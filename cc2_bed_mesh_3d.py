#!/usr/bin/env python3
"""
cc2_bed_mesh_3d.py
-------------------
Extracts the Elegoo Centauri Carbon 2 bed-mesh height map from a captured
MQTT traffic dump (the JSONL file produced by cc2_mesh_sniffer.py, one
JSON object per line: {"ts":..., "topic":..., "payload":{...}}).

The CC2 doesn't publish a single "here's your mesh" message. Instead,
during Auto Bed Leveling it streams incremental gcode_move.x/y/z position
updates as it visits each probe point on the bed (a regular grid - 11x11 =
121 points on stock hardware). This script:

  1. Reconstructs the full (x, y, z) trajectory from the delta updates.
  2. Groups consecutive samples into "visits" to each distinct grid point.
  3. Within each visit, discards travel/retract heights and the periodic
     Z+2 mm service excursions (G1 Z2 F1200), then keeps the last real
     contact reading as the probed mesh height at that point.
  4. Auto-detects which machine_status.sub_status phase corresponds to
     the *full* mesh pass (the one that produces the most, most-regular
     grid points), so it isn't hardcoded to one firmware's status codes.
  5. Validates all 121 stock-grid coordinates and reports repeated visits.
  6. Renders 2D/3D maps, saves the grid as CSV, and writes a detailed JSON
     audit containing full-precision contacts and excluded service events.

Usage:
    python cc2_bed_mesh_3d.py cc2_raw_dump.jsonl

Output (next to the input file, or via --output-dir):
    mesh_grid.csv             - the height grid as plain numbers (mm)
    mesh_heatmap.png          - 2D top-down heatmap with values + peak-to-valley
    mesh_3d_interactive.html  - rotatable 3D surface (open in a browser)
    mesh_report.json          - grid validation and full-precision audit

Requirements:
    pip install numpy matplotlib
"""

import argparse
import json
import math
import statistics
import sys
from pathlib import Path

try:
    import numpy as np
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
except ImportError:
    sys.exit("Missing dependency. Install with: pip install numpy matplotlib")


CONTACT_THRESHOLD_MM = 1.5  # Z readings smaller than this (abs) are treated
                            # as "settled on the bed"; travel/retract moves
                            # on stock CC2 firmware are always >= 3mm.


SERVICE_SPEED_MM_MIN = 1200
SERVICE_MIN_JUMP_MM = 1.5
SERVICE_MAX_JUMP_MM = 2.5
SERVICE_RETURN_TOLERANCE_MM = 0.1
STOCK_GRID_AXIS = tuple(range(6, 247, 24))
EXPECTED_GRID = {(x, y) for x in STOCK_GRID_AXIS for y in STOCK_GRID_AXIS}


def load_events(path):
    """Replay the JSONL dump and reconstruct positions from delta updates.

    Speed belongs only to the current MQTT update; unlike X/Y/Z it is not
    carried forward. Line numbers and timestamps make every accepted or
    excluded reading traceable to the original dump.
    """
    state = {"x": None, "y": None, "z": None}
    cur_sub = None
    events = []

    with open(path, "r", encoding="utf-8") as f:
        for line_number, line in enumerate(f, 1):
            line = line.strip()
            if not line:
                continue
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            if not obj.get("topic", "").endswith("api_status"):
                continue
            payload = obj.get("payload")
            if not isinstance(payload, dict):
                continue
            result = payload.get("result", {})

            ms = result.get("machine_status")
            if isinstance(ms, dict) and "sub_status" in ms:
                cur_sub = ms["sub_status"]

            gm = result.get("gcode_move")
            if not isinstance(gm, dict):
                continue
            state.update({k: v for k, v in gm.items() if k in ("x", "y", "z")})
            x, y, z = state["x"], state["y"], state["z"]
            if x is None or y is None or z is None:
                continue
            events.append({
                "line": line_number,
                "ts": obj.get("ts"),
                "x": x,
                "y": y,
                "z": z,
                "sub_status": cur_sub,
                "speed": gm.get("speed"),
            })

    return events


