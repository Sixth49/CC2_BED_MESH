use crate::mesh_view::{self, Camera, HeatmapView, MeshData, PlotMode};
use crate::ui_style::{
    BUTTON_HEIGHT, FONT_CAPTION, FONT_PAGE, FONT_SECTION, Palette, SPACE_L, SPACE_M, SPACE_S, card,
    configure_style, danger_button, metric, paired_panels, password_visibility, primary_button,
    secondary_button, section_heading, status_dot,
};
use anyhow::{Result, anyhow};
use cc2_bed_mesh::capture::{
    Capture, CaptureMode, CompletionState, DumpRecord, TimingEstimate, completion_ready,
    list_dumps, load_timing, record_completed_timing, rename_dump,
};
use cc2_bed_mesh::i18n::{Argument, Key, Language, Message, Preferences, Theme};
use cc2_bed_mesh::printer::{self, DiscoveredPrinter, PrinterStatus};
use cc2_bed_mesh::{core, profiles};
use eframe::egui::{
    self, Align, Align2, Button, Color32, ComboBox, Frame, Layout, Margin, RichText, ScrollArea,
    Stroke, Vec2,
};
use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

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
    Connected(Result<PrinterStatus>),
    Discovered(Result<Vec<DiscoveredPrinter>>),
    Status(Result<PrinterStatus>),
    Capture(Result<Capture>),
    AutoLeveling(Result<Capture>),
    CaptureStopped(Result<(PathBuf, u64)>),
    CaptureCancelled(Result<PathBuf>),
    Map(Result<(PathBuf, Value, bool)>),
    Comparison(Result<(PathBuf, Value, bool)>),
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
    captions: Vec<DumpCaption>,
}

struct DumpCaption {
    ru: Option<String>,
    en: Option<String>,
}

impl DumpCaption {
    fn from_report(report: &Value, field: &str) -> Self {
        let path = report["source"][field].as_str().map(Path::new);
        let caption = |language| path.and_then(|path| Cc2App::dump_name(path, language));
        Self {
            ru: caption(Language::Ru),
            en: caption(Language::En),
        }
    }

    fn text(&self, language: Language) -> Option<&str> {
        match language {
            Language::Ru => self.ru.as_deref(),
            Language::En => self.en.as_deref(),
        }
    }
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

struct PreferenceWriter {
    worker: io::Result<(Sender<Preferences>, thread::JoinHandle<()>)>,
    errors: Receiver<io::Error>,
}

impl PreferenceWriter {
    fn new(root: PathBuf, ctx: egui::Context) -> Self {
        let (sender, receiver) = mpsc::channel::<Preferences>();
        let (report_error, errors) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("ui-preferences".into())
            .spawn(move || {
                for preferences in receiver {
                    if let Err(error) = preferences.save(&root) {
                        let _ = report_error.send(error);
                        ctx.request_repaint();
                    }
                }
            })
            .map(|worker| (sender, worker));
        Self { worker, errors }
    }

    fn save(&self, preferences: Preferences) -> Result<()> {
        self.worker
            .as_ref()
            .map_err(|error| io::Error::new(error.kind(), error.to_string()))?
            .0
            .send(preferences)?;
        Ok(())
    }
}

impl Drop for PreferenceWriter {
    fn drop(&mut self) {
        if let Ok((sender, worker)) = std::mem::replace(
            &mut self.worker,
            Err(io::Error::from(io::ErrorKind::BrokenPipe)),
        ) {
            drop(sender);
            let _ = worker.join();
        }
    }
}

struct Cc2App {
    root: PathBuf,
    page: Page,
    busy: bool,
    status: Message,
    language: Language,
    theme: Theme,
    preferences: PreferenceWriter,
    status_error: bool,
    receiver: Option<Receiver<TaskResult>>,
    capture: Option<Capture>,
    profiles: Vec<profiles::Profile>,
    selected_profile: Option<usize>,
    host: String,
    password: String,
    password_visible: bool,
    profile_name: String,
    save_profile: bool,
    connected: bool,
    connecting: bool,
    printer_status: Option<PrinterStatus>,
    discovered: Vec<DiscoveredPrinter>,
    log_text: String,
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
    map_plot: PlotMode,
    result_generation: u64,
    comparison_plot: PlotMode,
    confirm_cancel_capture: bool,
    confirm_delete_profile: bool,
    confirm_auto_leveling: bool,
}

impl Cc2App {
    fn new(root: PathBuf, language: Language, ctx: egui::Context) -> Self {
        let theme = Preferences::load(&root, language).theme;
        let preferences = PreferenceWriter::new(root.clone(), ctx);
        let (profiles, status, status_error) = match profiles::load(&root) {
            Ok(profiles) => (profiles, Key::Ready.into(), false),
            Err(error) => (
                Vec::new(),
                Message::new(Key::LoadProfilesFailed, vec![Argument::Error(error)]),
                true,
            ),
        };
        let dumps = list_dumps(&root.join("dumps")).unwrap_or_default();
        let timing = load_timing(&root, 11).unwrap_or_else(|error| {
            core::log(
                &root,
                &language.format(Key::TimingUnavailable, &[Argument::Error(error)]),
            );
            cc2_bed_mesh::capture::default_timing(11)
        });
        Self {
            root,
            page: Page::Capture,
            busy: false,
            status,
            language,
            theme,
            preferences,
            status_error,
            receiver: None,
            capture: None,
            profiles,
            selected_profile: None,
            host: String::new(),
            password: String::new(),
            password_visible: false,
            profile_name: String::new(),
            save_profile: true,
            connected: false,
            connecting: false,
            printer_status: None,
            discovered: Vec::new(),
            log_text: String::new(),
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
            map_plot: PlotMode::Combined,
            result_generation: 0,
            comparison_plot: PlotMode::Heatmap,
            confirm_cancel_capture: false,
            confirm_delete_profile: false,
            confirm_auto_leveling: false,
        }
    }

    fn reload_profiles(&mut self) -> Result<()> {
        self.profiles = profiles::load(&self.root)?;
        Ok(())
    }

    fn spawn(&mut self, status: Key, task: impl FnOnce() -> TaskResult + Send + 'static) {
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
            self.connecting = false;
            self.set_status(
                Message::new(Key::WorkerStartFailed, vec![Argument::Error(error.into())]),
                true,
            );
        }
    }

