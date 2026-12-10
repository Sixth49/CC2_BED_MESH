use crate::mesh_view::{self, Camera, HeatmapView, MeshData};
use anyhow::{Result, anyhow};
use cc2_bed_mesh::capture::{
    Capture, CaptureMode, CompletionState, DumpRecord, TimingEstimate, completion_ready,
    list_dumps, load_timing, record_completed_timing, rename_dump,
};
use cc2_bed_mesh::printer::{self, DiscoveredPrinter, PrinterStatus};
use cc2_bed_mesh::{core, profiles};
use eframe::egui::{
    self, Align, Align2, Button, Color32, ComboBox, Frame, Layout, Margin, RichText, ScrollArea,
    Stroke, Vec2,
};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const BACKGROUND: Color32 = Color32::from_rgb(11, 13, 16);
const SIDEBAR: Color32 = Color32::from_rgb(15, 18, 23);
const PANEL: Color32 = Color32::from_rgb(20, 24, 30);
const PANEL_HOVER: Color32 = Color32::from_rgb(29, 35, 43);
const BORDER: Color32 = Color32::from_rgb(42, 48, 58);
const TEXT: Color32 = Color32::from_rgb(232, 234, 237);
const MUTED: Color32 = Color32::from_rgb(154, 163, 175);
const ACCENT: Color32 = Color32::from_rgb(110, 168, 254);
const SUCCESS: Color32 = Color32::from_rgb(79, 195, 138);
const WARNING: Color32 = Color32::from_rgb(229, 177, 85);
const ERROR: Color32 = Color32::from_rgb(240, 113, 120);

const SPACE_S: f32 = 8.0;
const SPACE_M: f32 = 12.0;
const SPACE_L: f32 = 16.0;
const SPACE_XXL: f32 = 24.0;
const SPACE_3XL: f32 = 32.0;
const FONT_CAPTION: f32 = 12.0;
const FONT_BODY: f32 = 14.0;
const FONT_SECTION: f32 = 18.0;
const FONT_PAGE: f32 = 26.0;
const BUTTON_HEIGHT: f32 = 36.0;
const FORM_WIDTH: f32 = 520.0;
/// The interface is designed against a 2560 × 1440 desktop. Larger displays get
/// more room rather than larger text, like any ordinary Windows application;
/// only smaller displays shrink the layout so that everything still fits.
const DESIGN_SIZE: Vec2 = Vec2::new(2560.0, 1440.0);
const MIN_UI_SCALE: f32 = 0.8;
/// Never enlarge beyond 100 %: a bigger monitor must show more content, not the
/// same content rendered larger. The operating system already handles real DPI
/// scaling through `pixels_per_point`.
const MAX_UI_SCALE: f32 = 1.0;
/// How long a display report must stay unchanged before the adaptive scale is
/// applied. Crossing the border between two monitors of different resolution
/// makes the window be reported on the first and then on the second display
/// again, so applying a scale on every report would flip the interface back and
/// forth and blink. Waiting out a short unstable interval breaks that loop.
const SCALE_SETTLE: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Page {
    Capture,
    Dumps,
    Compare,
    Result,
    Logs,
    Help,
}

enum TaskResult {
    Connected(Result<PrinterStatus, String>),
    Discovered(Result<Vec<DiscoveredPrinter>, String>),
    Status(Result<PrinterStatus, String>),
    Capture(Result<Capture, String>),
    AutoLeveling(Result<Capture, String>),
    CaptureStopped(Result<(PathBuf, u64), String>),
    CaptureCancelled(Result<PathBuf, String>),
    Map(Result<(PathBuf, Value, bool), String>),
    Comparison(Result<(PathBuf, Value, bool), String>),
}

enum ResultKind {
    Map {
        data: MeshData,
        shape: MeshData,
    },
    Comparison {
        first: MeshData,
        second: MeshData,
        delta: MeshData,
    },
}

struct ResultView {
    directory: PathBuf,
    report: Value,
    kind: ResultKind,
    reused: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum ComparisonTab {
    Separate,
    Delta,
}

#[derive(Clone, Copy, PartialEq)]
enum MapMode {
    Absolute,
    Relative,
    Shape,
}

#[derive(Clone, Copy, PartialEq)]
enum DumpSort {
    Newest,
    Oldest,
    NameAscending,
    NameDescending,
}

struct Cc2App {
    root: PathBuf,
    page: Page,
    busy: bool,
    status: String,
    status_error: bool,
    receiver: Option<Receiver<TaskResult>>,
    capture: Option<Capture>,
    profiles: Vec<profiles::Profile>,
    selected_profile: Option<usize>,
    host: String,
    password: String,
    profile_name: String,
    save_profile: bool,
    connected: bool,
    printer_status: Option<PrinterStatus>,
    discovered: Vec<DiscoveredPrinter>,
    grid_size: u8,
    soak_minutes: u8,
    bed_temperature: u16,
    auto_finish: bool,
    target_grid: u8,
    capture_soak_seconds: u64,
    last_capture_check: Option<std::time::Instant>,
    completion_candidate: Option<std::time::Instant>,
    completion_signature: Option<std::collections::BTreeMap<(i32, i32), f64>>,
    detected_points: usize,
    timing: TimingEstimate,
    dumps: Vec<DumpRecord>,
    dump_sort: DumpSort,
    dump_rename: String,
    selected_dump: Option<PathBuf>,
    first_dump: Option<PathBuf>,
    second_dump: Option<PathBuf>,
    result: Option<ResultView>,
    camera: Camera,
    heatmap: HeatmapView,
    relative: bool,
    map_mode: MapMode,
    comparison_tab: ComparisonTab,
    confirm_cancel_capture: bool,
    confirm_delete_profile: bool,
    confirm_auto_leveling: bool,
    /// Zoom factor that the adaptive scaling applied last; used to detect a
    /// manual zoom (Ctrl +/−) that must not be overridden.
    ui_scale: Option<((i32, i32), f32)>,
    /// Display size reported on the latest frame and when that report started.
    /// A scale is applied only after the display settles, so that moving the
    /// window between two monitors does not flip the interface.
    display_candidate: Option<(i32, i32)>,
    display_since: Option<Instant>,
    /// Zoom factor observed on the previous frame. `monitor_size` is reported in
    /// points divided by the zoom that was active when it was measured, which is
    /// one frame behind the zoom in the current input; remembering the previous
    /// zoom is what makes the physical resolution calculation exact.
    prev_zoom: f32,
    /// Whether maximization was already requested for the current display.
    maximize_requested: bool,
}

impl Cc2App {
    fn new(root: PathBuf) -> Self {
        let (profiles, status, status_error) = match profiles::load(&root) {
            Ok(profiles) => (profiles, "Готово к работе".into(), false),
            Err(error) => (
                Vec::new(),
                format!("Не удалось загрузить профили: {error}. Файл не изменён."),
                true,
            ),
        };
        let dumps = list_dumps(&root.join("dumps")).unwrap_or_default();
        let timing = load_timing(&root, 11).unwrap_or_else(|error| {
            core::log(&root, &format!("Статистика времени недоступна: {error}"));
            cc2_bed_mesh::capture::default_timing(11)
        });
        Self {
            root,
            page: Page::Capture,
            busy: false,
            status,
            status_error,
            receiver: None,
            capture: None,
            profiles,
            selected_profile: None,
            host: String::new(),
            password: String::new(),
            profile_name: String::new(),
            save_profile: true,
            connected: false,
            printer_status: None,
            discovered: Vec::new(),
            grid_size: 11,
            soak_minutes: 5,
            bed_temperature: 60,
            auto_finish: true,
            target_grid: 11,
            capture_soak_seconds: 0,
            last_capture_check: None,
            completion_candidate: None,
            completion_signature: None,
            detected_points: 0,
            timing,
            dumps,
            dump_sort: DumpSort::Newest,
            dump_rename: String::new(),
            selected_dump: None,
            first_dump: None,
            second_dump: None,
            result: None,
            camera: Camera::default(),
            heatmap: HeatmapView::default(),
            relative: true,
            map_mode: MapMode::Absolute,
            comparison_tab: ComparisonTab::Separate,
            confirm_cancel_capture: false,
            confirm_delete_profile: false,
            confirm_auto_leveling: false,
            ui_scale: None,
            display_candidate: None,
            display_since: None,
            prev_zoom: 1.0,
            maximize_requested: false,
        }
    }

    fn reload_profiles(&mut self) -> Result<()> {
        self.profiles = profiles::load(&self.root)?;
        Ok(())
    }

