use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Vec2};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const GRID_LINE: Color32 = Color32::from_rgb(65, 79, 96);
const TEXT: Color32 = Color32::from_rgb(220, 229, 239);
const MUTED: Color32 = Color32::from_rgb(135, 151, 170);

#[derive(Clone, Debug)]
pub struct MeshData {
    pub xs: Vec<i32>,
    pub ys: Vec<i32>,
    pub z: Vec<Vec<f64>>,
    relative_z: Vec<Vec<f64>>,
}

#[derive(Clone, Copy, Debug)]
pub struct MeshStats {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub peak_to_valley: f64,
}

impl MeshData {
    pub fn from_map_report(report: &Value) -> Option<Self> {
        Self::from_report(report, "z")
    }

    pub fn from_comparison_report(report: &Value, field: &str) -> Option<Self> {
        Self::from_report(report, field)
    }

    fn from_report(report: &Value, field: &str) -> Option<Self> {
        let mut points = BTreeMap::new();
        for point in report["points"].as_array()? {
            let x = i32::try_from(point["x"].as_i64()?).ok()?;
            let y = i32::try_from(point["y"].as_i64()?).ok()?;
            let z = point[field].as_f64()?;
            points.insert((x, y), z);
        }
        if points.is_empty() {
            return None;
        }
        let xs = points
            .keys()
            .map(|key| key.0)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let ys = points
            .keys()
            .map(|key| key.1)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let z = ys
            .iter()
            .map(|y| {
                xs.iter()
                    .map(|x| points.get(&(*x, *y)).copied())
                    .collect::<Option<Vec<_>>>()
            })
            .collect::<Option<Vec<_>>>()?;
        let mean = Self::stats_for_values(&z).mean;
        let relative_z = z
            .iter()
            .map(|row| row.iter().map(|z| z - mean).collect())
            .collect();
        Some(Self {
            xs,
            ys,
            z,
            relative_z,
        })
    }

    pub fn values(&self, relative: bool) -> &[Vec<f64>] {
        if relative { &self.relative_z } else { &self.z }
    }

    pub fn stats(&self, relative: bool) -> MeshStats {
        Self::stats_for_values(self.values(relative))
    }

    fn stats_for_values(values: &[Vec<f64>]) -> MeshStats {
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        let mut sum = 0.0;
        let mut count = 0;
        for &value in values.iter().flatten() {
            min = min.min(value);
            max = max.max(value);
            sum += value;
            count += 1;
        }
        MeshStats {
            min,
            max,
            mean: sum / count as f64,
            peak_to_valley: max - min,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Camera {
    yaw: f32,
    pitch: f32,
    zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 0.72,
            pitch: 0.88,
            zoom: 1.0,
        }
    }
}

impl Camera {
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

pub fn show_pair(ui: &mut egui::Ui, data: &MeshData, camera: &mut Camera, relative: bool) {
    let wide = ui.available_width() >= 820.0;
    if wide {
        ui.columns(2, |columns| {
            show_3d(&mut columns[0], data, camera, relative, None);
            show_heatmap(&mut columns[1], data, relative);
        });
    } else {
        show_3d(ui, data, camera, relative, None);
        show_heatmap(ui, data, relative);
    }
}

fn plot_size(ui: &egui::Ui) -> Vec2 {
    Vec2::new(
        ui.available_width(),
        ui.available_height().clamp(340.0, 520.0),
    )
}

pub fn show_3d(
    ui: &mut egui::Ui,
    data: &MeshData,
    camera: &mut Camera,
    relative: bool,
    opacity: Option<f32>,
) {
    let values = data.values(relative);
    let opacity = opacity.unwrap_or(1.0);
    let size = plot_size(ui);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 12.0, Color32::from_rgb(12, 18, 27));
    painter.rect_stroke(
        rect,
        12.0,
        Stroke::new(1.0_f32, Color32::from_rgb(35, 49, 66)),
        egui::StrokeKind::Inside,
    );

