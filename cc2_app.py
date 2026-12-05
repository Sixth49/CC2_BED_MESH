#!/usr/bin/env python3
"""CC2 Bed Mesh — sequential Textual interface for CC2 capture and bed maps."""

import os
import webbrowser

from textual import work
from textual.app import App, ComposeResult
from textual.containers import Horizontal, Vertical, VerticalScroll
from textual.screen import ModalScreen, Screen
from textual.widgets import (
    Button, Checkbox, Footer, Header, Input, Label, ListItem, ListView, Select, Static,
)

from printer_tool_core import PrinterToolCore, check_connection


STATUS_NAMES = {
    "completed": "Завершён и проверен",
    "incomplete": "Незавершён",
    "recording": "Запись выполняется",
    "unknown": "Статус неизвестен",
}


class ConfirmExitScreen(ModalScreen[bool]):
    def compose(self) -> ComposeResult:
        with Vertical(classes="dialog"):
            yield Static("Выйти из CC2 Bed Mesh?", classes="title")
            yield Static("Если идёт запись, она будет остановлена и помечена как незавершённая.")
            with Horizontal(classes="buttons"):
                yield Button("Выйти", id="confirm-exit", variant="error")
                yield Button("Остаться", id="cancel-exit", variant="primary")

    def on_button_pressed(self, event: Button.Pressed):
        self.dismiss(event.button.id == "confirm-exit")


class ConfirmActionScreen(ModalScreen[bool]):
    def __init__(self, title, message, confirm_label="Подтвердить"):
        super().__init__()
        self.title_text = title
        self.message = message
        self.confirm_label = confirm_label

    def compose(self) -> ComposeResult:
        with Vertical(classes="dialog"):
            yield Static(self.title_text, classes="title")
            yield Static(self.message)
            with Horizontal(classes="buttons"):
                yield Button(self.confirm_label, id="confirm-action", variant="error")
                yield Button("Отмена", id="cancel-action", variant="primary")

    def on_button_pressed(self, event: Button.Pressed):
        self.dismiss(event.button.id == "confirm-action")


class RenameProfileScreen(ModalScreen[str]):
    def __init__(self, current_name):
        super().__init__()
        self.current_name = current_name

    def compose(self) -> ComposeResult:
        with Vertical(classes="dialog"):
            yield Static("Название принтера", classes="title")
            yield Input(value=self.current_name, id="profile-name-input")
            with Horizontal(classes="buttons"):
                yield Button("Сохранить", id="save-name", variant="primary")
                yield Button("Отмена", id="cancel-name")

    def on_button_pressed(self, event: Button.Pressed):
        if event.button.id == "save-name":
            self.dismiss(self.query_one("#profile-name-input", Input).value.strip())
        else:
            self.dismiss(None)


class HelpScreen(Screen):
    def compose(self) -> ComposeResult:
        yield Header()
        with VerticalScroll(classes="panel"):
            yield Static("Справка CC2 Bed Mesh", classes="title")
            yield Static(
                "1. Выберите сохранённый принтер или введите IP и пароль нового.\n"
                "2. После проверки нажмите «Начать запись дампа» и запустите автовыравнивание.\n"
                "3. Подтвердите начало записи. Следите за счётчиком сообщений и временем связи.\n"
                "4. Дождитесь ПОЛНОГО завершения процедуры и нажмите «Автовыравнивание завершено».\n"
                "5. После проверки сформируйте карту. Остановка всегда ручная.\n\n"
                "Нулевой режим — отклонения от среднего уровня 121 точки, а не аппаратный Z=0.\n"
                "В просмотрщике доступны абсолютные и относительные 3D/тепловые карты.\n\n"
                "Управление: Tab и стрелки — навигация, Enter — выбор, Esc — назад.\n"
                "Ctrl+Q — выход. Во время записи закрытие требует подтверждения.\n"
                "Старые дампы и результаты не перезаписываются."
            )
            yield Button("Назад", id="back")
        yield Footer()

    def on_button_pressed(self, event: Button.Pressed):
        if event.button.id == "back":
            self.app.pop_screen()