    /// The layout is designed for a 2560 × 1440 desktop. On smaller displays the
    /// whole point-based interface is scaled down proportionally so that text,
    /// paddings and map sizes still fit; larger displays keep the design size and
    /// simply show more of the map and table.
    fn apply_adaptive_scale(&mut self, ctx: &egui::Context) {
        let (monitor, ppp, native_ppp, maximized) = ctx.input(|input| {
            (
                input.viewport().monitor_size,
                input.pixels_per_point,
                input.viewport().native_pixels_per_point,
                input.viewport().maximized.unwrap_or(false),
            )
        });
        let Some(monitor) = monitor else {
            return;
        };
        if monitor.x < 1.0 || monitor.y < 1.0 || !ppp.is_finite() || ppp <= 0.0 {
            return;
        }
        // `monitor_size` is reported in points divided by the zoom factor that
        // was active when egui measured the monitor, and that measurement is one
        // frame older than the `pixels_per_point` in this input. Multiplying the
        // report by the current zoom therefore gives a wrong physical size, the
        // next frame computes a different scale, and the interface chases itself
        // and blinks. Combining the previous frame's zoom with the stable native
        // (OS) factor recovers the real physical size exactly.
        let zoom = ctx.zoom_factor();
        let native = native_ppp
            .filter(|factor| factor.is_finite() && *factor > 0.0)
            .unwrap_or_else(|| ppp / zoom.max(f32::EPSILON));
        let physical = monitor * (self.prev_zoom * native);
        self.prev_zoom = zoom;
        // Quantize the key so float noise from the DPI transition cannot make
        // two nearly equal displays look like different ones.
        let key = (
            (physical.x.round() as i32) & !7,
            (physical.y.round() as i32) & !7,
        );
        let scale = (physical.x / DESIGN_SIZE.x)
            .min(physical.y / DESIGN_SIZE.y)
            .clamp(MIN_UI_SCALE, MAX_UI_SCALE);
        // Moving the window across the border of two monitors, or changing the
        // resolution, reports the new display for a frame or two and then the
        // old one again. Wait until the report stops changing before applying a
        // scale, so the interface cannot alternate between two zoom factors.
        let now = Instant::now();
        if self.display_candidate != Some(key) {
            self.display_candidate = Some(key);
            self.display_since = Some(now);
            self.maximize_requested = false;
        }
        let settled = self
            .display_since
            .map(|since| now.duration_since(since) >= SCALE_SETTLE)
            .unwrap_or(false);
        if !settled {
            // Ask for one deferred frame instead of spinning on `request_repaint`:
            // a continuous repaint loop during the settle interval looks exactly
            // like the blinking this is meant to remove.
            ctx.request_repaint_after(SCALE_SETTLE / 4);
            return;
        }
        // Recompute only when the display changes, so a manual interface zoom
        // (Ctrl +/−) made by the user is preserved.
        if self.ui_scale == Some((key, scale)) {
            return;
        }
        self.ui_scale = Some((key, scale));
        if (ctx.zoom_factor() - scale).abs() > 0.01 {
            ctx.set_zoom_factor(scale);
        }
        // The window is laid out for 2560 × 1440; on smaller displays open it
        // maximized so the layout keeps room for the maps. The command is sent
        // once per display, otherwise a display that keeps reporting an
        // unmaximized window would toggle it on every frame.
        if !maximized
            && !self.maximize_requested
            && (physical.x < DESIGN_SIZE.x || physical.y < DESIGN_SIZE.y)
        {
            self.maximize_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        }
    }