def group_visits(events):
    """Group consecutive samples into visits to the same rounded X/Y point."""
    by_sub = {}
    last_key = None
    last_sub = None
    cur_visit = None

    for event in events:
        key = (round(event["x"]), round(event["y"]))
        sub = event["sub_status"]
        if key != last_key or sub != last_sub:
            cur_visit = {"gx": key[0], "gy": key[1], "zs": [], "events": []}
            by_sub.setdefault(sub, []).append(cur_visit)
            last_key = key
            last_sub = sub
        cur_visit["zs"].append(event["z"])
        cur_visit["events"].append(event)

    return by_sub


def event_record(event, reason=None):
    """Create a JSON-safe audit record without changing source precision."""
    record = {
        "line": event.get("line"),
        "ts": event.get("ts"),
        "z": event["z"],
        "speed": event.get("speed"),
    }
    if reason is not None:
        record["reason"] = reason
    return record


def analyze_visit(visit):
    """Return real contact events and excluded service events for one visit.

    During a service excursion, high/intermediate Z values are ignored until
    Z returns near the last real contact. If no return is observed, contacts
    from before the excursion remain valid. No smoothing is applied.
    """
    contacts = []
    excluded_service = []
    events = visit["events"]
    service_active = False
    reference_z = None

    for index, event in enumerate(events):
        z = event["z"]
        previous = events[index - 1] if index else None
        delta = z - previous["z"] if previous is not None else None
        service_start = (
            previous is not None
            and delta > 0.5
            and (
                event["speed"] == SERVICE_SPEED_MM_MIN
                or SERVICE_MIN_JUMP_MM <= delta <= SERVICE_MAX_JUMP_MM
            )
        )

        if service_start:
            service_active = True
            if contacts:
                reference_z = contacts[-1]["z"]
            elif abs(previous["z"]) < CONTACT_THRESHOLD_MM:
                reference_z = previous["z"]
            else:
                reference_z = None
            excluded_service.append(event_record(event, "service_start"))
            continue

        if service_active:
            if abs(z) >= CONTACT_THRESHOLD_MM:
                excluded_service.append(event_record(event, "service_high_z"))
                continue
            if (reference_z is not None
                    and abs(z - reference_z) <= SERVICE_RETURN_TOLERANCE_MM):
                service_active = False
                contacts.append(event)
            else:
                excluded_service.append(event_record(event, "service_waiting_for_return"))
            continue

        if abs(z) < CONTACT_THRESHOLD_MM:
            contacts.append(event)

    return contacts, excluded_service


def settled_contact_zs(visit):
    """Return only real contact heights for compatibility with grid extraction."""
    contacts, _ = analyze_visit(visit)
    return [event["z"] for event in contacts]


def extract_grid(visits):
    """Build a height map from the last real contact of each visit."""
    pts = {}
    for v in visits:
        contact_zs = settled_contact_zs(v)
        if not contact_zs:
            continue
        final_z = contact_zs[-1]
        key = (v["gx"], v["gy"])
        pts.setdefault(key, []).append(final_z)

    final = {k: statistics.mean(vals) for k, vals in pts.items()}
    return final


def looks_like_regular_grid(points_dict):
    """Score how 'grid-like' a set of points is: a real bed mesh forms a
    roughly regular rectangular grid, so #distinct_x * #distinct_y should
    be close to the number of points actually found."""
    if len(points_dict) < 9:  # smaller than 3x3 isn't a mesh pass
        return 0
    xs = sorted(set(k[0] for k in points_dict))
    ys = sorted(set(k[1] for k in points_dict))
    expected = len(xs) * len(ys)
    coverage = len(points_dict) / expected if expected else 0
    # Prefer phases with many points AND high grid coverage.
    return len(points_dict) * coverage


def find_best_mesh_phase(events):
    by_sub = group_visits(events)
    best_sub, best_points, best_score = None, None, -1
    for sub, visits in by_sub.items():
        pts = extract_grid(visits)
        score = looks_like_regular_grid(pts)
        if score > best_score:
            best_sub, best_points, best_score = sub, pts, score
    return best_sub, best_points


def format_coordinates(coordinates, limit=12):
    """Format a short, readable coordinate list for validation errors."""
    ordered = sorted(coordinates)
    text = ", ".join(f"({x}, {y})" for x, y in ordered[:limit])
    if len(ordered) > limit:
        text += f", ... (+{len(ordered) - limit} more)"
    return text


