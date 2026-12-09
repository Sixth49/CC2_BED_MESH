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
        format!(
            "Min: {min:.4} mm   Max: {max:.4} mm   Peak-to-valley: {:.4} mm",
            max - min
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
        "X, mm",
        (550, 1005),
        ("sans-serif", 22).into_font(),
    ))?;
    root.present()?;
    Ok(())
}

pub fn save_single_viewer(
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
    std::fs::write(path, html)?;
    Ok(())
}

pub fn save_comparison_viewer(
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
    std::fs::write(path, html)?;
    Ok(())
}

pub fn save_map_outputs(directory: &Path, analysis: &crate::mesh::Analysis) -> Result<()> {
    std::fs::create_dir_all(directory)?;
    let (xs, ys) = axes(&analysis.points);
    let grid = grid(&analysis.points, &xs, &ys);
    let relative = relative(&grid);
    save_csv(&directory.join("mesh_grid.csv"), &xs, &ys, &grid)?;
    save_heatmap(
        &directory.join("mesh_heatmap.png"),
        &xs,
        &ys,
        &grid,
        "Elegoo CC2 - Absolute Z coordinates",
    )?;
    save_heatmap(
        &directory.join("mesh_heatmap_relative.png"),
        &xs,
        &ys,
        &relative,
        "Elegoo CC2 - Deviation from mean",
    )?;
    save_single_viewer(&directory.join("mesh_viewer.html"), &xs, &ys, &grid)?;
    save_single_viewer(&directory.join("mesh_3d_interactive.html"), &xs, &ys, &grid)?;
    save_single_viewer(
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
        &directory.join("mesh_heatmap_shape.png"),
        &xs,
        &ys,
        &shape,
        "Elegoo CC2 - Shape after tilt removal",
    )?;
    let mut screws = String::from("id,name,x_mm,y_mm,correction_mm,turns,degrees,action\n");
    for screw in analysis.report["geometry"]["screws"]
        .as_array()
        .into_iter()
        .flatten()
    {
        screws.push_str(&format!(
            "{},{},{},{},{:.6},{:.6},{:.2},\"{}\"\n",
            screw["id"].as_str().unwrap_or_default(),
            screw["name"].as_str().unwrap_or_default(),
            screw["x"].as_f64().unwrap_or_default(),
            screw["y"].as_f64().unwrap_or_default(),
            screw["correction_mm"].as_f64().unwrap_or_default(),
            screw["turns"].as_f64().unwrap_or_default(),
            screw["degrees"].as_f64().unwrap_or_default(),
            screw["action"].as_str().unwrap_or_default()
        ));
    }
    std::fs::write(directory.join("screw_recommendations.csv"), screws)?;
    std::fs::write(
        directory.join("mesh_report.json"),
        serde_json::to_string_pretty(&analysis.report)?,
    )?;
    Ok(())
}