    fn spawn(&mut self, status: &str, task: impl FnOnce() -> TaskResult + Send + 'static) {
        let (sender, receiver) = mpsc::channel();
        self.receiver = Some(receiver);
        self.busy = true;
        self.status = status.into();
        self.status_error = false;
        let worker = thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let _ = sender.send(task());
            });
        if let Err(error) = worker {
            self.receiver = None;
            self.busy = false;
            self.set_status(
                format!("Не удалось запустить фоновую задачу: {error}"),
                true,
            );
        }
    }

    fn process_tasks(&mut self) {
        let result = self
            .receiver
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok());
        let Some(result) = result else { return };
        self.receiver = None;
        self.busy = false;
        match result {
            TaskResult::Connected(Ok(printer_status)) => {
                self.connected = true;
                self.printer_status = Some(printer_status);
                self.status = "Подключение успешно. Состояние принтера получено.".into();
                if self.save_profile {
                    match profiles::save(&self.root, &self.host, &self.profile_name, &self.password)
                    {
                        Ok(()) => match self.reload_profiles() {
                            Ok(()) => {
                                self.selected_profile = self
                                    .profiles
                                    .iter()
                                    .position(|profile| profile.host == self.host.trim());
                            }
                            Err(error) => self.set_status(
                                format!("Профиль сохранён, но список не обновлён: {error}"),
                                true,
                            ),
                        },
                        Err(error) => self.set_status(
                            format!("Подключено, но профиль не сохранён: {error}"),
                            true,
                        ),
                    }
                }
            }
            TaskResult::Connected(Err(error)) => {
                self.connected = false;
                self.printer_status = None;
                self.set_status(format!("Ошибка подключения: {error}"), true)
            }
            TaskResult::Discovered(Ok(printers)) => {
                self.status = if printers.is_empty() {
                    "Принтеры не найдены. Проверьте LAN Only Mode и локальную сеть.".into()
                } else {
                    format!("Найдено принтеров: {}.", printers.len())
                };
                self.discovered = printers;
            }
            TaskResult::Discovered(Err(error)) => {
                self.set_status(format!("Ошибка поиска: {error}"), true)
            }
            TaskResult::Status(Ok(printer_status)) => {
                self.status = format!("Состояние: {}.", printer_status.state_name());
                self.printer_status = Some(printer_status);
                self.connected = true;
            }
            TaskResult::Status(Err(error)) => {
                self.set_status(format!("Не удалось получить состояние: {error}"), true)
            }
            TaskResult::Capture(Ok(capture)) => {
                self.capture = Some(capture);
                self.page = Page::Capture;
                self.status = "Запись выполняется. Запустите автовыравнивание на принтере.".into();
            }
            TaskResult::Capture(Err(error)) => {
                self.set_status(format!("Не удалось начать запись: {error}"), true)
            }
            TaskResult::AutoLeveling(Ok(capture)) => {
                self.capture = Some(capture);
                self.page = Page::Capture;
                self.status =
                    "Автовыравнивание запущено. Дождитесь завершения и постройте карту.".into();
                if let Some(status) = self.printer_status.as_mut() {
                    status.state = 5;
                }
            }
            TaskResult::AutoLeveling(Err(error)) => {
                self.set_status(format!("Автовыравнивание не запущено: {error}"), true)
            }
            TaskResult::CaptureStopped(Ok((directory, duration_seconds))) => {
                let expected_points = if self.target_grid == 4 { 16 } else { 121 };
                if self.detected_points == expected_points {
                    let measurement_seconds =
                        duration_seconds.saturating_sub(self.capture_soak_seconds);
                    match record_completed_timing(&self.root, self.target_grid, measurement_seconds)
                    {
                        Ok(timing) => self.timing = timing,
                        Err(error) => core::log(
                            &self.root,
                            &format!("Не удалось сохранить длительность замера: {error}"),
                        ),
                    }
                }
                self.refresh_dumps();
                self.analyze(directory.join("config_dump.jsonl"));
            }
            TaskResult::CaptureStopped(Err(error)) => {
                self.set_status(format!("Дамп не прошёл проверку: {error}"), true)
            }
            TaskResult::CaptureCancelled(result) => {
                self.refresh_dumps();
                match result {
                    Ok(_) => {
                        self.status = "Запись отменена; дамп сохранён как незавершённый.".into()
                    }
                    Err(error) => {
                        self.set_status(format!("Ошибка при отмене записи: {error}"), true)
                    }
                }
            }
            TaskResult::Map(Ok((directory, report, reused))) => {
                match (
                    MeshData::from_map_report(&report),
                    MeshData::from_comparison_report(&report, "shape_z_mm"),
                ) {
                    (Some(data), Some(shape)) => {
                        self.result = Some(ResultView {
                            directory,
                            report,
                            kind: ResultKind::Map { data, shape },
                            reused,
                        });
                        self.camera.reset();
                        self.heatmap.reset();
                        self.map_mode = MapMode::Absolute;
                        self.page = Page::Result;
                        self.status = if reused {
                            "Открыт готовый результат без создания дубликата.".into()
                        } else {
                            "Карта успешно сформирована.".into()
                        };
                    }
                    _ => self.set_status("Отчёт карты имеет неизвестный формат.".into(), true),
                }
            }
            TaskResult::Map(Err(error)) => {
                self.set_status(format!("Ошибка анализа: {error}"), true)
            }
            TaskResult::Comparison(Ok((directory, report, reused))) => {
                let first = MeshData::from_comparison_report(&report, "first_z_mm");
                let second = MeshData::from_comparison_report(&report, "second_z_mm");
                let delta =
                    MeshData::from_comparison_report(&report, "delta_second_minus_first_mm");
                match (first, second, delta) {
                    (Some(first), Some(second), Some(delta)) => {
                        self.result = Some(ResultView {
                            directory,
                            report,
                            kind: ResultKind::Comparison {
                                first,
                                second,
                                delta,
                            },
                            reused,
                        });
                        self.camera.reset();
                        self.heatmap.reset();
                        self.comparison_tab = ComparisonTab::Separate;
                        self.relative = false;
                        self.page = Page::Result;
                        self.status = if reused {
                            "Открыто готовое сравнение.".into()
                        } else {
                            "Сравнение успешно создано.".into()
                        };
                    }
                    _ => self.set_status("Отчёт сравнения имеет неизвестный формат.".into(), true),
                }
            }
            TaskResult::Comparison(Err(error)) => {
                self.set_status(format!("Ошибка сравнения: {error}"), true)
            }
        }
    }

    fn set_status(&mut self, text: String, error: bool) {
        self.status = text;
        self.status_error = error;
    }

    fn analyze(&mut self, path: PathBuf) {
        let root = self.root.clone();
        self.spawn(
            "Анализ дампа и построение карты…",
            move || {
                TaskResult::Map(
                    core::analyze_or_reuse(&root, &path).map_err(|error| error.to_string()),
                )
            },
        );
    }

    fn compare(&mut self) {
        let (Some(first), Some(second)) = (self.first_dump.clone(), self.second_dump.clone())
        else {
            return;
        };
        let root = self.root.clone();
        self.spawn("Сравнение замеров…", move || {
            TaskResult::Comparison(
                core::compare_or_reuse(&root, &first, &second).map_err(|error| error.to_string()),
            )
        });
    }

    fn connect(&mut self) {
        let host = self.host.clone();
        let password = self.password.clone();
        self.spawn(
            "Подключение и чтение состояния принтера…",
            move || {
                TaskResult::Connected(
                    printer::fetch_status(&host, &password).map_err(|error| error.to_string()),
                )
            },
        );
    }

    fn discover_printers(&mut self) {
        self.spawn(
            "Поиск принтеров в локальной сети…",
            || {
                TaskResult::Discovered(
                    printer::discover(Duration::from_secs(3), None)
                        .map_err(|error| error.to_string()),
                )
            },
        );
    }

    fn select_discovered(&mut self, index: usize) {
        if let Some(printer) = self.discovered.get(index).cloned() {
            self.host = printer.host.clone();
            self.profile_name = printer.name;
            self.connected = false;
            self.printer_status = None;
            if let Some(profile_index) = self.profiles.iter().position(|p| p.host == printer.host) {
                self.select_profile(profile_index);
            }
        }
    }

    fn refresh_printer_status(&mut self) {
        let host = self.host.clone();
        let password = self.password.clone();
        self.spawn(
            "Обновление состояния принтера…",
            move || {
                TaskResult::Status(
                    printer::fetch_status(&host, &password).map_err(|error| error.to_string()),
                )
            },
        );
    }

    fn start_capture(&mut self) {
        let dumps = self.root.join("dumps");
        let host = self.host.clone();
        let password = self.password.clone();
        self.target_grid = 11;
        self.capture_soak_seconds = 0;
        self.reset_completion();
        self.spawn("Создание MQTT-записи…", move || {
            TaskResult::Capture(
                Capture::start(&dumps, &host, &password, CaptureMode::Manual { grid: 11 })
                    .map_err(|error| error.to_string()),
            )
        });
    }

    fn start_auto_leveling(&mut self) {
        let dumps = self.root.join("dumps");
        let host = self.host.clone();
        let password = self.password.clone();
        let grid = self.grid_size;
        let soak_minutes = self.soak_minutes;
        let bed_temperature = self.bed_temperature;
        self.target_grid = grid;
        self.capture_soak_seconds = u64::from(soak_minutes) * 60;
        self.reset_completion();
        self.spawn(
            "Проверка состояния, загрузка G-code и запуск выравнивания…",
            move || {
                TaskResult::AutoLeveling((|| {
                    let capture = Capture::start(
                        &dumps,
                        &host,
                        &password,
                        CaptureMode::Automatic {
                            grid,
                            soak_minutes,
                            bed_temperature,
                        },
                    )
                    .map_err(|error| error.to_string())?;
                    match printer::start_auto_leveling(
                        &host,
                        &password,
                        grid,
                        soak_minutes,
                        bed_temperature,
                    ) {
                        Ok(()) => {
                            core::log(
                                dumps.parent().unwrap_or(&dumps),
                                &format!("Запущено автовыравнивание {grid} × {grid}, стол {bed_temperature} °C, выдержка {soak_minutes} мин"),
                            );
                            Ok(capture)
                        }
                        Err(error) => {
                            let _ = capture.cancel();
                            Err(error.to_string())
                        }
                    }
                })())
            },
        );
    }

    fn reset_completion(&mut self) {
        self.last_capture_check = None;
        self.completion_candidate = None;
        self.completion_signature = None;
        self.detected_points = 0;
        self.timing = load_timing(&self.root, self.target_grid).unwrap_or_else(|error| {
            core::log(
                &self.root,
                &format!("Статистика времени недоступна: {error}"),
            );
            cc2_bed_mesh::capture::default_timing(self.target_grid)
        });
    }

    fn check_capture_completion(&mut self) {
        if self.busy {
            return;
        }
        if self
            .last_capture_check
            .is_some_and(|last| last.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        let Some(capture) = self.capture.as_ref() else {
            return;
        };
        self.last_capture_check = Some(std::time::Instant::now());
        let (machine_status, disconnected, has_error, seconds_since_motion) = {
            let stats = capture.stats.lock().expect("capture mutex poisoned");
            (
                stats.machine_status,
                stats.disconnected,
                stats.error.is_some(),
                stats.last_motion.map(|time| time.elapsed().as_secs()),
            )
        };
        let Ok(events) = cc2_bed_mesh::mesh::load_events(&capture.dump_path) else {
            return;
        };
        let (_, points) = cc2_bed_mesh::mesh::find_best_mesh_phase(&events);
        self.detected_points = points.len();
        let Some(expected) = cc2_bed_mesh::mesh::expected_grid_for_size(self.target_grid) else {
            return;
        };
        let correct_grid =
            points.len() == expected.len() && points.keys().copied().eq(expected.iter().copied());
        if self.completion_signature.as_ref() != Some(&points) {
            self.completion_signature = Some(points.clone());
            self.completion_candidate = Some(std::time::Instant::now());
        }
        let stable_seconds = self
            .completion_candidate
            .map(|time| time.elapsed().as_secs())
            .unwrap_or(0);
        if self.auto_finish
            && completion_ready(CompletionState {
                expected_points: expected.len(),
                actual_points: points.len(),
                correct_grid,
                machine_status,
                disconnected,
                has_error,
                seconds_since_motion,
                stable_seconds,
            })
        {
            self.status =
                "Сетка завершена, принтер свободен. Запись останавливается автоматически.".into();
            self.stop_capture();
        }
    }

    fn stop_capture(&mut self) {
        if let Some(capture) = self.capture.take() {
            self.spawn(
                "Остановка записи и проверка дампа…",
                move || {
                    TaskResult::CaptureStopped(capture.stop().map_err(|error| error.to_string()))
                },
            );
        }
    }

    fn cancel_capture(&mut self) {
        if let Some(capture) = self.capture.take() {
            self.spawn("Отмена записи…", move || {
                TaskResult::CaptureCancelled(capture.cancel().map_err(|error| error.to_string()))
            });
        }
    }

    fn refresh_dumps(&mut self) {
        self.dumps = list_dumps(&self.root.join("dumps")).unwrap_or_default();
        self.sort_dumps();
    }

    fn sort_dumps(&mut self) {
        match self.dump_sort {
            DumpSort::Newest => self.dumps.sort_by(|a, b| b.created_at.cmp(&a.created_at)),
            DumpSort::Oldest => self.dumps.sort_by(|a, b| a.created_at.cmp(&b.created_at)),
            DumpSort::NameAscending => self.dumps.sort_by_key(|record| record.name.to_lowercase()),
            DumpSort::NameDescending => self
                .dumps
                .sort_by_key(|record| std::cmp::Reverse(record.name.to_lowercase())),
        }
    }

    fn select_profile(&mut self, index: usize) {
        if let Some(profile) = self.profiles.get(index).cloned() {
            self.selected_profile = Some(index);
            self.host = profile.host;
            self.password = profile.password;
            self.profile_name = profile.name;
            self.connected = false;
            self.printer_status = None;
        }
    }

    fn pick_dump(&mut self, target: Option<usize>) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("MQTT JSONL", &["jsonl"])
            .pick_file()
        {
            match target {
                Some(0) => self.first_dump = Some(path),
                Some(1) => self.second_dump = Some(path),
                _ => {
                    self.selected_dump = Some(path);
                    self.page = Page::Dumps;
                }
            }
        }
    }

    fn open_path(&mut self, path: impl AsRef<Path>) {
        if let Err(error) = open::that(path.as_ref()) {
            self.set_status(format!("Не удалось открыть путь: {error}"), true);
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let paths = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect::<Vec<_>>()
        });
        if let Some(path) = paths.into_iter().find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        }) {
            self.selected_dump = Some(path);
            self.page = Page::Dumps;
            self.status = "Файл добавлен. Нажмите «Построить карту».".into();
        }
    }

    fn page_title(&self) -> &'static str {
        match self.page {
            Page::Capture => "Новый замер",
            Page::Dumps => "Дампы",
            Page::Compare => "Сравнение замеров",
            Page::Result => "Карта стола",
            Page::Logs => "Журнал операций",
            Page::Help => "Справка",
        }
    }
}

