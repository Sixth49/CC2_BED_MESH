# Usage

## Workspace

The top bar shows printer status and provides language and theme controls. Both preferences take effect immediately and persist between launches. The connection and measurement forms stack in a narrow window.

## Automatic measurement

On the New measurement page, follow the discovery, connection, and start steps. The eye button next to the password shows and hides the entered text.

1. Open **New measurement**, select a profile or enter the printer IP address and password.
2. Connect and wait until the printer is idle.
3. Select an 11 × 11 or 4 × 4 grid, bed temperature and post-heating soak time.
4. Remove objects from the bed and click **Start leveling and recording**.
5. Confirm the start. The application records MQTT, loads the service G-code and starts leveling.
6. After a complete stable mesh and the printer returning to an idle state, recording can finish automatically. The map is then built automatically.

The 11 × 11 grid updates the built-in `default` mesh. The 4 × 4 grid is intended for diagnostics and does not execute `SAVE_CONFIG`.

## Manual recording

Click **Record manually**, then start auto-leveling from the printer screen. After completion, click **Finish and build bed map**. During manual recording, temperature and soak time are not added to the automatic name because the application does not know them.

> Cancelling recording does not stop the printer's physical calibration or heating.

## Bed map

Opening a bed map from a dump or after recording selects the combined “2D and 3D” view and starts at the top of the result.

- Both plots follow the selected theme. The height scale sits to the right on wide panels and below the plot on narrow panels.
- Drag to rotate the 3D surface; use the mouse wheel to zoom.
- Hover over a point to show X, Y and Z.
- Zoom the heatmap with the mouse wheel, pan by dragging, and reset with a double-click or the **Reset camera** button.
- A zoomed heatmap pans only within its own edges, so no empty space appears around it.
- Cell labels adapt their size to the window; when the map is small the colours remain and the exact values appear on hover.
- The view selector shows the heatmap, the 3D surface, or both. The statistics strip shows the range, minimum, maximum, mean, and point count for the active mode. Triangles mark extrema on the heatmap.
- **Absolute Z** shows source coordinates, not the machine zero.
- **Relative to mean** subtracts the measurement mean.
- **Shape without tilt** is the residual after subtracting the fitted tilt plane.

Tilt, anomalies, and estimated screw adjustments are always shown below the map. Suspicious points are flagged but not removed or corrected. If anomalies appear, repeat the measurement before adjusting the bed.

## Comparison

Select two different captures and click **Compare and show maps**. The difference is calculated as **second − first** for each common point. Separate maps and a difference map are available. The initial mode is **Absolute Z**.

## Captures and results

New automatic names contain the date, time, temperature, soak time and grid. Directories and source files are not renamed. Select a measurement from the library dropdown to build a map, rename the capture, open its folder, or use it for comparison.

The **Export** menu opens the result folder, HTML, or CSV. A map saves `mesh_grid.csv`, a detailed JSON report, PNG and HTML. HTML uses the Plotly CDN; built-in maps do not require the internet. Reopening an unchanged capture reuses the existing result without creating a duplicate.