    if response.dragged() {
        let delta = response.drag_delta();
        camera.yaw += delta.x * 0.008;
        camera.pitch = (camera.pitch + delta.y * 0.006).clamp(0.18, 1.45);
    }
    if response.hovered() {
        let scroll = ui.ctx().input(|input| input.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 {
            camera.zoom = (camera.zoom * (1.0 + scroll * 0.0015)).clamp(0.45, 2.8);
        }
    }

    draw_surface(
        &painter,
        rect,
        data,
        values,
        camera,
        opacity,
        response.hover_pos(),
    );
    painter.text(
        rect.left_bottom() + Vec2::new(14.0, -24.0),
        egui::Align2::LEFT_BOTTOM,
        "Перетаскивайте для вращения · колесо — масштаб",
        FontId::proportional(12.0),
        MUTED,
    );
}

#[derive(Clone)]
struct ProjectedTriangle {
    points: [Pos2; 3],
    depth: f32,
    color: Color32,
}

fn draw_surface(
    painter: &egui::Painter,
    rect: Rect,
    data: &MeshData,
    values: &[Vec<f64>],
    camera: &Camera,
    opacity: f32,
    hover: Option<Pos2>,
) {
    let stats = MeshData::stats_for_values(values);
    let min = stats.min;
    let max = stats.max;
    let range = (max - min).max(1e-9);
    let mid = (max + min) * 0.5;
    let xmin = *data.xs.first().expect("MeshData contains X coordinates") as f32;
    let xmax = *data.xs.last().expect("MeshData contains X coordinates") as f32;
    let ymin = *data.ys.first().expect("MeshData contains Y coordinates") as f32;
    let ymax = *data.ys.last().expect("MeshData contains Y coordinates") as f32;
    let xspan = (xmax - xmin).max(1.0);
    let yspan = (ymax - ymin).max(1.0);
    let scale = rect.width().min(rect.height()) * 0.62 * camera.zoom;
    let center = rect.center() + Vec2::new(0.0, 4.0);

    let project = |x: f32, y: f32, z: f64| {
        let nx = (x - xmin) / xspan - 0.5;
        let ny = (y - ymin) / yspan - 0.5;
        let nz = -((z - mid) / range * 0.38) as f32;
        let rx = nx * camera.yaw.cos() - ny * camera.yaw.sin();
        let ry = nx * camera.yaw.sin() + ny * camera.yaw.cos();
        let py = ry * camera.pitch.cos() - nz * camera.pitch.sin();
        let depth = ry * camera.pitch.sin() + nz * camera.pitch.cos();
        (center + Vec2::new(rx * scale, -py * scale), depth)
    };

    let cell_count = data.ys.len().saturating_sub(1) * data.xs.len().saturating_sub(1);
    let mut triangles = Vec::with_capacity(cell_count * 2);
    for row in 0..data.ys.len().saturating_sub(1) {
        for col in 0..data.xs.len().saturating_sub(1) {
            let corners = [
                (col, row),
                (col + 1, row),
                (col + 1, row + 1),
                (col, row + 1),
            ];
            let projected =
                corners.map(|(x, y)| project(data.xs[x] as f32, data.ys[y] as f32, values[y][x]));
            let average_z = corners.iter().map(|(x, y)| values[*y][*x]).sum::<f64>() / 4.0;
            let t = ((average_z - min) / range) as f32;
            let mut color = height_color(t);
            if opacity < 1.0 {
                color = Color32::from_rgba_unmultiplied(
                    color.r(),
                    color.g(),
                    color.b(),
                    (255.0 * opacity) as u8,
                );
            }
            for indices in [[0, 1, 2], [0, 2, 3]] {
                let triangle = indices.map(|index| projected[index]);
                triangles.push(ProjectedTriangle {
                    points: triangle.map(|point| point.0),
                    depth: triangle.iter().map(|point| point.1).sum::<f32>() / 3.0,
                    color,
                });
            }
        }
    }
    triangles.sort_by(|a, b| a.depth.total_cmp(&b.depth));
    let mut mesh = egui::Mesh::default();
    mesh.vertices.reserve(triangles.len() * 3);
    mesh.indices.reserve(triangles.len() * 3);
    for triangle in triangles {
        let base = mesh.vertices.len() as u32;
        for point in triangle.points {
            mesh.colored_vertex(point, triangle.color);
        }
        mesh.add_triangle(base, base + 1, base + 2);
    }
    painter.add(Shape::mesh(mesh));

    let mut nearest: Option<(f32, Pos2, i32, i32, f64)> = None;
    for (row, y) in data.ys.iter().enumerate() {
        for (col, x) in data.xs.iter().enumerate() {
            let (position, _) = project(*x as f32, *y as f32, values[row][col]);
            painter.circle_filled(
                position,
                1.65,
                Color32::from_rgba_unmultiplied(240, 247, 255, (210.0 * opacity) as u8),
            );
            if let Some(pointer) = hover {
                let distance = pointer.distance(position);
                if distance < 13.0 && nearest.as_ref().is_none_or(|(best, ..)| distance < *best) {
                    nearest = Some((distance, position, *x, *y, values[row][col]));
                }
            }
        }
    }

    let screw_color = Color32::from_rgb(255, 194, 82);
    let last_row = data.ys.len() - 1;
    let last_col = data.xs.len() - 1;
    for (label, x, y, row, col, offset) in [
        ("FL", 27.9, 25.95, 0, 0, Vec2::new(-12.0, 14.0)),
        ("FR", 227.15, 25.95, 0, last_col, Vec2::new(12.0, 14.0)),
        ("RL", 27.9, 225.5, last_row, 0, Vec2::new(-12.0, -12.0)),
        (
            "RR",
            227.15,
            225.5,
            last_row,
            last_col,
            Vec2::new(12.0, -12.0),
        ),
    ] {
        let (position, _) = project(x, y, values[row][col]);
        painter.circle_filled(position, 4.0, screw_color);
        painter.circle_stroke(position, 6.0, Stroke::new(1.0_f32, Color32::WHITE));
        painter.text(
            position + offset,
            egui::Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.0),
            screw_color,
        );
    }
    let middle_col = data.xs.len() / 2;
    let (door, _) = project((xmin + xmax) * 0.5, ymin, values[0][middle_col]);
    painter.text(
        door + Vec2::new(0.0, 31.0),
        egui::Align2::CENTER_CENTER,
        "ДВЕРЦА · ПЕРЕД",
        FontId::proportional(12.0),
        Color32::from_rgb(74, 172, 255),
    );

