use crate::i18n::{Argument, Key, Language};
use anyhow::Result;
use plotters::prelude::*;
use std::collections::BTreeMap;
use std::path::Path;

pub type Points = BTreeMap<(i32, i32), f64>;

pub fn axes(points: &Points) -> (Vec<i32>, Vec<i32>) {
    let xs = points
        .keys()
        .map(|k| k.0)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let ys = points
        .keys()
        .map(|k| k.1)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    (xs, ys)
}

pub fn grid(points: &Points, xs: &[i32], ys: &[i32]) -> Vec<Vec<f64>> {
    ys.iter()
        .map(|y| {
            xs.iter()
                .map(|x| points.get(&(*x, *y)).copied().unwrap_or(f64::NAN))
                .collect()
        })
        .collect()
}

fn relative(grid: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let mean = grid.iter().flatten().sum::<f64>() / grid.iter().flatten().count() as f64;
    grid.iter()
        .map(|row| row.iter().map(|z| z - mean).collect())
        .collect()
}

pub fn delta(first: &Points, second: &Points) -> Points {
    first
        .iter()
        .map(|(key, z)| (*key, second[key] - z))
        .collect()
}

pub fn save_csv(path: &Path, xs: &[i32], ys: &[i32], grid: &[Vec<f64>]) -> Result<()> {
    let mut text = format!(
        "y\\x,{}\n",
        xs.iter().map(i32::to_string).collect::<Vec<_>>().join(",")
    );
    for (row, y) in ys.iter().enumerate() {
        text.push_str(&format!(
            "{},{}\n",
            y,
            grid[row]
                .iter()
                .map(|z| format!("{z:.6}"))
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    std::fs::write(path, text)?;
    Ok(())
}

fn color(value: f64, min: f64, max: f64) -> RGBColor {
    let t = if max > min {
        ((value - min) / (max - min)).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let (r, g, b) = if t < 0.5 {
        let u = t * 2.0;
        (
            59.0 + (255.0 - 59.0) * u,
            76.0 + (255.0 - 76.0) * u,
            192.0 + (255.0 - 192.0) * u,
        )
    } else {
        let u = (t - 0.5) * 2.0;
        (
            255.0 - (255.0 - 180.0) * u,
            255.0 - (255.0 - 4.0) * u,
            255.0 - (255.0 - 38.0) * u,
        )
    };
    RGBColor(r as u8, g as u8, b as u8)
}

pub fn save_heatmap(
    language: Language,
    path: &Path,
    xs: &[i32],
    ys: &[i32],
    grid: &[Vec<f64>],
    title: &str,
) -> Result<()> {
    let values = grid
        .iter()
        .flatten()
        .copied()
        .filter(|z| z.is_finite())
        .collect::<Vec<_>>();
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let root = BitMapBackend::new(path, (1200, 1080)).into_drawing_area();
    root.fill(&WHITE)?;
    root.draw(&Text::new(title, (50, 35), ("sans-serif", 28).into_font()))?;
    root.draw(&Text::new(
        language.format(
            Key::PngStatistics,
            &[
                Argument::Text(format!("{min:.4}")),
                Argument::Text(format!("{max:.4}")),
                Argument::Text(format!("{:.4}", max - min)),
            ],
        ),
        (50, 68),
        ("sans-serif", 20).into_font(),
    ))?;
    let (cw, ch) = (88, 76);
    for (row, y) in ys.iter().enumerate() {
        for (col, x) in xs.iter().enumerate() {
            let z = grid[row][col];
            let left = 100 + col * cw;
            let top = 100 + (ys.len() - 1 - row) * ch;
            root.draw(&Rectangle::new(
                [
                    (left as i32, top as i32),
                    ((left + cw) as i32, (top + ch) as i32),
                ],
                color(z, min, max).filled(),
            ))?;
            root.draw(&Rectangle::new(
                [
                    (left as i32, top as i32),
                    ((left + cw) as i32, (top + ch) as i32),
                ],
                RGBColor(100, 100, 100).stroke_width(1),
            ))?;
            root.draw(&Text::new(
                format!("{z:.3}"),
                ((left + cw / 2) as i32, (top + ch / 2 - 8) as i32),
                ("sans-serif", 16).into_font().color(&BLACK),
            ))?;
            root.draw(&Text::new(
                x.to_string(),
                ((left + cw / 2 - 8) as i32, 965),
                ("sans-serif", 17).into_font(),
            ))?;
        }
        root.draw(&Text::new(
            y.to_string(),
            (58, (100 + (ys.len() - 1 - row) * ch + ch / 2 - 8) as i32),
            ("sans-serif", 17).into_font(),
        ))?;
    }
    root.draw(&Text::new(
        Key::AxisX.text(language),
        (550, 1005),
        ("sans-serif", 22).into_font(),
    ))?;
    root.present()?;
    Ok(())
}

const REPORT_MARKER: &str = r#"<meta name="cc2-localized-report" content="1">"#;

pub(crate) fn report_matches_language(path: &Path, language: Language) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut prefix = [0; 128];
    let Ok(length) = file.read(&mut prefix) else {
        return false;
    };
    let prefix = String::from_utf8_lossy(&prefix[..length]);
    prefix.contains(REPORT_MARKER) && prefix.contains(&format!(r#"lang="{}""#, language.code()))
}

fn localize_report(template: &str, language: Language) -> Result<String> {
    let locale_script = match language {
        Language::Ru => r#"<script src="https://cdn.plot.ly/plotly-locale-ru-latest.js"></script>"#,
        Language::En => "",
    };
    let template = template
        .replace("__LANG__", language.code())
        .replace("__REPORT_MARKER__", REPORT_MARKER)
        .replace("__PLOTLY_LOCALE__", locale_script);
    let mut html = String::with_capacity(template.len());
    let mut rest = template.as_str();
    while let Some((before, token)) = rest.split_once("__") {
        html.push_str(before);
        let Some((token, after)) = token.split_once("__") else {
            anyhow::bail!("Unterminated report template token");
        };
        let (is_script, name) = token.strip_prefix("JS_").map_or_else(
            || (false, token.strip_prefix("TR_")),
            |name| (true, Some(name)),
        );
        let key = name
            .and_then(Key::from_name)
            .ok_or_else(|| anyhow::anyhow!("Unknown report template token: {token}"))?;
        let text = key.text(language);
        if is_script {
            html.push_str(
                &serde_json::to_string(text)?
                    .replace('<', r"\u003c")
                    .replace('>', r"\u003e")
                    .replace('&', r"\u0026"),
            );
        } else {
            html.push_str(
                &text
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
                    .replace('"', "&quot;")
                    .replace('\'', "&#39;"),
            );
        }
        rest = after;
    }
    html.push_str(rest);
    Ok(html)
}

pub fn save_single_viewer(
    language: Language,
    path: &Path,
    xs: &[i32],
    ys: &[i32],
    absolute: &[Vec<f64>],
) -> Result<()> {
    let relative = relative(absolute);
    let mean = absolute.iter().flatten().sum::<f64>() / absolute.iter().flatten().count() as f64;
    let html = include_str!("../assets/viewer_template.html")
        .replace("__XS__", &serde_json::to_string(xs)?)
        .replace("__YS__", &serde_json::to_string(ys)?)
        .replace("__ABSOLUTE__", &serde_json::to_string(absolute)?)
        .replace("__RELATIVE__", &serde_json::to_string(&relative)?)
        .replace("__MEAN__", &format!("{mean:.6}"));
    std::fs::write(path, localize_report(&html, language)?)?;
    Ok(())
}

pub fn save_comparison_viewer(
    language: Language,
    path: &Path,
    xs: &[i32],
    ys: &[i32],
    first: &[Vec<f64>],
    second: &[Vec<f64>],
    delta: &[Vec<f64>],
) -> Result<()> {
    let html = include_str!("../assets/comparison_template.html")
        .replace("__XS__", &serde_json::to_string(xs)?)
        .replace("__YS__", &serde_json::to_string(ys)?)
        .replace("__FIRST__", &serde_json::to_string(first)?)
        .replace("__SECOND__", &serde_json::to_string(second)?)
        .replace("__DELTA__", &serde_json::to_string(delta)?);
    std::fs::write(path, localize_report(&html, language)?)?;
    Ok(())
}

pub fn save_map_outputs(
    language: Language,
    directory: &Path,
    analysis: &crate::mesh::Analysis,
) -> Result<()> {
    std::fs::create_dir_all(directory)?;
    let (xs, ys) = axes(&analysis.points);
    let grid = grid(&analysis.points, &xs, &ys);
    let relative = relative(&grid);
    save_csv(&directory.join("mesh_grid.csv"), &xs, &ys, &grid)?;
    save_heatmap(
        language,
        &directory.join("mesh_heatmap.png"),
        &xs,
        &ys,
        &grid,
        Key::PngAbsolute.text(language),
    )?;
    save_heatmap(
        language,
        &directory.join("mesh_heatmap_relative.png"),
        &xs,
        &ys,
        &relative,
        Key::PngRelative.text(language),
    )?;
    save_single_viewer(
        language,
        &directory.join("mesh_viewer.html"),
        &xs,
        &ys,
        &grid,
    )?;
    save_single_viewer(
        language,
        &directory.join("mesh_3d_interactive.html"),
        &xs,
        &ys,
        &grid,
    )?;
    save_single_viewer(
        language,
        &directory.join("mesh_3d_relative.html"),
        &xs,
        &ys,
        &relative,
    )?;
    let shape_points = analysis.report["points"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|point| {
            Some((
                (point["x"].as_i64()? as i32, point["y"].as_i64()? as i32),
                point["shape_z_mm"].as_f64()?,
            ))
        })
        .collect::<Points>();
    let shape = self::grid(&shape_points, &xs, &ys);
    save_csv(&directory.join("mesh_shape.csv"), &xs, &ys, &shape)?;
    save_heatmap(
        language,
        &directory.join("mesh_heatmap_shape.png"),
        &xs,
        &ys,
        &shape,
        Key::PngShape.text(language),
    )?;
    let mut screws = String::from("id,name,x_mm,y_mm,correction_mm,turns,degrees,action\n");
    for screw in analysis.report["geometry"]["screws"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let id = screw["id"].as_str().unwrap_or_default();
        let name = crate::geometry::screw_name_key(id).map_or_else(
            || screw["name"].as_str().unwrap_or_default(),
            |key| key.text(language),
        );
        let action = screw["correction_mm"].as_f64().map_or_else(
            || screw["action"].as_str().unwrap_or_default(),
            |correction| crate::geometry::screw_action_key(correction).text(language),
        );
        screws.push_str(&format!(
            "{},{},{},{},{:.6},{:.6},{:.2},\"{}\"\n",
            id,
            name,
            screw["x"].as_f64().unwrap_or_default(),
            screw["y"].as_f64().unwrap_or_default(),
            screw["correction_mm"].as_f64().unwrap_or_default(),
            screw["turns"].as_f64().unwrap_or_default(),
            screw["degrees"].as_f64().unwrap_or_default(),
            action.replace('"', "\"\"")
        ));
    }
    std::fs::write(directory.join("screw_recommendations.csv"), screws)?;
    std::fs::write(
        directory.join("mesh_report.json"),
        serde_json::to_string_pretty(&analysis.report)?,
    )?;
    Ok(())
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap for concise failure reporting"
)]
mod tests {
    use super::*;

    #[test]
    fn reports_resolve_every_translation_in_both_languages() {
        let root = std::env::temp_dir().join(format!("cc2-exports-{}", crate::capture::stamp()));
        std::fs::create_dir(&root).unwrap();
        let coordinates = [6, 250];
        let first = vec![vec![0.1, 0.2], vec![0.3, 0.4]];
        let second = vec![vec![0.2, 0.3], vec![0.4, 0.5]];
        let delta = vec![vec![0.1, 0.1], vec![0.1, 0.1]];
        for (language, other) in [(Language::Ru, Language::En), (Language::En, Language::Ru)] {
            let map = root.join(format!("map_{}.html", language.code()));
            let comparison = root.join(format!("comparison_{}.html", language.code()));
            save_single_viewer(language, &map, &coordinates, &coordinates, &first).unwrap();
            save_comparison_viewer(
                language,
                &comparison,
                &coordinates,
                &coordinates,
                &first,
                &second,
                &delta,
            )
            .unwrap();
            for (file, title) in [
                (map, Key::ReportMapTitle),
                (comparison, Key::ReportComparisonTitle),
            ] {
                let html = std::fs::read_to_string(&file).unwrap();
                assert!(html.contains(title.text(language)));
                assert!(!html.contains(title.text(other)));
                assert!(!html.contains("__TR_") && !html.contains("__JS_"));
                assert!(html.contains("[[0.1,0.2],[0.3,0.4]]"));
                assert!(report_matches_language(&file, language));
                assert!(!report_matches_language(&file, other));
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
