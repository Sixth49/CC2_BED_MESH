use crate::i18n::{Argument, Key, Language, LocalizedContext, Message};
use anyhow::{Result, bail};
use chrono::{DateTime, Local};
use rumqttc::{Client, ConnectReturnCode, Event, MqttOptions, Packet, QoS};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const DEFAULT_4X4_SECONDS: u64 = 310;
const DEFAULT_11X11_SECONDS: u64 = 840;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptureMode {
    Automatic {
        grid: u8,
        soak_minutes: u8,
        bed_temperature: u16,
    },
    Manual {
        grid: u8,
    },
}

impl CaptureMode {
    fn display_name<Tz: chrono::TimeZone>(
        self,
        created_at: &DateTime<Tz>,
        language: Language,
    ) -> String
    where
        Tz::Offset: std::fmt::Display,
    {
        let timestamp = created_at.format("%d.%m.%Y %H-%M");
        match self {
            Self::Automatic {
                grid,
                soak_minutes,
                bed_temperature,
            } => language.format(
                Key::AutomaticDumpName,
                &[
                    Argument::Text(timestamp.to_string()),
                    Argument::Text(bed_temperature.to_string()),
                    Argument::Text(soak_minutes.to_string()),
                    Argument::Text(grid.to_string()),
                ],
            ),
            Self::Manual { grid } => language.format(
                Key::ManualDumpName,
                &[
                    Argument::Text(timestamp.to_string()),
                    Argument::Text(grid.to_string()),
                ],
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimingEstimate {
    pub average_seconds: u64,
    pub samples: u64,
}

impl TimingEstimate {
    pub fn remaining_seconds(self, elapsed_seconds: u64, additional_seconds: u64) -> u64 {
        self.average_seconds
            .saturating_add(additional_seconds)
            .saturating_sub(elapsed_seconds)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
struct TimingAggregate {
    total_seconds: u64,
    samples: u64,
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct TimingHistory {
    #[serde(default)]
    grids: BTreeMap<u8, TimingAggregate>,
}

pub fn default_timing(grid: u8) -> TimingEstimate {
    TimingEstimate {
        average_seconds: if grid == 4 {
            DEFAULT_4X4_SECONDS
        } else {
            DEFAULT_11X11_SECONDS
        },
        samples: 0,
    }
}

fn timings_path(root: &Path) -> PathBuf {
    root.join("measurement_timings.json")
}

pub fn load_timing(root: &Path, grid: u8) -> Result<TimingEstimate> {
    let path = timings_path(root);
    if !path.exists() {
        return Ok(default_timing(grid));
    }
    let history: TimingHistory = serde_json::from_str(&std::fs::read_to_string(&path)?)
        .with_localized_context(|| {
            Message::new(
                Key::ReadFileFailed,
                vec![Argument::Text(path.display().to_string())],
            )
        })?;
    let Some(aggregate) = history.grids.get(&grid).copied() else {
        return Ok(default_timing(grid));
    };
    if aggregate.samples == 0 {
        return Ok(default_timing(grid));
    }
    Ok(TimingEstimate {
        average_seconds: aggregate.total_seconds / aggregate.samples,
        samples: aggregate.samples,
    })
}

pub fn record_completed_timing(root: &Path, grid: u8, seconds: u64) -> Result<TimingEstimate> {
    if seconds == 0 {
        bail!(Message::from(Key::PositiveDurationRequired));
    }
    let path = timings_path(root);
    let mut history = if path.exists() {
        serde_json::from_str::<TimingHistory>(&std::fs::read_to_string(&path)?)
            .with_localized_context(|| {
                Message::new(
                    Key::ReadFileFailed,
                    vec![Argument::Text(path.display().to_string())],
                )
            })?
    } else {
        TimingHistory::default()
    };
    let aggregate = history.grids.entry(grid).or_default();
    aggregate.total_seconds = aggregate
        .total_seconds
        .checked_add(seconds)
        .localized_context(Message::from(Key::TimingDurationOverflow))?;
    aggregate.samples = aggregate
        .samples
        .checked_add(1)
        .localized_context(Message::from(Key::TimingCountOverflow))?;
    let estimate = TimingEstimate {
        average_seconds: aggregate.total_seconds / aggregate.samples,
        samples: aggregate.samples,
    };
    std::fs::create_dir_all(root)?;
    let temporary = root.join("measurement_timings.json.tmp");
    std::fs::write(&temporary, serde_json::to_string_pretty(&history)?)?;
    std::fs::rename(temporary, path)?;
    Ok(estimate)
}

#[derive(Default, Debug)]
pub struct CaptureStats {
    pub messages: u64,
    pub started: Option<Instant>,
    pub last_message: Option<Instant>,
    pub last_motion: Option<Instant>,
    pub machine_status: Option<i64>,
    pub sub_status: Option<i64>,
    pub disconnected: bool,
    pub error: Option<String>,
}

impl CaptureStats {
    pub fn elapsed(&self) -> u64 {
        self.started.map(|t| t.elapsed().as_secs()).unwrap_or(0)
    }
    pub fn silence(&self) -> Option<u64> {
        self.last_message.map(|t| t.elapsed().as_secs())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CompletionState {
    pub expected_points: usize,
    pub actual_points: usize,
    pub correct_grid: bool,
    pub machine_status: Option<i64>,
    pub disconnected: bool,
    pub has_error: bool,
    pub seconds_since_motion: Option<u64>,
    pub stable_seconds: u64,
}

pub fn completion_ready(state: CompletionState) -> bool {
    state.correct_grid
        && state.actual_points == state.expected_points
        && state.machine_status == Some(1)
        && !state.disconnected
        && !state.has_error
        && state
            .seconds_since_motion
            .is_some_and(|seconds| seconds >= 3)
        && state.stable_seconds >= 3
}

pub struct Capture {
    client: Arc<Mutex<Client>>,
    worker: Option<JoinHandle<()>>,
    pub stats: Arc<Mutex<CaptureStats>>,
    pub directory: PathBuf,
    pub dump_path: PathBuf,
}

pub fn stamp() -> String {
    Local::now().format("%Y%m%d_%H%M%S_%6f").to_string()
}

pub fn write_status(directory: &Path, status: &str, extra: Value) -> Result<()> {
    let path = directory.join("operation.json");
    let mut document = if path.exists() {
        serde_json::from_str::<Value>(&std::fs::read_to_string(&path)?)?
    } else {
        json!({})
    };
    document["status"] = json!(status);
    document["updated_at"] = json!(Local::now().to_rfc3339());
    if let Some(values) = extra.as_object() {
        for (key, value) in values {
            document[key] = value.clone();
        }
    }
    let temporary = directory.join("operation.tmp");
    std::fs::write(&temporary, serde_json::to_string_pretty(&document)?)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

pub fn recover_unfinished(dumps: &Path) -> Result<usize> {
    let mut recovered = 0;
    if !dumps.exists() {
        return Ok(0);
    }
    for entry in std::fs::read_dir(dumps)? {
        let directory = entry?.path();
        let status = directory.join("operation.json");
        if !status.exists() {
            continue;
        }
        let Ok(document) = std::fs::read_to_string(&status) else {
            continue;
        };
        let Ok(document) = serde_json::from_str::<Value>(&document) else {
            continue;
        };
        if document["status"] == "recording" {
            write_status(
                &directory,
                "incomplete",
                json!({"recovered_after_restart":true,"message":Key::RecoveredDump.text(Language::Ru)}),
            )?;
            recovered += 1;
        }
    }
    Ok(recovered)
}

pub fn check_connection(host: &str, password: &str) -> Result<()> {
    if host.trim().is_empty() {
        bail!(Message::from(Key::PrinterHostRequired));
    }
    if password.is_empty() {
        bail!(Message::from(Key::PrinterPasswordRequired));
    }
    let options = mqtt_options(format!("0cli{:06x}", rand_id()), host, password);
    let (client, mut connection) = Client::new(options, 32);
    let (sender, receiver) = std::sync::mpsc::channel();
    thread::spawn(move || {
        for event in connection.iter() {
            if sender.send(event).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if Instant::now() > deadline {
            let _ = client.disconnect();
            bail!(Message::from(Key::CheckPrinterNetwork));
        }
        match receiver.recv_timeout(Duration::from_millis(200)) {
            Ok(Ok(Event::Incoming(Packet::ConnAck(ack)))) => match ack.code {
                ConnectReturnCode::Success => {
                    client.disconnect()?;
                    return Ok(());
                }
                ConnectReturnCode::BadUserNamePassword | ConnectReturnCode::NotAuthorized => {
                    let _ = client.disconnect();
                    bail!(Message::from(Key::PrinterAuthRejected));
                }
                code => {
                    let _ = client.disconnect();
                    bail!(Message::new(
                        Key::CaptureConnectionRejected,
                        vec![Argument::Text(format!("{:?}", code))]
                    ));
                }
            },
            Ok(Err(error)) => bail!(Message::new(
                Key::CaptureConnectFailed,
                vec![Argument::Error(error.into())]
            )),
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(error) => bail!(Message::new(
                Key::CaptureConnectionError,
                vec![Argument::Error(error.into())]
            )),
        }
    }
}

const MQTT_MAX_PACKET_SIZE: usize = 1024 * 1024;

pub(crate) fn mqtt_options(client_id: String, host: &str, password: &str) -> MqttOptions {
    let mut options = MqttOptions::new(client_id, host.trim(), 1883);
    options.set_credentials("elegoo", password);
    options.set_keep_alive(Duration::from_secs(60));
    // The printer occasionally sends telemetry larger than rumqttc's 10 KiB default.
    options.set_max_packet_size(MQTT_MAX_PACKET_SIZE, MQTT_MAX_PACKET_SIZE);
    options
}

fn rand_id() -> u32 {
    (Local::now().timestamp_nanos_opt().unwrap_or_default() as u32) & 0x00ff_ffff
}

impl Capture {
    pub fn start(dumps: &Path, host: &str, password: &str, mode: CaptureMode) -> Result<Self> {
        if host.trim().is_empty() || password.is_empty() {
            bail!(Message::from(Key::PrinterCredentialsRequired));
        }
        std::fs::create_dir_all(dumps)?;
        let directory = dumps.join(format!("dump_{}", stamp()));
        std::fs::create_dir(&directory)?;
        let dump_path = directory.join("config_dump.jsonl");
        let created_at = Local::now();
        write_status(
            &directory,
            "recording",
            json!({
                "created_at": created_at.to_rfc3339(),
                "printer_host": host,
                "dump_file": "config_dump.jsonl",
                "display_name": mode.display_name(&created_at, Language::Ru),
                "measurement": mode,
            }),
        )?;
        let options = mqtt_options(format!("0cli{:06x}", rand_id()), host, password);
        let (client, mut connection) = Client::new(options, 256);
        let client = Arc::new(Mutex::new(client));
        client
            .lock()
            .expect("capture mutex poisoned")
            .subscribe("#", QoS::AtMostOnce)
            .localized_context(Message::from(Key::MqttSubscribeFailed))?;
        let stats = Arc::new(Mutex::new(CaptureStats {
            started: Some(Instant::now()),
            ..Default::default()
        }));
        let thread_stats = Arc::clone(&stats);
        let thread_path = dump_path.clone();
        let worker = thread::spawn(move || {
            let result = (|| -> Result<()> {
                let file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&thread_path)?;
                let mut writer = BufWriter::new(file);
                let mut pending = 0u32;
                let mut last_flush = Instant::now();
                for notification in connection.iter() {
                    match notification {
                        Ok(Event::Incoming(Packet::Publish(publish))) => {
                            let ts = Local::now().to_rfc3339();
                            let raw = String::from_utf8_lossy(&publish.payload).into_owned();
                            let record = match serde_json::from_str::<Value>(&raw) {
                                Ok(payload) => {
                                    json!({"ts":ts,"topic":publish.topic,"payload":payload})
                                }
                                Err(_) => json!({"ts":ts,"topic":publish.topic,"raw":raw}),
                            };
                            serde_json::to_writer(&mut writer, &record)?;
                            writer.write_all(b"\n")?;
                            pending += 1;
                            let mut stats = thread_stats.lock().expect("capture mutex poisoned");
                            let now = Instant::now();
                            stats.messages += 1;
                            stats.last_message = Some(now);
                            stats.disconnected = false;
                            if let Some(result) = record
                                .get("payload")
                                .and_then(|payload| payload.get("result"))
                                .and_then(Value::as_object)
                            {
                                if let Some(machine) =
                                    result.get("machine_status").and_then(Value::as_object)
                                {
                                    if let Some(status) =
                                        machine.get("status").and_then(Value::as_i64)
                                    {
                                        stats.machine_status = Some(status);
                                    }
                                    if let Some(status) =
                                        machine.get("sub_status").and_then(Value::as_i64)
                                    {
                                        stats.sub_status = Some(status);
                                    }
                                }
                                if result.contains_key("gcode_move") {
                                    stats.last_motion = Some(now);
                                }
                            }
                            drop(stats);
                            if pending >= 100 || last_flush.elapsed() >= Duration::from_secs(1) {
                                writer.flush()?;
                                pending = 0;
                                last_flush = Instant::now();
                            }
                        }
                        Ok(Event::Incoming(Packet::Disconnect)) => {
                            thread_stats
                                .lock()
                                .expect("capture mutex poisoned")
                                .disconnected = true;
                        }
                        Ok(_) => {}
                        Err(error) => {
                            thread_stats.lock().expect("capture mutex poisoned").error =
                                Some(error.to_string());
                            return Err(error.into());
                        }
                    }
                }
                writer.flush()?;
                Ok(())
            })();
            if let Err(error) = result {
                thread_stats.lock().expect("capture mutex poisoned").error =
                    Some(error.to_string());
            }
        });
        Ok(Self {
            client,
            worker: Some(worker),
            stats,
            directory,
            dump_path,
        })
    }

    fn finish(&mut self) -> Result<()> {
        self.client
            .lock()
            .expect("capture mutex poisoned")
            .disconnect()
            .ok();
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!(Message::from(Key::MqttWorkerFailed)))?;
        }
        Ok(())
    }

    pub fn stop(mut self) -> Result<(PathBuf, u64)> {
        let duration_seconds = self.stats.lock().expect("capture mutex poisoned").elapsed();
        self.finish()?;
        match crate::mesh::validate_dump(&self.dump_path) {
            Ok(validation) => {
                write_status(
                    &self.directory,
                    "completed",
                    json!({"validation":validation,"duration_seconds":duration_seconds}),
                )?;
                Ok((self.directory.clone(), duration_seconds))
            }
            Err(error) => {
                write_status(
                    &self.directory,
                    "incomplete",
                    json!({"message":error.to_string(),"duration_seconds":duration_seconds}),
                )?;
                Err(error)
            }
        }
    }

    pub fn cancel(mut self) -> Result<PathBuf> {
        self.finish()?;
        write_status(
            &self.directory,
            "incomplete",
            json!({"message":Key::DumpStoppedByUser.text(Language::Ru)}),
        )?;
        Ok(self.directory.clone())
    }
}

#[derive(Clone, Debug)]
pub struct DumpRecord {
    pub path: PathBuf,
    pub name: String,
    pub status: String,
    pub created_at: String,
    english_name: Option<String>,
}

/// Recognize names created by older releases using the existing measurement metadata.
fn generated_dump_name(operation: &Value) -> Option<(CaptureMode, DateTime<chrono::FixedOffset>)> {
    let mode = CaptureMode::deserialize(&operation["measurement"]).ok()?;
    let timestamp = DateTime::parse_from_rfc3339(operation["created_at"].as_str()?).ok()?;
    let name = operation["display_name"].as_str()?;
    (name == mode.display_name(&timestamp, Language::Ru)).then_some((mode, timestamp))
}

pub fn dump_display_name(operation: &Value, language: Language) -> Option<String> {
    match generated_dump_name(operation) {
        Some((mode, timestamp)) => Some(mode.display_name(&timestamp, language)),
        None => operation["display_name"].as_str().map(str::to_owned),
    }
}

impl DumpRecord {
    pub fn display_name(&self, language: Language) -> &str {
        match language {
            Language::En => self.english_name.as_deref().unwrap_or(&self.name),
            Language::Ru => &self.name,
        }
    }
}

pub fn list_dumps(dumps: &Path) -> Result<Vec<DumpRecord>> {
    let mut records = Vec::new();
    if !dumps.exists() {
        return Ok(records);
    }
    for entry in std::fs::read_dir(dumps)? {
        let directory = entry?.path();
        let dump = directory.join("config_dump.jsonl");
        if !dump.is_file() {
            continue;
        }
        let directory_name = directory
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let status = directory.join("operation.json");
        let operation = std::fs::read_to_string(status)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .unwrap_or_else(|| json!({}));
        records.push(DumpRecord {
            path: dump,
            english_name: generated_dump_name(&operation)
                .map(|(mode, timestamp)| mode.display_name(&timestamp, Language::En)),
            name: operation["display_name"]
                .as_str()
                .unwrap_or(&directory_name)
                .into(),
            status: operation["status"].as_str().unwrap_or("unknown").into(),
            created_at: operation["created_at"]
                .as_str()
                .unwrap_or(&directory_name)
                .into(),
        });
    }
    records.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(records)
}

pub fn rename_dump(dump: &Path, name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        bail!(Message::from(Key::DumpNameRequired));
    }
    if name.chars().count() > 80 {
        bail!(Message::from(Key::DumpNameTooLong));
    }
    let directory = dump
        .parent()
        .localized_context(Message::from(Key::MissingDumpFolder))?;
    let status_path = directory.join("operation.json");
    let mut operation = if status_path.exists() {
        let content = std::fs::read_to_string(&status_path).with_localized_context(|| {
            Message::new(
                Key::ReadFileFailed,
                vec![Argument::Text(status_path.display().to_string())],
            )
        })?;
        let document = serde_json::from_str::<Value>(&content).with_localized_context(|| {
            Message::new(
                Key::CorruptFile,
                vec![Argument::Text(status_path.display().to_string())],
            )
        })?;
        if !document.is_object() {
            bail!(Message::new(
                Key::InvalidDumpMetadata,
                vec![Argument::Text(status_path.display().to_string())]
            ));
        }
        document
    } else {
        json!({})
    };
    operation["display_name"] = json!(name);
    let temporary = directory.join("operation.tmp");
    std::fs::write(&temporary, serde_json::to_string_pretty(&operation)?)?;
    std::fs::rename(temporary, status_path)?;
    Ok(name.into())
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap for concise failure reporting"
)]
mod tests {
    use super::*;

    fn ready() -> CompletionState {
        CompletionState {
            expected_points: 16,
            actual_points: 16,
            correct_grid: true,
            machine_status: Some(1),
            disconnected: false,
            has_error: false,
            seconds_since_motion: Some(4),
            stable_seconds: 4,
        }
    }

    #[test]
    fn capture_names_contain_only_known_measurement_parameters() {
        use chrono::TimeZone;

        let created_at = Local.with_ymd_and_hms(2026, 12, 9, 18, 45, 0).unwrap();
        let automatic = CaptureMode::Automatic {
            grid: 11,
            soak_minutes: 5,
            bed_temperature: 60,
        };
        assert_eq!(
            automatic.display_name(&created_at, Language::Ru),
            "09.12.2026 18-45 · 60 °C · выдержка 5 мин · сетка 11 × 11"
        );
        assert_eq!(
            CaptureMode::Manual { grid: 11 }.display_name(&created_at, Language::Ru),
            "09.12.2026 18-45 · ручной замер · сетка 11 × 11"
        );
        assert_eq!(
            CaptureMode::Automatic {
                grid: 4,
                soak_minutes: 0,
                bed_temperature: 0,
            }
            .display_name(&created_at, Language::Ru),
            "09.12.2026 18-45 · 0 °C · выдержка 0 мин · сетка 4 × 4"
        );
    }

    #[test]
    fn mqtt_accepts_printer_telemetry_larger_than_default_limit() {
        let options = mqtt_options("client".into(), " 192.168.1.102 ", "password");
        assert_eq!(options.max_packet_size(), MQTT_MAX_PACKET_SIZE);
        assert!(options.max_packet_size() > 13_794);
    }

    #[test]
    fn completion_requires_complete_stable_idle_mesh() {
        assert!(completion_ready(ready()));
        for invalid in [
            CompletionState {
                machine_status: Some(5),
                ..ready()
            },
            CompletionState {
                actual_points: 15,
                ..ready()
            },
            CompletionState {
                correct_grid: false,
                ..ready()
            },
            CompletionState {
                disconnected: true,
                ..ready()
            },
            CompletionState {
                has_error: true,
                ..ready()
            },
            CompletionState {
                seconds_since_motion: Some(2),
                ..ready()
            },
            CompletionState {
                seconds_since_motion: None,
                ..ready()
            },
            CompletionState {
                stable_seconds: 2,
                ..ready()
            },
        ] {
            assert!(!completion_ready(invalid));
        }
    }

    #[test]
    fn dumps_are_newest_first_and_renamed_without_moving_files() {
        let root = Path::new("../build/rust-dump-list-test");
        if root.exists() {
            std::fs::remove_dir_all(root).unwrap();
        }
        for (directory, created_at) in [
            ("dump_20261206_120000_000000", "2026-12-06T12:00:00+07:00"),
            ("dump_20261207_120000_000000", "2026-12-07T12:00:00+07:00"),
        ] {
            let path = root.join(directory);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("config_dump.jsonl"), "{}\n").unwrap();
            std::fs::write(
                path.join("operation.json"),
                serde_json::to_string(&json!({"created_at":created_at,"status":"completed"}))
                    .unwrap(),
            )
            .unwrap();
        }
        let records = list_dumps(root).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].created_at, "2026-12-07T12:00:00+07:00");
        let original_path = records[0].path.clone();
        rename_dump(&original_path, "Контрольный замер").unwrap();
        let renamed = list_dumps(root).unwrap();
        assert_eq!(renamed[0].name, "Контрольный замер");
        assert_eq!(renamed[0].path, original_path);
        assert!(original_path.is_file());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn corrupt_dump_metadata_is_not_replaced_during_rename() {
        let root = Path::new("../build/rust-dump-corrupt-test");
        if root.exists() {
            std::fs::remove_dir_all(root).unwrap();
        }
        std::fs::create_dir_all(root).unwrap();
        let dump = root.join("config_dump.jsonl");
        let metadata = root.join("operation.json");
        std::fs::write(&dump, "{}\n").unwrap();
        std::fs::write(&metadata, "{not-json").unwrap();

        assert!(rename_dump(&dump, "Новое имя").is_err());
        assert_eq!(std::fs::read_to_string(metadata).unwrap(), "{not-json");
    }

    #[test]
    fn countdown_starts_at_fourteen_minutes_and_never_underflows() {
        let estimate = default_timing(11);
        assert_eq!(estimate.average_seconds, 14 * 60);
        assert_eq!(estimate.remaining_seconds(0, 0), 14 * 60);
        assert_eq!(estimate.remaining_seconds(60, 0), 13 * 60);
        assert_eq!(estimate.remaining_seconds(14 * 60, 0), 0);
        assert_eq!(estimate.remaining_seconds(20 * 60, 0), 0);
        assert_eq!(estimate.remaining_seconds(0, 5 * 60), 19 * 60);
        assert_eq!(estimate.remaining_seconds(60, 5 * 60), 18 * 60);
        assert_eq!(estimate.remaining_seconds(20 * 60, 5 * 60), 0);
        assert_eq!(default_timing(4).average_seconds, 310);
    }

    #[test]
    fn completed_measurements_update_persistent_average_per_grid() {
        let root = Path::new("../build/rust-timing-test");
        if root.exists() {
            std::fs::remove_dir_all(root).unwrap();
        }
        assert_eq!(load_timing(root, 11).unwrap(), default_timing(11));
        let first = record_completed_timing(root, 11, 840).unwrap();
        assert_eq!(first.average_seconds, 840);
        assert_eq!(first.samples, 1);
        let second = record_completed_timing(root, 11, 900).unwrap();
        assert_eq!(second.average_seconds, 870);
        assert_eq!(second.samples, 2);
        assert_eq!(load_timing(root, 11).unwrap(), second);
        assert_eq!(load_timing(root, 4).unwrap(), default_timing(4));
        assert!(record_completed_timing(root, 4, 0).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
