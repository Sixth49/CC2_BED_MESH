use crate::ui_style::{Palette, RADIUS};
use cc2_bed_mesh::i18n::{Argument, Key, Language};
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Vec2};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub struct MeshData {
    pub xs: Vec<i32>,
    pub ys: Vec<i32>,
    pub z: Vec<Vec<f64>>,
    relative_z: Vec<Vec<f64>>,
    absolute_display: Box<GridDisplay>,
    relative_display: Box<GridDisplay>,
}

#[derive(Clone, Copy, Debug)]
pub struct MeshStats {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub peak_to_valley: f64,
}

#[derive(Clone, Debug)]
struct GridDisplay {
    stats: MeshStats,
    labels: Vec<Vec<String>>,
    compact_labels: Vec<Vec<String>>,
    label_chars: usize,
    compact_chars: usize,
    minimum: (usize, usize),
    maximum: (usize, usize),
}

// Do not amplify numerical residue from subtracting nearly identical heights.
const MIN_COLOR_SPAN: f64 = 1e-9;

impl GridDisplay {
    fn new(values: &[Vec<f64>]) -> Self {
        let stats = MeshData::stats_for_values(values);
        let extrema = |target| {
            values
                .iter()
                .enumerate()
                .find_map(|(row, values)| {
                    values
                        .iter()
                        .position(|&value| value == target)
                        .map(|col| (row, col))
                })
                .unwrap_or_default()
        };
        let labels = values
            .iter()
            .map(|row| row.iter().map(|z| format!("{z:.3}")).collect())
            .collect::<Vec<Vec<_>>>();
        let compact_labels = values
            .iter()
            .map(|row| {
                row.iter()
                    .map(|z| {
                        let text = format!("{z:+.2}");
                        let text = text.trim_end_matches('0').trim_end_matches('.');
                        if matches!(text, "-0" | "+0") {
                            "0".to_owned()
                        } else {
                            text.to_owned()
                        }
                    })
                    .collect()
            })
            .collect::<Vec<Vec<_>>>();
        let max_chars =
            |labels: &[Vec<String>]| labels.iter().flatten().map(String::len).max().unwrap_or(1);
        Self {
            stats,
            label_chars: max_chars(&labels),
            compact_chars: max_chars(&compact_labels),
            labels,
            compact_labels,
            minimum: extrema(stats.min),
            maximum: extrema(stats.max),
        }
    }

    fn normalized(&self, value: f64) -> f32 {
        if self.stats.peak_to_valley >= MIN_COLOR_SPAN {
            ((value - self.stats.min) / self.stats.peak_to_valley) as f32
        } else {
            0.5
        }
    }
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
            .collect::<Vec<Vec<f64>>>();
        let absolute_display = Box::new(GridDisplay::new(&z));
        let relative_display = Box::new(GridDisplay::new(&relative_z));
        Some(Self {
            xs,
            ys,
            z,
            relative_z,
            absolute_display,
            relative_display,
        })
    }

    pub fn values(&self, relative: bool) -> &[Vec<f64>] {
        if relative { &self.relative_z } else { &self.z }
    }

    pub fn stats(&self, relative: bool) -> MeshStats {
        self.display(relative).stats
    }

    fn display(&self, relative: bool) -> &GridDisplay {
        if relative {
            &self.relative_display
        } else {
            &self.absolute_display
        }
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

#[derive(Clone, Debug)]
pub struct HeatmapView {
    zoom: f32,
    pan: Vec2,
    /// Pan at the moment the current drag started; keeps dragging anchored to
    /// the grab point even when the pan limit is reached.
    drag_start_pan: Option<Vec2>,
}

impl Default for HeatmapView {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: Vec2::ZERO,
            drag_start_pan: None,
        }
    }
}

