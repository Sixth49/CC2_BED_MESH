use crate::i18n::{Argument, Key, LocalizedContext, Message};
use anyhow::{Result, bail};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

pub const MESH_SCHEMA_VERSION: u64 = 4;
const CONTACT_THRESHOLD_MM: f64 = 3.0;
const SERVICE_SPEED_MM_MIN: i64 = 1200;
const SERVICE_MIN_JUMP_MM: f64 = 1.5;
const SERVICE_MAX_JUMP_MM: f64 = 2.5;
const SERVICE_RETURN_TOLERANCE_MM: f64 = 0.1;
pub const STOCK_GRID_AXIS: [i32; 11] = [6, 30, 54, 78, 102, 126, 150, 174, 198, 222, 246];

#[derive(Clone, Debug)]
pub struct Event {
    pub line: usize,
    pub ts: Value,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub sub_status: Option<i64>,
    pub speed: Option<i64>,
}

#[derive(Debug)]
pub struct Visit<'a> {
    pub gx: i32,
    pub gy: i32,
    pub events: Vec<&'a Event>,
}

#[derive(Debug)]
pub struct Analysis {
    pub sub_status: Option<i64>,
    pub points: BTreeMap<(i32, i32), f64>,
    pub report: Value,
}

fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64)
}

#[derive(Clone, Copy)]
enum ReadMode {
    Live,
    Strict,
}

fn read_events(path: &Path, mode: ReadMode) -> Result<(Vec<Event>, usize)> {
    let file = File::open(path).with_localized_context(|| {
        Message::new(
            Key::OpenDumpFailed,
            vec![Argument::Text(path.display().to_string())],
        )
    })?;
    let mut events = Vec::new();
    let mut lines = 0;
    let mut state = [None::<f64>; 3];
    let mut current_sub = None;
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let object = match serde_json::from_str::<Value>(&line) {
            Ok(object) => object,
            Err(_) if matches!(mode, ReadMode::Live) => {
                // A live capture can end in a partially written JSONL record.
                continue;
            }
            Err(error) => {
                return Err(error).with_localized_context(|| {
                    Message::new(
                        Key::DumpJsonLineFailed,
                        vec![Argument::Text((index + 1).to_string())],
                    )
                });
            }
        };
        if matches!(mode, ReadMode::Strict)
            && (!object.is_object() || object.get("topic").is_none())
        {
            bail!(Message::new(
                Key::InvalidDumpLine,
                vec![Argument::Text((index + 1).to_string())]
            ));
        }
        lines += 1;
        if !object
            .get("topic")
            .and_then(Value::as_str)
            .unwrap_or("")
            .ends_with("api_status")
        {
            continue;
        }
        let Some(payload) = object.get("payload").and_then(Value::as_object) else {
            continue;
        };
        let Some(result) = payload.get("result").and_then(Value::as_object) else {
            continue;
        };
        if let Some(status) = result.get("machine_status").and_then(Value::as_object)
            && let Some(sub) = status.get("sub_status").and_then(Value::as_i64)
        {
            current_sub = Some(sub);
        }
        let Some(motion) = result.get("gcode_move").and_then(Value::as_object) else {
            continue;
        };
        for (i, key) in ["x", "y", "z"].iter().enumerate() {
            if let Some(value) = number(motion.get(*key)) {
                state[i] = Some(value);
            }
        }
        let (Some(x), Some(y), Some(z)) = (state[0], state[1], state[2]) else {
            continue;
        };
        events.push(Event {
            line: index + 1,
            ts: object.get("ts").cloned().unwrap_or(Value::Null),
            x,
            y,
            z,
            sub_status: current_sub,
            speed: motion.get("speed").and_then(Value::as_i64),
        });
    }
    Ok((events, lines))
}

pub fn load_events(path: &Path) -> Result<Vec<Event>> {
    read_events(path, ReadMode::Live).map(|(events, _)| events)
}

pub fn group_visits(events: &[Event]) -> BTreeMap<Option<i64>, Vec<Visit<'_>>> {
    let mut by_sub = BTreeMap::<Option<i64>, Vec<Visit<'_>>>::new();
    let mut last = None::<((i32, i32), Option<i64>)>;
    for event in events {
        let key = (event.x.round() as i32, event.y.round() as i32);
        let identity = (key, event.sub_status);
        let visits = by_sub.entry(event.sub_status).or_default();
        if last != Some(identity) {
            visits.push(Visit {
                gx: key.0,
                gy: key.1,
                events: Vec::new(),
            });
            last = Some(identity);
        }
        visits
            .last_mut()
            .expect("visit inserted before appending its event")
            .events
            .push(event);
    }
    by_sub
}

