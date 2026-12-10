# Usage

## Automatic measurement

1. Open **Новый замер**, select a profile or enter the printer IP address and password.
2. Connect and wait until the printer is idle.
3. Select an 11 × 11 or 4 × 4 grid, bed temperature and post-heating soak time.
4. Remove objects from the bed and click **Запустить выравнивание и запись**.
5. Confirm the start. The application records MQTT, loads the service G-code and starts leveling.
6. After a complete stable mesh and the printer returning to an idle state, recording can finish automatically. The map is then built automatically.

The 11 × 11 grid updates the built-in `default` mesh. The 4 × 4 grid is intended for diagnostics and does not execute `SAVE_CONFIG`.

## Manual recording

Click **Только запись вручную**, then start auto-leveling from the printer screen. After completion, click **Завершить и построить карту**. During manual recording, temperature and soak time are not added to the automatic name because the application does not know them.

> Cancelling recording does not stop the printer's physical calibration or heating.

## Bed map

- Drag to rotate the 3D surface; use the mouse wheel to zoom.
- Hover over a point to show X, Y and Z.
- Zoom the heatmap with the mouse wheel, pan by dragging, and reset with a double-click or the **Сбросить камеру** button.
- A zoomed heatmap pans only within its own edges, so no empty space appears around it.
- Cell labels adapt their size to the window; when the map is small the colours remain and the exact values appear on hover.
- The interface targets 2560 × 1440: smaller screens scale it down proportionally, while larger screens keep the button and text size and show more of the map and table; the window opens maximized on smaller screens.
- **Абсолютные Z** shows source coordinates, not the machine zero.
- **Относительно среднего** subtracts the measurement mean.
- **Форма без наклона** is the residual after subtracting the fitted tilt plane.

Screw guidance is an aid, not automatic adjustment. Suspicious points are flagged but not removed or corrected. If anomalies appear, repeat the measurement before adjusting the bed.

## Comparison

Select two different captures and click **Сравнить и показать карты**. The difference is calculated as **second − first** for each common point. Separate maps and a difference map are available. The initial mode is **Абсолютные Z**.

## Captures and results

New automatic names contain the date, time, temperature, soak time and grid. Directories and source files are not renamed. A manual name can be changed in the library.

A map saves `mesh_grid.csv`, a detailed JSON report, PNG and HTML. HTML uses the Plotly CDN; built-in maps do not require the internet. Reopening an unchanged capture reuses the existing result without creating a duplicate.