def build_mesh_report(source_path, events, sub, points):
    """Validate the stock 11x11 grid and build a full-precision audit report."""
    visits = group_visits(events)[sub]
    point_records = {}
    visits_without_contact = set()
    ignored_non_contact_visits = 0

    for visit in visits:
        key = (visit["gx"], visit["gy"])
        contacts, excluded_service = analyze_visit(visit)
        if not contacts:
            if key in EXPECTED_GRID:
                visits_without_contact.add(key)
            else:
                ignored_non_contact_visits += 1
            continue

        record = point_records.setdefault(key, {
            "x": key[0],
            "y": key[1],
            "z": None,
            "visit_count": 0,
            "contacts": [],
            "excluded_service_events": [],
        })
        record["visit_count"] += 1
        record["contacts"].extend(event_record(event) for event in contacts)
        record["excluded_service_events"].extend(excluded_service)

    for key, record in point_records.items():
        record["z"] = points[key]

    actual_keys = set(points)
    missing = EXPECTED_GRID - actual_keys
    extra = actual_keys - EXPECTED_GRID
    nonfinite = {key for key, value in points.items() if not math.isfinite(value)}
    errors = []
    if missing:
        errors.append(f"missing {len(missing)} points: {format_coordinates(missing)}")
    if extra:
        errors.append(f"unexpected {len(extra)} points: {format_coordinates(extra)}")
    if nonfinite:
        errors.append(f"non-finite Z values: {format_coordinates(nonfinite)}")
    if errors:
        raise ValueError("Invalid stock 11x11 mesh; " + "; ".join(errors))

    records = list(point_records.values())
    values = list(points.values())
    phase_events = [event for visit in visits for event in visit["events"]]
    service_count = sum(
        event["reason"] == "service_start"
        for record in records
        for event in record["excluded_service_events"]
    )
    revisited = [
        {"x": record["x"], "y": record["y"], "visit_count": record["visit_count"]}
        for record in records if record["visit_count"] > 1
    ]

    return {
        "schema_version": 1,
        "source": {
            "dump": str(Path(source_path).resolve()),
            "position_samples": len(events),
            "sub_status": sub,
            "pass_start": phase_events[0].get("ts") if phase_events else None,
            "pass_end": phase_events[-1].get("ts") if phase_events else None,
        },
        "grid": {
            "expected_rows": len(STOCK_GRID_AXIS),
            "expected_columns": len(STOCK_GRID_AXIS),
            "expected_axis": list(STOCK_GRID_AXIS),
            "actual_rows": len({key[1] for key in actual_keys}),
            "actual_columns": len({key[0] for key in actual_keys}),
            "point_count": len(points),
            "complete": True,
            "missing_coordinates": [],
            "unexpected_coordinates": [],
            "nonfinite_coordinates": [],
            "revisited_coordinates": revisited,
            "visits_without_contact": [
                {"x": x, "y": y} for x, y in sorted(visits_without_contact)
            ],
            "ignored_non_contact_visits": ignored_non_contact_visits,
        },
        "filter": {
            "contact_threshold_mm": CONTACT_THRESHOLD_MM,
            "service_speed_mm_min": SERVICE_SPEED_MM_MIN,
            "service_min_jump_mm": SERVICE_MIN_JUMP_MM,
            "service_max_jump_mm": SERVICE_MAX_JUMP_MM,
            "service_return_tolerance_mm": SERVICE_RETURN_TOLERANCE_MM,
            "selection": "last real contact per visit; arithmetic mean across repeated visits",
        },
        "summary": {
            "z_min_mm": min(values),
            "z_max_mm": max(values),
            "peak_to_valley_mm": max(values) - min(values),
            "visit_count": sum(record["visit_count"] for record in records),
            "accepted_contact_count": sum(len(record["contacts"]) for record in records),
            "excluded_service_event_count": sum(
                len(record["excluded_service_events"]) for record in records
            ),
            "service_excursion_count": service_count,
            "points_with_service_excursions": sum(
                bool(record["excluded_service_events"]) for record in records
            ),
        },
        "points": records,
    }


def to_arrays(points_dict):
    xs = sorted(set(k[0] for k in points_dict))
    ys = sorted(set(k[1] for k in points_dict))
    grid = np.full((len(ys), len(xs)), np.nan)
    for (x, y), z in points_dict.items():
        grid[ys.index(y), xs.index(x)] = z
    return np.array(xs), np.array(ys), grid