    if let Some((_, position, x, y, z)) = nearest {
        painter.circle_stroke(position, 7.0, Stroke::new(1.5_f32, Color32::WHITE));
        let text = format!("X {x} · Y {y}\nZ {z:.6} мм");
        let galley = painter.layout_no_wrap(text, FontId::proportional(13.0), TEXT);
        let tooltip = Rect::from_min_size(
            position + Vec2::new(14.0, -52.0),
            galley.size() + Vec2::new(18.0, 14.0),
        );
        painter.rect_filled(
            tooltip,
            7.0,
            Color32::from_rgba_unmultiplied(8, 13, 21, 242),
        );
        painter.rect_stroke(
            tooltip,
            7.0,
            Stroke::new(1.0_f32, GRID_LINE),
            egui::StrokeKind::Inside,
        );
        painter.galley(tooltip.left_top() + Vec2::new(9.0, 7.0), galley, TEXT);
    }

    let legend = format!("{:.3} мм", stats.min);
    painter.text(
        rect.left_top() + Vec2::new(14.0, 12.0),
        egui::Align2::LEFT_TOP,
        legend,
        FontId::proportional(12.0),
        MUTED,
    );
    painter.text(
        rect.right_top() + Vec2::new(-14.0, 12.0),
        egui::Align2::RIGHT_TOP,
        format!("{:.3} мм", stats.max),
        FontId::proportional(12.0),
        MUTED,
    );
}

pub fn show_heatmap(ui: &mut egui::Ui, data: &MeshData, relative: bool) {
    let values = data.values(relative);
    let stats = MeshData::stats_for_values(values);
    let size = plot_size(ui);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 12.0, Color32::from_rgb(12, 18, 27));
    painter.rect_stroke(
        rect,
        12.0,
        Stroke::new(1.0_f32, Color32::from_rgb(35, 49, 66)),
        egui::StrokeKind::Inside,
    );
    let side = (rect.width() - 110.0).min(rect.height() - 130.0).max(100.0);
    let origin = Pos2::new(rect.center().x - side * 0.5 + 14.0, rect.top() + 40.0);
    let cw = side / data.xs.len() as f32;
    let ch = side / data.ys.len() as f32;
    let font_size = (cw.min(ch) * 0.27).clamp(8.0, 12.0);
    for (row, y) in data.ys.iter().enumerate() {
        for (col, x) in data.xs.iter().enumerate() {
            let display_row = data.ys.len() - 1 - row;
            let cell = Rect::from_min_size(
                origin + Vec2::new(col as f32 * cw, display_row as f32 * ch),
                Vec2::new(cw, ch),
            );
            let z = values[row][col];
            let t = ((z - stats.min) / stats.peak_to_valley.max(1e-9)) as f32;
            painter.rect_filled(cell, 0.0, height_color(t));
            painter.rect_stroke(
                cell,
                0.0,
                Stroke::new(0.55_f32, Color32::from_rgb(80, 91, 105)),
                egui::StrokeKind::Inside,
            );
            painter.text(
                cell.center(),
                egui::Align2::CENTER_CENTER,
                format!("{z:.3}"),
                FontId::proportional(font_size),
                Color32::from_rgb(8, 15, 24),
            );
            if display_row == data.ys.len() - 1 {
                painter.text(
                    Pos2::new(cell.center().x, cell.bottom() + 13.0),
                    egui::Align2::CENTER_CENTER,
                    x.to_string(),
                    FontId::proportional(10.0),
                    MUTED,
                );
            }
        }
        let display_row = data.ys.len() - 1 - row;
        painter.text(
            Pos2::new(origin.x - 12.0, origin.y + (display_row as f32 + 0.5) * ch),
            egui::Align2::RIGHT_CENTER,
            y.to_string(),
            FontId::proportional(10.0),
            MUTED,
        );
    }