fn event_record(event: &Event, reason: Option<&str>) -> Value {
    let mut record =
        json!({"line": event.line, "ts": event.ts, "z": event.z, "speed": event.speed});
    if let Some(reason) = reason {
        record["reason"] = json!(reason);
    }
    record
}

fn analyze_visit<'a>(visit: &Visit<'a>) -> (Vec<&'a Event>, Vec<Value>) {
    let mut contacts = Vec::new();
    let mut excluded = Vec::new();
    let mut service_active = false;
    let mut reference_z = None::<f64>;
    for (index, event) in visit.events.iter().enumerate() {
        let previous = index.checked_sub(1).map(|i| &visit.events[i]);
        let delta = previous.map(|p| event.z - p.z);
        // The printer can publish one intermediate parking-height sample after
        // the final contact. A sharp rise at the end of a visit is a withdrawal,
        // not another touch, even when it remains below the contact threshold.
        if index + 1 == visit.events.len() && !contacts.is_empty() && delta.is_some_and(|d| d > 0.5)
        {
            excluded.push(event_record(event, Some("trailing_withdrawal")));
            continue;
        }
        let service_start = delta.is_some_and(|d| {
            d > 0.5
                && (event.speed == Some(SERVICE_SPEED_MM_MIN)
                    || (SERVICE_MIN_JUMP_MM..=SERVICE_MAX_JUMP_MM).contains(&d))
        });
        if service_start {
            let mut new_reference = contacts.last().map(|event: &&Event| event.z).or_else(|| {
                previous
                    .filter(|p| p.z.abs() < CONTACT_THRESHOLD_MM)
                    .map(|p| p.z)
            });
            // A speed-marked service move is always significant. The jump-only
            // fallback needs an earlier contact: pre-probe Z-hop can also be 2 mm.
            if event.speed == Some(SERVICE_SPEED_MM_MIN) || new_reference.is_some() {
                if contacts.len() >= 2 {
                    let previous_contact = contacts[contacts.len() - 2];
                    let last_contact = contacts[contacts.len() - 1];
                    if last_contact.z - previous_contact.z > 0.5 {
                        let withdrawal = contacts
                            .pop()
                            .expect("two contacts remain before removing pre-service withdrawal");
                        excluded.push(event_record(withdrawal, Some("pre_service_withdrawal")));
                        new_reference = contacts.last().map(|event: &&Event| event.z);
                    }
                }
                service_active = true;
                reference_z = new_reference;
                excluded.push(event_record(event, Some("service_start")));
                continue;
            }
        }
        if service_active {
            if event.z.abs() >= CONTACT_THRESHOLD_MM {
                excluded.push(event_record(event, Some("service_high_z")));
            } else if reference_z
                .is_some_and(|reference| (event.z - reference).abs() <= SERVICE_RETURN_TOLERANCE_MM)
            {
                service_active = false;
                contacts.push(event);
            } else {
                excluded.push(event_record(event, Some("service_waiting_for_return")));
            }
            continue;
        }
        if event.z.abs() < CONTACT_THRESHOLD_MM {
            contacts.push(event);
        }
    }
    (contacts, excluded)
}

fn extract_grid(visits: &[Visit]) -> BTreeMap<(i32, i32), f64> {
    let mut samples = BTreeMap::<(i32, i32), Vec<f64>>::new();
    for visit in visits {
        let (contacts, _) = analyze_visit(visit);
        if let Some(last) = contacts.last() {
            samples
                .entry((visit.gx, visit.gy))
                .or_default()
                .push(last.z);
        }
    }
    samples
        .into_iter()
        .map(|(key, values)| (key, values.iter().sum::<f64>() / values.len() as f64))
        .collect()
}

fn grid_score(points: &BTreeMap<(i32, i32), f64>) -> f64 {
    if points.len() < 9 {
        return 0.0;
    }
    let xs = points.keys().map(|key| key.0).collect::<BTreeSet<_>>();
    let ys = points.keys().map(|key| key.1).collect::<BTreeSet<_>>();
    points.len() as f64 * points.len() as f64 / (xs.len() * ys.len()) as f64
}