class MainMenuScreen(Screen):
    def compose(self) -> ComposeResult:
        yield Header()
        with Vertical(classes="panel"):
            yield Static("CC2 Bed Mesh — Elegoo Centauri Carbon 2", classes="title")
            yield Static("Запись конфигурации и формирование карты стола")
            yield Button("Новая запись дампа", id="new-capture", variant="primary")
            yield Button("Сформировать карту из существующего дампа", id="existing-dump")
            yield Button("Сравнить два замера", id="compare-dumps")
            yield Button("Журнал операций", id="show-log")
            yield Button("Справка", id="help")
            yield Button("Выход", id="exit")
        yield Footer()

    def on_button_pressed(self, event: Button.Pressed):
        if event.button.id == "new-capture":
            self.app.push_screen(ConnectionScreen())
        elif event.button.id == "existing-dump":
            self.app.push_screen(ExistingDumpsScreen())
        elif event.button.id == "compare-dumps":
            self.app.push_screen(CompareDumpsScreen())
        elif event.button.id == "show-log":
            self.app.push_screen(LogScreen())
        elif event.button.id == "help":
            self.app.push_screen(HelpScreen())
        elif event.button.id == "exit":
            self.app.request_exit()


class ConnectionScreen(Screen):
    def __init__(self):
        super().__init__()
        self.profiles = {}

    def compose(self) -> ComposeResult:
        yield Header()
        with VerticalScroll(classes="panel"):
            yield Static("Новая запись — подключение", classes="title")
            yield Static("Выберите сохранённый принтер или добавьте новый.")
            yield Select([("Новый принтер", "__new__")], value="__new__", allow_blank=False, id="profile-select")
            yield Label("Название в списке")
            yield Input(placeholder="Например, Домашний CC2", id="profile-name")
            yield Label("IP-адрес принтера")
            yield Input(placeholder="Например, 192.168.1.50", id="host")
            yield Label("Пароль / LAN-код")
            yield Input(password=True, placeholder="Пароль", id="password")
            yield Checkbox("Сохранить принтер (пароль шифруется Windows)", True, id="remember")
            yield Static("Пароль не записывается в журнал.", id="status", classes="status")
            with Horizontal(classes="buttons"):
                yield Button("Проверить подключение", id="connect", variant="primary")
                yield Button("Назад", id="back")
            with Horizontal(classes="buttons"):
                yield Button("Переименовать", id="rename-profile", disabled=True)
                yield Button("Удалить из списка", id="delete-profile", variant="error", disabled=True)
        yield Footer()

    def on_mount(self):
        self.refresh_profiles()

    def refresh_profiles(self, selected_host=None):
        try:
            profiles = self.app.core.load_profiles()
        except Exception as exc:
            self.query_one("#status", Static).update(str(exc))
            return
        self.profiles = {profile["host"]: profile for profile in profiles}
        options = [("Новый принтер", "__new__")]
        options.extend((f"{p['name']} — {p['host']}", p["host"]) for p in profiles)
        select = self.query_one("#profile-select", Select)
        select.set_options(options)
        select.value = selected_host if selected_host in self.profiles else "__new__"
        self.fill_profile(select.value)
        self.query_one("#status", Static).update(
            f"Сохранённых принтеров: {len(profiles)}. Пароль не записывается в журнал."
        )

    def fill_profile(self, value):
        profile = self.profiles.get(str(value))
        self.query_one("#profile-name", Input).value = profile["name"] if profile else ""
        self.query_one("#host", Input).value = profile["host"] if profile else ""
        self.query_one("#password", Input).value = profile["password"] if profile else ""
        self.query_one("#rename-profile", Button).disabled = profile is None
        self.query_one("#delete-profile", Button).disabled = profile is None

    def on_select_changed(self, event: Select.Changed):
        if event.select.id == "profile-select":
            self.fill_profile(event.value)

    def selected_host(self):
        value = self.query_one("#profile-select", Select).value
        return str(value) if value in self.profiles else None

    def on_button_pressed(self, event: Button.Pressed):
        button_id = event.button.id
        if button_id == "back":
            self.app.pop_screen()
            return
        if button_id == "rename-profile" and self.selected_host():
            host = self.selected_host()
            self.app.push_screen(
                RenameProfileScreen(self.profiles[host]["name"]),
                lambda name: self.rename_done(host, name),
            )
            return
        if button_id == "delete-profile" and self.selected_host():
            host = self.selected_host()
            self.app.push_screen(
                ConfirmActionScreen("Удалить сохранённый принтер?", self.profiles[host]["name"], "Удалить"),
                lambda confirmed: self.delete_done(host, confirmed),
            )
            return
        if button_id != "connect":
            return
        host = self.query_one("#host", Input).value.strip()
        password = self.query_one("#password", Input).value
        self.query_one("#connect", Button).disabled = True
        self.query_one("#status", Static).update("Проверяем подключение…")
        self.connect_worker(host, password)

    def rename_done(self, host, name):
        if not name:
            return
        try:
            self.app.core.rename_profile(host, name)
            self.refresh_profiles(host)
        except Exception as exc:
            self.query_one("#status", Static).update(f"Ошибка: {exc}")

    def delete_done(self, host, confirmed):
        if not confirmed:
            return
        try:
            self.app.core.delete_profile(host)
            self.refresh_profiles()
        except Exception as exc:
            self.query_one("#status", Static).update(f"Ошибка: {exc}")

    @work(thread=True)
    def connect_worker(self, host, password):
        try:
            check_connection(host, password)
            self.app.core.logger.info("Подключение к %s успешно проверено", host)
        except Exception as exc:
            self.app.core.logger.error("Ошибка подключения к %s: %s", host, exc)
            self.app.call_from_thread(self._connection_failed, str(exc))
            return
        self.app.call_from_thread(self._connection_ok, host, password)

    def _connection_failed(self, message):
        self.query_one("#connect", Button).disabled = False
        self.query_one("#status", Static).update(f"Ошибка: {message}\nИсправьте данные и повторите.")

    def _connection_ok(self, host, password):
        if self.query_one("#remember", Checkbox).value:
            try:
                name = self.query_one("#profile-name", Input).value
                self.app.core.save_profile(host, password, name=name)
            except Exception as exc:
                self.app.core.logger.error("Ошибка сохранения профиля: %s", exc)
                self.app.notify(f"Подключено, но профиль не сохранён: {exc}", severity="warning")
        self.app.push_screen(RecordingScreen(host, password))


