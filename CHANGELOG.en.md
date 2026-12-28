# Changelog

The project uses [Semantic Versioning](https://semver.org/).

## [2.5.1] — 2026-12-28

- The library uses a scrollable dropdown to select measurements. Help sections are fully expanded.
- Added connection step guidance and a password visibility button.
- Bed geometry and screw recommendations remain visible below the map.
- Aligned paired measurement, library, and comparison panels. Opening a new bed map selects “2D and 3D” and resets the result scroll position.
- The heatmap and 3D surface follow the interface theme. The height scale sits beside each plot when enough space is available.
- Redesigned the measurement setup, dump library, and map workspace. Added a light theme, a plot view selector, and statistics for the active mode.
- The interface, PNG labels, and HTML reports are available in Russian and English. The interface language switches immediately and is saved between launches.

## [2.5.0] — 2026-12-10

### Added

- Heatmap zoom and pan with the mouse wheel and dragging, reset by double-click or the **Сбросить камеру** button.
- Heatmap cell labels adapt their size and format to the window, so values stay readable below 2K; exact X, Y and Z appear on hover.
- The interface scales proportionally to the display resolution against a 2560 × 1440 design size; the window opens maximized on smaller screens.
- Displays larger than 2560 × 1440 keep the design size: buttons and text are not enlarged, and the extra room goes to the map and table.

### Fixed

- Panning a zoomed heatmap no longer drifts into empty space: movement is clamped to the map edges and keeps the grabbed point under the cursor.
- The mouse wheel scrolls the page when the heatmap or 3D surface zoom is already at its limit.
- The window no longer blinks when moved between monitors of different resolution or when the resolution changes: the scale is applied once the display settles, and the monitor's physical size is computed without a one-frame error.

## [2.4.1] — 2026-12-09

### Added

- Native Rust Windows application with MQTT capture and map building in one process.
- Automatic leveling with 11 × 11 and 4 × 4 grids, bed temperature and soak time.
- Automatic completion after receiving a complete stable mesh and the printer returning to an idle state.
- Interactive 3D surface and heatmap, absolute-Z, relative and untilted-shape modes.
- Comparison of two measurements with point-by-point differences and separate maps.
- Plane, shape and suspicious-point assessment without changing source values.
- CSV, JSON, PNG and HTML export, plus reuse of existing results.
- Printer profiles with password encryption through Windows DPAPI.
- Dump sorting and renaming, and readable automatic names for new measurements.
- Remaining-time estimation based on completed measurements and soak time.
- Reference and regression tests for mesh recovery and geometry.

### Changed

- Comparison opens in absolute-Z mode by default.
- The 3D map and heatmap heights are aligned.
- **Новый замер** is the initial application page; the separate overview screen was removed.
- The repository was prepared as a standalone Rust project with documentation and an EXE release.

[2.5.0]: https://github.com/Sixth49/CC2_BED_MESH/releases/tag/v2.5.0
[2.4.1]: https://github.com/Sixth49/CC2_BED_MESH/releases/tag/v2.4.1