fn best_mesh_phase(
    visits_by_sub: &BTreeMap<Option<i64>, Vec<Visit<'_>>>,
) -> (Option<i64>, BTreeMap<(i32, i32), f64>) {
    let mut best = (None, BTreeMap::new(), -1.0);
    for (sub, visits) in visits_by_sub {
        let points = extract_grid(visits);
        let score = grid_score(&points);
        if score > best.2 {
            best = (*sub, points, score);
        }
    }
    (best.0, best.1)
}

pub fn find_best_mesh_phase(events: &[Event]) -> (Option<i64>, BTreeMap<(i32, i32), f64>) {
    best_mesh_phase(&group_visits(events))
}

fn coordinates(keys: &BTreeSet<(i32, i32)>) -> String {
    let mut values = keys
        .iter()
        .take(12)
        .map(|(x, y)| format!("({x}, {y})"))
        .collect::<Vec<_>>();
    if keys.len() > 12 {
        values.push(format!("… (+{})", keys.len() - 12));
    }
    values.join(", ")
}

pub const QUICK_GRID_AXIS: [i32; 4] = [6, 86, 166, 246];

fn axis_grid(axis: &[i32]) -> BTreeSet<(i32, i32)> {
    axis.iter()
        .flat_map(|x| axis.iter().map(move |y| (*x, *y)))
        .collect()
}

pub fn expected_grid() -> BTreeSet<(i32, i32)> {
    axis_grid(&STOCK_GRID_AXIS)
}

pub fn expected_grid_for_size(grid: u8) -> Option<BTreeSet<(i32, i32)>> {
    match grid {
        11 => Some(axis_grid(&STOCK_GRID_AXIS)),
        4 => Some(axis_grid(&QUICK_GRID_AXIS)),
        _ => None,
    }
}

type Grid = BTreeSet<(i32, i32)>;

fn matching_grid(actual: &Grid) -> Option<(&'static [i32], Grid)> {
    [STOCK_GRID_AXIS.as_slice(), QUICK_GRID_AXIS.as_slice()]
        .into_iter()
        .map(|axis| (axis, axis_grid(axis)))
        .find(|(_, expected)| {
            let expected_x = expected.iter().map(|key| key.0).collect::<BTreeSet<_>>();
            let expected_y = expected.iter().map(|key| key.1).collect::<BTreeSet<_>>();
            actual
                .iter()
                .all(|point| expected_x.contains(&point.0) && expected_y.contains(&point.1))
        })
}

pub fn analyze(path: &Path) -> Result<Analysis> {
    let events = load_events(path)?;
    analyze_events(path, &events)
}