class RecordingScreen(Screen):
    def __init__(self, host, password):
        super().__init__()
        self.host = host
        self.password = password
        self.dump_dir = None
        self.dump_path = None
        self.stage = "connected"

    def compose(self) -> ComposeResult:
        yield Header()
        with VerticalScroll(classes="panel"):
            yield Static("Новая запись дампа", classes="title")
            yield Static("Подключение проверено успешно.", id="status", classes="status")
            yield Static("Нажмите «Начать запись дампа».", id="instructions")
            yield Static("", id="capture-stats", classes="stats")
            with Horizontal(classes="buttons"):
                yield Button("Начать запись дампа", id="prepare", variant="primary")
                yield Button("Я запустил автовыравнивание — начать запись", id="begin", variant="success")
                yield Button("Автовыравнивание завершено", id="finish", variant="success")
                yield Button("Сформировать карту стола", id="analyze", variant="primary")
                yield Button("Завершить работу", id="finish-app")
                yield Button("Прервать запись", id="cancel", variant="error")
                yield Button("Главное меню", id="menu")
        yield Footer()

    def on_mount(self):
        for button_id in ("begin", "finish", "analyze", "finish-app", "cancel", "menu"):
            self.query_one(f"#{button_id}", Button).display = False
        self.query_one("#capture-stats", Static).display = False
        self.set_interval(1.0, self.refresh_capture_stats)

    def set_stage(self, stage, status, instructions):
        self.stage = stage
        self.query_one("#status", Static).update(status)
        self.query_one("#instructions", Static).update(instructions)
        visibility = {
            "connected": {"prepare"},
            "ready": {"begin", "menu"},
            "recording": {"finish", "cancel"},
            "saved": {"analyze", "finish-app", "menu"},
            "busy": set(),
        }.get(stage, set())
        for button in self.query(Button):
            button.display = button.id in visibility
        self.query_one("#capture-stats", Static).display = stage == "recording"

    def refresh_capture_stats(self):
        if self.stage != "recording" or self.app.core.sniffer is None:
            return
        snapshot = self.app.core.capture_snapshot()
        elapsed = snapshot["elapsed_seconds"]
        duration = f"{elapsed // 60:02d}:{elapsed % 60:02d}"
        silence = snapshot["seconds_since_message"]
        if snapshot["disconnected"]:
            state = "Нет MQTT-соединения. Принтер может быть недоступен."
        elif snapshot["error"]:
            state = f"Ошибка записи: {snapshot['error']}"
        elif silence is None:
            state = "Ожидание первых сообщений. Проверьте, что автовыравнивание запущено."
        elif silence > 15:
            state = f"Данные не поступают {silence} с. Проверьте принтер и сеть."
        else:
            state = f"Данные поступают; последнее сообщение {silence} с назад."
        self.query_one("#capture-stats", Static).update(
            f"Время записи: {duration}\nMQTT-сообщений: {snapshot['messages']}\n{state}"
        )

    @work(thread=True)
    def _stop_worker(self):
        try:
            dump_dir = self.app.core.stop_capture()
        except Exception as exc:
            self.app.call_from_thread(self._stop_failed, str(exc))
            return
        self.app.call_from_thread(self._capture_saved, dump_dir)

    @work(thread=True)
    def _analyze_worker(self):
        try:
            result = self.app.core.analyze_dump(self.dump_path)
        except Exception as exc:
            self.app.core.logger.error("Ошибка формирования карты: %s", exc)
            self.app.call_from_thread(self._analysis_failed, str(exc))
            return
        self.app.call_from_thread(self._analysis_done, result)

    def on_button_pressed(self, event: Button.Pressed):
        button_id = event.button.id
        if button_id == "prepare":
            try:
                preflight = self.app.core.check_preflight()
            except Exception as exc:
                self.query_one("#status", Static).update(f"Проверка не пройдена: {exc}")
                return
            self.set_stage(
                "ready", f"Готовность к записи; свободно {preflight['free_mb']:.0f} МБ",
                "Запустите на экране принтера «Автовыравнивание», затем вернитесь сюда и подтвердите запуск.",
            )
        elif button_id == "begin":
            try:
                self.dump_dir = self.app.core.start_capture(self.host, self.password)
                self.dump_path = self.dump_dir / "config_dump.jsonl"
            except Exception as exc:
                self.set_stage("ready", f"Ошибка: {exc}", "Исправьте проблему и повторите запись.")
                return
            self.set_stage(
                "recording", "Идёт запись конфигурации…",
                "Дождитесь полного завершения автовыравнивания и нажмите «Автовыравнивание завершено».",
            )
            self.refresh_capture_stats()
        elif button_id == "finish":
            self.set_stage("busy", "Останавливаем запись и проверяем дамп…", "Не закрывайте приложение.")
            self._stop_worker()
        elif button_id == "cancel":
            self.app.push_screen(
                ConfirmActionScreen("Прервать запись?", "Полученные данные будут сохранены как незавершённые.", "Прервать"),
                self.cancel_done,
            )
        elif button_id == "analyze":
            self.set_stage("busy", "Формируем карту стола…", "Алгоритм анализа выполняется автоматически.")
            self._analyze_worker()
        elif button_id == "finish-app":
            self.app.request_exit()
        elif button_id == "menu":
            self.app.show_main()

    def cancel_done(self, confirmed):
        if not confirmed:
            return
        try:
            self.app.core.cancel_capture()
        except Exception as exc:
            self.query_one("#status", Static).update(f"Ошибка: {exc}")
            return
        self.app.show_main()

    def _capture_saved(self, dump_dir):
        self.set_stage(
            "saved", "Дамп успешно записан, сохранён и проверен.",
            "Хотите сформировать карту стола из полученных данных?",
        )

    def _stop_failed(self, message):
        self.set_stage(
            "saved", f"Дамп сохранён как незавершённый: {message}",
            "Можно вернуться в меню и посмотреть диагностику записи.",
        )
        self.query_one("#analyze", Button).display = False

    def _analysis_failed(self, message):
        self.set_stage(
            "saved", f"Ошибка формирования карты: {message}",
            "Дамп сохранён. Можно повторить попытку или вернуться в меню.",
        )

    def _analysis_done(self, result):
        self.app.push_screen(ResultScreen(result))