impl HeatmapView {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn drag_to(&mut self, total: Vec2, limit: Vec2) {
        let start = *self.drag_start_pan.get_or_insert(self.pan);
        self.pan = (start + total).clamp(-limit, limit);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum PlotMode {
    Combined,
    Surface,
    Heatmap,
}

pub fn show_pair(
    language: Language,
    ui: &mut egui::Ui,
    data: &MeshData,
    camera: &mut Camera,
    heatmap: &mut HeatmapView,
    relative: bool,
    mode: PlotMode,
) {
    let width = ui.available_width();
    let height = (ui.clip_rect().bottom() - ui.cursor().min.y - 70.0).clamp(280.0, 660.0);
    match mode {
        PlotMode::Combined if width >= 700.0 => ui.columns(2, |columns| {
            show_3d(
                language,
                &mut columns[0],
                data,
                camera,
                relative,
                Some(height),
            );
            show_heatmap(
                language,
                &mut columns[1],
                data,
                heatmap,
                relative,
                Some(height),
            );
        }),
        PlotMode::Combined => {
            let height = height.min(390.0);
            show_heatmap(language, ui, data, heatmap, relative, Some(height));
            show_3d(language, ui, data, camera, relative, Some(height));
        }
        PlotMode::Surface => show_3d(language, ui, data, camera, relative, Some(height)),
        PlotMode::Heatmap => show_heatmap(language, ui, data, heatmap, relative, Some(height)),
    }
    if mode != PlotMode::Surface && data.stats(relative).peak_to_valley >= MIN_COLOR_SPAN {
        ui.small(Key::ExtremaLegend.text(language));
    }
}

fn plot_size(ui: &egui::Ui, height: Option<f32>) -> Vec2 {
    Vec2::new(ui.available_width(), height.unwrap_or(380.0))
}

fn show_legend(language: Language, ui: &mut egui::Ui, stats: MeshStats) {
    ui.horizontal_wrapped(|ui| {
        ui.small(language.format(
            Key::LegendHeight,
            &[Argument::Text(format!("{:.3}", stats.min))],
        ));
        let width = (ui.available_width() - 84.0).clamp(45.0, 164.0);
        let (bar, _) = ui.allocate_exact_size(Vec2::new(width, 8.0), Sense::hover());
        for index in 0..32 {
            let left = bar.left() + bar.width() * index as f32 / 32.0;
            let right = bar.left() + bar.width() * (index + 1) as f32 / 32.0;
            let t = if stats.peak_to_valley < MIN_COLOR_SPAN {
                0.5
            } else {
                index as f32 / 31.0
            };
            ui.painter().rect_filled(
                Rect::from_min_max(Pos2::new(left, bar.top()), Pos2::new(right, bar.bottom())),
                0.0,
                height_color(t),
            );
        }
        ui.small(language.format(
            Key::LegendHeight,
            &[Argument::Text(format!("{:.3}", stats.max))],
        ));
    });
}

const LEGEND_MIN_WIDTH: f32 = 432.0;
const LEGEND_GUTTER: f32 = 88.0;
const PLOT_HEADER: f32 = 33.0;

fn plot_frame(painter: &egui::Painter, rect: Rect, palette: Palette, title: &str) {
    painter.rect_filled(rect, RADIUS, palette.plot);
    painter.rect_filled(
        Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.top() + PLOT_HEADER)),
        egui::CornerRadius {
            nw: RADIUS,
            ne: RADIUS,
            ..Default::default()
        },
        palette.raised,
    );
    let line_y = rect.top() + PLOT_HEADER;
    painter.line_segment(
        [
            Pos2::new(rect.left(), line_y),
            Pos2::new(rect.right(), line_y),
        ],
        Stroke::new(1.0_f32, palette.border),
    );
    painter.rect_stroke(
        rect,
        RADIUS,
        Stroke::new(1.0_f32, palette.border),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.left_top() + Vec2::new(12.0, PLOT_HEADER * 0.5),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.0),
        palette.text,
    );
}