fn primary_button(text: &str) -> Button<'static> {
    Button::new(
        RichText::new(text.to_owned())
            .size(FONT_BODY)
            .color(Color32::from_rgb(10, 20, 32))
            .strong(),
    )
    .fill(ACCENT)
    .corner_radius(6.0)
    .min_size(Vec2::new(0.0, BUTTON_HEIGHT))
}

fn secondary_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_owned()).size(FONT_BODY).color(TEXT))
        .fill(PANEL_HOVER)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(6.0)
        .min_size(Vec2::new(0.0, BUTTON_HEIGHT))
}

fn danger_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_owned()).size(FONT_BODY).color(ERROR))
        .fill(Color32::from_rgb(55, 30, 35))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(102, 50, 58)))
        .corner_radius(6.0)
        .min_size(Vec2::new(0.0, BUTTON_HEIGHT))
}

fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(8.0)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

fn section_heading(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).size(FONT_SECTION).strong().color(TEXT));
    ui.label(RichText::new(subtitle).size(13.0).color(MUTED));
    ui.add_space(SPACE_M);
}

fn configure_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BACKGROUND;
    style.visuals.window_fill = PANEL;
    style.visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    style.visuals.extreme_bg_color = Color32::from_rgb(14, 17, 21);
    style.visuals.selection.bg_fill = Color32::from_rgb(43, 72, 108);
    style.visuals.widgets.inactive.bg_fill = PANEL_HOVER;
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(38, 46, 56);
    style.visuals.widgets.active.bg_fill = Color32::from_rgb(47, 58, 71);
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    style.spacing.item_spacing = Vec2::new(SPACE_S, SPACE_S);
    style.spacing.button_padding = Vec2::new(SPACE_M, SPACE_S);
    style.spacing.interact_size.y = BUTTON_HEIGHT;
    for (text_style, size) in [
        (egui::TextStyle::Small, FONT_CAPTION),
        (egui::TextStyle::Body, FONT_BODY),
        (egui::TextStyle::Button, FONT_BODY),
        (egui::TextStyle::Heading, FONT_SECTION),
    ] {
        style.text_styles.insert(
            text_style,
            egui::FontId::new(size, egui::FontFamily::Proportional),
        );
    }
    style.text_styles.insert(
        egui::TextStyle::Monospace,
        egui::FontId::new(FONT_CAPTION, egui::FontFamily::Monospace),
    );
    ctx.set_style(style);
}

pub fn run() -> Result<()> {
    let root = core::application_root();
    core::ensure_directories(&root)?;
    let recovered = cc2_bed_mesh::capture::recover_unfinished(&root.join("dumps"))?;
    core::log(&root, "Графическое приложение Rust запущено");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1040.0, 700.0]),
        ..Default::default()
    };
    eframe::run_native(
        "CC2 Bed Mesh",
        options,
        Box::new(move |creation| {
            configure_style(&creation.egui_ctx);
            let mut app = Cc2App::new(root);
            if recovered > 0 {
                app.status = format!("Обнаружены незавершённые записи: {recovered}");
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow!(error.to_string()))
}

impl eframe::App for Cc2App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_adaptive_scale(ctx);
        self.process_tasks();
        self.check_capture_completion();
        self.handle_dropped_files(ctx);

        egui::SidePanel::left("navigation")
            .exact_width(208.0)
            .frame(Frame::new().fill(SIDEBAR).inner_margin(Margin::same(16)))
            .show(ctx, |ui| {
                ui.add_space(SPACE_S);
                ui.label(RichText::new("CC2").size(26.0).strong().color(ACCENT));
                ui.label(RichText::new("BED MESH").size(13.0).strong().color(TEXT));
                ui.label(
                    RichText::new("Elegoo Centauri Carbon 2")
                        .size(FONT_CAPTION)
                        .color(MUTED),
                );
                ui.add_space(SPACE_3XL);
                let items = [
                    (Page::Capture, "Новый замер"),
                    (Page::Dumps, "Дампы"),
                    (Page::Compare, "Сравнение"),
                    (Page::Result, "Карта стола"),
                    (Page::Logs, "Журнал"),
                    (Page::Help, "Справка"),
                ];
                for (page, label) in items {
                    let selected = self.page == page;
                    let response = ui.add_sized(
                        Vec2::new(ui.available_width(), 40.0),
                        egui::Button::selectable(
                            selected,
                            RichText::new(label).size(FONT_BODY).color(if selected {
                                TEXT
                            } else {
                                MUTED
                            }),
                        ),
                    );
                    if response.clicked() {
                        self.page = page;
                    }
                    ui.add_space(4.0);
                }
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.label(
                        RichText::new(format!("Версия {}", env!("CARGO_PKG_VERSION")))
                            .size(FONT_CAPTION)
                            .color(MUTED),
                    );
                    if self.capture.is_some() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("●").color(SUCCESS));
                            ui.label(RichText::new("Идёт запись").color(SUCCESS));
                        });
                    }
                });
            });

        egui::CentralPanel::default()
            .frame(Frame::new().fill(BACKGROUND).inner_margin(Margin::same(24)))
            .show(ctx, |ui| {
                ui.set_max_width(ui.available_width().min(1600.0));
                ui.label(
                    RichText::new(self.page_title())
                        .size(FONT_PAGE)
                        .strong()
                        .color(TEXT),
                );
                ui.horizontal(|ui| {
                    if self.busy {
                        ui.spinner();
                    }
                    let color = if self.status_error { ERROR } else { MUTED };
                    ui.label(RichText::new(&self.status).size(FONT_CAPTION).color(color));
                });
                ui.add_space(SPACE_XXL);
                match self.page {
                    Page::Capture => self.show_capture(ui),
                    Page::Dumps => self.show_dumps(ui),
                    Page::Compare => self.show_compare(ui),
                    Page::Result => self.show_result(ui),
                    Page::Logs => self.show_logs(ui),
                    Page::Help => self.show_help(ui),
                }
            });

        self.show_confirmations(ctx);
        if self.capture.is_some() {
            // Recording counters and completion checks update once per second.
            // User input still triggers an immediate repaint.
            ctx.request_repaint_after(Duration::from_secs(1));
        } else if self.busy {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(capture) = self.capture.take() {
            let _ = capture.cancel();
        }
    }
}