class ExistingDumpsScreen(Screen):
    def __init__(self):
        super().__init__()
        self.selected = None

    def compose(self) -> ComposeResult:
        yield Header()
        with Vertical(classes="panel"):
            yield Static("Существующие дампы", classes="title")
            yield Static("Выберите запись. Подключение к принтеру не требуется.")
            yield ListView(id="dumps-list")
            yield Static("", id="status", classes="status")
            with Horizontal(classes="buttons"):
                yield Button("Сформировать карту", id="analyze-existing", variant="primary", disabled=True)
                yield Button("Диагностика", id="diagnose", disabled=True)
                yield Button("Назад", id="back")
        yield Footer()

    def on_mount(self):
        list_view = self.query_one("#dumps-list", ListView)
        records = self.app.core.list_dumps()
        if not records:
            self.query_one("#status", Static).update("Сохранённых дампов пока нет.")
            return
        for record in records:
            created = record["created_at"] or record["name"]
            status = STATUS_NAMES.get(record["status"], record["status"])
            label = Label(f"{created} | {record['name']} | {status} | {record['size_bytes']} байт")
            item = ListItem(label)
            item.dump_record = record
            list_view.append(item)

    def on_list_view_selected(self, event: ListView.Selected):
        self.selected = event.item.dump_record
        self.query_one("#analyze-existing", Button).disabled = False
        self.query_one("#diagnose", Button).disabled = False
        self.query_one("#status", Static).update(f"Выбран: {self.selected['name']}")

    def on_button_pressed(self, event: Button.Pressed):
        if event.button.id == "back":
            self.app.pop_screen()
        elif event.button.id == "diagnose" and self.selected:
            self.show_diagnostics()
        elif event.button.id == "analyze-existing" and self.selected:
            self.query_one("#analyze-existing", Button).disabled = True
            self.query_one("#status", Static).update("Формируем карту…")
            self.analyze_worker(self.selected["path"])

    def show_diagnostics(self):
        info = self.app.core.diagnose_dump(self.selected["path"])
        missing = ", ".join(f"({x}, {y})" for x, y in info["missing_coordinates"][:12])
        if len(info["missing_coordinates"]) > 12:
            missing += "…"
        lines = [
            f"Диагностика {self.selected['name']}",
            f"Корректных строк JSONL: {info['jsonl_lines']}; ошибочных: {len(info['invalid_lines'])}",
            f"Позиционных событий: {info['position_samples']}; точек: {info['mesh_points']} из 121",
            f"Отсутствует координат: {len(info['missing_coordinates'])}",
        ]
        if missing:
            lines.append(f"Координаты: {missing}")
        if info["unexpected_coordinates"]:
            lines.append(f"Неожиданных координат: {len(info['unexpected_coordinates'])}")
        if info["capture_error"]:
            lines.append(f"Состояние записи: {info['capture_error']}")
        lines.append("Неполный дамп можно исследовать, но нельзя считать успешной картой.")
        self.query_one("#status", Static).update("\n".join(lines))

    @work(thread=True)
    def analyze_worker(self, path):
        try:
            result = self.app.core.analyze_dump(path)
        except Exception as exc:
            self.app.core.logger.error("Ошибка повторного анализа: %s", exc)
            self.app.call_from_thread(self._failed, str(exc))
            return
        self.app.call_from_thread(self._done, result)

    def _failed(self, message):
        self.query_one("#analyze-existing", Button).disabled = False
        self.query_one("#status", Static).update(f"Ошибка: {message}\nНажмите «Диагностика» для подробностей.")

    def _done(self, result):
        self.app.push_screen(ResultScreen(result))