def plot_heatmap(xs, ys, grid, out_path, relative=False):
    if relative:
        grid = grid - np.nanmean(grid)
    finite = grid[~np.isnan(grid)]
    peak_to_valley = finite.max() - finite.min()
    color_limit = float(np.max(np.abs(finite))) if relative else None

    fig, ax = plt.subplots(figsize=(8, 7))
    im = ax.imshow(grid, cmap="coolwarm", origin="lower",
                    extent=[xs.min(), xs.max(), ys.min(), ys.max()],
                    aspect="equal", vmin=-color_limit if relative else None,
                    vmax=color_limit if relative else None)
    for j, y in enumerate(ys):
        for i, x in enumerate(xs):
            val = grid[j, i]
            if not np.isnan(val):
                ax.text(x, y, f"{val:.2f}", ha="center", va="center", fontsize=6)
    title = "Deviation from mean (zero = average bed)" if relative else "Absolute Z coordinates"
    ax.set_title(
        f"Elegoo Centauri Carbon 2 - {title}\n"
        f"Min: {finite.min():.3f}  Max: {finite.max():.3f}  "
        f"Peak-to-valley: {peak_to_valley:.3f} mm"
    )
    ax.set_xlabel("X (mm)")
    ax.set_ylabel("Y (mm)")
    fig.colorbar(im, ax=ax, label="Z offset (mm)")
    fig.tight_layout()
    fig.savefig(out_path, dpi=150)
    plt.close(fig)


PLOTLY_HTML_TEMPLATE = """<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<title>CC2 Bed Mesh (3D)</title>
<meta name="viewport" content="width=device-width, initial-scale=1">
<script src="https://cdnjs.cloudflare.com/ajax/libs/plotly.js/2.27.0/plotly.min.js"></script>
<style>
  body {{ margin:0; font-family: -apple-system, Segoe UI, Roboto, sans-serif;
         background:#f8f9fb; color:#1a1a1a; }}
  @media (prefers-color-scheme: dark) {{
    body {{ background:#14161a; color:#eaecef; }}
  }}
  .wrap {{ max-width: 1000px; margin: 0 auto; padding: 20px 16px 40px; }}
  .stats {{ display:flex; gap:12px; flex-wrap:wrap; margin: 10px 0 16px; }}
  .stat {{ background: rgba(128,128,128,0.1); border-radius: 10px;
           padding: 8px 14px; font-size: 0.85rem; }}
  .stat b {{ font-size: 1rem; }}
  #plot {{ width: 100%; height: 620px; }}
  .hint {{ color:#8a8f98; font-size:0.85rem; text-align:center; margin-top:10px; }}
</style>
</head>
<body>
<div class="wrap">
  <h2>Elegoo Centauri Carbon 2 &mdash; Сетка стола / Bed mesh (3D)</h2>
  <div class="stats">
    <div class="stat">Min: <b>{zmin:.3f} mm</b></div>
    <div class="stat">Max: <b>{zmax:.3f} mm</b></div>
    <div class="stat">Peak-to-valley: <b>{ptv:.3f} mm</b></div>
  </div>
  <div id="plot"></div>
  <p class="hint">Drag to rotate &middot; scroll to zoom &middot; right-drag to pan</p>
</div>
<script>
const xs = {xs_json};
const ys = {ys_json};
const z = {z_json};
const zeroPlane = z.map(row => row.map(() => 0));
const isDark = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches;

Plotly.newPlot('plot', [
  {{
    type: 'surface', x: xs, y: ys, z: z,
    colorscale: 'RdBu', reversescale: true,
    colorbar: {{ title: 'mm' }},
    name: 'Bed mesh'
  }},
  {{
    type: 'surface', x: xs, y: ys, z: zeroPlane,
    opacity: 0.25,
    colorscale: [[0, 'rgb(160,160,160)'], [1, 'rgb(160,160,160)']],
    showscale: false,
    hoverinfo: 'skip',
    name: 'Zero plane'
  }}
], {{
  paper_bgcolor: isDark ? '#1c1f26' : '#f8f9fb',
  plot_bgcolor: isDark ? '#1c1f26' : '#f8f9fb',
  font: {{ color: isDark ? '#eaecef' : '#1a1a1a' }},
  margin: {{ l:0, r:0, t:10, b:0 }},
  scene: {{
    xaxis: {{ title: 'X (mm)' }}, yaxis: {{ title: 'Y (mm)' }}, zaxis: {{ title: 'Z (mm)' }},
    aspectratio: {{ x:1, y:1, z:0.35 }}
  }}
}}, {{responsive: true, displaylogo: false}});
</script>
</body>
</html>
"""