    fn process_tasks(&mut self) {
        let language = self.language;
        let result = self
            .receiver
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok());
        let Some(result) = result else { return };
        self.receiver = None;
        self.busy = false;
        self.connecting = false;
        match result {
            TaskResult::Connected(Ok(printer_status)) => {
                self.connected = true;
                self.printer_status = Some(printer_status);
                self.status = Key::Connected.into();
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
                                Message::new(
                                    Key::ProfileSavedReloadFailed,
                                    vec![Argument::Error(error)],
                                ),
                                true,
                            ),
                        },
                        Err(error) => self.set_status(
                            Message::new(Key::ConnectedSaveFailed, vec![Argument::Error(error)]),
                            true,
                        ),
                    }
                }
            }
            TaskResult::Connected(Err(error)) => {
                self.connected = false;
                self.printer_status = None;
                self.set_status(
                    Message::new(Key::ConnectionFailed, vec![Argument::Error(error)]),
                    true,
                )
            }
            TaskResult::Discovered(Ok(printers)) => {
                self.status = if printers.is_empty() {
                    Key::NoPrinters.into()
                } else {
                    Message::new(
                        Key::PrintersFound,
                        vec![Argument::Text(printers.len().to_string())],
                    )
                };
                self.discovered = printers;
            }
            TaskResult::Discovered(Err(error)) => self.set_status(
                Message::new(Key::DiscoveryFailed, vec![Argument::Error(error)]),
                true,
            ),
            TaskResult::Status(Ok(printer_status)) => {
                self.status = Message::new(
                    Key::PrinterState,
                    vec![Argument::Key(printer_status.state_key())],
                );
                self.printer_status = Some(printer_status);
                self.connected = true;
            }
            TaskResult::Status(Err(error)) => self.set_status(
                Message::new(Key::StatusFailed, vec![Argument::Error(error)]),
                true,
            ),
            TaskResult::Capture(Ok(capture)) => {
                self.capture = Some(capture);
                self.page = Page::Capture;
                self.status = Key::ManualRecordingStarted.into();
            }
            TaskResult::Capture(Err(error)) => self.set_status(
                Message::new(Key::RecordingStartFailed, vec![Argument::Error(error)]),
                true,
            ),
            TaskResult::AutoLeveling(Ok(capture)) => {
                self.capture = Some(capture);
                self.page = Page::Capture;
                self.status = Key::LevelingStarted.into();
                if let Some(status) = self.printer_status.as_mut() {
                    status.state = 5;
                }
            }
            TaskResult::AutoLeveling(Err(error)) => self.set_status(
                Message::new(Key::LevelingStartFailed, vec![Argument::Error(error)]),
                true,
            ),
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
                            &language.format(Key::SaveTimingFailed, &[Argument::Error(error)]),
                        ),
                    }
                }
                self.refresh_dumps();
                self.analyze(directory.join("config_dump.jsonl"));
            }
            TaskResult::CaptureStopped(Err(error)) => self.set_status(
                Message::new(Key::DumpValidationFailed, vec![Argument::Error(error)]),
                true,
            ),
            TaskResult::CaptureCancelled(result) => {
                self.refresh_dumps();
                match result {
                    Ok(_) => self.status = Key::RecordingCancelled.into(),
                    Err(error) => self.set_status(
                        Message::new(Key::CancelRecordingFailed, vec![Argument::Error(error)]),
                        true,
                    ),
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
                            captions: vec![DumpCaption::from_report(&report, "dump")],
                            report,
                            kind: ResultKind::Map { data, shape },
                            reused,
                        });
                        self.camera.reset();
                        self.heatmap.reset();
                        self.map_mode = MapMode::Absolute;
                        self.map_plot = PlotMode::Combined;
                        self.result_generation = self.result_generation.wrapping_add(1);
                        self.page = Page::Result;
                        self.status = if reused {
                            Key::MapReused.into()
                        } else {
                            Key::MapCreated.into()
                        };
                    }
                    _ => self.set_status(Key::UnknownMapFormat.into(), true),
                }
            }
            TaskResult::Map(Err(error)) => self.set_status(
                Message::new(Key::AnalysisFailed, vec![Argument::Error(error)]),
                true,
            ),
            TaskResult::Comparison(Ok((directory, report, reused))) => {
                let first = MeshData::from_comparison_report(&report, "first_z_mm");
                let second = MeshData::from_comparison_report(&report, "second_z_mm");
                let delta =
                    MeshData::from_comparison_report(&report, "delta_second_minus_first_mm");
                match (first, second, delta) {
                    (Some(first), Some(second), Some(delta)) => {
                        self.result = Some(ResultView {
                            directory,
                            captions: ["first_dump", "second_dump"]
                                .map(|field| DumpCaption::from_report(&report, field))
                                .into(),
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
                            Key::ComparisonReused.into()
                        } else {
                            Key::ComparisonCreated.into()
                        };
                    }
                    _ => self.set_status(Key::UnknownComparisonFormat.into(), true),
                }
            }
            TaskResult::Comparison(Err(error)) => self.set_status(
                Message::new(Key::ComparisonFailed, vec![Argument::Error(error)]),
                true,
            ),
        }
    }

    fn set_status(&mut self, text: Message, error: bool) {
        self.status = text;
        self.status_error = error;
    }

    fn analyze(&mut self, path: PathBuf) {
        let language = self.language;
        let root = self.root.clone();
        self.spawn(Key::AnalyzingDump, move || {
            TaskResult::Map(core::analyze_or_reuse(&root, &path, language))
        });
    }

    fn compare(&mut self) {
        let language = self.language;
        let (Some(first), Some(second)) = (self.first_dump.clone(), self.second_dump.clone())
        else {
            return;
        };
        let root = self.root.clone();
        self.spawn(Key::Comparing, move || {
            TaskResult::Comparison(core::compare_or_reuse(&root, &first, &second, language))
        });
    }

    fn connect(&mut self) {
        self.connecting = true;
        let host = self.host.clone();
        let password = self.password.clone();
        self.spawn(Key::Connecting, move || {
            TaskResult::Connected(printer::fetch_status(&host, &password))
        });
    }

    fn discover_printers(&mut self) {
        self.spawn(Key::Discovering, || {
            TaskResult::Discovered(printer::discover(Duration::from_secs(3), None))
        });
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
        self.spawn(Key::RefreshingStatus, move || {
            TaskResult::Status(printer::fetch_status(&host, &password))
        });
    }

    fn start_capture(&mut self) {
        let dumps = self.root.join("dumps");
        let host = self.host.clone();
        let password = self.password.clone();
        self.target_grid = 11;
        self.capture_soak_seconds = 0;
        self.reset_completion();
        self.spawn(Key::StartingRecording, move || {
            TaskResult::Capture(Capture::start(
                &dumps,
                &host,
                &password,
                CaptureMode::Manual { grid: 11 },
            ))
        });
    }

    fn start_auto_leveling(&mut self) {
        let language = self.language;
        let dumps = self.root.join("dumps");
        let host = self.host.clone();
        let password = self.password.clone();
        let grid = self.grid_size;
        let soak_minutes = self.soak_minutes;
        let bed_temperature = self.bed_temperature;
        self.target_grid = grid;
        self.capture_soak_seconds = u64::from(soak_minutes) * 60;
        self.reset_completion();
        self.spawn(Key::StartingLeveling, move || {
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
                )?;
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
                            &language.format(
                                Key::LevelingLog,
                                &[
                                    Argument::Text(grid.to_string()),
                                    Argument::Text(bed_temperature.to_string()),
                                    Argument::Text(soak_minutes.to_string()),
                                ],
                            ),
                        );
                        Ok(capture)
                    }
                    Err(error) => {
                        let _ = capture.cancel();
                        Err(error)
                    }
                }
            })())
        });
    }

    fn reset_completion(&mut self) {
        let language = self.language;
        self.last_capture_check = None;
        self.completion_candidate = None;
        self.completion_signature = None;
        self.detected_points = 0;
        self.timing = load_timing(&self.root, self.target_grid).unwrap_or_else(|error| {
            core::log(
                &self.root,
                &language.format(Key::TimingUnavailable, &[Argument::Error(error)]),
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
            self.status = Key::AutoStopping.into();
            self.stop_capture();
        }
    }

    fn stop_capture(&mut self) {
        if let Some(capture) = self.capture.take() {
            self.spawn(Key::StoppingRecording, move || {
                TaskResult::CaptureStopped(capture.stop())
            });
        }
    }

    fn cancel_capture(&mut self) {
        if let Some(capture) = self.capture.take() {
            self.spawn(Key::CancelingRecording, move || {
                TaskResult::CaptureCancelled(capture.cancel())
            });
        }
    }

    fn refresh_dumps(&mut self) {
        self.dumps = list_dumps(&self.root.join("dumps")).unwrap_or_default();
        self.sort_dumps();
    }

    fn sort_dumps(&mut self) {
        let language = self.language;
        match self.dump_sort {
            DumpSort::Newest => self.dumps.sort_by(|a, b| b.created_at.cmp(&a.created_at)),
            DumpSort::Oldest => self.dumps.sort_by(|a, b| a.created_at.cmp(&b.created_at)),
            DumpSort::NameAscending => self
                .dumps
                .sort_by_key(|record| record.display_name(language).to_lowercase()),
            DumpSort::NameDescending => self.dumps.sort_by_key(|record| {
                std::cmp::Reverse(record.display_name(language).to_lowercase())
            }),
        }
    }

    fn select_profile(&mut self, index: usize) {
        if let Some(profile) = self.profiles.get(index).cloned() {
            self.selected_profile = Some(index);
            self.host = profile.host;
            self.password = profile.password;
            self.password_visible = false;
            self.profile_name = profile.name;
            self.connected = false;
            self.printer_status = None;
        }
    }

    fn pick_dump(&mut self, target: Option<usize>) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title(Key::ChooseJsonl.text(self.language))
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
            self.set_status(
                Message::new(Key::OpenPathFailed, vec![Argument::Error(error.into())]),
                true,
            );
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
            self.status = Key::DumpAdded.into();
        }
    }

    fn page_title(&self) -> &'static str {
        let language = self.language;
        match self.page {
            Page::Capture => Key::NewMeasurement.text(language),
            Page::Dumps => Key::Dumps.text(language),
            Page::Compare => Key::CompareMeasurements.text(language),
            Page::Result => Key::BedMap.text(language),
            Page::Logs => Key::ActivityLog.text(language),
            Page::Help => Key::Help.text(language),
        }
    }
}