class CompareDumpsScreen(Screen):
    def compose(self) -> ComposeResult:
        records = self.app.core.list_dumps()
        options = [(record["name"], str(record["path"])) for record in records]
        yield Header()
        with VerticalScroll(classes="panel"):
            yield Static("Сравнение двух замеров", classes="title")
            yield Static("Разница вычисляется как «второй замер минус первый». Исходники не изменяются.")
            yield Label("Первый замер")
            yield Select(options, prompt="Выберите дамп", id="compare-first")
            yield Label("Второй замер")
            yield Select(options, prompt="Выберите дамп", id="compare-second")
            yield Static("", id="status", classes="status")
            with Horizontal(classes="buttons"):
                yield Button("Сравнить", id="run-comparison", variant="primary", disabled=True)
                yield Button("Назад", id="back")
        yield Footer()

    def on_select_changed(self, event: Select.Changed):
        first = self.query_one("#compare-first", Select).value
        second = self.query_one("#compare-second", Select).value
        enabled = first != Select.BLANK and second != Select.BLANK and first != second
        self.query_one("#run-comparison", Button).disabled = not enabled

    def on_button_pressed(self, event: Button.Pressed):
        if event.button.id == "back":
            self.app.pop_screen()
        elif event.button.id == "run-comparison":
            first = self.query_one("#compare-first", Select).value
            second = self.query_one("#compare-second", Select).value
            self.query_one("#run-comparison", Button).disabled = True
            self.query_one("#status", Static).update("Сравниваем 121 точку…")
            self.compare_worker(first, second)

    @work(thread=True)
    def compare_worker(self, first, second):
        try:
            result = self.app.core.compare_dumps(first, second)
        except Exception as exc:
            self.app.core.logger.error("Ошибка сравнения: %s", exc)
            self.app.call_from_thread(self._failed, str(exc))
            return
        self.app.call_from_thread(self._done, result)

    def _failed(self, message):
        self.query_one("#run-comparison", Button).disabled = False
        self.query_one("#status", Static).update(f"Ошибка: {message}")

    def _done(self, result):
        self.app.push_screen(ResultScreen(result))