impl Cc2App {
    fn show_capture(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if self.capture.is_some() {
                self.show_recording(ui);
                return;
            }
            section_heading(ui, "Подключение к принтеру", "Найдите CC2 в сети или выберите сохранённый профиль. На принтере включите LAN Only Mode.");
            card(ui, |ui| {
                let form_width = FORM_WIDTH.min(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Принтеры в сети").strong().color(TEXT));
                    if ui.add_enabled(!self.busy, secondary_button("Найти принтеры")).clicked() {
                        self.discover_printers();
                    }
                });
                if !self.discovered.is_empty() {
                    let mut selected = None;
                    for (index, printer) in self.discovered.iter().enumerate() {
                        if ui.add(secondary_button(&format!("{} · {} · {}", printer.name, printer.model, printer.host))).clicked() {
                            selected = Some(index);
                        }
                    }
                    if let Some(index) = selected {
                        self.select_discovered(index);
                    }
                }
                ui.add_space(SPACE_M);
                ui.label(RichText::new("Сохранённые принтеры").strong().color(TEXT));
                let selected_text = self.selected_profile.and_then(|index| self.profiles.get(index)).map(|profile| profile.name.clone()).unwrap_or_else(|| "Выбрать профиль".into());
                let mut selection = None;
                ComboBox::from_id_salt("printer_profiles")
                    .selected_text(selected_text)
                    .width(form_width)
                    .show_ui(ui, |ui| {
                        for (index, profile) in self.profiles.iter().enumerate() {
                            if ui.selectable_label(self.selected_profile == Some(index), format!("{} · {}", profile.name, profile.host)).clicked() {
                                selection = Some(index);
                            }
                        }
                    });
                if let Some(index) = selection {
                    self.select_profile(index);
                }
                ui.add_space(SPACE_M);
                ui.label(RichText::new("IP-адрес").color(MUTED));
                ui.add_enabled(!self.busy, egui::TextEdit::singleline(&mut self.host).hint_text("Например, 192.168.1.102").desired_width(form_width));
                ui.label(RichText::new("Пароль").color(MUTED));
                ui.add_enabled(!self.busy, egui::TextEdit::singleline(&mut self.password).password(true).hint_text("Пароль LAN-режима").desired_width(form_width));
                ui.label(RichText::new("Название профиля").color(MUTED));
                ui.add_enabled(!self.busy, egui::TextEdit::singleline(&mut self.profile_name).hint_text("Необязательно").desired_width(form_width));
                ui.checkbox(&mut self.save_profile, "Сохранить принтер и зашифровать пароль через Windows DPAPI");
                ui.add_space(SPACE_M);
                if ui.add_enabled(!self.busy && !self.host.trim().is_empty() && !self.password.is_empty(), primary_button("Подключить и прочитать состояние")).clicked() {
                    self.connected = false;
                    self.connect();
                }
            });
            ui.add_space(SPACE_L);
            if let Some(printer_status) = self.printer_status.clone() {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Состояние принтера").size(FONT_SECTION).strong().color(TEXT));
                        ui.label(RichText::new(printer_status.state_name()).size(FONT_SECTION).color(if printer_status.is_idle() { SUCCESS } else { WARNING }));
                        if ui.add_enabled(!self.busy, secondary_button("Обновить")).clicked() {
                            self.refresh_printer_status();
                        }
                    });
                    ui.label(RichText::new(format!(
                        "Сопло: {:.1} / {:.0} °C    Стол: {:.1} / {:.0} °C    Код этапа: {}",
                        printer_status.nozzle_temperature.unwrap_or(0.0),
                        printer_status.nozzle_target.unwrap_or(0.0),
                        printer_status.bed_temperature.unwrap_or(0.0),
                        printer_status.bed_target.unwrap_or(0.0),
                        printer_status.sub_state
                    )).color(MUTED));
                });
                ui.add_space(SPACE_L);
            }
            card(ui, |ui| {
                ui.label(RichText::new("Автоматический замер").size(FONT_SECTION).strong().color(TEXT));
                ui.label(RichText::new("Приложение запишет дамп, загрузит служебный G-code и запустит выравнивание.").color(MUTED));
                ui.add_space(SPACE_S);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Сетка:");
                    ui.selectable_value(&mut self.grid_size, 11, "11 × 11 · 121 точка · сохраняется в принтере");
                    ui.selectable_value(&mut self.grid_size, 4, "4 × 4 · 16 точек · быстрый диагностический замер");
                });
                ui.add_space(SPACE_S);
                ui.style_mut().spacing.slider_width = 320.0;
                egui::Grid::new("measurement_settings")
                    .num_columns(2)
                    .spacing([SPACE_L, SPACE_M])
                    .show(ui, |ui| {
                        ui.label("Температура стола:");
                        ui.add_sized(
                            [320.0, BUTTON_HEIGHT],
                            egui::Slider::new(&mut self.bed_temperature, 0..=120).suffix(" °C"),
                        );
                        ui.end_row();
                        ui.label("Выдержка после нагрева:");
                        ui.add_sized(
                            [320.0, BUTTON_HEIGHT],
                            egui::Slider::new(&mut self.soak_minutes, 0..=60).suffix(" мин"),
                        );
                        ui.end_row();
                    });
                ui.add_space(SPACE_S);
                ui.checkbox(
                    &mut self.auto_finish,
                    "Автоматически завершить запись после полной сетки и возврата принтера в свободное состояние",
                );
                ui.label(RichText::new("Выдержка начинается после достижения выбранной температуры. При 0 °C нагрев не выполняется. Настройки применяются к автоматическому замеру.").color(MUTED));
                ui.add_space(SPACE_S);
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(!self.busy && self.connected, primary_button("Запустить выравнивание и запись")).clicked() {
                        self.confirm_auto_leveling = true;
                    }
                    if ui.add_enabled(!self.busy && self.connected, secondary_button("Только запись вручную")).clicked() {
                        self.start_capture();
                    }
                });
                ui.label(RichText::new("Перед автоматическим запуском приложение повторно проверит, что принтер свободен. Уберите модели и посторонние предметы со стола.").color(WARNING));
            });
            ui.add_space(SPACE_L);
            if self.selected_profile.is_some() {
                card(ui, |ui| {
                    ui.label(RichText::new("Управление профилем").strong().color(TEXT));
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(secondary_button("Сохранить название")).clicked() {
                            match profiles::rename(&self.root, &self.host, &self.profile_name) {
                                Ok(()) => match self.reload_profiles() {
                                    Ok(()) => self.set_status(
                                        "Название профиля сохранено.".into(),
                                        false,
                                    ),
                                    Err(error) => self.set_status(
                                        format!("Название сохранено, но список не обновлён: {error}"),
                                        true,
                                    ),
                                },
                                Err(error) => self.set_status(format!("Не удалось переименовать профиль: {error}"), true),
                            }
                        }
                        if ui.add(danger_button("Удалить профиль")).clicked() {
                            self.confirm_delete_profile = true;
                        }
                    });
                });
            }
        });
    }

    fn show_recording(&mut self, ui: &mut egui::Ui) {
        let Some(capture) = self.capture.as_ref() else {
            return;
        };
        let stats = capture.stats.lock().expect("capture mutex poisoned");
        let elapsed = stats.elapsed();
        let messages = stats.messages;
        let disconnected = stats.disconnected;
        let machine_status = stats.machine_status;
        let error = stats.error.clone();
        drop(stats);
        section_heading(
            ui,
            "Идёт запись MQTT",
            "Автозавершение ждёт полную выбранную сетку, остановку движения и свободное состояние принтера.",
        );
        ui.columns(4, |columns| {
            let expected = if self.target_grid == 4 { 16 } else { 121 };
            let remaining = if self.detected_points == expected {
                "Завершение".into()
            } else {
                let seconds = self
                    .timing
                    .remaining_seconds(elapsed, self.capture_soak_seconds);
                format!("≈ {}:{:02}", seconds / 60, seconds % 60)
            };
            for (index, title, value) in [
                (0, "Время записи", format!("{elapsed} с")),
                (1, "Сообщений", messages.to_string()),
                (
                    2,
                    "Точек сетки",
                    format!("{} / {expected}", self.detected_points),
                ),
                (3, "Осталось примерно", remaining),
            ] {
                card(&mut columns[index], |ui| {
                    ui.label(RichText::new(title).color(MUTED));
                    ui.label(RichText::new(value).size(25.0).strong().color(TEXT));
                });
            }
        });
        let average = self
            .timing
            .average_seconds
            .saturating_add(self.capture_soak_seconds);
        let timing_note = if self.timing.samples == 0 {
            format!(
                "Начальный ориентир с учётом выдержки: {}:{:02}",
                average / 60,
                average % 60
            )
        } else {
            format!(
                "Среднее время с учётом выдержки: {}:{:02} · завершённых замеров: {}",
                average / 60,
                average % 60,
                self.timing.samples
            )
        };
        ui.label(RichText::new(timing_note).color(MUTED));
        ui.add_space(16.0);
        let status_width = ui.available_width() - 36.0;
        card(ui, |ui| {
            ui.set_width(status_width);
            ui.horizontal(|ui| {
                ui.label(RichText::new("●").color(if disconnected { ERROR } else { SUCCESS }));
                ui.label(
                    RichText::new(if disconnected {
                        "Связь оборвана"
                    } else {
                        "Приём данных активен"
                    })
                    .size(18.0)
                    .color(if disconnected { ERROR } else { SUCCESS }),
                );
            });
            ui.label(
                RichText::new(format!(
                    "Состояние: {} · автозавершение: {}",
                    machine_status
                        .map(|status| status.to_string())
                        .unwrap_or_else(|| "ожидание данных".into()),
                    if self.auto_finish {
                        "включено"
                    } else {
                        "выключено"
                    }
                ))
                .color(MUTED),
            );
            if let Some(error) = error {
                ui.label(RichText::new(error).color(ERROR));
            }
            ui.checkbox(
                &mut self.auto_finish,
                "Завершить автоматически после стабильной полной сетки",
            );
            ui.label(RichText::new("Для ручного завершения дождитесь остановки движения. Отмена записи не останавливает калибровку и не выключает нагрев принтера.").color(WARNING));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.busy, primary_button("Завершить и построить карту"))
                    .clicked()
                {
                    self.stop_capture();
                }
                if ui
                    .add_enabled(!self.busy, secondary_button("Отменить запись"))
                    .clicked()
                {
                    self.confirm_cancel_capture = true;
                }
            });
        });
    }

    fn show_dumps(&mut self, ui: &mut egui::Ui) {
        section_heading(
            ui,
            "Библиотека дампов",
            "Выберите запись или перетащите JSONL-файл в окно приложения.",
        );
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !self.busy && self.selected_dump.is_some(),
                        primary_button("Построить карту"),
                    )
                    .clicked()
                    && let Some(path) = self.selected_dump.clone()
                {
                    self.analyze(path);
                }
                if ui.add(secondary_button("Выбрать файл")).clicked() {
                    self.pick_dump(None);
                }
                if ui.add(secondary_button("Обновить список")).clicked() {
                    self.refresh_dumps();
                }
            });
            ui.add_space(SPACE_S);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Сортировка:").color(MUTED));
                let previous = self.dump_sort;
                ComboBox::from_id_salt("dump_sort")
                    .selected_text(match self.dump_sort {
                        DumpSort::Newest => "Сначала новые",
                        DumpSort::Oldest => "Сначала старые",
                        DumpSort::NameAscending => "Имя: А–Я",
                        DumpSort::NameDescending => "Имя: Я–А",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.dump_sort, DumpSort::Newest, "Сначала новые");
                        ui.selectable_value(
                            &mut self.dump_sort,
                            DumpSort::Oldest,
                            "Сначала старые",
                        );
                        ui.selectable_value(
                            &mut self.dump_sort,
                            DumpSort::NameAscending,
                            "Имя: А–Я",
                        );
                        ui.selectable_value(
                            &mut self.dump_sort,
                            DumpSort::NameDescending,
                            "Имя: Я–А",
                        );
                    });
                if self.dump_sort != previous {
                    self.sort_dumps();
                }
            });
        });
        ui.add_space(SPACE_M);
        let rows = self.dumps.clone();
        let available = ui.available_height() - 230.0;
        ScrollArea::vertical()
            .max_height(available.max(160.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if rows.is_empty() {
                    card(ui, |ui| {
                        ui.label(
                            RichText::new("Локальных дампов пока нет")
                                .strong()
                                .color(TEXT),
                        );
                        ui.label(
                            RichText::new(
                                "Создайте новый замер или выберите существующий JSONL-файл.",
                            )
                            .color(MUTED),
                        );
                    });
                }
                for record in rows {
                    let selected = self.selected_dump.as_ref() == Some(&record.path);
                    let created = chrono::DateTime::parse_from_rfc3339(&record.created_at)
                        .map(|date| date.format("%d.%m.%Y %H:%M:%S").to_string())
                        .unwrap_or_else(|_| record.created_at.clone());
                    let completed = record.status == "completed";
                    Frame::new()
                        .fill(if selected {
                            Color32::from_rgb(29, 48, 70)
                        } else {
                            PANEL
                        })
                        .stroke(Stroke::new(1.0_f32, if selected { ACCENT } else { BORDER }))
                        .corner_radius(8.0)
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                if ui
                                    .selectable_label(
                                        selected,
                                        RichText::new(&record.name).strong().color(TEXT),
                                    )
                                    .clicked()
                                {
                                    self.selected_dump = Some(record.path.clone());
                                    self.dump_rename = record.name.clone();
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(if completed {
                                            "Завершён"
                                        } else {
                                            "Незавершён"
                                        })
                                        .color(if completed { SUCCESS } else { WARNING }),
                                    );
                                });
                            });
                            ui.label(RichText::new(created).size(FONT_CAPTION).color(MUTED));
                        });
                    ui.add_space(SPACE_S);
                }
            });
        ui.add_space(SPACE_M);
        if let Some(path) = self.selected_dump.clone() {
            let managed = self
                .dumps
                .iter()
                .find(|record| record.path == path)
                .cloned();
            card(ui, |ui| {
                ui.label(
                    RichText::new("Выбранный файл")
                        .size(FONT_SECTION)
                        .strong()
                        .color(TEXT),
                );
                ui.label(
                    RichText::new(path.display().to_string())
                        .size(FONT_CAPTION)
                        .color(MUTED),
                );
                if managed.is_some() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Название:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.dump_rename)
                                .desired_width(280.0)
                                .char_limit(80),
                        );
                        if ui.add(secondary_button("Сохранить название")).clicked()
                        {
                            match rename_dump(&path, &self.dump_rename) {
                                Ok(name) => {
                                    self.dump_rename = name;
                                    self.refresh_dumps();
                                    self.status = "Название дампа сохранено.".into();
                                    self.status_error = false;
                                }
                                Err(error) => self
                                    .set_status(format!("Не удалось переименовать: {error}"), true),
                            }
                        }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(secondary_button("Использовать для сравнения"))
                        .clicked()
                    {
                        self.first_dump = Some(path.clone());
                        self.page = Page::Compare;
                    }
                    if let Some(parent) = path.parent()
                        && ui.add(secondary_button("Открыть папку")).clicked()
                    {
                        self.open_path(parent);
                    }
                });
            });
        }
    }

    fn dump_selector(
        ui: &mut egui::Ui,
        id: &str,
        title: &str,
        selected: &mut Option<PathBuf>,
        dumps: &[DumpRecord],
    ) {
        card(ui, |ui| {
            ui.set_min_height(116.0);
            ui.label(RichText::new(title).size(FONT_SECTION).strong().color(TEXT));
            let current = selected
                .as_ref()
                .and_then(|path| dumps.iter().find(|record| &record.path == path))
                .map(|record| record.name.clone())
                .unwrap_or_else(|| "Не выбран".into());
            ComboBox::from_id_salt(id)
                .selected_text(current)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for record in dumps {
                        ui.selectable_value(selected, Some(record.path.clone()), &record.name);
                    }
                });
            if let Some(path) = selected.as_ref() {
                ui.label(
                    RichText::new(path.display().to_string())
                        .size(FONT_CAPTION)
                        .color(MUTED),
                );
            }
        });
    }

    fn show_compare(&mut self, ui: &mut egui::Ui) {
        section_heading(
            ui,
            "Два замера",
            "Разница рассчитывается как «второй замер − первый замер» для каждой общей точки сетки.",
        );
        let dumps = self.dumps.clone();
        let mut pick_first = false;
        let mut pick_second = false;
        ui.columns(2, |columns| {
            Self::dump_selector(
                &mut columns[0],
                "first_dump",
                "Первый замер",
                &mut self.first_dump,
                &dumps,
            );
            columns[0].add_space(SPACE_S);
            columns[0].horizontal(|ui| {
                if ui.add(secondary_button("Выбрать JSONL")).clicked() {
                    pick_first = true;
                }
            });
            Self::dump_selector(
                &mut columns[1],
                "second_dump",
                "Второй замер",
                &mut self.second_dump,
                &dumps,
            );
            columns[1].add_space(SPACE_S);
            columns[1].horizontal(|ui| {
                if ui.add(secondary_button("Выбрать JSONL")).clicked() {
                    pick_second = true;
                }
            });
        });
        if pick_first {
            self.pick_dump(Some(0));
        }
        if pick_second {
            self.pick_dump(Some(1));
        }
        ui.add_space(SPACE_L);
        ui.horizontal_wrapped(|ui| {
            let enabled = !self.busy
                && self.first_dump.is_some()
                && self.second_dump.is_some()
                && self.first_dump != self.second_dump;
            if ui
                .add_enabled(enabled, primary_button("Сравнить и показать карты"))
                .clicked()
            {
                self.compare();
            }
            if ui.add(secondary_button("Поменять местами")).clicked() {
                std::mem::swap(&mut self.first_dump, &mut self.second_dump);
            }
        });
        if self.first_dump.is_some() && self.first_dump == self.second_dump {
            ui.label(RichText::new("Выберите два разных файла.").color(ERROR));
        }
    }

    fn show_result(&mut self, ui: &mut egui::Ui) {
        let Some(mut result) = self.result.take() else {
            card(ui, |ui| {
                ui.label(
                    RichText::new("Результат ещё не выбран")
                        .strong()
                        .color(TEXT),
                );
                ui.label(
                    RichText::new("Постройте карту из дампа или создайте сравнение.").color(MUTED),
                );
                if ui.add(primary_button("Перейти к дампам")).clicked() {
                    self.page = Page::Dumps;
                }
            });
            return;
        };
        let directory = result.directory.clone();
        let report = &result.report;
        let reused = result.reused;
        let kind = &mut result.kind;
        let comparison = matches!(kind, ResultKind::Comparison { .. });
        ui.horizontal(|ui| {
            if ui.add(secondary_button("Открыть папку")).clicked() {
                self.open_path(&directory);
            }
            if ui.add(secondary_button("HTML в браузере")).clicked() {
                self.open_path(directory.join(if comparison {
                    "comparison_3d.html"
                } else {
                    "mesh_viewer.html"
                }));
            }
            if ui.add(secondary_button("Открыть CSV")).clicked() {
                self.open_path(directory.join(if comparison {
                    "delta_grid.csv"
                } else {
                    "mesh_grid.csv"
                }));
            }
            if reused {
                ui.label(RichText::new("Использован готовый результат").color(SUCCESS));
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Режим:").color(MUTED));
            if comparison {
                ui.selectable_value(&mut self.relative, false, "Абсолютные Z");
                ui.selectable_value(&mut self.relative, true, "Относительно среднего");
            } else {
                ui.selectable_value(&mut self.map_mode, MapMode::Absolute, "Абсолютные Z");
                ui.selectable_value(
                    &mut self.map_mode,
                    MapMode::Relative,
                    "Относительно среднего",
                );
                ui.selectable_value(&mut self.map_mode, MapMode::Shape, "Форма без наклона");
            }
            if ui.add(secondary_button("Сбросить камеру")).clicked() {
                self.camera.reset();
                self.heatmap.reset();
            }
        });
        ui.add_space(10.0);
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                match kind {
                    ResultKind::Map { data, shape } => {
                        if let Some(name) = report["source"]["dump"]
                            .as_str()
                            .and_then(|path| Self::dump_name(Path::new(path)))
                        {
                            ui.label(RichText::new(name).size(FONT_CAPTION).color(MUTED));
                            ui.add_space(SPACE_S);
                        }
                        Self::show_stats(ui, report);
                        ui.add_space(10.0);
                        Self::show_geometry(ui, report);
                        ui.add_space(10.0);
                        match self.map_mode {
                            MapMode::Absolute => mesh_view::show_pair(
                                ui,
                                data,
                                &mut self.camera,
                                &mut self.heatmap,
                                false,
                            ),
                            MapMode::Relative => mesh_view::show_pair(
                                ui,
                                data,
                                &mut self.camera,
                                &mut self.heatmap,
                                true,
                            ),
                            MapMode::Shape => mesh_view::show_pair(
                                ui,
                                shape,
                                &mut self.camera,
                                &mut self.heatmap,
                                false,
                            ),
                        }
                    }
                    ResultKind::Comparison {
                        first,
                        second,
                        delta,
                    } => {
                        let first_name = Self::comparison_dump_name(report, "first_dump");
                        let second_name = Self::comparison_dump_name(report, "second_dump");
                        Self::show_comparison_stats(ui, first, second, &first_name, &second_name);
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.selectable_value(
                                &mut self.comparison_tab,
                                ComparisonTab::Separate,
                                "По отдельности",
                            );
                            ui.selectable_value(
                                &mut self.comparison_tab,
                                ComparisonTab::Delta,
                                "Разница",
                            );
                        });
                        ui.add_space(10.0);
                        match self.comparison_tab {
                            ComparisonTab::Separate => {
                                ui.columns(2, |columns| {
                                    card(&mut columns[0], |ui| {
                                        ui.label(
                                            RichText::new("Первый замер")
                                                .size(18.0)
                                                .strong()
                                                .color(TEXT),
                                        );
                                        ui.label(
                                            RichText::new(&first_name).size(11.0).color(MUTED),
                                        );
                                        mesh_view::show_pair(
                                            ui,
                                            first,
                                            &mut self.camera,
                                            &mut self.heatmap,
                                            self.relative,
                                        );
                                    });
                                    card(&mut columns[1], |ui| {
                                        ui.label(
                                            RichText::new("Второй замер")
                                                .size(18.0)
                                                .strong()
                                                .color(TEXT),
                                        );
                                        ui.label(
                                            RichText::new(&second_name).size(11.0).color(MUTED),
                                        );
                                        mesh_view::show_pair(
                                            ui,
                                            second,
                                            &mut self.camera,
                                            &mut self.heatmap,
                                            self.relative,
                                        );
                                    });
                                });
                            }
                            ComparisonTab::Delta => {
                                ui.label(
                                    RichText::new("Разница высот: второй − первый")
                                        .size(17.0)
                                        .strong()
                                        .color(TEXT),
                                );
                                mesh_view::show_pair(
                                    ui,
                                    delta,
                                    &mut self.camera,
                                    &mut self.heatmap,
                                    false,
                                );
                            }
                        }
                    }
                }
                ui.add_space(10.0);
                ui.label(
                    RichText::new(directory.display().to_string())
                        .size(11.0)
                        .color(MUTED),
                );
            });
        self.result = Some(result);
    }

    fn show_geometry(ui: &mut egui::Ui, report: &Value) {
        let geometry = &report["geometry"];
        let number = |field: &str| geometry[field].as_f64().unwrap_or(0.0);
        let shape_name = match geometry["shape_class"].as_str().unwrap_or("shape") {
            "flat" => "плоская",
            "dome" => "купол",
            "bowl" => "чаша",
            "saddle" => "седло",
            _ => "сложная форма",
        };
        card(ui, |ui| {
            ui.label(
                RichText::new("Плоскость и форма пластины")
                    .size(18.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(RichText::new(format!(
                "Наклон X: {:+.4} мм / 240 мм · Y: {:+.4} мм / 240 мм\nФорма: {} · разница высот {:.4} мм · RMS {:.4} мм",
                number("tilt_x_mm"),
                number("tilt_y_mm"),
                shape_name,
                number("shape_peak_to_valley_mm"),
                number("shape_rms_mm")
            )).color(TEXT));
            ui.label(RichText::new("«Форма без наклона» показывает остаток после вычитания наклонной плоскости; исходные значения Z сохранены.").color(MUTED));
        });
        let anomalies = geometry["anomalies"].as_array();
        if let Some(anomalies) = anomalies.filter(|items| !items.is_empty()) {
            ui.add_space(8.0);
            Frame::new()
                .fill(Color32::from_rgb(55, 43, 22))
                .stroke(Stroke::new(1.0_f32, WARNING))
                .corner_radius(10.0)
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.label(RichText::new("Обнаружены подозрительные точки").strong().color(WARNING));
                    for anomaly in anomalies {
                        ui.label(RichText::new(format!(
                            "X {} · Y {} — отклонение от соседей {:+.3} мм",
                            anomaly["x"].as_i64().unwrap_or_default(),
                            anomaly["y"].as_i64().unwrap_or_default(),
                            anomaly["deviation_mm"].as_f64().unwrap_or_default()
                        )).color(TEXT));
                    }
                    ui.label(RichText::new("Точки не исправлены и не удалены. Проверьте стол и повторите замер; рекомендации по винтам пока не считаются надёжными.").color(WARNING));
                });
        }
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.label(
                RichText::new("Оценочная регулировка винтов")
                    .size(18.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(RichText::new("Передний левый винт (FL) — неподвижный опорный. Направление указано при взгляде снизу на головку винта. Шаг M4: 0,7 мм/оборот. Делайте небольшие коррекции и повторяйте замер.").color(WARNING));
            egui::Grid::new("screw_recommendations")
                .striped(true)
                .show(ui, |ui| {
                    for title in ["Винт", "Коррекция", "Обороты", "Действие"]
                    {
                        ui.label(RichText::new(title).strong().color(MUTED));
                    }
                    ui.end_row();
                    for screw in geometry["screws"].as_array().into_iter().flatten() {
                        let correction = screw["correction_mm"].as_f64().unwrap_or_default();
                        let turns = screw["turns"].as_f64().unwrap_or_default();
                        let reference = screw["reference"].as_bool().unwrap_or(false);
                        ui.label(format!(
                            "{} · {}",
                            screw["id"].as_str().unwrap_or(""),
                            screw["name"].as_str().unwrap_or("—")
                        ));
                        ui.label(if reference {
                            "Опорный".into()
                        } else {
                            format!("{correction:+.3} мм")
                        });
                        ui.label(if reference {
                            "—".into()
                        } else {
                            format!("{turns:+.2} ({:+.0}°)", turns * 360.0)
                        });
                        ui.label(if reference || correction.abs() < 0.005 {
                            "Не регулировать"
                        } else if correction > 0.0 {
                            "↺ Поднять · против часовой снизу"
                        } else {
                            "↻ Опустить · по часовой снизу"
                        });
                        ui.end_row();
                    }
                });
            if geometry["screw_recommendations_reliable"].as_bool() == Some(false) {
                ui.label(
                    RichText::new(
                        "Сначала устраните причину аномальных точек и выполните новый замер.",
                    )
                    .color(ERROR),
                );
            }
        });
    }

    fn dump_name(path: &Path) -> Option<String> {
        let directory = path.parent()?;
        let display_name = std::fs::read_to_string(directory.join("operation.json"))
            .ok()
            .and_then(|content| serde_json::from_str::<Value>(&content).ok())
            .and_then(|operation| operation["display_name"].as_str().map(str::to_owned));
        display_name.or_else(|| {
            directory
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
    }

    fn comparison_dump_name(report: &Value, field: &str) -> String {
        report["source"][field]
            .as_str()
            .and_then(|path| Self::dump_name(Path::new(path)))
            .unwrap_or_else(|| "Название дампа недоступно".into())
    }

    fn comparison_stat_card(
        ui: &mut egui::Ui,
        title: &str,
        dump_name: &str,
        stats: mesh_view::MeshStats,
    ) {
        card(ui, |ui| {
            ui.label(RichText::new(title).size(15.0).strong().color(TEXT));
            if !dump_name.is_empty() {
                ui.label(RichText::new(dump_name).size(11.0).color(MUTED));
            }
            ui.label(
                RichText::new(format!(
                    "Минимум: {:.4} мм\nМаксимум: {:.4} мм\nРазница высот: {:.4} мм",
                    stats.min, stats.max, stats.peak_to_valley
                ))
                .size(14.0)
                .color(TEXT),
            );
        });
    }

    fn show_comparison_stats(
        ui: &mut egui::Ui,
        first: &MeshData,
        second: &MeshData,
        first_name: &str,
        second_name: &str,
    ) {
        ui.columns(2, |columns| {
            Self::comparison_stat_card(
                &mut columns[0],
                "Первый замер",
                first_name,
                first.stats(false),
            );
            Self::comparison_stat_card(
                &mut columns[1],
                "Второй замер",
                second_name,
                second.stats(false),
            );
        });
    }

    fn show_stats(ui: &mut egui::Ui, report: &Value) {
        let summary = &report["summary"];
        let values = [
            (
                "Точек",
                summary["point_count"]
                    .as_u64()
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "121".into()),
            ),
            (
                "Минимум",
                summary["z_min_mm"]
                    .as_f64()
                    .map(|value| format!("{value:.4} мм"))
                    .unwrap_or_else(|| "—".into()),
            ),
            (
                "Максимум",
                summary["z_max_mm"]
                    .as_f64()
                    .map(|value| format!("{value:.4} мм"))
                    .unwrap_or_else(|| "—".into()),
            ),
            (
                "Разница высот",
                summary["peak_to_valley_mm"]
                    .as_f64()
                    .map(|value| format!("{value:.4} мм"))
                    .unwrap_or_else(|| "—".into()),
            ),
        ];
        ui.columns(4, |columns| {
            for (index, (title, value)) in values.into_iter().enumerate() {
                card(&mut columns[index], |ui| {
                    ui.label(RichText::new(title).size(11.0).color(MUTED));
                    ui.label(RichText::new(value).size(18.0).strong().color(TEXT));
                });
            }
        });
    }

    fn show_logs(&mut self, ui: &mut egui::Ui) {
        section_heading(
            ui,
            "Журнал операций",
            "Технические события приложения. Пароли в журнал не записываются.",
        );
        ui.horizontal(|ui| {
            if ui.add(secondary_button("Обновить")).clicked() {
                self.status = "Журнал обновлён.".into();
            }
            if ui.add(secondary_button("Открыть папку журнала")).clicked() {
                self.open_path(self.root.join("logs"));
            }
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let logs = core::recent_logs(&self.root, 300);
                    if logs.is_empty() {
                        ui.label(RichText::new("Записей пока нет").color(MUTED));
                    } else {
                        ui.label(
                            RichText::new(logs.join("\n"))
                                .family(egui::FontFamily::Monospace)
                                .size(12.0)
                                .color(TEXT),
                        );
                    }
                });
        });
    }

    fn show_help(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            section_heading(ui, "Как пользоваться приложением", "Все основные действия выполняются внутри окна; командная строка не нужна.");
            card(ui, |ui| {
                ui.label(RichText::new("Новый замер").size(18.0).strong().color(TEXT));
                ui.label(RichText::new("1. Найдите принтер в сети или введите IP и пароль вручную. При необходимости сохраните профиль.\n2. Подключитесь к принтеру и проверьте его состояние и температуры.\n3. Выберите сетку 11 × 11 или быстрый замер 4 × 4, температуру стола 0–120 °C и выдержку 0–60 минут. При 0 °C предварительный нагрев отключён.\n4. В автоматическом режиме подтвердите запуск: приложение начнёт запись, нагреет стол до выбранной температуры, выдержит заданное время и запустит автовыравнивание. Перед этим уберите со стола модели и посторонние предметы.\n5. При включённом автозавершении запись остановится после получения полной сетки, прекращения движения и возврата принтера в свободное состояние. Можно завершить вручную.\n\nРежим «Только запись вручную» сохраняет прежний сценарий: начните запись в приложении, а автовыравнивание запустите с экрана принтера.\n\nСетка 11 × 11 обновляет штатную карту default. Быстрый замер 4 × 4 не выполняет SAVE_CONFIG и не заменяет сохранённую штатную карту. Отмена записи не останавливает физическую калибровку и не выключает нагрев.").color(TEXT));
            });
            ui.add_space(12.0);
            card(ui, |ui| {
                ui.label(RichText::new("Просмотр карты").size(18.0).strong().color(TEXT));
                ui.label(RichText::new("Перетаскивайте 3D-поверхность мышью для вращения, используйте колесо для масштабирования. Наведите указатель на точку, чтобы увидеть X, Y и Z. Тепловая карта содержит значения в каждой ячейке.\n\nАбсолютный режим показывает исходные координаты Z. Относительный режим вычитает среднее значение замера: средний уровень стола становится нулём. Это не аппаратный Z=0. Режим «Форма без наклона» вычитает наклонную плоскость и показывает форму пластины.\n\nРекомендации по четырём винтам оценочные: FL является опорным, направление указано при взгляде снизу. Подозрительные точки только отмечаются и никогда не исправляются автоматически. При аномалиях повторите замер до регулировки.").color(TEXT));
            });
            ui.add_space(12.0);
            card(ui, |ui| {
                ui.label(RichText::new("Данные и диагностика").size(18.0).strong().color(TEXT));
                ui.label(RichText::new(format!("Папка приложения: {}\nДампов в библиотеке: {}\n\nHTML-версии карт продолжают сохраняться. Для их открытия в браузере требуется доступ к CDN Plotly; встроенному просмотрщику интернет не нужен.", self.root.display(), self.dumps.len())).color(TEXT));
            });
        });
    }

    fn show_confirmations(&mut self, ctx: &egui::Context) {
        if self.confirm_cancel_capture {
            egui::Window::new("Отменить запись?")
                .collapsible(false)
                .resizable(false)
                .default_width(440.0)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.add_space(SPACE_S);
                    ui.label("Дамп будет сохранён со статусом «незавершённый».");
                    ui.label(
                        RichText::new(
                            "Физическая калибровка и нагрев принтера при этом не останавливаются.",
                        )
                        .color(WARNING),
                    );
                    ui.add_space(SPACE_L);
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(danger_button("Отменить запись")).clicked() {
                            self.confirm_cancel_capture = false;
                            self.cancel_capture();
                        }
                        if ui.add(secondary_button("Продолжить запись")).clicked() {
                            self.confirm_cancel_capture = false;
                        }
                    });
                });
        }
        if self.confirm_auto_leveling {
            egui::Window::new("Запустить автовыравнивание?")
                .collapsible(false)
                .resizable(false)
                .default_width(480.0)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.add_space(SPACE_S);
                    ui.label(format!("Будет запущен замер по сетке {} × {}.", self.grid_size, self.grid_size));
                    if self.bed_temperature == 0 {
                        ui.label(format!("Нагрев отключён. Выдержка перед измерением: {} мин.", self.soak_minutes));
                    } else {
                        ui.label(format!("Стол нагреется до {} °C, затем будет выдержка {} мин до начала измерения.", self.bed_temperature, self.soak_minutes));
                    }
                    ui.label("Стол и печатающая головка начнут двигаться. Уберите модели и посторонние предметы.");
                    if self.grid_size == 11 {
                        ui.label("Штатная сохранённая карта default будет обновлена, как при запуске с экрана.");
                    } else {
                        ui.label("Быстрый замер не выполняет SAVE_CONFIG и не заменяет сохранённую штатную карту.");
                    }
                    ui.add_space(SPACE_L);
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(primary_button("Подтверждаю запуск")).clicked() {
                            self.confirm_auto_leveling = false;
                            self.start_auto_leveling();
                        }
                        if ui.add(secondary_button("Отмена")).clicked() {
                            self.confirm_auto_leveling = false;
                        }
                    });
                });
        }
        if self.confirm_delete_profile {
            egui::Window::new("Удалить профиль принтера?")
                .collapsible(false)
                .resizable(false)
                .default_width(440.0)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.add_space(SPACE_S);
                    ui.label("IP, название и сохранённый пароль будут удалены.");
                    ui.add_space(SPACE_L);
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(danger_button("Удалить")).clicked() {
                            self.confirm_delete_profile = false;
                            let host = self.host.clone();
                            match profiles::delete(&self.root, &host) {
                                Ok(()) => match self.reload_profiles() {
                                    Ok(()) => {
                                        self.selected_profile = None;
                                        self.host.clear();
                                        self.password.clear();
                                        self.profile_name.clear();
                                        self.connected = false;
                                        self.set_status("Профиль удалён.".into(), false);
                                    }
                                    Err(error) => self.set_status(
                                        format!("Профиль удалён, но список не обновлён: {error}"),
                                        true,
                                    ),
                                },
                                Err(error) => self.set_status(
                                    format!("Не удалось удалить профиль: {error}"),
                                    true,
                                ),
                            }
                        }
                        if ui.add(secondary_button("Отмена")).clicked() {
                            self.confirm_delete_profile = false;
                        }
                    });
                });
        }
    }
}