pub fn run(language: Language) -> Result<()> {
    let root = core::application_root();
    core::ensure_directories(&root)?;
    let recovered = cc2_bed_mesh::capture::recover_unfinished(&root.join("dumps"))?;
    core::log(&root, Key::StartupLog.text(language));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([600.0, 310.0]),
        ..Default::default()
    };
    eframe::run_native(
        "CC2 Bed Mesh",
        options,
        Box::new(move |creation| {
            let mut app = Cc2App::new(root, language, creation.egui_ctx.clone());
            configure_style(&creation.egui_ctx, app.theme);
            if recovered > 0 {
                app.status = Message::new(
                    Key::RecoveredRecordings,
                    vec![Argument::Text(recovered.to_string())],
                );
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow!(error.to_string()))
}

impl eframe::App for Cc2App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.draw_workspace(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(capture) = self.capture.take() {
            let _ = capture.cancel();
        }
    }
}

impl Cc2App {
    fn draw_workspace(&mut self, ctx: &egui::Context) {
        self.process_tasks();
        self.check_capture_completion();
        self.handle_dropped_files(ctx);
        if let Ok(error) = self.preferences.errors.try_recv() {
            self.set_status(
                Message::new(
                    Key::SaveAppearanceFailed,
                    vec![Argument::Error(error.into())],
                ),
                true,
            );
        }
        let compact = ctx.content_rect().width() < 850.0;
        egui::TopBottomPanel::top("workbench_header").show(ctx, |ui| self.show_header(ui, compact));
        egui::SidePanel::left("workbench_navigation")
            .exact_width(if compact { 118.0 } else { 174.0 })
            .show(ctx, |ui| self.show_navigation(ui));

        egui::CentralPanel::default().show(ctx, |ui| {
            let palette = Palette::of(ui);
            Frame::new()
                .inner_margin(Margin::same(if compact { 8 } else { 14 }))
                .show(ui, |ui| {
                    ui.label(RichText::new(self.page_title()).size(FONT_PAGE).strong());
                    ui.horizontal_wrapped(|ui| {
                        if self.busy {
                            ui.spinner();
                        }
                        ui.label(
                            RichText::new(self.status.render(self.language))
                                .size(FONT_CAPTION)
                                .color(if self.status_error {
                                    palette.error
                                } else {
                                    palette.muted
                                }),
                        );
                    });
                    ui.add_space(SPACE_S);
                    ui.separator();
                    ui.add_space(SPACE_S);
                    match self.page {
                        Page::Capture => self.show_capture(ui),
                        Page::Dumps => self.show_dumps(ui),
                        Page::Compare => {
                            ScrollArea::vertical()
                                .show(ui, |ui| self.show_compare(ui))
                                .inner
                        }
                        Page::Result => self.show_result(ui),
                        Page::Logs => self.show_logs(ui),
                        Page::Help => {
                            ScrollArea::vertical()
                                .show(ui, |ui| self.show_help(ui))
                                .inner
                        }
                    }
                });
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

    fn show_header(&mut self, ui: &mut egui::Ui, compact: bool) {
        let palette = Palette::of(ui);
        let language = self.language;
        let theme = self.theme;
        let mut next = Preferences { language, theme };
        let recording_disconnected = self
            .capture
            .as_ref()
            .and_then(|capture| capture.stats.try_lock().ok())
            .is_some_and(|stats| stats.disconnected);
        let (state, color) = if recording_disconnected {
            (Key::ConnectionLost, palette.error)
        } else if self.capture.is_some() {
            (Key::Recording, palette.success)
        } else if self.connecting {
            (Key::ConnectionPending, palette.accent)
        } else if self.connected {
            (Key::ConnectionOnline, palette.success)
        } else {
            (Key::ConnectionOffline, palette.muted)
        };
        Frame::new()
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let (mark, _) = ui.allocate_exact_size(Vec2::splat(21.0), egui::Sense::hover());
                    for row in 0..3 {
                        for col in 0..3 {
                            let top = mark.min
                                + Vec2::new(1.0 + col as f32 * 7.0, 1.0 + row as f32 * 7.0);
                            ui.painter().rect_filled(
                                egui::Rect::from_min_size(top, Vec2::splat(5.0)),
                                1.0,
                                if row == 1 || col == 1 {
                                    palette.accent
                                } else {
                                    palette.border
                                },
                            );
                        }
                    }
                    ui.label(RichText::new(if compact { "CC2" } else { "CC2 BED MESH" }).strong());
                    ui.separator();
                    status_dot(ui, color);
                    ui.label(
                        RichText::new(state.text(language))
                            .size(FONT_CAPTION)
                            .color(color),
                    );
                    if !compact
                        && let Some(status) =
                            self.printer_status.as_ref().filter(|_| self.connected)
                    {
                        ui.label(
                            RichText::new(status.state_key().text(language))
                                .size(FONT_CAPTION)
                                .color(palette.muted),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ComboBox::from_id_salt("interface_language")
                            .width(if compact { 44.0 } else { 78.0 })
                            .selected_text(if compact {
                                language.code().to_ascii_uppercase()
                            } else {
                                language.native_name().to_owned()
                            })
                            .show_ui(ui, |ui| {
                                for choice in [Language::Ru, Language::En] {
                                    ui.selectable_value(
                                        &mut next.language,
                                        choice,
                                        choice.native_name(),
                                    );
                                }
                            })
                            .response
                            .on_hover_text(Key::LanguageSetting.text(language));
                        ComboBox::from_id_salt("interface_theme")
                            .width(66.0)
                            .selected_text(
                                if theme == Theme::Dark {
                                    Key::ThemeDark
                                } else {
                                    Key::ThemeLight
                                }
                                .text(language),
                            )
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut next.theme,
                                    Theme::Dark,
                                    Key::ThemeDark.text(language),
                                );
                                ui.selectable_value(
                                    &mut next.theme,
                                    Theme::Light,
                                    Key::ThemeLight.text(language),
                                );
                            })
                            .response
                            .on_hover_text(Key::Appearance.text(language));
                    });
                });
            });
        if next.language != language || next.theme != theme {
            self.language = next.language;
            self.theme = next.theme;
            if next.language != language {
                self.sort_dumps();
            }
            if next.theme != theme {
                configure_style(ui.ctx(), next.theme);
            }
            if let Err(error) = self.preferences.save(next) {
                self.set_status(
                    Message::new(Key::SaveAppearanceFailed, vec![Argument::Error(error)]),
                    true,
                );
            }
            ui.ctx().request_repaint();
        }
    }

    fn show_navigation(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        ui.add_space(SPACE_S);
        for (page, label) in [
            (Page::Capture, Key::NewMeasurement),
            (Page::Dumps, Key::Dumps),
            (Page::Compare, Key::Comparison),
            (Page::Result, Key::BedMap),
            (Page::Logs, Key::Logs),
            (Page::Help, Key::Help),
        ] {
            if page == Page::Logs {
                ui.add_space(SPACE_S);
                ui.separator();
            }
            let selected = self.page == page;
            let response = ui.add_sized(
                [ui.available_width(), 32.0],
                Button::selectable(selected, label.text(language)).wrap(),
            );
            if selected {
                let rect = response.rect;
                ui.painter().rect_filled(
                    egui::Rect::from_min_max(
                        rect.left_top() + Vec2::new(0.0, 6.0),
                        rect.left_bottom() + Vec2::new(2.0, -6.0),
                    ),
                    1.0,
                    Palette::of(ui).accent,
                );
            }
            if response.clicked() {
                self.page = page;
                if page == Page::Logs {
                    self.refresh_log();
                }
            }
        }
        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.label(
                RichText::new(language.format(
                    Key::Version,
                    &[Argument::Text(env!("CARGO_PKG_VERSION").to_owned())],
                ))
                .size(FONT_CAPTION)
                .color(Palette::of(ui).muted),
            );
        });
    }

    fn show_capture(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical()
            .id_salt("capture_workspace")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.capture.is_some() {
                    self.show_recording(ui);
                    return;
                }
                if ui.available_width() >= 880.0 {
                    paired_panels(ui, |ui, index| {
                        if index == 0 {
                            self.connection_form(ui);
                        } else {
                            self.measurement_form(ui);
                        }
                    });
                } else {
                    card(ui, |ui| self.connection_form(ui));
                    ui.add_space(SPACE_L);
                    card(ui, |ui| self.measurement_form(ui));
                }
            });
    }

    fn connection_form(&mut self, ui: &mut egui::Ui) {
        let language = self.language;

        section_heading(
            ui,
            Key::PrinterConnection.text(language),
            Key::PrinterConnectionHint.text(language),
        );
        let form_width = (ui.available_width() - 8.0).max(40.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(Key::FindPrinterStep.text(language))
                    .strong()
                    .color(Palette::of(ui).text),
            );
            if ui
                .add_enabled(
                    !self.busy,
                    if !self.connected && self.host.trim().is_empty() {
                        primary_button(ui, Key::FindPrinters.text(language))
                    } else {
                        secondary_button(Key::FindPrinters.text(language))
                    },
                )
                .clicked()
            {
                self.discover_printers();
            }
        });
        if !self.discovered.is_empty() {
            let mut selected = None;
            for (index, printer) in self.discovered.iter().enumerate() {
                if ui
                    .add(secondary_button(&format!(
                        "{} · {} · {}",
                        printer.name, printer.model, printer.host
                    )))
                    .clicked()
                {
                    selected = Some(index);
                }
            }
            if let Some(index) = selected {
                self.select_discovered(index);
            }
        }
        ui.add_space(SPACE_M);
        ui.label(
            RichText::new(Key::SavedPrinters.text(language))
                .strong()
                .color(Palette::of(ui).text),
        );
        let selected_text = self
            .selected_profile
            .and_then(|index| self.profiles.get(index))
            .map(|profile| profile.name.clone())
            .unwrap_or_else(|| Key::ChooseProfile.text(language).into());
        let mut selection = None;
        ComboBox::from_id_salt("printer_profiles")
            .selected_text(selected_text)
            .width(form_width)
            .show_ui(ui, |ui| {
                for (index, profile) in self.profiles.iter().enumerate() {
                    if ui
                        .selectable_label(
                            self.selected_profile == Some(index),
                            format!("{} · {}", profile.name, profile.host),
                        )
                        .clicked()
                    {
                        selection = Some(index);
                    }
                }
            });
        if let Some(index) = selection {
            self.select_profile(index);
        }
        ui.add_space(SPACE_M);
        ui.separator();
        ui.label(RichText::new(Key::ConnectPrinterStep.text(language)).strong());
        ui.label(RichText::new(Key::IpAddress.text(language)).color(Palette::of(ui).muted));
        ui.add_enabled(
            !self.busy,
            egui::TextEdit::singleline(&mut self.host)
                .hint_text(Key::IpExample.text(language))
                .desired_width(form_width),
        );
        ui.label(RichText::new(Key::Password.text(language)).color(Palette::of(ui).muted));
        ui.horizontal(|ui| {
            let width = (ui.available_width() - BUTTON_HEIGHT - ui.spacing().item_spacing.x - 8.0)
                .max(40.0);
            ui.add_enabled(
                !self.busy,
                egui::TextEdit::singleline(&mut self.password)
                    .password(!self.password_visible)
                    .hint_text(Key::LanPassword.text(language))
                    .desired_width(width)
                    .min_size(Vec2::new(0.0, BUTTON_HEIGHT)),
            );
            let label = if self.password_visible {
                Key::HidePassword
            } else {
                Key::ShowPassword
            };
            password_visibility(ui, &mut self.password_visible, label.text(language));
        });
        ui.label(RichText::new(Key::ProfileName.text(language)).color(Palette::of(ui).muted));
        ui.add_enabled(
            !self.busy,
            egui::TextEdit::singleline(&mut self.profile_name)
                .hint_text(Key::Optional.text(language))
                .desired_width(form_width),
        );
        ui.checkbox(&mut self.save_profile, Key::SavePrinter.text(language));
        ui.add_space(SPACE_M);
        if ui
            .add_enabled(
                !self.busy && !self.host.trim().is_empty() && !self.password.is_empty(),
                primary_button(ui, Key::ConnectReadStatus.text(language)),
            )
            .clicked()
        {
            self.connected = false;
            self.connect();
        }

        ui.small(
            if self.connected {
                Key::ReadyMeasurementHint
            } else {
                Key::EnterConnectionHint
            }
            .text(language),
        );
        ui.add_space(SPACE_L);
        if let Some(printer_status) = self.printer_status.clone() {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(Key::PrinterStatus.text(language))
                            .size(FONT_SECTION)
                            .strong()
                            .color(Palette::of(ui).text),
                    );
                    ui.label(
                        RichText::new(printer_status.state_key().text(language))
                            .size(FONT_SECTION)
                            .color(if printer_status.is_idle() {
                                Palette::of(ui).success
                            } else {
                                Palette::of(ui).warning
                            }),
                    );
                    if ui
                        .add_enabled(!self.busy, secondary_button(Key::Refresh.text(language)))
                        .clicked()
                    {
                        self.refresh_printer_status();
                    }
                });
                ui.label(
                    RichText::new(
                        language.format(
                            Key::PrinterTemperatures,
                            &[
                                Argument::Text(
                                    printer_status
                                        .nozzle_temperature
                                        .map_or_else(|| "—".into(), |value| format!("{value:.1}")),
                                ),
                                Argument::Text(
                                    printer_status
                                        .nozzle_target
                                        .map_or_else(|| "—".into(), |value| format!("{value:.0}")),
                                ),
                                Argument::Text(
                                    printer_status
                                        .bed_temperature
                                        .map_or_else(|| "—".into(), |value| format!("{value:.1}")),
                                ),
                                Argument::Text(
                                    printer_status
                                        .bed_target
                                        .map_or_else(|| "—".into(), |value| format!("{value:.0}")),
                                ),
                                Argument::Text(printer_status.sub_state.to_string()),
                            ],
                        ),
                    )
                    .color(Palette::of(ui).muted),
                );
            });
            ui.add_space(SPACE_L);
        }
        if self.selected_profile.is_some() {
            card(ui, |ui| {
                ui.label(
                    RichText::new(Key::ManageProfile.text(language))
                        .strong()
                        .color(Palette::of(ui).text),
                );
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(secondary_button(Key::SaveName.text(language)))
                        .clicked()
                    {
                        match profiles::rename(&self.root, &self.host, &self.profile_name) {
                            Ok(()) => match self.reload_profiles() {
                                Ok(()) => self.set_status(Key::ProfileNameSaved.into(), false),
                                Err(error) => self.set_status(
                                    Message::new(
                                        Key::ProfileRenameReloadFailed,
                                        vec![Argument::Error(error)],
                                    ),
                                    true,
                                ),
                            },
                            Err(error) => self.set_status(
                                Message::new(
                                    Key::ProfileRenameFailed,
                                    vec![Argument::Error(error)],
                                ),
                                true,
                            ),
                        }
                    }
                    if ui
                        .add(danger_button(ui, Key::DeleteProfile.text(language)))
                        .clicked()
                    {
                        self.confirm_delete_profile = true;
                    }
                });
            });
        }
    }

    fn measurement_form(&mut self, ui: &mut egui::Ui) {
        let language = self.language;

        ui.label(
            RichText::new(Key::StartMeasurementStep.text(language))
                .size(FONT_SECTION)
                .strong()
                .color(Palette::of(ui).text),
        );
        ui.label(
            RichText::new(Key::AutomaticMeasurementHint.text(language))
                .color(Palette::of(ui).muted),
        );
        ui.add_space(SPACE_S);
        ui.horizontal_wrapped(|ui| {
            ui.label(Key::Grid.text(language));
            ui.selectable_value(
                &mut self.grid_size,
                11,
                Key::GridStandardShort.text(language),
            )
            .on_hover_text(Key::StandardGrid.text(language));
            ui.selectable_value(&mut self.grid_size, 4, Key::GridQuickShort.text(language))
                .on_hover_text(Key::QuickGrid.text(language));
        });
        ui.add_space(SPACE_S);
        let slider_width = (ui.available_width() - 172.0).clamp(68.0, 210.0);
        ui.spacing_mut().slider_width = slider_width;
        egui::Grid::new("measurement_settings")
            .num_columns(2)
            .spacing([SPACE_L, SPACE_M])
            .show(ui, |ui| {
                ui.label(Key::BedTemperature.text(language));
                ui.add_sized(
                    [slider_width, BUTTON_HEIGHT],
                    egui::Slider::new(&mut self.bed_temperature, 0..=120).suffix(" °C"),
                );
                ui.end_row();
                ui.label(Key::HeatSoak.text(language));
                ui.add_sized(
                    [slider_width, BUTTON_HEIGHT],
                    egui::Slider::new(&mut self.soak_minutes, 0..=60)
                        .suffix(Key::MinutesSuffix.text(language)),
                );
                ui.end_row();
            });
        ui.add_space(SPACE_S);
        ui.checkbox(&mut self.auto_finish, Key::AutoFinishHint.text(language));
        ui.label(RichText::new(Key::HeatSoakHint.text(language)).color(Palette::of(ui).muted));
        ui.add_space(SPACE_S);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !self.busy && self.connected,
                    primary_button(ui, Key::StartLevelingAndRecording.text(language)),
                )
                .clicked()
            {
                self.confirm_auto_leveling = true;
            }
            if ui
                .add_enabled(
                    !self.busy && self.connected,
                    secondary_button(Key::ManualRecording.text(language)),
                )
                .clicked()
            {
                self.start_capture();
            }
        });
        if !self.connected {
            ui.label(RichText::new(Key::NeedPrinter.text(language)).color(Palette::of(ui).muted));
        } else {
            ui.label(
                RichText::new(Key::StartLevelingWarning.text(language))
                    .color(Palette::of(ui).warning),
            );
        }

        ui.add_space(SPACE_L);
    }

    fn show_recording(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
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
            Key::MqttRecording.text(language),
            Key::RecordingHint.text(language),
        );
        ui.columns(4, |columns| {
            let expected = if self.target_grid == 4 { 16 } else { 121 };
            let remaining = if self.detected_points == expected {
                Key::Finishing.text(language).into()
            } else {
                let seconds = self
                    .timing
                    .remaining_seconds(elapsed, self.capture_soak_seconds);
                format!("≈ {}:{:02}", seconds / 60, seconds % 60)
            };
            for (index, title, value) in [
                (
                    0,
                    Key::RecordingTime.text(language),
                    language.format(Key::ElapsedSeconds, &[Argument::Text(elapsed.to_string())]),
                ),
                (1, Key::Messages.text(language), messages.to_string()),
                (
                    2,
                    Key::GridPoints.text(language),
                    format!("{} / {expected}", self.detected_points),
                ),
                (3, Key::EstimatedRemaining.text(language), remaining),
            ] {
                card(&mut columns[index], |ui| {
                    ui.label(RichText::new(title).color(Palette::of(ui).muted));
                    ui.label(
                        RichText::new(value)
                            .size(25.0)
                            .strong()
                            .color(Palette::of(ui).text),
                    );
                });
            }
        });
        let target_points = if self.target_grid == 4 { 16.0 } else { 121.0 };
        ui.add(
            egui::ProgressBar::new((self.detected_points as f32 / target_points).clamp(0.0, 1.0))
                .desired_height(5.0),
        );
        let average = self
            .timing
            .average_seconds
            .saturating_add(self.capture_soak_seconds);
        let timing_note = if self.timing.samples == 0 {
            language.format(
                Key::InitialEstimate,
                &[
                    Argument::Text((average / 60).to_string()),
                    Argument::Text(format!("{:02}", average % 60)),
                ],
            )
        } else {
            language.format(
                Key::AverageEstimate,
                &[
                    Argument::Text((average / 60).to_string()),
                    Argument::Text(format!("{:02}", average % 60)),
                    Argument::Text(self.timing.samples.to_string()),
                ],
            )
        };
        ui.label(RichText::new(timing_note).color(Palette::of(ui).muted));
        ui.add_space(16.0);
        let status_width = ui.available_width() - 36.0;
        card(ui, |ui| {
            ui.set_width(status_width);
            ui.horizontal(|ui| {
                ui.label(RichText::new("●").color(if disconnected {
                    Palette::of(ui).error
                } else {
                    Palette::of(ui).success
                }));
                ui.label(
                    RichText::new(if disconnected {
                        Key::Disconnected.text(language)
                    } else {
                        Key::ReceivingData.text(language)
                    })
                    .size(18.0)
                    .color(if disconnected {
                        Palette::of(ui).error
                    } else {
                        Palette::of(ui).success
                    }),
                );
            });
            ui.label(
                RichText::new(language.format(
                    Key::RecordingStatus,
                    &[
                        Argument::Key(
                            machine_status.map_or(Key::WaitingForData, printer::state_key),
                        ),
                        Argument::Key(if self.auto_finish {
                            Key::Enabled
                        } else {
                            Key::Disabled
                        }),
                    ],
                ))
                .color(Palette::of(ui).muted),
            );
            if let Some(error) = error {
                ui.label(
                    RichText::new(
                        language.format(Key::RecordingStreamError, &[Argument::Text(error)]),
                    )
                    .color(Palette::of(ui).error),
                );
            }
            ui.checkbox(&mut self.auto_finish, Key::AutoFinishStable.text(language));
            ui.label(
                RichText::new(Key::ManualStopWarning.text(language)).color(Palette::of(ui).warning),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !self.busy,
                        primary_button(ui, Key::FinishAndBuildMap.text(language)),
                    )
                    .clicked()
                {
                    self.stop_capture();
                }
                if ui
                    .add_enabled(
                        !self.busy,
                        secondary_button(Key::CancelRecording.text(language)),
                    )
                    .clicked()
                {
                    self.confirm_cancel_capture = true;
                }
            });
        });
    }

    fn show_dumps(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(secondary_button(Key::ChooseFile.text(language)))
                .clicked()
            {
                self.pick_dump(None);
            }
            if ui
                .add(secondary_button(Key::RefreshList.text(language)))
                .clicked()
            {
                self.refresh_dumps();
            }
            ui.separator();
            ui.small(Key::Sort.text(language));
            let previous = self.dump_sort;
            ComboBox::from_id_salt("dump_sort")
                .selected_text(match self.dump_sort {
                    DumpSort::Newest => Key::NewestFirst.text(language),
                    DumpSort::Oldest => Key::OldestFirst.text(language),
                    DumpSort::NameAscending => Key::NameAscending.text(language),
                    DumpSort::NameDescending => Key::NameDescending.text(language),
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.dump_sort,
                        DumpSort::Newest,
                        Key::NewestFirst.text(language),
                    );
                    ui.selectable_value(
                        &mut self.dump_sort,
                        DumpSort::Oldest,
                        Key::OldestFirst.text(language),
                    );
                    ui.selectable_value(
                        &mut self.dump_sort,
                        DumpSort::NameAscending,
                        Key::NameAscending.text(language),
                    );
                    ui.selectable_value(
                        &mut self.dump_sort,
                        DumpSort::NameDescending,
                        Key::NameDescending.text(language),
                    );
                });
            if self.dump_sort != previous {
                self.sort_dumps();
            }
        });
        ui.small(Key::DumpLibraryHint.text(language));
        ui.add_space(SPACE_S);
        if ui.available_width() >= 760.0 {
            paired_panels(ui, |ui, index| {
                if index == 0 {
                    self.dump_list(ui);
                } else {
                    ScrollArea::vertical()
                        .id_salt("dump_details_scroll")
                        .show(ui, |ui| self.dump_details(ui));
                }
            });
        } else {
            card(ui, |ui| self.dump_list(ui));
            ScrollArea::vertical()
                .id_salt("dump_details_scroll")
                .show(ui, |ui| {
                    card(ui, |ui| self.dump_details(ui));
                });
        }
    }

    fn dump_list(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        ui.label(
            RichText::new(language.format(
                Key::DumpCount,
                &[Argument::Text(self.dumps.len().to_string())],
            ))
            .strong(),
        );
        if self.dumps.is_empty() {
            ui.label(Key::NoLocalDumpsHint.text(language));
            return;
        }
        let current = self
            .selected_dump
            .as_ref()
            .and_then(|path| self.dumps.iter().find(|record| &record.path == path))
            .map_or_else(
                || Key::NoSelection.text(language),
                |record| record.display_name(language),
            );
        let mut selection = None;
        ComboBox::from_id_salt("library_dump_selection")
            .selected_text(current)
            .width(ui.available_width())
            .height(300.0)
            .show_ui(ui, |ui| {
                for (index, record) in self.dumps.iter().enumerate() {
                    let selected = self.selected_dump.as_ref() == Some(&record.path);
                    if ui
                        .selectable_label(selected, record.display_name(language))
                        .on_hover_text(&record.created_at)
                        .clicked()
                    {
                        selection = Some(index);
                    }
                }
            });
        if let Some(index) = selection {
            self.selected_dump = Some(self.dumps[index].path.clone());
            self.dump_rename.clear();
        }
        if let Some(record) = self
            .selected_dump
            .as_ref()
            .and_then(|path| self.dumps.iter().find(|record| &record.path == path))
        {
            let created = chrono::DateTime::parse_from_rfc3339(&record.created_at)
                .map(|date| date.format("%d.%m.%Y %H:%M:%S").to_string())
                .unwrap_or_else(|_| record.created_at.clone());
            ui.small(created);
            let palette = Palette::of(ui);
            let (state, color) = if record.status == "completed" {
                (Key::Completed, palette.success)
            } else {
                (Key::Incomplete, palette.warning)
            };
            ui.label(RichText::new(state.text(language)).color(color));
        }
    }

    fn dump_details(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        if let Some(path) = self.selected_dump.clone() {
            let managed = self
                .dumps
                .iter()
                .find(|record| record.path == path)
                .cloned();
            ui.scope(|ui| {
                ui.label(
                    RichText::new(Key::SelectedFile.text(language))
                        .size(FONT_SECTION)
                        .strong()
                        .color(Palette::of(ui).text),
                );
                let label = managed.as_ref().map_or_else(
                    || {
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    },
                    |record| record.display_name(language).to_owned(),
                );
                ui.label(label).on_hover_text(path.display().to_string());
                if ui
                    .add_enabled(!self.busy, primary_button(ui, Key::BuildMap.text(language)))
                    .clicked()
                {
                    self.analyze(path.clone());
                }
                ui.separator();
                if let Some(record) = managed.as_ref() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(Key::Name.text(language));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.dump_rename)
                                .hint_text(record.display_name(language))
                                .desired_width(ui.available_width())
                                .char_limit(80),
                        );
                        if ui
                            .add(secondary_button(Key::SaveName.text(language)))
                            .clicked()
                        {
                            match rename_dump(&path, &self.dump_rename) {
                                Ok(name) => {
                                    self.dump_rename = name;
                                    self.refresh_dumps();
                                    self.status = Key::DumpNameSaved.into();
                                    self.status_error = false;
                                }
                                Err(error) => self.set_status(
                                    Message::new(
                                        Key::DumpRenameFailed,
                                        vec![Argument::Error(error)],
                                    ),
                                    true,
                                ),
                            }
                        }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(secondary_button(Key::UseForComparison.text(language)))
                        .clicked()
                    {
                        self.first_dump = Some(path.clone());
                        self.page = Page::Compare;
                    }
                    if let Some(parent) = path.parent()
                        && ui
                            .add(secondary_button(Key::OpenFolder.text(language)))
                            .clicked()
                    {
                        self.open_path(parent);
                    }
                });
            });
        } else {
            ui.scope(|ui| {
                section_heading(
                    ui,
                    Key::SelectedFile.text(language),
                    Key::SelectDumpHint.text(language),
                )
            });
        }
    }

    fn dump_selector(
        language: Language,
        ui: &mut egui::Ui,
        id: &str,
        title: &str,
        selected: &mut Option<PathBuf>,
        dumps: &[DumpRecord],
    ) {
        ui.scope(|ui| {
            ui.set_min_height(68.0);
            ui.label(
                RichText::new(title)
                    .size(FONT_SECTION)
                    .strong()
                    .color(Palette::of(ui).text),
            );
            let current = selected
                .as_ref()
                .and_then(|path| dumps.iter().find(|record| &record.path == path))
                .map(|record| record.display_name(language).to_owned())
                .unwrap_or_else(|| Key::NoSelection.text(language).into());
            ComboBox::from_id_salt(id)
                .selected_text(current)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for record in dumps {
                        ui.selectable_value(
                            selected,
                            Some(record.path.clone()),
                            record.display_name(language),
                        );
                    }
                });
            let filename = selected
                .as_ref()
                .map(|path| {
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
                .unwrap_or_else(|| "—".into());
            let response = ui.small(filename);
            if let Some(path) = selected.as_ref() {
                response.on_hover_text(path.display().to_string());
            }
        });
    }

    fn show_compare(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        section_heading(
            ui,
            Key::TwoMeasurements.text(language),
            Key::ComparisonHint.text(language),
        );
        let dumps = &self.dumps;
        let mut pick_first = false;
        let mut pick_second = false;
        let mut selector = |ui: &mut egui::Ui, first: bool| {
            let (id, title, selected, pick) = if first {
                (
                    "first_dump",
                    Key::FirstMeasurement,
                    &mut self.first_dump,
                    &mut pick_first,
                )
            } else {
                (
                    "second_dump",
                    Key::SecondMeasurement,
                    &mut self.second_dump,
                    &mut pick_second,
                )
            };
            Self::dump_selector(language, ui, id, title.text(language), selected, dumps);
            if ui
                .add(secondary_button(Key::ChooseJsonl.text(language)))
                .clicked()
            {
                *pick = true;
            }
        };
        if ui.available_width() >= 620.0 {
            paired_panels(ui, |ui, index| selector(ui, index == 0));
        } else {
            card(ui, |ui| selector(ui, true));
            ui.add_space(SPACE_S);
            card(ui, |ui| selector(ui, false));
        }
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
                .add_enabled(
                    enabled,
                    primary_button(ui, Key::CompareAndShow.text(language)),
                )
                .clicked()
            {
                self.compare();
            }
            if ui
                .add(secondary_button(Key::SwapMeasurements.text(language)))
                .clicked()
            {
                std::mem::swap(&mut self.first_dump, &mut self.second_dump);
            }
        });
        if self.first_dump.is_none() || self.second_dump.is_none() {
            ui.small(Key::MissingComparisonFile.text(language));
        } else if self.first_dump == self.second_dump {
            ui.label(
                RichText::new(Key::ChooseDifferentFiles.text(language))
                    .color(Palette::of(ui).error),
            );
        }
    }

    fn show_result(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let Some(result) = self.result.take() else {
            card(ui, |ui| {
                section_heading(
                    ui,
                    Key::NoResult.text(language),
                    Key::NoResultHint.text(language),
                );
                if ui
                    .add(primary_button(ui, Key::GoToDumps.text(language)))
                    .clicked()
                {
                    self.page = Page::Dumps;
                }
            });
            return;
        };
        let report = &result.report;
        let comparison = matches!(result.kind, ResultKind::Comparison { .. });
        ui.horizontal_wrapped(|ui| {
            if comparison {
                ui.selectable_value(
                    &mut self.comparison_tab,
                    ComparisonTab::Separate,
                    Key::Separate.text(language),
                );
                ui.selectable_value(
                    &mut self.comparison_tab,
                    ComparisonTab::Delta,
                    Key::Difference.text(language),
                );
                ui.separator();
                if self.comparison_tab == ComparisonTab::Separate {
                    ui.selectable_value(&mut self.relative, false, Key::AbsoluteZ.text(language));
                    ui.selectable_value(
                        &mut self.relative,
                        true,
                        Key::RelativeToMean.text(language),
                    );
                }
            } else {
                for (mode, key) in [
                    (MapMode::Absolute, Key::AbsoluteZ),
                    (MapMode::Relative, Key::RelativeToMean),
                    (MapMode::Shape, Key::ShapeWithoutTilt),
                ] {
                    ui.selectable_value(&mut self.map_mode, mode, key.text(language));
                }
            }
            let plot = if comparison && self.comparison_tab == ComparisonTab::Separate {
                &mut self.comparison_plot
            } else {
                &mut self.map_plot
            };
            let view = |mode| {
                match mode {
                    PlotMode::Combined => Key::ViewCombined,
                    PlotMode::Heatmap => Key::ViewHeatmap,
                    PlotMode::Surface => Key::ViewSurface,
                }
                .text(language)
            };
            ComboBox::from_id_salt("plot_mode")
                .selected_text(view(*plot))
                .show_ui(ui, |ui| {
                    for mode in [PlotMode::Combined, PlotMode::Heatmap, PlotMode::Surface] {
                        ui.selectable_value(plot, mode, view(mode));
                    }
                })
                .response
                .on_hover_text(Key::ViewSelect.text(language));
            if ui
                .add(secondary_button(Key::ResetCamera.text(language)))
                .clicked()
            {
                self.camera.reset();
                self.heatmap.reset();
            }
            ui.menu_button(Key::ExportActions.text(language), |ui| {
                for (label, file) in [
                    (
                        Key::OpenHtml,
                        if comparison {
                            "comparison_3d.html"
                        } else {
                            "mesh_viewer.html"
                        },
                    ),
                    (
                        Key::OpenCsv,
                        if comparison {
                            "delta_grid.csv"
                        } else {
                            "mesh_grid.csv"
                        },
                    ),
                    (Key::OpenFolder, ""),
                ] {
                    if ui.button(label.text(language)).clicked() {
                        self.open_path(result.directory.join(file));
                        ui.close();
                    }
                }
            });
        });
        if result.reused {
            ui.small(Key::ReusedResult.text(language));
        }
        ui.add_space(SPACE_S);
        ScrollArea::vertical()
            .id_salt(("result_workspace", self.result_generation))
            .auto_shrink([false, false])
            .show(ui, |ui| match &result.kind {
                ResultKind::Map { data, shape } => {
                    let (display, relative) = match self.map_mode {
                        MapMode::Absolute => (data, false),
                        MapMode::Relative => (data, true),
                        MapMode::Shape => (shape, false),
                    };
                    if let Some(name) = result
                        .captions
                        .first()
                        .and_then(|caption| caption.text(language))
                    {
                        ui.small(name);
                    }
                    Self::show_metrics(language, ui, display, relative);
                    mesh_view::show_pair(
                        language,
                        ui,
                        display,
                        &mut self.camera,
                        &mut self.heatmap,
                        relative,
                        self.map_plot,
                    );
                    ui.separator();
                    ui.add_space(SPACE_S);
                    Self::show_geometry(language, ui, report);
                }
                ResultKind::Comparison {
                    first,
                    second,
                    delta,
                } => match self.comparison_tab {
                    ComparisonTab::Delta => {
                        ui.small(Key::DifferenceDefinition.text(language));
                        Self::show_metrics(language, ui, delta, false);
                        mesh_view::show_pair(
                            language,
                            ui,
                            delta,
                            &mut self.camera,
                            &mut self.heatmap,
                            false,
                            self.map_plot,
                        );
                    }
                    ComparisonTab::Separate => {
                        let mut measurement =
                            |ui: &mut egui::Ui, data: &MeshData, key: Key, field: &str| {
                                ui.push_id(field, |ui| {
                                    ui.heading(key.text(language));
                                    let index = usize::from(field == "second_dump");
                                    ui.small(
                                        result
                                            .captions
                                            .get(index)
                                            .and_then(|caption| caption.text(language))
                                            .unwrap_or_else(|| {
                                                Key::DumpNameUnavailable.text(language)
                                            }),
                                    );
                                    Self::show_metrics(language, ui, data, self.relative);
                                    mesh_view::show_pair(
                                        language,
                                        ui,
                                        data,
                                        &mut self.camera,
                                        &mut self.heatmap,
                                        self.relative,
                                        self.comparison_plot,
                                    );
                                });
                            };
                        if ui.available_width() >= 710.0 {
                            ui.columns(2, |columns| {
                                measurement(
                                    &mut columns[0],
                                    first,
                                    Key::FirstMeasurement,
                                    "first_dump",
                                );
                                measurement(
                                    &mut columns[1],
                                    second,
                                    Key::SecondMeasurement,
                                    "second_dump",
                                );
                            });
                        } else {
                            measurement(ui, first, Key::FirstMeasurement, "first_dump");
                            ui.separator();
                            measurement(ui, second, Key::SecondMeasurement, "second_dump");
                        }
                    }
                },
            });
        self.result = Some(result);
    }

    fn show_metrics(language: Language, ui: &mut egui::Ui, data: &MeshData, relative: bool) {
        let stats = data.stats(relative);
        let mm = |value: f64| {
            language.format(Key::LegendHeight, &[Argument::Text(format!("{value:.4}"))])
        };
        let items = [
            (Key::PeakToValley, mm(stats.peak_to_valley)),
            (Key::Minimum, mm(stats.min)),
            (Key::Maximum, mm(stats.max)),
            (Key::MeanHeight, mm(stats.mean)),
            (Key::Points, (data.xs.len() * data.ys.len()).to_string()),
        ];
        card(ui, |ui| {
            let count = if ui.available_width() >= 650.0 {
                5
            } else if ui.available_width() >= 390.0 {
                3
            } else {
                2
            };
            for row in items.chunks(count) {
                ui.columns(count, |columns| {
                    for (index, ((key, value), column)) in row.iter().zip(columns).enumerate() {
                        let palette = Palette::of(column);
                        let color = match key {
                            Key::PeakToValley => palette.accent,
                            Key::Minimum => palette.low_height,
                            Key::Maximum => palette.high_height,
                            _ => palette.text,
                        };
                        let bounds = Frame::new()
                            .inner_margin(Margin {
                                left: if index == 0 { 0 } else { 10 },
                                ..Margin::ZERO
                            })
                            .show(column, |ui| metric(ui, key.text(language), value, color))
                            .response
                            .rect;
                        if index != 0 {
                            column.painter().line_segment(
                                [
                                    bounds.left_top() + Vec2::new(0.0, 3.0),
                                    bounds.left_bottom() - Vec2::new(0.0, 3.0),
                                ],
                                Stroke::new(1.0_f32, palette.border),
                            );
                        }
                    }
                });
            }
        });
        ui.add_space(SPACE_S);
    }

    fn show_geometry(language: Language, ui: &mut egui::Ui, report: &Value) {
        let geometry = &report["geometry"];
        let number = |field: &str| geometry[field].as_f64().unwrap_or(0.0);
        let shape_name = match geometry["shape_class"].as_str().unwrap_or("shape") {
            "flat" => Key::FlatShape.text(language),
            "dome" => Key::DomeShape.text(language),
            "bowl" => Key::BowlShape.text(language),
            "saddle" => Key::SaddleShape.text(language),
            _ => Key::ComplexShape.text(language),
        };
        card(ui, |ui| {
            ui.label(
                RichText::new(Key::BedGeometry.text(language))
                    .size(18.0)
                    .strong()
                    .color(Palette::of(ui).text),
            );
            ui.label(
                RichText::new(language.format(
                    Key::GeometrySummary,
                    &[
                        Argument::Text(format!("{:+.4}", number("tilt_x_mm"))),
                        Argument::Text(format!("{:+.4}", number("tilt_y_mm"))),
                        Argument::Text(shape_name.to_string()),
                        Argument::Text(format!("{:.4}", number("shape_peak_to_valley_mm"))),
                        Argument::Text(format!("{:.4}", number("shape_rms_mm"))),
                    ],
                ))
                .color(Palette::of(ui).text),
            );
            ui.label(RichText::new(Key::ShapeModeHint.text(language)).color(Palette::of(ui).muted));
        });
        let anomalies = geometry["anomalies"].as_array();
        if let Some(anomalies) = anomalies.filter(|items| !items.is_empty()) {
            ui.add_space(8.0);
            Frame::new()
                .fill(Color32::from_rgb(55, 43, 22))
                .stroke(Stroke::new(1.0_f32, Palette::of(ui).warning))
                .corner_radius(10.0)
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(Key::SuspectPoints.text(language))
                            .strong()
                            .color(Palette::of(ui).warning),
                    );
                    for anomaly in anomalies {
                        ui.label(
                            RichText::new(language.format(
                                Key::SuspectPoint,
                                &[
                                    Argument::Text(
                                        anomaly["x"].as_i64().unwrap_or_default().to_string(),
                                    ),
                                    Argument::Text(
                                        anomaly["y"].as_i64().unwrap_or_default().to_string(),
                                    ),
                                    Argument::Text(format!(
                                        "{:+.3}",
                                        anomaly["deviation_mm"].as_f64().unwrap_or_default()
                                    )),
                                ],
                            ))
                            .color(Palette::of(ui).text),
                        );
                    }
                    ui.label(
                        RichText::new(Key::SuspectPointsWarning.text(language))
                            .color(Palette::of(ui).warning),
                    );
                });
        }
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.label(
                RichText::new(Key::ScrewAdjustments.text(language))
                    .size(18.0)
                    .strong()
                    .color(Palette::of(ui).text),
            );
            ui.label(
                RichText::new(Key::ScrewAdjustmentsHint.text(language))
                    .color(Palette::of(ui).warning),
            );
            egui::Grid::new("screw_recommendations")
                .striped(true)
                .show(ui, |ui| {
                    for title in [
                        Key::Screw.text(language),
                        Key::Correction.text(language),
                        Key::Turns.text(language),
                        Key::Action.text(language),
                    ] {
                        ui.label(RichText::new(title).strong().color(Palette::of(ui).muted));
                    }
                    ui.end_row();
                    for screw in geometry["screws"].as_array().into_iter().flatten() {
                        let correction = screw["correction_mm"].as_f64().unwrap_or_default();
                        let turns = screw["turns"].as_f64().unwrap_or_default();
                        let reference = screw["reference"].as_bool().unwrap_or(false);
                        ui.label(format!(
                            "{} · {}",
                            screw["id"].as_str().unwrap_or(""),
                            cc2_bed_mesh::geometry::screw_name_key(
                                screw["id"].as_str().unwrap_or_default()
                            )
                            .map_or_else(
                                || screw["name"].as_str().unwrap_or("—"),
                                |key| key.text(language)
                            )
                        ));
                        ui.label(if reference {
                            Key::ReferenceScrew.text(language).into()
                        } else {
                            language.format(
                                Key::CorrectionMm,
                                &[Argument::Text(format!("{:+.3}", correction))],
                            )
                        });
                        ui.label(if reference {
                            "—".into()
                        } else {
                            format!("{turns:+.2} ({:+.0}°)", turns * 360.0)
                        });
                        ui.label(if reference || correction.abs() < 0.005 {
                            Key::NoAdjustment.text(language)
                        } else if correction > 0.0 {
                            Key::RaiseCorner.text(language)
                        } else {
                            Key::LowerCorner.text(language)
                        });
                        ui.end_row();
                    }
                });
            if geometry["screw_recommendations_reliable"].as_bool() == Some(false) {
                ui.label(
                    RichText::new(Key::ScrewAnomalyHint.text(language))
                        .color(Palette::of(ui).error),
                );
            }
        });
    }

    fn dump_name(path: &Path, language: Language) -> Option<String> {
        let directory = path.parent()?;
        let display_name = std::fs::read_to_string(directory.join("operation.json"))
            .ok()
            .and_then(|content| serde_json::from_str::<Value>(&content).ok())
            .and_then(|operation| cc2_bed_mesh::capture::dump_display_name(&operation, language));
        display_name.or_else(|| {
            directory
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
    }

    fn refresh_log(&mut self) {
        self.log_text = core::recent_logs(&self.root, 300).join("\n");
    }

    fn show_logs(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(secondary_button(Key::Refresh.text(language)))
                .clicked()
            {
                self.refresh_log();
                self.set_status(Key::LogsRefreshed.into(), false);
            }
            if ui
                .add(secondary_button(Key::OpenLogFolder.text(language)))
                .clicked()
            {
                self.open_path(self.root.join("logs"));
            }
        });
        ui.small(Key::LogsHint.text(language));
        ui.add_space(SPACE_S);
        card(ui, |ui| {
            ScrollArea::vertical()
                .id_salt("activity_log")
                .show(ui, |ui| {
                    if self.log_text.is_empty() {
                        ui.label(Key::NoLogEntries.text(language));
                    } else {
                        ui.label(RichText::new(&self.log_text).monospace().size(FONT_CAPTION));
                    }
                });
        });
    }

    fn show_help(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        ui.set_max_width(ui.available_width().min(900.0));
        for (title, body) in [
            (Key::NewMeasurement, Key::CaptureHelp),
            (Key::ViewMap, Key::ViewMapHelp),
        ] {
            ui.heading(title.text(language));
            ui.label(body.text(language));
            ui.add_space(SPACE_L);
            ui.separator();
            ui.add_space(SPACE_S);
        }
        ui.heading(Key::DataAndDiagnostics.text(language));
        ui.label(language.format(
            Key::StorageHelp,
            &[Argument::Text(self.dumps.len().to_string())],
        ));
        if ui
            .add(secondary_button(Key::OpenFolder.text(language)))
            .on_hover_text(self.root.display().to_string())
            .clicked()
        {
            self.open_path(self.root.clone());
        }
    }

    fn show_confirmations(&mut self, ctx: &egui::Context) {
        let language = self.language;
        if self.confirm_cancel_capture {
            egui::Window::new(Key::ConfirmCancelRecording.text(language))
                .id(egui::Id::new("cancel_recording"))
                .collapsible(false)
                .max_width((ctx.content_rect().width() - 24.0).clamp(280.0, 520.0))
                .resizable(false)
                .default_width(440.0)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.add_space(SPACE_S);
                    ui.label(Key::IncompleteDumpHint.text(language));
                    ui.label(
                        RichText::new(Key::CancelLevelingWarning.text(language))
                            .color(Palette::of(ui).warning),
                    );
                    ui.add_space(SPACE_L);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add(danger_button(ui, Key::CancelRecording.text(language)))
                            .clicked()
                        {
                            self.confirm_cancel_capture = false;
                            self.cancel_capture();
                        }
                        if ui
                            .add(secondary_button(Key::ContinueRecording.text(language)))
                            .clicked()
                        {
                            self.confirm_cancel_capture = false;
                        }
                    });
                });
        }
        if self.confirm_auto_leveling {
            egui::Window::new(Key::ConfirmStartLeveling.text(language))
                .id(egui::Id::new("start_leveling"))
                .collapsible(false)
                .max_width((ctx.content_rect().width() - 24.0).clamp(280.0, 520.0))
                .resizable(false)
                .default_width(480.0)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.add_space(SPACE_S);
                    ui.label(language.format(
                        Key::ConfirmGrid,
                        &[
                            Argument::Text(self.grid_size.to_string()),
                            Argument::Text(self.grid_size.to_string()),
                        ],
                    ));
                    if self.bed_temperature == 0 {
                        ui.label(language.format(
                            Key::ConfirmSoakWithoutHeat,
                            &[Argument::Text(self.soak_minutes.to_string())],
                        ));
                    } else {
                        ui.label(language.format(
                            Key::ConfirmHeatAndSoak,
                            &[
                                Argument::Text(self.bed_temperature.to_string()),
                                Argument::Text(self.soak_minutes.to_string()),
                            ],
                        ));
                    }
                    ui.label(Key::ConfirmMotion.text(language));
                    if self.grid_size == 11 {
                        ui.label(Key::ConfirmDefaultMesh.text(language));
                    } else {
                        ui.label(Key::ConfirmDiagnosticGrid.text(language));
                    }
                    ui.add_space(SPACE_L);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add(primary_button(ui, Key::ConfirmStart.text(language)))
                            .clicked()
                        {
                            self.confirm_auto_leveling = false;
                            self.start_auto_leveling();
                        }
                        if ui
                            .add(secondary_button(Key::Cancel.text(language)))
                            .clicked()
                        {
                            self.confirm_auto_leveling = false;
                        }
                    });
                });
        }
        if self.confirm_delete_profile {
            egui::Window::new(Key::ConfirmDeleteProfile.text(language))
                .id(egui::Id::new("delete_profile"))
                .collapsible(false)
                .max_width((ctx.content_rect().width() - 24.0).clamp(280.0, 520.0))
                .resizable(false)
                .default_width(440.0)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.add_space(SPACE_S);
                    ui.label(Key::DeleteProfileHint.text(language));
                    ui.add_space(SPACE_L);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add(danger_button(ui, Key::Delete.text(language)))
                            .clicked()
                        {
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
                                        self.set_status(Key::ProfileDeleted.into(), false);
                                    }
                                    Err(error) => self.set_status(
                                        Message::new(
                                            Key::ProfileDeleteReloadFailed,
                                            vec![Argument::Error(error)],
                                        ),
                                        true,
                                    ),
                                },
                                Err(error) => self.set_status(
                                    Message::new(
                                        Key::ProfileDeleteFailed,
                                        vec![Argument::Error(error)],
                                    ),
                                    true,
                                ),
                            }
                        }
                        if ui
                            .add(secondary_button(Key::Cancel.text(language)))
                            .clicked()
                        {
                            self.confirm_delete_profile = false;
                        }
                    });
                });
        }
    }
}