fn analyze_events(path: &Path, events: &[Event]) -> Result<Analysis> {
    let visits_by_sub = group_visits(events);
    let (sub_status, points) = best_mesh_phase(&visits_by_sub);
    if points.is_empty() {
        bail!(Message::from(Key::NoBedCalibration));
    }
    let visits = visits_by_sub
        .get(&sub_status)
        .localized_context(Message::from(Key::NoCalibrationPhase))?;
    let actual = points.keys().copied().collect::<BTreeSet<_>>();
    let Some((expected_axis, expected)) = matching_grid(&actual) else {
        bail!(Message::from(Key::UnrecognizedGrid));
    };
    let missing = expected
        .difference(&actual)
        .copied()
        .collect::<BTreeSet<_>>();
    let extra = actual
        .difference(&expected)
        .copied()
        .collect::<BTreeSet<_>>();
    let nonfinite = points
        .iter()
        .filter(|(_, z)| !z.is_finite())
        .map(|(key, _)| *key)
        .collect::<BTreeSet<_>>();
    let mut errors = Vec::new();
    if !missing.is_empty() {
        errors.push(Message::new(
            Key::MissingMeshPoints,
            vec![
                Argument::Text(missing.len().to_string()),
                Argument::Text(coordinates(&missing)),
            ],
        ));
    }
    if !extra.is_empty() {
        errors.push(Message::new(
            Key::UnexpectedMeshPoints,
            vec![
                Argument::Text(extra.len().to_string()),
                Argument::Text(coordinates(&extra)),
            ],
        ));
    }
    if !nonfinite.is_empty() {
        errors.push(Message::new(
            Key::NonfiniteMeshPoints,
            vec![Argument::Text(coordinates(&nonfinite))],
        ));
    }
    if !errors.is_empty() {
        bail!(Message::new(
            Key::InvalidMesh,
            vec![
                Argument::Text(expected_axis.len().to_string()),
                Argument::Text(expected_axis.len().to_string()),
                Argument::List(errors)
            ]
        ));
    }

    let mut records = BTreeMap::<(i32, i32), Map<String, Value>>::new();
    let mut visits_without_contact = BTreeSet::new();
    let mut ignored_non_contact_visits = 0;
    for visit in visits {
        let key = (visit.gx, visit.gy);
        let (contacts, excluded) = analyze_visit(visit);
        if contacts.is_empty() {
            if expected.contains(&key) {
                visits_without_contact.insert(key);
            } else {
                ignored_non_contact_visits += 1;
            }
            continue;
        }
        let record = records.entry(key).or_insert_with(|| {
            Map::from_iter([
                ("x".into(), json!(key.0)),
                ("y".into(), json!(key.1)),
                ("z".into(), Value::Null),
                ("visit_count".into(), json!(0)),
                ("contacts".into(), json!([])),
                ("excluded_service_events".into(), json!([])),
            ])
        });
        record["visit_count"] = json!(record["visit_count"].as_i64().unwrap_or(0) + 1);
        record["contacts"]
            .as_array_mut()
            .expect("contacts initialized as an array")
            .extend(contacts.iter().map(|event| event_record(event, None)));
        record["excluded_service_events"]
            .as_array_mut()
            .expect("excluded events initialized as an array")
            .extend(excluded);
    }
    let geometry = crate::geometry::analyze(&points);
    for (key, record) in &mut records {
        record["z"] = json!(points[key]);
        record.insert(
            "plane_z_mm".into(),
            json!(geometry.plane.at(key.0 as f64, key.1 as f64)),
        );
        record.insert("shape_z_mm".into(), json!(geometry.shape[key]));
    }
    let values = points.values().copied().collect::<Vec<_>>();
    let z_min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let z_max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let visit_count: i64 = records
        .values()
        .map(|r| {
            r["visit_count"]
                .as_i64()
                .expect("visit count initialized as an integer")
        })
        .sum();
    let accepted: usize = records
        .values()
        .map(|r| {
            r["contacts"]
                .as_array()
                .expect("contacts initialized as an array")
                .len()
        })
        .sum();
    let excluded: usize = records
        .values()
        .map(|r| {
            r["excluded_service_events"]
                .as_array()
                .expect("excluded events initialized as an array")
                .len()
        })
        .sum();
    let service_count: usize = records
        .values()
        .map(|r| {
            r["excluded_service_events"]
                .as_array()
                .expect("excluded events initialized as an array")
                .iter()
                .filter(|e| e["reason"] == "service_start")
                .count()
        })
        .sum();
    let service_points = records
        .values()
        .filter(|r| {
            !r["excluded_service_events"]
                .as_array()
                .expect("excluded events initialized as an array")
                .is_empty()
        })
        .count();
    let revisited = records
        .values()
        .filter(|r| {
            r["visit_count"]
                .as_i64()
                .expect("visit count initialized as an integer")
                > 1
        })
        .map(|r| json!({"x": r["x"], "y": r["y"], "visit_count": r["visit_count"]}))
        .collect::<Vec<_>>();
    let pass_start = visits
        .first()
        .and_then(|visit| visit.events.first())
        .map(|event| event.ts.clone())
        .unwrap_or(Value::Null);
    let pass_end = visits
        .last()
        .and_then(|visit| visit.events.last())
        .map(|event| event.ts.clone())
        .unwrap_or(Value::Null);
    let report = json!({
        "schema_version": MESH_SCHEMA_VERSION,
        "source": {
            "dump": path.canonicalize().unwrap_or_else(|_| path.to_path_buf()).to_string_lossy(),
            "position_samples": events.len(), "sub_status": sub_status,
            "pass_start": pass_start,
            "pass_end": pass_end
        },
        "grid": {
            "expected_rows": expected_axis.len(), "expected_columns": expected_axis.len(), "expected_axis": expected_axis,
            "actual_rows": actual.iter().map(|k| k.1).collect::<BTreeSet<_>>().len(),
            "actual_columns": actual.iter().map(|k| k.0).collect::<BTreeSet<_>>().len(),
            "point_count": points.len(), "complete": true, "missing_coordinates": [],
            "unexpected_coordinates": [], "nonfinite_coordinates": [], "revisited_coordinates": revisited,
            "visits_without_contact": visits_without_contact.iter().map(|(x,y)| json!({"x":x,"y":y})).collect::<Vec<_>>(),
            "ignored_non_contact_visits": ignored_non_contact_visits
        },
        "filter": {
            "contact_threshold_mm": CONTACT_THRESHOLD_MM, "service_speed_mm_min": SERVICE_SPEED_MM_MIN,
            "service_min_jump_mm": SERVICE_MIN_JUMP_MM, "service_max_jump_mm": SERVICE_MAX_JUMP_MM,
            "service_return_tolerance_mm": SERVICE_RETURN_TOLERANCE_MM,
            "selection": "last real contact per visit; arithmetic mean across repeated visits"
        },
        "summary": {
            "point_count": points.len(),
            "z_min_mm": z_min, "z_max_mm": z_max, "peak_to_valley_mm": z_max-z_min,
            "visit_count": visit_count, "accepted_contact_count": accepted,
            "excluded_service_event_count": excluded, "service_excursion_count": service_count,
            "points_with_service_excursions": service_points,
            "relative_zero_reference_mm": values.iter().sum::<f64>() / values.len() as f64
        },
        "geometry": geometry,
        "points": records.into_values().collect::<Vec<_>>()
    });
    Ok(Analysis {
        sub_status,
        points,
        report,
    })
}

