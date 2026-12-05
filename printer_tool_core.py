#!/usr/bin/env python3
"""Operations controller for the CC2 PrinterTool TUI.

Existing capture and mesh algorithms are called directly and remain separate.
"""

import base64
import ctypes
from ctypes import wintypes
import hashlib
import json
import logging
from logging.handlers import RotatingFileHandler
import math
import os
import shutil
import sys
import threading
import time
import uuid
from datetime import datetime
from pathlib import Path
from types import SimpleNamespace

import paho.mqtt.client as mqtt

from cc2_mesh_sniffer import MeshSniffer
from cc2_bed_mesh_3d import (
    build_mesh_report,
    find_best_mesh_phase,
    load_events,
    plot_heatmap,
    save_csv,
    save_interactive_html,
    to_arrays,
)
from mesh_viewer import save_combined_viewer, save_delta_outputs


def application_root():
    """Keep user data beside the EXE, never in PyInstaller's temp directory."""
    if getattr(sys, "frozen", False):
        return Path(sys.executable).resolve().parent
    return Path(__file__).resolve().parent


def unique_stamp():
    return datetime.now().strftime("%Y%m%d_%H%M%S_%f")


def check_connection(host, password, port=1883, user="elegoo", timeout=10):
    """Check MQTT connectivity and authentication without creating a dump."""
    host = host.strip()
    if not host:
        raise ValueError("Укажите IP-адрес принтера.")
    if not password:
        raise ValueError("Укажите пароль для подключения.")

    client_id = "0cli" + uuid.uuid4().hex[:6]
    client = mqtt.Client(client_id=client_id)
    client.username_pw_set(user, password)
    connected = threading.Event()
    result = {"rc": None}

    def on_connect(client, userdata, flags, rc):
        result["rc"] = int(rc)
        connected.set()

    client.on_connect = on_connect
    try:
        client.connect(host, port, keepalive=60)
        client.loop_start()
        if not connected.wait(timeout):
            raise ConnectionError("Принтер не ответил. Проверьте IP-адрес и сеть.")
        if result["rc"] != 0:
            if result["rc"] in (4, 5):
                raise PermissionError("Неверный пароль или отклонена авторизация.")
            raise ConnectionError(f"Подключение отклонено принтером (код {result['rc']}).")
    except (PermissionError, ConnectionError):
        raise
    except TimeoutError as exc:
        raise ConnectionError("Принтер недоступен. Проверьте IP-адрес и сеть.") from exc
    except OSError as exc:
        raise ConnectionError(f"Не удалось подключиться: {exc}") from exc
    finally:
        try:
            client.disconnect()
        finally:
            client.loop_stop()


class _DataBlob(ctypes.Structure):
    _fields_ = [("cbData", wintypes.DWORD), ("pbData", ctypes.POINTER(ctypes.c_byte))]


def _protect_password(password):
    """Encrypt with Windows DPAPI for the current Windows user."""
    if sys.platform != "win32":
        raise OSError("Сохранение пароля поддерживается только в Windows.")
    raw = password.encode("utf-8")
    source_buffer = ctypes.create_string_buffer(raw)
    source = _DataBlob(len(raw), ctypes.cast(source_buffer, ctypes.POINTER(ctypes.c_byte)))
    target = _DataBlob()
    function = ctypes.windll.crypt32.CryptProtectData
    function.argtypes = [
        ctypes.POINTER(_DataBlob), wintypes.LPCWSTR, ctypes.c_void_p,
        ctypes.c_void_p, ctypes.c_void_p, wintypes.DWORD, ctypes.POINTER(_DataBlob),
    ]
    function.restype = wintypes.BOOL
    try:
        if not function(ctypes.byref(source), "PrinterTool", None, None, None, 0, ctypes.byref(target)):
            raise ctypes.WinError()
        encrypted = ctypes.string_at(target.pbData, target.cbData)
    finally:
        if target.pbData:
            ctypes.windll.kernel32.LocalFree(target.pbData)
    return base64.b64encode(encrypted).decode("ascii")


