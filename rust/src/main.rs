#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod mesh_view;
mod ui;
mod ui_style;

use anyhow::{Result, bail};
use cc2_bed_mesh::i18n::{Argument, Key, Language, Message};
use cc2_bed_mesh::{core, mesh, output};
use std::path::{Path, PathBuf};

fn run_with_large_stack<F>(operation: Key, work: F) -> Result<()>
where
    F: FnOnce() -> Result<()> + Send + 'static,
{
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(work)?
        .join()
        .map_err(|_| {
            anyhow::anyhow!(Message::new(
                Key::CliThreadFailed,
                vec![Argument::Key(operation)]
            ))
        })?
}

fn map(dump: &Path, directory: &Path, language: Language) -> Result<()> {
    let dump = dump.to_path_buf();
    let directory = directory.to_path_buf();
    run_with_large_stack(Key::CliMapWork, move || {
        let mut analysis = mesh::analyze(&dump)?;
        analysis.report["source"]["sha256"] = serde_json::json!(core::sha256(&dump)?);
        output::save_map_outputs(language, &directory, &analysis)?;
        println!(
            "{}",
            language.format(
                Key::CliMapSaved,
                &[Argument::Text(directory.display().to_string())]
            )
        );
        Ok(())
    })
}

fn compare(first: &Path, second: &Path, directory: &Path, language: Language) -> Result<()> {
    let first = first.to_path_buf();
    let second = second.to_path_buf();
    let directory = directory.to_path_buf();
    run_with_large_stack(Key::CliComparisonWork, move || {
        core::compare(&first, &second, &directory, language)?;
        println!(
            "{}",
            language.format(
                Key::CliComparisonSaved,
                &[Argument::Text(directory.display().to_string())]
            )
        );
        Ok(())
    })
}

fn main() -> std::process::ExitCode {
    let language = Language::load(&core::application_root());
    match run(language) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", language.describe(&error));
            std::process::ExitCode::FAILURE
        }
    }
}

fn run(language: Language) -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("analyze") => {
            let path = PathBuf::from(args.next().unwrap_or_default());
            let analysis = mesh::analyze(&path)?;
            println!("{}", serde_json::to_string_pretty(&analysis.report)?);
        }
        Some("validate") => {
            let path = PathBuf::from(args.next().unwrap_or_default());
            println!(
                "{}",
                serde_json::to_string_pretty(&mesh::validate_dump(&path)?)?
            );
        }
        Some("map") => {
            let dump = PathBuf::from(args.next().unwrap_or_default());
            let directory = PathBuf::from(args.next().unwrap_or_else(|| "results/map_rust".into()));
            map(&dump, &directory, language)?;
        }
        Some("compare") => {
            let first = PathBuf::from(args.next().unwrap_or_default());
            let second = PathBuf::from(args.next().unwrap_or_default());
            let directory = PathBuf::from(
                args.next()
                    .unwrap_or_else(|| "results/comparison_rust".into()),
            );
            compare(&first, &second, &directory, language)?;
        }
        Some("--smoke-test") => {
            let root = core::application_root();
            core::ensure_directories(&root)?;
            println!(
                "{}",
                serde_json::json!({"ok":true,"application":"CC2 Bed Mesh Rust GUI","root":root})
            );
        }
        None => ui::run(language)?,
        _ => bail!(Message::from(Key::CliHelp)),
    }
    Ok(())
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap for concise failure reporting"
)]
mod tests {
    use super::*;

    fn capture(name: &str) -> PathBuf {
        Path::new("../versions/v1")
            .join(name)
            .join("cc2_raw_dump.jsonl")
    }

    fn reference_captures_available() -> bool {
        capture("live_capture_01").is_file() && capture("live_capture_02").is_file()
    }

    #[test]
    fn comparison_contains_second_minus_first_for_every_point() {
        if !reference_captures_available() {
            return;
        }
        let directory = Path::new("../build/rust-test-comparison");
        if directory.exists() {
            std::fs::remove_dir_all(directory).unwrap();
        }
        let first = capture("live_capture_01");
        let second = capture("live_capture_02");
        compare(&first, &second, directory, Language::Ru).unwrap();
        let report: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(directory.join("comparison.json")).unwrap(),
        )
        .unwrap();
        let first_analysis = mesh::analyze(&first).unwrap();
        let second_analysis = mesh::analyze(&second).unwrap();
        let points = report["points"].as_array().unwrap();
        assert_eq!(points.len(), 121);
        assert_eq!(report["summary"]["definition"], "second minus first");
        for point in points {
            let key = (
                point["x"].as_i64().unwrap() as i32,
                point["y"].as_i64().unwrap() as i32,
            );
            let expected = second_analysis.points[&key] - first_analysis.points[&key];
            assert!(
                (point["delta_second_minus_first_mm"].as_f64().unwrap() - expected).abs() <= 1e-12
            );
        }
    }

    #[test]
    fn existing_maps_and_comparisons_are_reused() {
        if !reference_captures_available() {
            return;
        }
        let root = Path::new("../build/rust-test-reuse");
        if root.exists() {
            std::fs::remove_dir_all(root).unwrap();
        }
        core::ensure_directories(root).unwrap();
        let first = capture("live_capture_01");
        let second = capture("live_capture_02");

        let (map_path, _, map_reused) = core::analyze_or_reuse(root, &first, Language::Ru).unwrap();
        assert!(!map_reused);
        let (same_map, _, map_reused) = core::analyze_or_reuse(root, &first, Language::Ru).unwrap();
        assert!(map_reused);
        assert_eq!(map_path, same_map);
        assert_eq!(std::fs::read_dir(root.join("results")).unwrap().count(), 1);

        let (comparison_path, _, comparison_reused) =
            core::compare_or_reuse(root, &first, &second, Language::Ru).unwrap();
        assert!(!comparison_reused);
        let (same_comparison, _, comparison_reused) =
            core::compare_or_reuse(root, &first, &second, Language::Ru).unwrap();
        assert!(comparison_reused);
        assert_eq!(comparison_path, same_comparison);
        assert_eq!(std::fs::read_dir(root.join("results")).unwrap().count(), 2);
    }
}