#[cfg(test)]
mod responsive_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn workspaces_render_at_requested_logical_sizes_in_both_languages_and_themes() -> Result<()> {
        let root =
            std::env::temp_dir().join(format!("cc2-layout-{}", cc2_bed_mesh::capture::stamp()));
        std::fs::create_dir(&root)?;
        let ctx = egui::Context::default();
        let mut app = Cc2App::new(root.clone(), Language::Ru, ctx.clone());
        let points: Vec<_> = (0..4)
            .flat_map(|x| {
                (0..4)
                    .map(move |y| json!({"x": x * 80 + 6, "y": y * 80 + 6, "z": x as f64 / 100.0}))
            })
            .collect();
        let report = json!({"points": points});
        let data = MeshData::from_map_report(&report)
            .ok_or_else(|| anyhow!("invalid layout test grid"))?;
        app.result = Some(ResultView {
            directory: root.clone(),
            report,
            kind: ResultKind::Map {
                data: data.clone(),
                shape: data,
            },
            reused: false,
            captions: Vec::new(),
        });

        for theme in [Theme::Dark, Theme::Light] {
            for language in [Language::Ru, Language::En] {
                app.language = language;
                app.theme = theme;
                configure_style(&ctx, theme);
                for (width, height) in [
                    (1280.0, 720.0),
                    (1366.0, 768.0),
                    (1920.0, 1080.0),
                    (2560.0, 1440.0),
                ] {
                    for dpi in [1.0, 1.25, 1.5, 2.0] {
                        for page in [
                            Page::Capture,
                            Page::Dumps,
                            Page::Compare,
                            Page::Result,
                            Page::Logs,
                            Page::Help,
                        ] {
                            app.page = page;
                            let input = egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    Vec2::new(width / dpi, height / dpi),
                                )),
                                ..Default::default()
                            };
                            let output = ctx.run(input, |ctx| app.draw_workspace(ctx));
                            assert!(
                                !output.shapes.is_empty(),
                                "{page:?} {width}×{height} at {dpi}"
                            );
                            assert_eq!(app.page, page);
                        }
                    }
                }
            }
        }
        drop(app);
        std::fs::remove_dir(root)?;
        Ok(())
    }
}