class LogScreen(Screen):
    def compose(self) -> ComposeResult:
        yield Header()
        with Vertical(classes="panel"):
            yield Static("Журнал операций — последние 100 событий", classes="title")
            with VerticalScroll():
                yield Static("\n".join(self.app.core.recent_logs()), id="log-text")
            yield Button("Назад", id="back")
        yield Footer()

    def on_button_pressed(self, event: Button.Pressed):
        if event.button.id == "back":
            self.app.pop_screen()


class ResultScreen(Screen):
    def __init__(self, result):
        super().__init__()
        self.result = result

    def compose(self) -> ComposeResult:
        summary = self.result["report"]["summary"]
        mean_z = summary["relative_zero_reference_mm"]
        yield Header()
        with VerticalScroll(classes="panel"):
            title = ("Найден ранее созданный результат — новая папка не создана"
                     if self.result.get("reused") else "Карта стола успешно сформирована")
            yield Static(title, classes="title")
            yield Static(
                f"Точек: {self.result['validation']['mesh_points']}\n"
                f"Средний уровень (ноль отклонений): {mean_z:.6f} мм\n"
                f"Отклонения: {summary['z_min_mm'] - mean_z:+.6f} … {summary['z_max_mm'] - mean_z:+.6f} мм\n"
                f"Перепад высот: {summary['peak_to_valley_mm']:.6f} мм\n\n"
                f"Результаты: {self.result['result_dir']}", classes="status",
            )
            yield Static("В просмотрщике 3D и тепловая карта расположены рядом; режимы переключаются кнопками.")
            with Horizontal(classes="buttons"):
                yield Button("3D + тепловая карта", id="open-map", variant="primary")
                yield Button("Таблица CSV", id="open-csv")
            with Horizontal(classes="buttons"):
                yield Button("Открыть папку результатов", id="open-folder")
                yield Button("Главное меню", id="menu")
        yield Footer()

    def on_button_pressed(self, event: Button.Pressed):
        if event.button.id == "open-map":
            webbrowser.open(self.result["paths"]["viewer"].as_uri())
        elif event.button.id == "open-csv":
            os.startfile(self.result["paths"]["csv"])
        elif event.button.id == "open-folder":
            os.startfile(self.result["result_dir"])
        elif event.button.id == "menu":
            self.app.show_main()