    let screw_color = Color32::from_rgb(255, 194, 82);
    for (label, position, align) in [
        (
            "RL",
            Pos2::new(origin.x - 9.0, origin.y),
            egui::Align2::RIGHT_BOTTOM,
        ),
        (
            "RR",
            Pos2::new(origin.x + side + 9.0, origin.y),
            egui::Align2::LEFT_BOTTOM,
        ),
        (
            "FL",
            Pos2::new(origin.x - 9.0, origin.y + side),
            egui::Align2::RIGHT_TOP,
        ),
        (
            "FR",
            Pos2::new(origin.x + side + 9.0, origin.y + side),
            egui::Align2::LEFT_TOP,
        ),
    ] {
        painter.text(
            position,
            align,
            label,
            FontId::proportional(12.0),
            screw_color,
        );
    }
    painter.text(
        Pos2::new(origin.x + side * 0.5, origin.y - 18.0),
        egui::Align2::CENTER_CENTER,
        "ЗАД",
        FontId::proportional(11.0),
        MUTED,
    );
    painter.text(
        rect.left_top() + Vec2::new(14.0, 10.0),
        egui::Align2::LEFT_TOP,
        "Y, мм · тепловая карта",
        FontId::proportional(12.0),
        MUTED,
    );
    painter.text(
        Pos2::new(origin.x + side * 0.5, origin.y + side + 30.0),
        egui::Align2::CENTER_CENTER,
        "X, мм",
        FontId::proportional(11.0),
        MUTED,
    );
    painter.text(
        Pos2::new(origin.x + side * 0.5, origin.y + side + 50.0),
        egui::Align2::CENTER_CENTER,
        "↑  ДВЕРЦА · ПЕРЕД",
        FontId::proportional(13.0),
        Color32::from_rgb(74, 172, 255),
    );
}

pub fn height_color(t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let (r, g, b) = if t < 0.25 {
        let u = t / 0.25;
        (46.0 + 35.0 * u, 83.0 + 112.0 * u, 173.0 + 34.0 * u)
    } else if t < 0.5 {
        let u = (t - 0.25) / 0.25;
        (81.0 - 22.0 * u, 195.0 + 16.0 * u, 207.0 - 151.0 * u)
    } else if t < 0.75 {
        let u = (t - 0.5) / 0.25;
        (59.0 + 183.0 * u, 211.0 - 35.0 * u, 56.0 + 77.0 * u)
    } else {
        let u = (t - 0.75) / 0.25;
        (242.0 + 13.0 * u, 176.0 - 115.0 * u, 133.0 - 93.0 * u)
    };
    Color32::from_rgb(r as u8, g as u8, b as u8)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap for concise failure reporting"
)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn report_data_and_relative_mode_are_correct() {
        let report = json!({"points":[
            {"x":0,"y":0,"z":-0.6,"first_z_mm":-0.6,"second_z_mm":-0.5,"delta_second_minus_first_mm":0.1},
            {"x":1,"y":0,"z":-0.4,"first_z_mm":-0.4,"second_z_mm":-0.3,"delta_second_minus_first_mm":0.1}
        ]});
        let data = MeshData::from_map_report(&report).unwrap();
        assert_eq!(data.xs, [0, 1]);
        assert_eq!(MeshData::stats_for_values(data.values(false)).mean, -0.5);
        let relative = data.values(true);
        assert!((relative[0][0] + 0.1).abs() < 1e-12);
        assert!((relative[0][1] - 0.1).abs() < 1e-12);
        assert_eq!(
            MeshData::from_comparison_report(&report, "delta_second_minus_first_mm")
                .unwrap()
                .z,
            [[0.1, 0.1]]
        );
    }

    #[test]
    fn malformed_report_is_rejected_without_indexing_panics() {
        let ragged = json!({"points":[{"x":0,"y":0,"z":0.0},{"x":1,"y":1,"z":0.0}]});
        assert!(MeshData::from_map_report(&ragged).is_none());
        let overflow = json!({"points":[{"x":i64::MAX,"y":0,"z":0.0}]});
        assert!(MeshData::from_map_report(&overflow).is_none());
    }
}