pub fn validate_dump(path: &Path) -> Result<Value> {
    validate_and_analyze(path).map(|(validation, _)| validation)
}

pub(crate) fn validate_and_analyze(path: &Path) -> Result<(Value, Analysis)> {
    if !path.is_file() || path.metadata()?.len() == 0 {
        bail!(Message::from(Key::MissingOrEmptyDump));
    }
    let (events, lines) = read_events(path, ReadMode::Strict)?;
    if lines == 0 {
        bail!(Message::from(Key::EmptyDump));
    }
    let analysis = analyze_events(path, &events)?;
    let validation = json!({"jsonl_lines": lines, "position_samples": analysis.report["source"]["position_samples"], "mesh_points": analysis.points.len(), "sub_status": analysis.sub_status, "size_bytes": path.metadata()?.len()});
    Ok((validation, analysis))
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap for concise failure reporting"
)]
mod tests {
    use super::*;

    fn reference_captures_available() -> bool {
        ["live_capture_01", "live_capture_02", "live_capture_03"]
            .iter()
            .all(|name| {
                Path::new("../versions/v1")
                    .join(name)
                    .join("cc2_raw_dump.jsonl")
                    .is_file()
            })
    }

    #[test]
    fn reference_captures_have_complete_identical_grid() {
        if !reference_captures_available() {
            return;
        }
        for name in ["live_capture_01", "live_capture_02", "live_capture_03"] {
            let path = Path::new("../versions/v1")
                .join(name)
                .join("cc2_raw_dump.jsonl");
            let analysis = analyze(&path).unwrap();
            assert_eq!(analysis.points.len(), 121);
            assert_eq!(analysis.report["grid"]["complete"], true);
        }
    }

    #[test]
    fn every_height_matches_python_reference() {
        if !reference_captures_available() {
            return;
        }
        let expected: Value =
            serde_json::from_str(include_str!("../tests/reference_grids.json")).unwrap();
        let mut compared = 0;
        for name in ["live_capture_01", "live_capture_02", "live_capture_03"] {
            let path = Path::new("../versions/v1")
                .join(name)
                .join("cc2_raw_dump.jsonl");
            let analysis = analyze(&path).unwrap();
            for point in expected[name].as_array().unwrap() {
                let key = (
                    point["x"].as_i64().unwrap() as i32,
                    point["y"].as_i64().unwrap() as i32,
                );
                let difference = (analysis.points[&key] - point["z"].as_f64().unwrap()).abs();
                assert!(
                    difference <= 1e-12,
                    "{name} {key:?}: difference {difference}"
                );
                compared += 1;
            }
        }
        assert_eq!(compared, 363);
    }

    #[test]
    fn quick_grid_is_recognized_without_relaxing_completeness() {
        let actual = axis_grid(&QUICK_GRID_AXIS);
        let (axis, expected) = matching_grid(&actual).unwrap();
        assert_eq!(axis, QUICK_GRID_AXIS);
        assert_eq!(expected.len(), 16);
        let mut incomplete = actual;
        incomplete.remove(&(6, 6));
        let (_, expected) = matching_grid(&incomplete).unwrap();
        assert_eq!(expected.difference(&incomplete).count(), 1);
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap for concise failure reporting"
)]
mod new_capture_regression_tests {
    use super::*;

