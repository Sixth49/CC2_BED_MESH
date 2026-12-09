use anyhow::{Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

pub fn application_root() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn ensure_directories(root: &Path) -> Result<()> {
    for name in ["dumps", "results", "logs"] {
        std::fs::create_dir_all(root.join(name))
            .with_context(|| format!("Не удалось создать папку данных: {}", root.display()))?;
    }
    Ok(())
}

pub fn sha256(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(hex::encode(hash.finalize()))
}

fn complete(directory: &Path, files: &[&str]) -> bool {
    files.iter().all(|name| {
        directory
            .join(name)
            .metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
    })
}

const MAP_FILES: &[&str] = &[
    "mesh_grid.csv",
    "mesh_heatmap.png",
    "mesh_heatmap_relative.png",
    "mesh_shape.csv",
    "mesh_heatmap_shape.png",
    "screw_recommendations.csv",
    "mesh_3d_interactive.html",
    "mesh_3d_relative.html",
    "mesh_viewer.html",
    "mesh_report.json",
];
const COMPARISON_FILES: &[&str] = &[
    "delta_grid.csv",
    "comparison_heatmap.png",
    "comparison_3d.html",
    "comparison.json",
];

pub fn analyze_or_reuse(root: &Path, dump: &Path) -> Result<(PathBuf, Value, bool)> {
    let (_, mut analysis) = crate::mesh::validate_and_analyze(dump)?;
    let hash = sha256(dump)?;
    let results = root.join("results");
    if results.exists() {
        for entry in std::fs::read_dir(&results)? {
            let directory = entry?.path();
            let report_path = directory.join("mesh_report.json");
            if !report_path.is_file() || !complete(&directory, MAP_FILES) {
                continue;
            }
            let Ok(document) = std::fs::read_to_string(&report_path) else {
                continue;
            };
            let Ok(report) = serde_json::from_str::<Value>(&document) else {
                continue;
            };
            if report["source"]["sha256"] == hash
                && report["schema_version"] == crate::mesh::MESH_SCHEMA_VERSION
                && report["summary"]["relative_zero_reference_mm"].is_number()
            {
                return Ok((directory, report, true));
            }
        }
    }
    analysis.report["source"]["sha256"] = serde_json::json!(hash);
    let directory = results.join(format!("map_{}", crate::capture::stamp()));
    crate::output::save_map_outputs(&directory, &analysis)?;
    if !complete(&directory, MAP_FILES) {
        anyhow::bail!("Не удалось создать полный комплект карты.");
    }
    Ok((directory, analysis.report, false))
}

pub fn compare_or_reuse(
    root: &Path,
    first: &Path,
    second: &Path,
) -> Result<(PathBuf, Value, bool)> {
    let first_hash = sha256(first)?;
    let second_hash = sha256(second)?;
    let results = root.join("results");
    if results.exists() {
        for entry in std::fs::read_dir(&results)? {
            let directory = entry?.path();
            let report_path = directory.join("comparison.json");
            if !report_path.is_file() || !complete(&directory, COMPARISON_FILES) {
                continue;
            }
            let Ok(document) = std::fs::read_to_string(&report_path) else {
                continue;
            };
            let Ok(report) = serde_json::from_str::<Value>(&document) else {
                continue;
            };
            if report["source"]["first_sha256"] == first_hash
                && report["source"]["second_sha256"] == second_hash
            {
                return Ok((directory, report, true));
            }
        }
    }
    let directory = results.join(format!("comparison_{}", crate::capture::stamp()));
    compare_with_hashes(first, second, &directory, &first_hash, &second_hash)?;
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(directory.join("comparison.json"))?)?;
    Ok((directory, report, false))
}

pub fn compare(first: &Path, second: &Path, directory: &Path) -> Result<()> {
    if first == second {
        anyhow::bail!("Выберите два разных дампа.");
    }
    compare_with_hashes(first, second, directory, &sha256(first)?, &sha256(second)?)
}

fn compare_with_hashes(
    first: &Path,
    second: &Path,
    directory: &Path,
    first_hash: &str,
    second_hash: &str,
) -> Result<()> {
    if first == second {
        anyhow::bail!("Выберите два разных дампа.");
    }
    let first_analysis = crate::mesh::analyze(first)?;
    let second_analysis = crate::mesh::analyze(second)?;
    if !first_analysis
        .points
        .keys()
        .eq(second_analysis.points.keys())
    {
        anyhow::bail!("Сетки замеров различаются; сравнение невозможно.");
    }
    let delta = crate::output::delta(&first_analysis.points, &second_analysis.points);
    let (xs, ys) = crate::output::axes(&delta);
    let first_grid = crate::output::grid(&first_analysis.points, &xs, &ys);
    let second_grid = crate::output::grid(&second_analysis.points, &xs, &ys);
    let delta_grid = crate::output::grid(&delta, &xs, &ys);
    std::fs::create_dir_all(directory)?;
    crate::output::save_csv(&directory.join("delta_grid.csv"), &xs, &ys, &delta_grid)?;
    crate::output::save_heatmap(
        &directory.join("comparison_heatmap.png"),
        &xs,
        &ys,
        &delta_grid,
        "CC2 comparison: second minus first",
    )?;
    crate::output::save_comparison_viewer(
        &directory.join("comparison_3d.html"),
        &xs,
        &ys,
        &first_grid,
        &second_grid,
        &delta_grid,
    )?;
    let values = delta.values().copied().collect::<Vec<_>>();
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let rms = (values.iter().map(|z| z * z).sum::<f64>() / values.len() as f64).sqrt();
    let centered =
        (values.iter().map(|z| (z - mean) * (z - mean)).sum::<f64>() / values.len() as f64).sqrt();
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let points = first_analysis.points.iter().map(|((x, y), z)| {
        serde_json::json!({"x":x,"y":y,"first_z_mm":z,"second_z_mm":second_analysis.points[&(*x,*y)],"delta_second_minus_first_mm":second_analysis.points[&(*x,*y)]-z})
    }).collect::<Vec<_>>();
    let report = serde_json::json!({"summary":{"definition":"second minus first","point_count":values.len(),"mean_delta_mm":mean,"rms_delta_mm":rms,"centered_rms_delta_mm":centered,"max_abs_delta_mm":values.iter().map(|z|z.abs()).fold(0.0,f64::max),"z_min_mm":min,"z_max_mm":max,"peak_to_valley_mm":max-min,"relative_zero_reference_mm":0.0},"points":points,"source":{"first_dump":first,"second_dump":second,"first_sha256":first_hash,"second_sha256":second_hash}});
    std::fs::write(
        directory.join("comparison.json"),
        serde_json::to_string_pretty(&report)?,
    )?;
    Ok(())
}

pub fn log(root: &Path, message: &str) {
    let path = root.join("logs/application.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        use std::io::Write;
        let _ = writeln!(
            file,
            "{} | INFO | {}",
            chrono::Local::now().to_rfc3339(),
            message
        );
    }
}

pub fn recent_logs(root: &Path, count: usize) -> Vec<String> {
    std::fs::read_to_string(root.join("logs/application.log"))
        .unwrap_or_default()
        .lines()
        .rev()
        .take(count)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(str::to_owned)
        .collect()
}