def _unprotect_password(encoded):
    if sys.platform != "win32":
        raise OSError("Чтение сохранённого пароля поддерживается только в Windows.")
    raw = base64.b64decode(encoded, validate=True)
    source_buffer = ctypes.create_string_buffer(raw)
    source = _DataBlob(len(raw), ctypes.cast(source_buffer, ctypes.POINTER(ctypes.c_byte)))
    target = _DataBlob()
    function = ctypes.windll.crypt32.CryptUnprotectData
    function.argtypes = [
        ctypes.POINTER(_DataBlob), ctypes.c_void_p, ctypes.c_void_p,
        ctypes.c_void_p, ctypes.c_void_p, wintypes.DWORD, ctypes.POINTER(_DataBlob),
    ]
    function.restype = wintypes.BOOL
    try:
        if not function(ctypes.byref(source), None, None, None, None, 0, ctypes.byref(target)):
            raise ctypes.WinError()
        decrypted = ctypes.string_at(target.pbData, target.cbData)
    finally:
        if target.pbData:
            ctypes.windll.kernel32.LocalFree(target.pbData)
    return decrypted.decode("utf-8")


class PrinterToolCore:
    def __init__(self, root=None):
        self.root = Path(root).resolve() if root else application_root()
        self.dumps_dir = self.root / "dumps"
        self.results_dir = self.root / "results"
        self.logs_dir = self.root / "logs"
        for directory in (self.dumps_dir, self.results_dir, self.logs_dir):
            directory.mkdir(parents=True, exist_ok=True)
        self.log_path = self.logs_dir / "application.log"
        self.settings_path = self.root / "settings.json"
        self.logger = logging.getLogger(f"PrinterTool.{id(self)}")
        self.logger.setLevel(logging.INFO)
        self.logger.propagate = False
        handler = RotatingFileHandler(
            self.log_path, maxBytes=1_000_000, backupCount=3, encoding="utf-8"
        )
        handler.setFormatter(logging.Formatter("%(asctime)s | %(levelname)s | %(message)s"))
        self.logger.addHandler(handler)
        self.sniffer = None
        self.capture_thread = None
        self.capture_error = None
        self.active_dump_dir = None
        self.active_dump_path = None
        self.capture_started_monotonic = None
        self.capture_message_count = 0
        self.capture_last_message_monotonic = None
        self.capture_disconnected = False
        self.logger.info("Приложение запущено")

    def recent_logs(self, count=100):
        if not self.log_path.exists():
            return []
        lines = self.log_path.read_text(encoding="utf-8", errors="replace").splitlines()
        return lines[-count:]

    def _read_profiles(self):
        if not self.settings_path.exists():
            return []
        try:
            document = json.loads(self.settings_path.read_text(encoding="utf-8"))
            return document.get("profiles", [])
        except (OSError, json.JSONDecodeError) as exc:
            raise ValueError("Не удалось прочитать файл профилей.") from exc

    def _write_profiles(self, profiles):
        profiles.sort(key=lambda item: (item.get("name", ""), item["host"]))
        temporary = self.settings_path.with_suffix(".tmp")
        temporary.write_text(
            json.dumps({"profiles": profiles}, ensure_ascii=False, indent=2), encoding="utf-8"
        )
        temporary.replace(self.settings_path)

    def load_profiles(self):
        """Return saved printer profiles with passwords decrypted in memory only."""
        try:
            return [{
                "host": item["host"],
                "name": item.get("name") or item["host"],
                "password": _unprotect_password(item["protected_password"]),
            } for item in self._read_profiles()]
        except (OSError, ValueError, KeyError, TypeError, json.JSONDecodeError) as exc:
            self.logger.error("Не удалось прочитать сохранённые принтеры: %s", exc)
            raise ValueError(
                "Сохранённые профили повреждены или принадлежат другому пользователю Windows. "
                "Добавьте принтер заново."
            ) from exc

    def save_profile(self, host, password, name=None):
        """Create or replace one host profile without storing plaintext credentials."""
        host = host.strip()
        name = name.strip() if name is not None else ""
        if not host or not password:
            raise ValueError("Для сохранения профиля нужны IP-адрес и пароль.")
        profiles = self._read_profiles()
        previous = next((item for item in profiles if item.get("host") == host), None)
        name = name or (previous or {}).get("name") or host
        updated = {
            "host": host,
            "name": name,
            "protected_password": _protect_password(password),
        }
        profiles = [item for item in profiles if item.get("host") != host]
        profiles.append(updated)
        self._write_profiles(profiles)
        self.logger.info("Сохранён защищённый профиль принтера %s", host)

    def rename_profile(self, host, name):
        name = name.strip()
        if not name:
            raise ValueError("Название принтера не может быть пустым.")
        profiles = self._read_profiles()
        if not any(item.get("host") == host for item in profiles):
            raise ValueError("Сохранённый принтер не найден.")
        for item in profiles:
            if item.get("host") == host:
                item["name"] = name
        self._write_profiles(profiles)
        self.logger.info("Профиль %s переименован", host)

    def delete_profile(self, host):
        profiles = self._read_profiles()
        remaining = [item for item in profiles if item.get("host") != host]
        if len(remaining) == len(profiles):
            raise ValueError("Сохранённый принтер не найден.")
        self._write_profiles(remaining)
        self.logger.info("Профиль %s удалён", host)

    def write_status(self, dump_dir, status, **extra):
        path = Path(dump_dir) / "operation.json"
        document = {}
        if path.exists():
            document = json.loads(path.read_text(encoding="utf-8"))
        document.update(extra)
        document["status"] = status
        document["updated_at"] = datetime.now().isoformat(timespec="seconds")
        temporary = path.with_suffix(".tmp")
        temporary.write_text(json.dumps(document, ensure_ascii=False, indent=2), encoding="utf-8")
        temporary.replace(path)

    def recover_unfinished(self):
        """Mark interrupted captures as incomplete and return their directories."""
        recovered = []
        if not self.dumps_dir.exists():
            return recovered
        for status_path in sorted(self.dumps_dir.glob("dump_*/operation.json")):
            try:
                document = json.loads(status_path.read_text(encoding="utf-8"))
            except (OSError, json.JSONDecodeError):
                continue
            if document.get("status") == "recording":
                self.write_status(
                    status_path.parent,
                    "incomplete",
                    recovered_after_restart=True,
                    message="Обнаружена незавершённая операция записи дампа",
                )
                self.logger.warning("Незавершённая запись: %s", status_path.parent.name)
                recovered.append(status_path.parent)
        return recovered

    def check_preflight(self):
        """Check local storage before creating the next operation directory."""
        if self.sniffer is not None:
            raise RuntimeError("Другая запись уже выполняется. Сначала завершите её.")
        if not os.access(self.dumps_dir, os.W_OK):
            raise PermissionError("Папка приложения недоступна для записи. Переместите её из системного каталога.")
        free_mb = shutil.disk_usage(self.root).free / (1024 * 1024)
        if free_mb < 20:
            raise OSError(f"Недостаточно места на диске: доступно {free_mb:.1f} МБ, нужно минимум 20 МБ.")
        return {"free_mb": free_mb, "storage_writable": True}

    def capture_snapshot(self):
        now = time.monotonic()
        started = self.capture_started_monotonic
        last = self.capture_last_message_monotonic
        return {
            "elapsed_seconds": max(0, int(now - started)) if started is not None else 0,
            "messages": self.capture_message_count,
            "seconds_since_message": max(0, int(now - last)) if last is not None else None,
            "disconnected": self.capture_disconnected,
            "error": self.capture_error,
        }

    def start_capture(self, host, password, port=1883, user="elegoo"):
        self.check_preflight()
        dump_dir = self.dumps_dir / f"dump_{unique_stamp()}"
        dump_dir.mkdir(parents=True, exist_ok=False)
        dump_path = dump_dir / "config_dump.jsonl"
        self.write_status(
            dump_dir,
            "recording",
            created_at=datetime.now().isoformat(timespec="seconds"),
            printer_host=host,
            dump_file=dump_path.name,
        )
        args = SimpleNamespace(
            host=host.strip(), port=port, user=user, password=password,
            topic="#", output=dump_path,
        )
        try:
            self.sniffer = MeshSniffer(args)
        except Exception:
            self.write_status(dump_dir, "incomplete", message="Не удалось создать дамп")
            raise
        self.active_dump_dir = dump_dir
        self.active_dump_path = dump_path
        self.capture_error = None
        self.capture_started_monotonic = time.monotonic()
        self.capture_message_count = 0
        self.capture_last_message_monotonic = None
        self.capture_disconnected = False

        original_message = getattr(self.sniffer, "on_message", None)
        if original_message is not None:
            def monitored_message(client, userdata, message):
                self.capture_message_count += 1
                self.capture_last_message_monotonic = time.monotonic()
                original_message(client, userdata, message)
            self.sniffer.client.on_message = monitored_message

        original_connect = getattr(self.sniffer, "on_connect", None)
        if original_connect is not None:
            def monitored_connect(client, userdata, flags, rc):
                original_connect(client, userdata, flags, rc)
                if rc == 0:
                    self.capture_disconnected = False
            self.sniffer.client.on_connect = monitored_connect

        def monitored_disconnect(client, userdata, rc):
            self.capture_disconnected = True
        self.sniffer.client.on_disconnect = monitored_disconnect
        self.logger.info("Начало записи дампа для %s: %s", host, dump_dir.name)
        self.capture_thread = threading.Thread(target=self._capture_worker, daemon=True)
        self.capture_thread.start()
        return dump_dir

    def _capture_worker(self):
        try:
            self.sniffer.run()
        except Exception as exc:
            self.capture_error = str(exc)
            self.logger.error("Ошибка записи: %s", exc)

    def stop_capture(self):
        """Stop only on explicit user request, then verify a complete mesh."""
        if self.sniffer is None or self.active_dump_dir is None:
            raise RuntimeError("Активная запись отсутствует.")
        dump_dir = self.active_dump_dir
        self.logger.info("Остановка записи: %s", dump_dir.name)
        try:
            self.sniffer.client.disconnect()
        except Exception as exc:
            self.logger.warning("Ошибка отключения MQTT: %s", exc)
        self.capture_thread.join(timeout=10)
        if self.capture_thread.is_alive():
            self.write_status(dump_dir, "incomplete", message="Не удалось остановить MQTT-поток")
            raise RuntimeError("Не удалось корректно остановить запись. Дамп помечен как незавершённый.")
        if not self.sniffer.raw_log.closed:
            self.sniffer.raw_log.close()
        self.sniffer = None
        self.capture_thread = None

        try:
            validation = self.validate_dump(self.active_dump_path)
        except Exception as exc:
            self.write_status(
                dump_dir, "incomplete", message=str(exc), capture_error=self.capture_error,
            )
            self.logger.error("Дамп не прошёл проверку: %s", exc)
            raise
        self.write_status(dump_dir, "completed", validation=validation)
        self.logger.info("Дамп успешно сохранён и проверен: %s", dump_dir.name)
        return dump_dir

    def cancel_capture(self):
        if self.sniffer is None:
            return
        dump_dir = self.active_dump_dir
        try:
            self.sniffer.client.disconnect()
        except Exception:
            pass
        self.capture_thread.join(timeout=10)
        if self.capture_thread.is_alive():
            self.write_status(dump_dir, "incomplete", message="Не удалось остановить MQTT-поток")
            raise RuntimeError(
                "Не удалось корректно остановить запись. Файл оставлен открытым; "
                "не удаляйте его и повторите завершение работы."
            )
        if not self.sniffer.raw_log.closed:
            self.sniffer.raw_log.close()
        self.sniffer = None
        self.capture_thread = None
        self.write_status(
            dump_dir, "incomplete", message="Запись остановлена пользователем",
            capture_error=self.capture_error,
        )
        self.logger.warning("Запись остановлена пользователем: %s", dump_dir.name)

    def close(self):
        """Release log handlers without touching any existing dump."""
        for handler in list(self.logger.handlers):
            handler.close()
            self.logger.removeHandler(handler)

    def validate_dump(self, dump_path):
        dump_path = Path(dump_path)
        if not dump_path.is_file() or dump_path.stat().st_size == 0:
            raise ValueError("Файл дампа отсутствует или пуст. Повторите запись.")
        lines = 0
        with dump_path.open("r", encoding="utf-8") as handle:
            for line_number, line in enumerate(handle, 1):
                if not line.strip():
                    continue
                try:
                    record = json.loads(line)
                except json.JSONDecodeError as exc:
                    raise ValueError(f"Дамп повреждён: ошибка JSON в строке {line_number}.") from exc
                if not isinstance(record, dict) or "topic" not in record:
                    raise ValueError(f"Дамп повреждён: неверная запись в строке {line_number}.")
                lines += 1
        if lines == 0:
            raise ValueError("Дамп не содержит данных. Повторите запись.")

        events = load_events(dump_path)
        sub, points = find_best_mesh_phase(events)
        if not points:
            raise ValueError("В дампе не найдена калибровка стола.")
        try:
            build_mesh_report(dump_path, events, sub, points)
        except ValueError as exc:
            raise ValueError(f"Дамп неполный: {exc}") from exc
        return {
            "jsonl_lines": lines,
            "position_samples": len(events),
            "mesh_points": len(points),
            "sub_status": sub,
            "size_bytes": dump_path.stat().st_size,
        }

    def diagnose_dump(self, dump_path):
        """Return safe diagnostics without presenting an incomplete mesh as valid."""
        dump_path = Path(dump_path)
        diagnostics = {
            "path": dump_path, "jsonl_lines": 0, "invalid_lines": [],
            "position_samples": 0, "mesh_points": 0, "missing_coordinates": [],
            "unexpected_coordinates": [], "capture_error": None,
        }
        status_path = dump_path.parent / "operation.json"
        if status_path.exists():
            try:
                operation = json.loads(status_path.read_text(encoding="utf-8"))
                diagnostics["capture_error"] = operation.get("capture_error") or operation.get("message")
            except (OSError, json.JSONDecodeError):
                pass
        if not dump_path.is_file():
            return diagnostics
        with dump_path.open("r", encoding="utf-8", errors="replace") as handle:
            for line_number, line in enumerate(handle, 1):
                if not line.strip():
                    continue
                try:
                    record = json.loads(line)
                    if not isinstance(record, dict) or "topic" not in record:
                        raise ValueError
                    diagnostics["jsonl_lines"] += 1
                except (json.JSONDecodeError, ValueError):
                    diagnostics["invalid_lines"].append(line_number)
        try:
            events = load_events(dump_path)
            sub, points = find_best_mesh_phase(events)
            points = points or {}
            diagnostics["position_samples"] = len(events)
            diagnostics["mesh_points"] = len(points)
            diagnostics["sub_status"] = sub
            from cc2_bed_mesh_3d import EXPECTED_GRID
            diagnostics["missing_coordinates"] = sorted(EXPECTED_GRID - set(points))
            diagnostics["unexpected_coordinates"] = sorted(set(points) - EXPECTED_GRID)
        except Exception as exc:
            diagnostics["analysis_error"] = str(exc)
        return diagnostics

    @staticmethod
    def _map_output_paths(result_dir):
        result_dir = Path(result_dir)
        return {
            "csv": result_dir / "mesh_grid.csv",
            "heatmap": result_dir / "mesh_heatmap.png",
            "html": result_dir / "mesh_3d_interactive.html",
            "heatmap_relative": result_dir / "mesh_heatmap_relative.png",
            "html_relative": result_dir / "mesh_3d_relative.html",
            "viewer": result_dir / "mesh_viewer.html",
            "report": result_dir / "mesh_report.json",
        }

    @staticmethod
    def _file_sha256(path):
        digest = hashlib.sha256()
        with Path(path).open("rb") as handle:
            for block in iter(lambda: handle.read(1024 * 1024), b""):
                digest.update(block)
        return digest.hexdigest()

    def _find_reusable_analysis(self, dump_path, dump_sha256, validation):
        """Find a complete existing map for the same path or identical content."""
        normalized_path = os.path.normcase(str(dump_path))
        for report_path in sorted(self.results_dir.glob("map_*/mesh_report.json"), reverse=True):
            try:
                report = json.loads(report_path.read_text(encoding="utf-8"))
                source = report["source"]
                stored_sha256 = source.get("sha256")
                if stored_sha256:
                    if stored_sha256 != dump_sha256:
                        continue
                else:
                    # Maps created before hashes were introduced can be matched by path.
                    stored_path = source.get("dump")
                    if not stored_path or os.path.normcase(str(Path(stored_path).resolve())) != normalized_path:
                        continue
                if "summary" not in report or "relative_zero_reference_mm" not in report["summary"]:
                    continue
                result_dir = report_path.parent
                paths = self._map_output_paths(result_dir)
                if not all(path.is_file() and path.stat().st_size > 0 for path in paths.values()):
                    continue
            except (OSError, ValueError, KeyError, TypeError, json.JSONDecodeError):
                continue
            self.logger.info("Найдена ранее созданная карта: %s", result_dir.name)
            return {
                "result_dir": result_dir, "paths": paths, "report": report,
                "validation": validation, "source_dump": dump_path, "reused": True,
            }
        return None

    def analyze_dump(self, dump_path):
        """Reuse a complete existing map or run the unchanged mesh functions."""
        dump_path = Path(dump_path).resolve()
        self.logger.info("Начало формирования карты: %s", dump_path)
        validation = self.validate_dump(dump_path)
        dump_sha256 = self._file_sha256(dump_path)
        existing = self._find_reusable_analysis(dump_path, dump_sha256, validation)
        if existing is not None:
            return existing

        events = load_events(dump_path)
        sub, points = find_best_mesh_phase(events)
        report = build_mesh_report(dump_path, events, sub, points)
        report["source"]["sha256"] = dump_sha256

        result_dir = self.results_dir / f"map_{unique_stamp()}"
        result_dir.mkdir(parents=True, exist_ok=False)
        xs, ys, grid = to_arrays(points)
        paths = self._map_output_paths(result_dir)
        save_csv(xs, ys, grid, paths["csv"])
        plot_heatmap(xs, ys, grid, paths["heatmap"])
        save_interactive_html(xs, ys, grid, paths["html"])
        plot_heatmap(xs, ys, grid, paths["heatmap_relative"], relative=True)
        save_interactive_html(xs, ys, grid, paths["html_relative"], relative=True)
        save_combined_viewer(xs, ys, grid, paths["viewer"])
        report["summary"]["relative_zero_reference_mm"] = float(
            sum(point["z"] for point in report["points"]) / len(report["points"])
        )
        paths["report"].write_text(
            json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8"
        )
        for path in paths.values():
            if not path.is_file() or path.stat().st_size == 0:
                raise OSError(f"Не удалось создать выходной файл: {path.name}")
        self.logger.info("Карта успешно сформирована: %s", result_dir.name)
        return {
            "result_dir": result_dir,
            "paths": paths,
            "report": report,
            "validation": validation,
            "source_dump": dump_path,
            "reused": False,
        }

    @staticmethod
    def _comparison_output_paths(result_dir):
        result_dir = Path(result_dir)
        return {
            "csv": result_dir / "delta_grid.csv",
            "heatmap": result_dir / "comparison_heatmap.png",
            "viewer": result_dir / "comparison_3d.html",
            "report": result_dir / "comparison.json",
        }

    def _find_reusable_comparison(self, first_path, second_path, first_sha256, second_sha256):
        """Find a complete comparison of the same ordered pair of dump contents."""
        for report_path in sorted(self.results_dir.glob("comparison_*/comparison.json"), reverse=True):
            try:
                report = json.loads(report_path.read_text(encoding="utf-8"))
                source = report["source"]
                if (source["first_sha256"] != first_sha256 or
                        source["second_sha256"] != second_sha256):
                    continue
                if "summary" not in report or "points" not in report:
                    continue
                result_dir = report_path.parent
                paths = self._comparison_output_paths(result_dir)
                if not all(path.is_file() and path.stat().st_size > 0 for path in paths.values()):
                    continue
                point_count = int(report["summary"]["point_count"])
            except (OSError, ValueError, KeyError, TypeError, json.JSONDecodeError):
                continue
            self.logger.info("Найдено ранее созданное сравнение: %s", result_dir.name)
            return {
                "result_dir": result_dir, "paths": paths, "report": report,
                "validation": {"mesh_points": point_count},
                "source_dump": second_path, "first_dump": first_path, "reused": True,
            }
        return None

    def compare_dumps(self, first_path, second_path):
        """Reuse or create a second-minus-first comparison, preserving both sources."""
        first_path = Path(first_path).resolve()
        second_path = Path(second_path).resolve()
        if first_path == second_path:
            raise ValueError("Выберите два разных дампа.")
        self.validate_dump(first_path)
        self.validate_dump(second_path)
        first_sha256 = self._file_sha256(first_path)
        second_sha256 = self._file_sha256(second_path)
        existing = self._find_reusable_comparison(
            first_path, second_path, first_sha256, second_sha256,
        )
        if existing is not None:
            return existing

        first_events = load_events(first_path)
        second_events = load_events(second_path)
        _, first_points = find_best_mesh_phase(first_events)
        _, second_points = find_best_mesh_phase(second_events)
        if set(first_points) != set(second_points):
            raise ValueError("Сетки замеров различаются; сравнение невозможно.")
        xs, ys, first_grid = to_arrays(first_points)
        _, _, second_grid = to_arrays(second_points)
        delta = second_grid - first_grid
        values = [float(value) for value in delta.flat]
        mean_delta = sum(values) / len(values)
        rms = math.sqrt(sum(value * value for value in values) / len(values))
        centered_rms = math.sqrt(sum((value - mean_delta) ** 2 for value in values) / len(values))
        max_index = max(range(len(values)), key=lambda index: abs(values[index]))

        result_dir = self.results_dir / f"comparison_{unique_stamp()}"
        result_dir.mkdir(parents=True, exist_ok=False)
        paths = self._comparison_output_paths(result_dir)
        save_delta_outputs(
            xs, ys, delta, paths["csv"], paths["heatmap"], paths["viewer"],
            first_grid=first_grid, second_grid=second_grid,
        )
        keys = sorted(first_points)
        points = [{
            "x": x, "y": y, "first_z_mm": first_points[(x, y)],
            "second_z_mm": second_points[(x, y)],
            "delta_second_minus_first_mm": second_points[(x, y)] - first_points[(x, y)],
        } for x, y in keys]
        summary = {
            "definition": "second minus first",
            "point_count": len(values), "mean_delta_mm": mean_delta,
            "rms_delta_mm": rms, "centered_rms_delta_mm": centered_rms,
            "max_abs_delta_mm": abs(values[max_index]),
            "z_min_mm": min(values), "z_max_mm": max(values),
            "peak_to_valley_mm": max(values) - min(values),
            "relative_zero_reference_mm": 0.0,
        }
        report = {
            "summary": summary, "points": points,
            "source": {
                "first_dump": str(first_path), "second_dump": str(second_path),
                "first_sha256": first_sha256, "second_sha256": second_sha256,
            },
        }
        paths["report"].write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
        for path in paths.values():
            if not path.is_file() or path.stat().st_size == 0:
                raise OSError(f"Не удалось создать результат сравнения: {path.name}")
        self.logger.info("Сравнение замеров создано: %s", result_dir.name)
        return {
            "result_dir": result_dir, "paths": paths, "report": report,
            "validation": {"mesh_points": len(values)},
            "source_dump": second_path, "first_dump": first_path, "reused": False,
        }

    def list_dumps(self):
        records = []
        for dump_path in sorted(self.dumps_dir.glob("dump_*/config_dump.jsonl"), reverse=True):
            dump_dir = dump_path.parent
            status_path = dump_dir / "operation.json"
            document = {}
            if status_path.exists():
                try:
                    document = json.loads(status_path.read_text(encoding="utf-8"))
                except (OSError, json.JSONDecodeError):
                    pass
            records.append({
                "name": dump_dir.name,
                "path": dump_path,
                "directory": dump_dir,
                "status": document.get("status", "unknown"),
                "created_at": document.get("created_at"),
                "size_bytes": dump_path.stat().st_size,
                "validation": document.get("validation"),
            })
        return records