    #[test]
    fn low_contacts_and_preprobe_z_hops_keep_full_grid() {
        for name in ["dump_20261206_194503_911614", "dump_20261207_192033_721673"] {
            let path = Path::new("../incoming_dumps")
                .join(name)
                .join("config_dump.jsonl");
            if !path.is_file() {
                continue;
            }
            let analysis = analyze(&path).unwrap();
            assert_eq!(analysis.points.len(), 121, "{name}");
            assert_eq!(analysis.report["grid"]["complete"], true, "{name}");
        }
    }

    #[test]
    fn jump_without_contact_reference_is_not_a_service_excursion() {
        let events = [
            Event {
                line: 1,
                ts: Value::Null,
                x: 198.0,
                y: 198.0,
                z: 5.06,
                sub_status: Some(2901),
                speed: Some(1200),
            },
            Event {
                line: 2,
                ts: Value::Null,
                x: 198.0,
                y: 198.0,
                z: 5.06,
                sub_status: Some(2901),
                speed: Some(3000),
            },
            Event {
                line: 3,
                ts: Value::Null,
                x: 198.0,
                y: 198.0,
                z: 4.667596,
                sub_status: Some(2901),
                speed: None,
            },
            Event {
                line: 4,
                ts: Value::Null,
                x: 198.0,
                y: 198.0,
                z: 6.667596,
                sub_status: Some(2901),
                speed: None,
            },
            Event {
                line: 5,
                ts: Value::Null,
                x: 198.0,
                y: 198.0,
                z: -0.284904,
                sub_status: Some(2901),
                speed: None,
            },
            Event {
                line: 6,
                ts: Value::Null,
                x: 198.0,
                y: 198.0,
                z: -0.252404,
                sub_status: Some(2901),
                speed: None,
            },
        ];
        let visit = Visit {
            gx: 198,
            gy: 198,
            events: events.iter().collect(),
        };
        let (contacts, _) = analyze_visit(&visit);
        assert_eq!(contacts.last().map(|event| event.z), Some(-0.252404));
    }

    #[test]
    fn real_contact_below_previous_threshold_is_accepted() {
        let events = [
            Event {
                line: 1,
                ts: Value::Null,
                x: 246.0,
                y: 6.0,
                z: 3.06,
                sub_status: Some(2901),
                speed: None,
            },
            Event {
                line: 2,
                ts: Value::Null,
                x: 246.0,
                y: 6.0,
                z: -1.679904,
                sub_status: Some(2901),
                speed: None,
            },
            Event {
                line: 3,
                ts: Value::Null,
                x: 246.0,
                y: 6.0,
                z: -1.684904,
                sub_status: Some(2901),
                speed: None,
            },
        ];
        let visit = Visit {
            gx: 246,
            gy: 6,
            events: events.iter().collect(),
        };
        let (contacts, _) = analyze_visit(&visit);
        assert_eq!(contacts.last().map(|event| event.z), Some(-1.684904));
    }

    #[test]
    fn service_return_uses_stable_contact_before_pre_service_withdrawal() {
        let heights = [
            3.06,
            0.02259600000965717,
            0.08759600000964213,
            0.6100960000096258,
            2.132596000009681,
            4.132596000009681,
            14.652596000009968,
            0.04009600001260821,
        ];
        let events = heights
            .into_iter()
            .enumerate()
            .map(|(index, z)| Event {
                line: index + 1,
                ts: Value::Null,
                x: 54.0,
                y: 222.0,
                z,
                sub_status: Some(2901),
                speed: None,
            })
            .collect::<Vec<_>>();
        let visit = Visit {
            gx: 54,
            gy: 222,
            events: events.iter().collect(),
        };

        let (contacts, excluded) = analyze_visit(&visit);
        assert_eq!(
            contacts.last().map(|event| event.z),
            Some(0.04009600001260821)
        );
        assert!(excluded.iter().any(|event| {
            event["reason"] == "pre_service_withdrawal" && event["z"] == 0.6100960000096258
        }));
        assert!(
            !excluded
                .iter()
                .any(|event| event["z"] == 0.04009600001260821)
        );
    }

    #[test]
    fn final_withdrawal_is_not_the_last_bed_contact() {
        let path = Path::new("../comparison_11x11/app_dump.jsonl");
        if !path.is_file() {
            return;
        }
        let analysis = analyze(path).unwrap();
        assert_eq!(analysis.points.len(), 121);
        let corner = analysis.points[&(246, 246)];
        assert!(
            (corner - 0.030096000009364132).abs() < 1e-12,
            "corner: {corner}"
        );
        assert!(
            analysis.report["geometry"]["anomalies"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
}
