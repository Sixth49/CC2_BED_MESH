use crate::i18n::{Key, Language};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SCREW_PITCH_MM: f64 = 0.7;
pub const SCREW_ZERO_TOLERANCE_MM: f64 = 0.005;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plane {
    pub offset: f64,
    pub x_slope: f64,
    pub y_slope: f64,
}

impl Plane {
    pub fn at(&self, x: f64, y: f64) -> f64 {
        self.offset + self.x_slope * x + self.y_slope * y
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScrewCorrection {
    pub id: String,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub correction_mm: f64,
    pub turns: f64,
    pub degrees: f64,
    pub action: String,
    pub reference: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Anomaly {
    pub x: i32,
    pub y: i32,
    pub deviation_mm: f64,
    pub threshold_mm: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MeshGeometry {
    pub plane: Plane,
    pub tilt_x_mm: f64,
    pub tilt_y_mm: f64,
    #[serde(skip)]
    pub shape: BTreeMap<(i32, i32), f64>,
    pub shape_min_mm: f64,
    pub shape_max_mm: f64,
    pub shape_peak_to_valley_mm: f64,
    pub shape_rms_mm: f64,
    pub shape_class: String,
    pub shape_r_squared: f64,
    pub screws: Vec<ScrewCorrection>,
    pub anomalies: Vec<Anomaly>,
    pub anomaly_mad_mm: f64,
    pub anomaly_threshold_mm: f64,
    pub screw_recommendations_reliable: bool,
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[middle - 1] + values[middle]) * 0.5
    } else {
        values[middle]
    }
}

fn fit_plane(points: &BTreeMap<(i32, i32), f64>) -> Plane {
    let count = points.len() as f64;
    let mean_x = points.keys().map(|(x, _)| *x as f64).sum::<f64>() / count;
    let mean_y = points.keys().map(|(_, y)| *y as f64).sum::<f64>() / count;
    let mean_z = points.values().sum::<f64>() / count;
    let mut xx = 0.0;
    let mut yy = 0.0;
    let mut xy = 0.0;
    let mut xz = 0.0;
    let mut yz = 0.0;
    for ((x, y), z) in points {
        let dx = *x as f64 - mean_x;
        let dy = *y as f64 - mean_y;
        let dz = z - mean_z;
        xx += dx * dx;
        yy += dy * dy;
        xy += dx * dy;
        xz += dx * dz;
        yz += dy * dz;
    }
    let determinant = xx * yy - xy * xy;
    let (x_slope, y_slope) = if determinant.abs() > 1e-12 {
        (
            (xz * yy - yz * xy) / determinant,
            (yz * xx - xz * xy) / determinant,
        )
    } else {
        (0.0, 0.0)
    };
    Plane {
        offset: mean_z - x_slope * mean_x - y_slope * mean_y,
        x_slope,
        y_slope,
    }
}

fn solve(mut matrix: Vec<Vec<f64>>, mut rhs: Vec<f64>) -> Option<Vec<f64>> {
    let n = rhs.len();
    for column in 0..n {
        let pivot = (column..n).max_by(|a, b| {
            matrix[*a][column]
                .abs()
                .total_cmp(&matrix[*b][column].abs())
        })?;
        if matrix[pivot][column].abs() < 1e-12 {
            return None;
        }
        matrix.swap(column, pivot);
        rhs.swap(column, pivot);
        let (upper, lower) = matrix.split_at_mut(column + 1);
        let pivot_row = &upper[column];
        let rhs_pivot = rhs[column];
        for (row, rhs_value) in lower.iter_mut().zip(rhs[column + 1..].iter_mut()) {
            let factor = row[column] / pivot_row[column];
            for (cell, pivot_cell) in row[column..].iter_mut().zip(&pivot_row[column..]) {
                *cell -= factor * pivot_cell;
            }
            *rhs_value -= factor * rhs_pivot;
        }
    }
    let mut result = vec![0.0; n];
    for row in (0..n).rev() {
        let value = rhs[row]
            - (row + 1..n)
                .map(|column| matrix[row][column] * result[column])
                .sum::<f64>();
        result[row] = value / matrix[row][row];
    }
    Some(result)
}

fn fit_quadratic(points: &BTreeMap<(i32, i32), f64>) -> Option<(Vec<f64>, f64, f64, f64)> {
    let count = points.len();
    if count < 6 {
        return None;
    }
    let mean_x = points.keys().map(|(x, _)| *x as f64).sum::<f64>() / count as f64;
    let mean_y = points.keys().map(|(_, y)| *y as f64).sum::<f64>() / count as f64;
    let span_x = points
        .keys()
        .map(|(x, _)| (*x as f64 - mean_x).abs())
        .fold(0.0, f64::max)
        .max(1.0);
    let span_y = points
        .keys()
        .map(|(_, y)| (*y as f64 - mean_y).abs())
        .fold(0.0, f64::max)
        .max(1.0);
    let features = |x: i32, y: i32| {
        let u = (x as f64 - mean_x) / span_x;
        let v = (y as f64 - mean_y) / span_y;
        [1.0, u, v, u * u, u * v, v * v]
    };
    let mut normal = vec![vec![0.0; 6]; 6];
    let mut rhs = vec![0.0; 6];
    for ((x, y), z) in points {
        let row = features(*x, *y);
        for i in 0..6 {
            rhs[i] += row[i] * z;
            for j in 0..6 {
                normal[i][j] += row[i] * row[j];
            }
        }
    }
    let coefficients = solve(normal, rhs)?;
    let mean_z = points.values().sum::<f64>() / count as f64;
    let total = points
        .values()
        .map(|z| (z - mean_z) * (z - mean_z))
        .sum::<f64>();
    let residual = points
        .iter()
        .map(|((x, y), z)| {
            let prediction = features(*x, *y)
                .iter()
                .zip(&coefficients)
                .map(|(feature, coefficient)| feature * coefficient)
                .sum::<f64>();
            (z - prediction).powi(2)
        })
        .sum::<f64>();
    let r_squared = if total > 1e-12 {
        (1.0 - residual / total).clamp(0.0, 1.0)
    } else {
        1.0
    };
    Some((coefficients, mean_x, span_x.max(span_y), r_squared))
}

fn classify_shape(points: &BTreeMap<(i32, i32), f64>, shape_range: f64) -> (String, f64) {
    if shape_range <= 0.005 {
        return ("flat".into(), 1.0);
    }
    let Some((coefficients, _, _, r_squared)) = fit_quadratic(points) else {
        return ("shape".into(), 0.0);
    };
    if r_squared < 0.5 {
        return ("shape".into(), r_squared);
    }
    let xx = coefficients[3];
    let yy = coefficients[5];
    let ratio = xx.abs().min(yy.abs()) / xx.abs().max(yy.abs()).max(1e-12);
    let class = if xx * yy < 0.0 && ratio >= 0.4 {
        "saddle"
    } else if xx < 0.0 && yy < 0.0 && ratio >= 0.4 {
        "dome"
    } else if xx > 0.0 && yy > 0.0 && ratio >= 0.4 {
        "bowl"
    } else {
        "shape"
    };
    (class.into(), r_squared)
}

fn interpolated_height(points: &BTreeMap<(i32, i32), f64>, x: f64, y: f64) -> Option<f64> {
    let bracket = |coordinate: f64, axis: fn(&(i32, i32)) -> i32| {
        let lower = points
            .keys()
            .map(axis)
            .filter(|value| (*value as f64) <= coordinate)
            .max()?;
        let upper = points
            .keys()
            .map(axis)
            .filter(|value| (*value as f64) >= coordinate)
            .min()?;
        Some((lower, upper))
    };
    let (x0, x1) = bracket(x, |point| point.0)?;
    let (y0, y1) = bracket(y, |point| point.1)?;
    let z00 = *points.get(&(x0, y0))?;
    let z10 = *points.get(&(x1, y0))?;
    let z01 = *points.get(&(x0, y1))?;
    let z11 = *points.get(&(x1, y1))?;
    let tx = if x0 == x1 {
        0.0
    } else {
        (x - x0 as f64) / (x1 - x0) as f64
    };
    let ty = if y0 == y1 {
        0.0
    } else {
        (y - y0 as f64) / (y1 - y0) as f64
    };
    let front = z00 + (z10 - z00) * tx;
    let back = z01 + (z11 - z01) * tx;
    Some(front + (back - front) * ty)
}

pub fn screw_name_key(id: &str) -> Option<Key> {
    Some(match id {
        "FL" => Key::FrontLeft,
        "FR" => Key::FrontRight,
        "RR" => Key::RearRight,
        "RL" => Key::RearLeft,
        _ => return None,
    })
}

pub fn screw_action_key(correction: f64) -> Key {
    if correction.abs() < SCREW_ZERO_TOLERANCE_MM {
        Key::NoAdjustment
    } else if correction > 0.0 {
        Key::RaiseCornerDetail
    } else {
        Key::LowerCornerDetail
    }
}

fn screw(id: &str, name: &str, x: f64, y: f64, height: f64, reference: f64) -> ScrewCorrection {
    let correction = reference - height;
    let turns = correction / SCREW_PITCH_MM;
    let action = screw_action_key(correction).text(Language::Ru);
    ScrewCorrection {
        id: id.into(),
        name: name.into(),
        x,
        y,
        correction_mm: correction,
        turns,
        degrees: turns * 360.0,
        action: action.into(),
        reference: id == "FL",
    }
}

fn find_anomalies(shape: &BTreeMap<(i32, i32), f64>) -> (Vec<Anomaly>, f64, f64) {
    let xs = shape
        .keys()
        .map(|(x, _)| *x)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let ys = shape
        .keys()
        .map(|(_, y)| *y)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let x_index = xs
        .iter()
        .enumerate()
        .map(|(index, x)| (*x, index))
        .collect::<BTreeMap<_, _>>();
    let y_index = ys
        .iter()
        .enumerate()
        .map(|(index, y)| (*y, index))
        .collect::<BTreeMap<_, _>>();
    let mut differences = BTreeMap::new();
    let mut absolute = Vec::new();
    for ((x, y), z) in shape {
        let xi = x_index[x];
        let yi = y_index[y];
        let mut neighbors = Vec::new();
        for (nx, neighbor_x) in xs
            .iter()
            .enumerate()
            .take((xi + 1).min(xs.len() - 1) + 1)
            .skip(xi.saturating_sub(1))
        {
            for (ny, neighbor_y) in ys
                .iter()
                .enumerate()
                .take((yi + 1).min(ys.len() - 1) + 1)
                .skip(yi.saturating_sub(1))
            {
                if (nx, ny) != (xi, yi)
                    && let Some(value) = shape.get(&(*neighbor_x, *neighbor_y))
                {
                    neighbors.push(*value);
                }
            }
        }
        if neighbors.is_empty() {
            continue;
        }
        let difference = z - median(&mut neighbors);
        differences.insert((*x, *y), difference);
        absolute.push(difference.abs());
    }
    let mad = if absolute.is_empty() {
        0.0
    } else {
        median(&mut absolute)
    };
    let threshold = 0.15_f64.max(0.05 + 6.0 * mad);
    let anomalies = differences
        .into_iter()
        .filter(|(_, difference)| difference.abs() > threshold)
        .map(|((x, y), difference)| Anomaly {
            x,
            y,
            deviation_mm: difference,
            threshold_mm: threshold,
        })
        .collect();
    (anomalies, mad, threshold)
}

pub fn analyze(points: &BTreeMap<(i32, i32), f64>) -> MeshGeometry {
    let plane = fit_plane(points);
    let shape = points
        .iter()
        .map(|((x, y), z)| ((*x, *y), z - plane.at(*x as f64, *y as f64)))
        .collect::<BTreeMap<_, _>>();
    let values = shape.values().copied().collect::<Vec<_>>();
    let shape_min_mm = values.iter().copied().fold(f64::INFINITY, f64::min);
    let shape_max_mm = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let shape_peak_to_valley_mm = shape_max_mm - shape_min_mm;
    let shape_rms_mm = (values.iter().map(|z| z * z).sum::<f64>() / values.len() as f64).sqrt();
    let (shape_class, shape_r_squared) = classify_shape(&shape, shape_peak_to_valley_mm);
    let (anomalies, anomaly_mad_mm, anomaly_threshold_mm) = find_anomalies(&shape);
    let height_at_screw =
        |x: f64, y: f64| interpolated_height(points, x, y).unwrap_or_else(|| plane.at(x, y));
    let reference = height_at_screw(27.9, 25.95);
    let screws = vec![
        screw(
            "FL",
            Key::FrontLeft.text(Language::Ru),
            27.9,
            25.95,
            reference,
            reference,
        ),
        screw(
            "FR",
            Key::FrontRight.text(Language::Ru),
            227.15,
            25.95,
            height_at_screw(227.15, 25.95),
            reference,
        ),
        screw(
            "RR",
            Key::RearRight.text(Language::Ru),
            227.15,
            225.5,
            height_at_screw(227.15, 225.5),
            reference,
        ),
        screw(
            "RL",
            Key::RearLeft.text(Language::Ru),
            27.9,
            225.5,
            height_at_screw(27.9, 225.5),
            reference,
        ),
    ];
    MeshGeometry {
        tilt_x_mm: plane.x_slope * 240.0,
        tilt_y_mm: plane.y_slope * 240.0,
        plane,
        shape,
        shape_min_mm,
        shape_max_mm,
        shape_peak_to_valley_mm,
        shape_rms_mm,
        shape_class,
        shape_r_squared,
        screws,
        screw_recommendations_reliable: anomalies.is_empty(),
        anomalies,
        anomaly_mad_mm,
        anomaly_threshold_mm,
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap for concise failure reporting"
)]
mod tests {
    use super::*;

    fn grid(function: impl Fn(f64, f64) -> f64) -> BTreeMap<(i32, i32), f64> {
        let mut points = BTreeMap::new();
        for x in [6, 86, 166, 246] {
            for y in [6, 86, 166, 246] {
                points.insert((x, y), function(x as f64, y as f64));
            }
        }
        points
    }

    #[test]
    fn exact_plane_has_correct_tilt_and_screw_signs() {
        let points = grid(|x, y| -0.5 + 0.001 * x - 0.002 * y);
        let geometry = analyze(&points);
        assert!((geometry.tilt_x_mm - 0.24).abs() < 1e-12);
        assert!((geometry.tilt_y_mm + 0.48).abs() < 1e-12);
        assert!(geometry.shape_peak_to_valley_mm < 1e-12);
        assert!(geometry.screws[0].correction_mm.abs() < 1e-12);
        assert!(geometry.screws[1].correction_mm < 0.0);
        assert!(geometry.screws[1].action.contains("по часовой"));
        assert!(geometry.screws[3].correction_mm > 0.0);
        assert!(geometry.screws[3].action.contains("против часовой"));
        assert!(geometry.anomalies.is_empty());
    }

    #[test]
    fn raised_front_right_requires_lowering() {
        let points = grid(|x, _| x * 0.001);
        let geometry = analyze(&points);
        let front_right = geometry.screws.iter().find(|item| item.id == "FR").unwrap();
        assert!(front_right.correction_mm < 0.0);
        assert!(front_right.turns < 0.0);
        assert!(geometry.screws[0].reference);
    }

    #[test]
    fn lowered_front_right_requires_raising_despite_overall_plane_tilt() {
        let mut points = grid(|x, _| x * 0.001);
        points.insert((246, 6), -0.5);
        points.insert((246, 86), -0.4);
        let geometry = analyze(&points);
        let front_right = geometry.screws.iter().find(|item| item.id == "FR").unwrap();
        assert!(front_right.correction_mm > 0.0);
        assert!(front_right.turns > 0.0);
        assert!(front_right.action.contains("Поднять"));
        assert!(front_right.action.contains("против часовой"));
    }

    #[test]
    fn flat_and_dome_shapes_are_classified() {
        let flat = analyze(&grid(|_, _| -0.5));
        assert_eq!(flat.shape_class, "flat");
        let dome = analyze(&grid(|x, y| {
            -((x - 126.0).powi(2) + (y - 126.0).powi(2)) / 20000.0
        }));
        assert_eq!(dome.shape_class, "dome");
        assert!(dome.shape_r_squared >= 0.5);
    }

    #[test]
    fn outlier_is_flagged_but_source_is_never_changed() {
        let mut points = grid(|x, y| -0.5 + 0.001 * x - 0.001 * y);
        points.insert((166, 166), 1.0);
        let original = points[&(166, 166)];
        let geometry = analyze(&points);
        assert_eq!(points[&(166, 166)], original);
        assert!(
            geometry
                .anomalies
                .iter()
                .any(|item| (item.x, item.y) == (166, 166))
        );
        assert!(!geometry.screw_recommendations_reliable);
        let clean = analyze(&grid(|x, y| -0.5 + 0.001 * x - 0.001 * y));
        assert!(clean.anomalies.is_empty());
    }
}