fn vertical_legend(
    language: Language,
    painter: &egui::Painter,
    rect: Rect,
    palette: Palette,
    stats: MeshStats,
) {
    let area = Rect::from_min_max(
        Pos2::new(
            rect.right() - LEGEND_GUTTER + 3.0,
            rect.top() + PLOT_HEADER + 13.0,
        ),
        Pos2::new(rect.right() - 9.0, rect.bottom() - 48.0),
    );
    let bar = Rect::from_min_max(
        area.left_top() + Vec2::new(8.0, 28.0),
        Pos2::new(area.left() + 18.0, area.bottom() - 9.0),
    );
    painter.rect_filled(area, RADIUS, palette.panel);
    painter.rect_stroke(
        area,
        RADIUS,
        Stroke::new(1.0_f32, palette.border),
        egui::StrokeKind::Inside,
    );
    painter.text(
        area.left_top() + Vec2::new(8.0, 9.0),
        egui::Align2::LEFT_TOP,
        Key::AxisZ.text(language),
        FontId::proportional(11.0),
        palette.muted,
    );

    let flat = stats.peak_to_valley < MIN_COLOR_SPAN;
    for index in 0..32 {
        let top = bar.top() + bar.height() * index as f32 / 32.0;
        let bottom = bar.top() + bar.height() * (index + 1) as f32 / 32.0;
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(bar.left(), top), Pos2::new(bar.right(), bottom)),
            0.0,
            height_color(if flat { 0.5 } else { 1.0 - index as f32 / 31.0 }),
        );
    }
    let labels: &[f32] = if flat {
        &[0.5]
    } else {
        &[0.0, 0.25, 0.5, 0.75, 1.0]
    };
    for &fraction in labels {
        let y = bar.bottom() - bar.height() * fraction;
        let value = stats.min + stats.peak_to_valley * f64::from(fraction);
        let point = Pos2::new(bar.right(), y);
        painter.line_segment(
            [point, point + Vec2::new(4.0, 0.0)],
            Stroke::new(1.0_f32, palette.muted),
        );
        painter.text(
            point + Vec2::new(7.0, 0.0),
            egui::Align2::LEFT_CENTER,
            format!("{value:.3}"),
            FontId::monospace(10.0),
            palette.text,
        );
    }
}

fn plot_tooltip(
    painter: &egui::Painter,
    rect: Rect,
    position: Pos2,
    text: String,
    palette: Palette,
) {
    let galley = painter.layout_no_wrap(text, FontId::proportional(13.0), palette.text);
    let size = galley.size() + Vec2::new(18.0, 14.0);
    let edge = (rect.max - size - Vec2::splat(4.0)).max(rect.min + Vec2::splat(4.0));
    let min = (position + Vec2::new(12.0, 12.0)).clamp(rect.min + Vec2::splat(4.0), edge);
    let tooltip = Rect::from_min_size(min, size);
    painter.rect_filled(tooltip, RADIUS, palette.panel);
    painter.rect_stroke(
        tooltip,
        RADIUS,
        Stroke::new(1.0_f32, palette.border),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        tooltip.left_top() + Vec2::new(9.0, 7.0),
        galley,
        palette.text,
    );
}