def save_interactive_html(xs, ys, grid, out_path, relative=False):
    import json as _json
    if relative:
        grid = grid - np.nanmean(grid)
    z_list = [[None if np.isnan(v) else round(float(v), 4) for v in row] for row in grid]
    finite = grid[~np.isnan(grid)]
    html = PLOTLY_HTML_TEMPLATE.format(
        xs_json=_json.dumps([int(x) for x in xs]),
        ys_json=_json.dumps([int(y) for y in ys]),
        z_json=_json.dumps(z_list),
        zmin=finite.min(),
        zmax=finite.max(),
        ptv=finite.max() - finite.min(),
    )
    if relative:
        html = html.replace(
            "Сетка стола / Bed mesh (3D)",
            "Отклонения от среднего уровня / Deviations (zero = mean)",
        )
    with open(out_path, "w", encoding="utf-8") as f:
        f.write(html)


def save_csv(xs, ys, grid, out_path):
    with open(out_path, "w", encoding="utf-8") as f:
        f.write("y\\x," + ",".join(str(x) for x in xs) + "\n")
        for j, y in enumerate(ys):
            row = ",".join(f"{v:.4f}" if not np.isnan(v) else "" for v in grid[j])
            f.write(f"{y},{row}\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", help="Path to cc2_raw_dump.jsonl")
    parser.add_argument("--output-dir", default=None,
                         help="Where to write outputs (default: alongside input)")
    args = parser.parse_args()

    in_path = Path(args.input)
    out_dir = Path(args.output_dir) if args.output_dir else in_path.parent

    print(f"[+] Loading {in_path} ...")
    events = load_events(in_path)
    print(f"[+] Reconstructed {len(events)} position samples")

    sub, points = find_best_mesh_phase(events)
    if not points or len(points) < 9:
        sys.exit("[!] Could not find a plausible bed-mesh grid in this dump. "
                  "Make sure the capture covers a full Auto Bed Leveling run.")

    try:
        report = build_mesh_report(in_path, events, sub, points)
    except ValueError as exc:
        sys.exit(f"[!] Mesh validation failed: {exc}")

    xs = sorted(set(k[0] for k in points))
    ys = sorted(set(k[1] for k in points))
    print(f"[+] Best mesh phase: sub_status={sub}, "
          f"{len(points)} points, grid {len(xs)}x{len(ys)}")
    print(f"[+] Grid validation passed; service excursions excluded: "
          f"{report['summary']['service_excursion_count']}")

    xs_arr, ys_arr, grid = to_arrays(points)
    out_dir.mkdir(parents=True, exist_ok=True)

    csv_path = out_dir / "mesh_grid.csv"
    heatmap_path = out_dir / "mesh_heatmap.png"
    interactive_path = out_dir / "mesh_3d_interactive.html"
    report_path = out_dir / "mesh_report.json"

    save_csv(xs_arr, ys_arr, grid, csv_path)
    plot_heatmap(xs_arr, ys_arr, grid, heatmap_path)
    save_interactive_html(xs_arr, ys_arr, grid, interactive_path)
    with report_path.open("w", encoding="utf-8") as f:
        json.dump(report, f, ensure_ascii=False, indent=2)

    finite = grid[~np.isnan(grid)]
    print(f"[+] Z range: {finite.min():.3f} .. {finite.max():.3f} mm "
          f"(peak-to-valley: {finite.max() - finite.min():.3f} mm)")
    print(f"[+] Saved: {csv_path}")
    print(f"[+] Saved: {heatmap_path}  (peak-to-valley annotated in title)")
    print(f"[+] Saved: {interactive_path}  (open in a browser to rotate/zoom)")
    print(f"[+] Saved: {report_path}  (full-precision contacts and exclusions)")


if __name__ == "__main__":
    main()