class PrinterToolApp(App):
    TITLE = "CC2 Bed Mesh — Elegoo Centauri Carbon 2"
    BINDINGS = [
        ("ctrl+q", "request_quit", "Выход"),
        ("ctrl+c", "request_quit", "Выход"),
        ("escape", "back", "Назад"),
    ]
    CSS = """
    Screen { background: #101820; color: #e8edf2; }
    .panel { width: 100%; height: auto; max-height: 100%; padding: 1 3; overflow-y: auto; }
    .title { text-style: bold; color: #63d2ff; margin-bottom: 1; }
    .status { margin: 1 0; color: #b8f2c9; }
    .stats { margin: 1 0; padding: 1; background: #1c2a35; color: #e8edf2; }
    Button { width: 100%; margin: 1 0; }
    Horizontal.buttons { width: 100%; height: auto; }
    Horizontal.buttons Button { width: 1fr; margin: 1; }
    .dialog { width: 70; height: auto; padding: 2; background: #1c2a35; border: thick #63d2ff; }
    #dumps-list { height: 14; border: solid #466578; margin: 1 0; }
    #log-text { width: 100%; }
    """

    def __init__(self, core=None):
        super().__init__()
        self.core = core or PrinterToolCore()
        self._exit_prompt_open = False

    def on_mount(self):
        recovered = self.core.recover_unfinished()
        self.push_screen(MainMenuScreen())
        if recovered:
            self.notify(
                f"Обнаружена незавершённая операция записи дампа: {len(recovered)}. "
                "Откройте список дампов и нажмите «Диагностика».", severity="warning", timeout=15,
            )

    @work
    async def show_main(self):
        while len(self.screen_stack) > 1 and not isinstance(self.screen, MainMenuScreen):
            await self.pop_screen()

    def action_back(self):
        if isinstance(self.screen, (MainMenuScreen, ModalScreen)):
            return
        if isinstance(self.screen, RecordingScreen) and self.core.sniffer is not None:
            self.notify("Во время записи используйте «Прервать запись» или подтвердите выход.", severity="warning")
            return
        if isinstance(self.screen, ResultScreen):
            self.show_main()
        else:
            self.pop_screen()

    def request_exit(self):
        if not self._exit_prompt_open:
            self._exit_prompt_open = True
            self.push_screen(ConfirmExitScreen(), self._exit_callback)

    def action_request_quit(self):
        self.request_exit()

    def action_quit(self):
        self.request_exit()

    def _exit_callback(self, confirmed):
        self._exit_prompt_open = False
        if not confirmed:
            return
        try:
            if self.core.sniffer is not None:
                self.core.cancel_capture()
        except Exception as exc:
            self.core.logger.error("Ошибка безопасного завершения: %s", exc)
            self.notify(str(exc), severity="error", timeout=15)
            return
        self.core.logger.info("Приложение завершено")
        self.core.close()
        self.exit()


def smoke_test():
    """Non-interactive integrity check for the frozen Windows executable."""
    import argparse
    import json
    from pathlib import Path

    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--smoke-test", action="store_true")
    parser.add_argument("--smoke-dump")
    args, _ = parser.parse_known_args()
    if not args.smoke_test:
        return False

    core = PrinterToolCore()
    try:
        required = [core.dumps_dir, core.results_dir, core.logs_dir, core.log_path]
        missing = [str(path) for path in required if not path.exists()]
        if missing:
            raise RuntimeError(f"Не созданы служебные объекты: {missing}")
        document = {
            "status": "ok", "root": str(core.root),
            "directories": [str(path) for path in required[:3]],
        }
        if args.smoke_dump:
            result = core.analyze_dump(Path(args.smoke_dump))
            document["mesh_points"] = result["validation"]["mesh_points"]
            document["peak_to_valley_mm"] = result["report"]["summary"]["peak_to_valley_mm"]
            document["outputs"] = {name: str(path) for name, path in result["paths"].items()}
        print(json.dumps(document, ensure_ascii=False))
    finally:
        core.close()
    return True


if __name__ == "__main__":
    if not smoke_test():
        PrinterToolApp().run()