pub fn show_3d(
    language: Language,
    ui: &mut egui::Ui,
    data: &MeshData,
    camera: &mut Camera,
    relative: bool,
    height: Option<f32>,
) {
    let palette = Palette::of(ui);
    let size = plot_size(ui, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    plot_frame(&painter, rect, palette, Key::ViewSurface.text(language));
    let wide = rect.width() >= LEGEND_MIN_WIDTH;
    let group_width = (rect.height() * 1.13 + LEGEND_GUTTER).min(rect.width());
    let group = Rect::from_center_size(rect.center(), Vec2::new(group_width, rect.height()));
    let chart = Rect::from_min_max(
        group.min + Vec2::new(8.0, PLOT_HEADER + 5.0),
        group.max - Vec2::new(if wide { LEGEND_GUTTER + 7.0 } else { 8.0 }, 33.0),
    );
    let pointer = response.hover_pos().filter(|point| chart.contains(*point));

    if response.dragged() {
        let delta = response.drag_delta();
        camera.yaw += delta.x * 0.008;
        camera.pitch = (camera.pitch + delta.y * 0.006).clamp(0.18, 1.45);
    }
    if response.hovered() {
        let scroll = ui.ctx().input(|input| input.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 {
            let zoom = (camera.zoom * (1.0 + scroll * 0.0015)).clamp(0.45, 2.8);
            if (zoom - camera.zoom).abs() > 1e-4 {
                camera.zoom = zoom;
                ui.ctx()
                    .input_mut(|input| input.smooth_scroll_delta.y = 0.0);
            }
        }
    }

    let chart_painter = painter.with_clip_rect(chart);
    draw_surface(
        language,
        &chart_painter,
        PlotRegion {
            bounds: chart,
            pointer,
        },
        data,
        relative,
        camera,
        palette,
    );
    let hint = Key::RotateZoomHint.text(language);
    let hint_font = FontId::proportional(11.0);
    if painter
        .layout_no_wrap(hint.to_owned(), hint_font.clone(), palette.muted)
        .size()
        .x
        <= rect.width() - 24.0
    {
        painter.text(
            rect.left_bottom() + Vec2::new(12.0, -9.0),
            egui::Align2::LEFT_BOTTOM,
            hint,
            hint_font,
            palette.muted,
        );
    }
    if wide {
        vertical_legend(language, &painter, group, palette, data.stats(relative));
    } else {
        show_legend(language, ui, data.stats(relative));
    }
}

#[derive(Clone)]
struct ProjectedTriangle {
    points: [Pos2; 3],
    depth: f32,
    color: Color32,
}

#[derive(Clone, Copy)]
struct PlotRegion {
    bounds: Rect,
    pointer: Option<Pos2>,
}

fn draw_surface(
    language: Language,
    painter: &egui::Painter,
    region: PlotRegion,
    data: &MeshData,
    relative: bool,
    camera: &Camera,
    palette: Palette,
) {
    let rect = region.bounds;
    let hover = region.pointer;
    let values = data.values(relative);
    let display = data.display(relative);
    let stats = display.stats;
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

    let base_z = min - range * 0.16;
    let guide = Stroke::new(0.7_f32, palette.plot_grid);
    for &x in &data.xs {
        let x = x as f32;
        painter.line_segment(
            [project(x, ymin, base_z).0, project(x, ymax, base_z).0],
            guide,
        );
    }
    for &y in &data.ys {
        let y = y as f32;
        painter.line_segment(
            [project(xmin, y, base_z).0, project(xmax, y, base_z).0],
            guide,
        );
    }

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
            let t = display.normalized(average_z);
            let color = height_color(t);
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

    let line = Stroke::new(0.7_f32, Color32::from_rgba_unmultiplied(25, 42, 63, 107));
    for (row, &y) in data.ys.iter().enumerate() {
        for (col, &x) in data.xs.iter().enumerate() {
            let from = project(x as f32, y as f32, values[row][col]).0;
            if let Some(&next_x) = data.xs.get(col + 1) {
                painter.line_segment(
                    [
                        from,
                        project(next_x as f32, y as f32, values[row][col + 1]).0,
                    ],
                    line,
                );
            }
            if let Some(&next_y) = data.ys.get(row + 1) {
                painter.line_segment(
                    [
                        from,
                        project(x as f32, next_y as f32, values[row + 1][col]).0,
                    ],
                    line,
                );
            }
        }
    }

    let mut nearest: Option<(f32, Pos2, i32, i32, f64)> = None;
    for (row, y) in data.ys.iter().enumerate() {
        for (col, x) in data.xs.iter().enumerate() {
            let (position, _) = project(*x as f32, *y as f32, values[row][col]);
            painter.circle_filled(
                position,
                1.65,
                heatmap_text(height_color(display.normalized(values[row][col]))),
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
            palette.warning,
        );
    }
    let middle_col = data.xs.len() / 2;
    let (door, _) = project((xmin + xmax) * 0.5, ymin, values[0][middle_col]);
    painter.text(
        door + Vec2::new(0.0, 31.0),
        egui::Align2::CENTER_CENTER,
        Key::BedFront.text(language),
        FontId::proportional(12.0),
        palette.accent,
    );

    if let Some((_, position, x, y, z)) = nearest {
        painter.circle_stroke(position, 7.0, Stroke::new(1.5_f32, Color32::WHITE));
        let text = language.format(
            Key::SurfaceHover,
            &[
                Argument::Text(x.to_string()),
                Argument::Text(y.to_string()),
                Argument::Text(format!("{:.6}", z)),
            ],
        );
        plot_tooltip(painter, rect, position, text, palette);
    }
}

const HEATMAP_MIN_ZOOM: f32 = 1.0;
const HEATMAP_MAX_ZOOM: f32 = 8.0;
const HEATMAP_MIN_LABEL: f32 = 7.5;
const HEATMAP_MAX_LABEL: f32 = 13.0;

pub fn show_heatmap(
    language: Language,
    ui: &mut egui::Ui,
    data: &MeshData,
    view: &mut HeatmapView,
    relative: bool,
    height: Option<f32>,
) {
    let palette = Palette::of(ui);
    let values = data.values(relative);
    let display = data.display(relative);
    let stats = display.stats;
    let size = plot_size(ui, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let title = format!(
        "{} · {}",
        Key::ViewHeatmap.text(language),
        Key::AxisY.text(language),
    );
    plot_frame(&painter, rect, palette, &title);
    let wide = rect.width() >= LEGEND_MIN_WIDTH;
    let left = 43.0;
    let top = PLOT_HEADER + 25.0;
    let bottom = 55.0;
    let right = if wide { LEGEND_GUTTER + 25.0 } else { 31.0 };
    let group_width = (rect.height() - top - bottom + left + right).min(rect.width());
    let group = Rect::from_center_size(rect.center(), Vec2::new(group_width, rect.height()));
    let area = Rect::from_min_max(
        group.min + Vec2::new(left, top),
        group.max - Vec2::new(right, bottom),
    );
    let side = area.width().min(area.height()).max(80.0);
    let center = area.center();
    let nx = data.xs.len();
    let ny = data.ys.len();

    if response.double_clicked() {
        view.reset();
    }
    if response.hovered() {
        let scroll = ui.ctx().input(|input| input.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 {
            let old = view.zoom;
            let new = (old * (1.0 + scroll * 0.0018)).clamp(HEATMAP_MIN_ZOOM, HEATMAP_MAX_ZOOM);
            if (new - old).abs() > 1e-6 {
                // Keep the cell under the pointer in place while the map grows or shrinks.
                if let Some(pointer) = response.hover_pos() {
                    let anchor = pointer - center;
                    view.pan = anchor - (new / old) * (anchor - view.pan);
                }
                view.zoom = new;
                ui.ctx()
                    .input_mut(|input| input.smooth_scroll_delta.y = 0.0);
            }
        }
    }
    if view.zoom <= HEATMAP_MIN_ZOOM + 1e-4 {
        view.zoom = HEATMAP_MIN_ZOOM;
        view.pan = Vec2::ZERO;
    }
    // The map is centered in the plot area, so panning is only allowed by the
    // amount the zoomed map overflows each edge. This keeps the map filled edge
    // to edge instead of letting it drift into the empty background.
    let map_size = side * view.zoom;
    let limit = Vec2::new(
        ((map_size - area.width()) * 0.5).max(0.0),
        ((map_size - area.height()) * 0.5).max(0.0),
    );
    if response.dragged() {
        // Anchor the drag to the point where it started, so that the map does
        // not drift away from the cursor after reaching the pan limit.
        let total = response.total_drag_delta().unwrap_or_default();
        view.drag_to(total, limit);
    } else {
        view.drag_start_pan = None;
        view.pan = view.pan.clamp(-limit, limit);
    }

    let origin = center - Vec2::splat(map_size * 0.5) + view.pan;
    let cw = map_size / nx as f32;
    let ch = map_size / ny as f32;
    let cells = painter.with_clip_rect(area.expand(0.5));

    let cell_min = cw.min(ch);
    let glyph_width = painter
        .layout_no_wrap(
            "0".to_owned(),
            FontId::monospace(HEATMAP_MAX_LABEL),
            palette.text,
        )
        .size()
        .x;
    let font_for = |chars: usize, cap: f32| {
        (HEATMAP_MAX_LABEL * (cell_min - 5.0) / (glyph_width * chars as f32)).min(cap)
    };
    let (font_size, labels) = {
        let full = font_for(display.label_chars, HEATMAP_MAX_LABEL);
        if full >= HEATMAP_MIN_LABEL {
            (full, &display.labels)
        } else {
            (
                font_for(display.compact_chars, 10.0),
                &display.compact_labels,
            )
        }
    };
    let show_values = font_size >= HEATMAP_MIN_LABEL;

    let tick_font = if cell_min < 24.0 { 9.0 } else { 10.0 };
    let tick_step = |cell: f32| ((24.0 / cell).ceil() as usize).max(1);
    let plot_left = origin.x.clamp(area.left(), area.right());
    let plot_bottom = (origin.y + side * view.zoom).clamp(area.top(), area.bottom());

    for (row, y) in data.ys.iter().enumerate() {
        let display_row = ny - 1 - row;
        let row_top = origin.y + display_row as f32 * ch;
        let row_visible = row_top + ch > area.top() && row_top < area.bottom();
        for col in 0..nx {
            let cell = Rect::from_min_size(
                origin + Vec2::new(col as f32 * cw, display_row as f32 * ch),
                Vec2::new(cw, ch),
            );
            if !cell.intersects(area) {
                continue;
            }
            let z = values[row][col];
            let color = height_color(display.normalized(z));
            cells.rect_filled(cell, 0.0, color);
            cells.rect_stroke(
                cell,
                0.0,
                Stroke::new(0.55_f32, Color32::from_rgb(80, 91, 105)),
                egui::StrokeKind::Inside,
            );
            if show_values {
                cells.text(
                    cell.center(),
                    egui::Align2::CENTER_CENTER,
                    &labels[row][col],
                    FontId::monospace(font_size),
                    heatmap_text(color),
                );
            }
            if stats.peak_to_valley >= MIN_COLOR_SPAN
                && cell_min > 17.0
                && ((row, col) == display.minimum || (row, col) == display.maximum)
            {
                let edge = heatmap_text(color);
                cells.rect_stroke(
                    cell.shrink(1.5),
                    1.0,
                    Stroke::new(1.3_f32, edge),
                    egui::StrokeKind::Inside,
                );
                let point = cell.left_top() + Vec2::new(8.0, 8.0);
                let direction = if (row, col) == display.minimum {
                    1.0
                } else {
                    -1.0
                };
                cells.add(Shape::convex_polygon(
                    vec![
                        point + Vec2::new(0.0, 4.0 * direction),
                        point + Vec2::new(-3.5, -2.0 * direction),
                        point + Vec2::new(3.5, -2.0 * direction),
                    ],
                    edge,
                    Stroke::NONE,
                ));
            }
        }
        if row_visible && row % tick_step(ch) == 0 {
            painter.text(
                Pos2::new(plot_left - 9.0, row_top + ch * 0.5),
                egui::Align2::RIGHT_CENTER,
                y.to_string(),
                FontId::proportional(tick_font),
                palette.muted,
            );
        }
    }

    let horizontal_ticks = painter.with_clip_rect(Rect::from_min_max(
        Pos2::new(area.left(), plot_bottom),
        Pos2::new(area.right(), rect.bottom()),
    ));
    for (col, x) in data.xs.iter().enumerate().step_by(tick_step(cw)) {
        let center_x = origin.x + (col as f32 + 0.5) * cw;
        if center_x >= area.left() && center_x <= area.right() {
            horizontal_ticks.text(
                Pos2::new(center_x, plot_bottom + 12.0),
                egui::Align2::CENTER_CENTER,
                x.to_string(),
                FontId::proportional(tick_font),
                palette.muted,
            );
        }
    }

    let corner_labels = [
        (
            "RL",
            Pos2::new(origin.x, origin.y),
            egui::Align2::RIGHT_BOTTOM,
        ),
        (
            "RR",
            Pos2::new(origin.x + side * view.zoom, origin.y),
            egui::Align2::LEFT_BOTTOM,
        ),
        (
            "FL",
            Pos2::new(origin.x, origin.y + side * view.zoom),
            egui::Align2::RIGHT_TOP,
        ),
        (
            "FR",
            Pos2::new(origin.x + side * view.zoom, origin.y + side * view.zoom),
            egui::Align2::LEFT_TOP,
        ),
    ];
    for (label, position, align) in corner_labels {
        if !area.expand(10.0).contains(position) {
            continue;
        }
        painter.text(
            position,
            align,
            label,
            FontId::proportional(12.0),
            palette.warning,
        );
    }
    if view.zoom > HEATMAP_MIN_ZOOM + 1e-3 {
        painter.text(
            rect.right_top() + Vec2::new(-12.0, PLOT_HEADER * 0.5),
            egui::Align2::RIGHT_CENTER,
            format!("×{:.1}", view.zoom),
            FontId::monospace(11.0),
            palette.muted,
        );
    }
    painter.text(
        Pos2::new(area.center().x, rect.top() + PLOT_HEADER + 6.0),
        egui::Align2::CENTER_TOP,
        Key::BedRear.text(language),
        FontId::proportional(11.0),
        palette.muted,
    );
    if wide {
        vertical_legend(language, &painter, group, palette, stats);
    }
    let hint = Key::HeatmapControls.text(language);
    let hint_width = painter
        .layout_no_wrap(hint.to_owned(), FontId::proportional(10.5), palette.muted)
        .size()
        .x;
    if rect.width() > hint_width + 40.0 {
        painter.text(
            rect.right_bottom() + Vec2::new(-14.0, -8.0),
            egui::Align2::RIGHT_BOTTOM,
            hint,
            FontId::proportional(10.5),
            palette.muted,
        );
    } else if rect.width() > 260.0 {
        painter.text(
            rect.right_bottom() + Vec2::new(-14.0, -8.0),
            egui::Align2::RIGHT_BOTTOM,
            Key::ScrollToZoom.text(language),
            FontId::proportional(10.5),
            palette.muted,
        );
    }
    painter.text(
        Pos2::new(area.center().x, rect.bottom() - 26.0),
        egui::Align2::CENTER_CENTER,
        Key::HeatmapAxisX.text(language),
        FontId::proportional(12.0),
        palette.accent,
    );

    if let Some(pointer) = response.hover_pos() {
        if area.contains(pointer) {
            let col = ((pointer.x - origin.x) / cw).floor();
            let display_row = ((pointer.y - origin.y) / ch).floor();
            if col >= 0.0 && display_row >= 0.0 {
                let (col, display_row) = (col as usize, display_row as usize);
                if col < nx && display_row < ny {
                    let row = ny - 1 - display_row;
                    let cell = Rect::from_min_size(
                        origin + Vec2::new(col as f32 * cw, display_row as f32 * ch),
                        Vec2::new(cw, ch),
                    );
                    cells.rect_stroke(
                        cell,
                        0.0,
                        Stroke::new(1.6_f32, Color32::WHITE),
                        egui::StrokeKind::Inside,
                    );
                    let text = language.format(
                        Key::HeatmapHover,
                        &[
                            Argument::Text(data.xs[col].to_string()),
                            Argument::Text(data.ys[row].to_string()),
                            Argument::Text(format!("{:.4}", values[row][col])),
                        ],
                    );
                    plot_tooltip(&painter, rect, pointer, text, palette);
                }
            }
        }
    }
    if !wide {
        show_legend(language, ui, stats);
    }
}

fn heatmap_text(color: Color32) -> Color32 {
    let [red, green, blue, _] = color.to_array();
    let luminance = 0.2126 * f32::from(red) + 0.7152 * f32::from(green) + 0.0722 * f32::from(blue);
    if luminance > 122.0 {
        Color32::from_rgb(15, 23, 36)
    } else {
        Color32::WHITE
    }
}

fn height_color(t: f32) -> Color32 {
    const STOPS: [[f32; 3]; 5] = [
        [34.0, 72.0, 137.0],
        [73.0, 139.0, 184.0],
        [235.0, 240.0, 242.0],
        [232.0, 153.0, 97.0],
        [156.0, 53.0, 48.0],
    ];
    let position = t.clamp(0.0, 1.0) * 4.0;
    let first = (position as usize).min(3);
    let fraction = position - first as f32;
    let [r, g, b] = [0, 1, 2].map(|channel| {
        (STOPS[first][channel] + (STOPS[first + 1][channel] - STOPS[first][channel]) * fraction)
            as u8
    });
    Color32::from_rgb(r, g, b)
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
    fn both_plot_canvases_use_the_current_theme() {
        use crate::ui_style::configure_style;
        use cc2_bed_mesh::i18n::Theme;

        let report = json!({"points": [
            {"x": 0, "y": 0, "z": 0.1},
            {"x": 1, "y": 0, "z": 0.2},
            {"x": 0, "y": 1, "z": 0.3},
            {"x": 1, "y": 1, "z": 0.4}
        ]});
        let data = MeshData::from_map_report(&report).unwrap();
        let ctx = egui::Context::default();
        for theme in [Theme::Light, Theme::Dark] {
            configure_style(&ctx, theme);
            let mut plot_color = Color32::TRANSPARENT;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 900.0))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        plot_color = Palette::of(ui).plot;
                        show_pair(
                            Language::En,
                            ui,
                            &data,
                            &mut Camera::default(),
                            &mut HeatmapView::default(),
                            false,
                            PlotMode::Combined,
                        );
                    });
                },
            );
            assert_eq!(output.shapes.iter().filter(|shape| matches!(
                &shape.shape, Shape::Rect(rect) if rect.fill == plot_color && rect.rect.height() >= 280.0
            )).count(), 2);
            assert_eq!(plot_color.r() > 127, theme == Theme::Light);
        }
    }

    #[test]
    fn color_scale_does_not_amplify_floating_point_noise() {
        let grid = GridDisplay::new(&[vec![0.1, 0.1 + f64::EPSILON]]);
        assert!(grid.stats.peak_to_valley > 0.0);
        assert_eq!(grid.normalized(0.1), 0.5);
        assert_eq!(grid.normalized(0.1 + f64::EPSILON), 0.5);
    }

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
