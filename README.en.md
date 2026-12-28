<div align="center">
  <img src="assets/cc2-bed-mesh-icon.png" width="76" alt="CC2 Bed Mesh logo">

  # CC2 Bed Mesh

  **Bed mesh recording, visualization and comparison for Elegoo Centauri Carbon 2**

  Capture the printer's auto-leveling data over MQTT and turn it into an interactive 3D surface, a heatmap and a repeatable measurement report — in one Windows application.

  [Русская версия](README.md)

  [![Release](https://img.shields.io/badge/release-2.5.1-6ea8fe)](https://github.com/Sixth49/CC2_BED_MESH/releases/latest)
  [![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4)](https://github.com/Sixth49/CC2_BED_MESH/releases/latest)
  [![Rust](https://img.shields.io/badge/Rust-stable-orange)](rust/Cargo.toml)
  [![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

  **[Download for Windows](https://github.com/Sixth49/CC2_BED_MESH/releases/latest)** · [Quick start](#quick-start) · [Documentation](#documentation)

  <img src="assets/screenshots/bed-mesh-overview.png" alt="An 11 × 11 bed map with a 3D surface, heatmap, and measurement statistics in the dark theme">
</div>

## Why CC2 Bed Mesh

The printer does not expose its measured mesh as one convenient document. CC2 Bed Mesh records the coordinate stream during auto-leveling, identifies bed contacts, rejects service movements and builds a usable map without requiring Python or a separate analysis script.

The application is intended for CC2 owners who want to inspect bed geometry, compare repeat measurements and keep the original capture for later analysis.

## Features

- **Automatic or manual capture** — start leveling from the application or from the printer screen.
- **11 × 11 and 4 × 4 grids** — a full 121-point mesh or a faster 16-point diagnostic run.
- **Controlled warm-up** — configurable bed temperature and soak time.
- **Interactive maps** — rotate and zoom the 3D surface; zoom, pan and inspect every heatmap cell. The layout adapts to the available window width.
- **Three views** — absolute Z, deviation from the mean, and shape with the fitted tilt removed.
- **Measurement comparison** — separate maps and point-by-point “second − first” differences.
- **Local reports** — CSV, JSON, PNG and interactive HTML output.
- **Multiple printer profiles** — optional password encryption with Windows DPAPI.

## Light and dark themes

![The same 11 × 11 bed map with measurement statistics and bed geometry in the light theme](assets/screenshots/bed-mesh-light.png)

Theme and language controls are in the top bar, and both preferences persist between launches. Both screenshots were supplied by a user and show the same measurement in different themes.

Comparison opens in **Absolute Z** mode by default.

## Quick start

### Requirements

- 64-bit Windows 10 or 11.
- Elegoo Centauri Carbon 2 connected to the same local network.
- **LAN Only Mode** enabled on the printer: `Settings → Network → LAN Only Mode → ON`.
- The printer IP address and LAN password.

### Run the application

1. Download **`CC2-Bed-Mesh.exe`** from the [latest release](https://github.com/Sixth49/CC2_BED_MESH/releases/latest).
2. Place it in a separate writable folder and run it. Python and additional runtimes are not required.
3. Open **New measurement**, select a saved printer or enter its IP address and password, then connect.
4. Choose the grid, temperature and soak time. Click **Start leveling and recording** and confirm.
5. Wait for the complete grid. The application can stop recording automatically and build the map.

To start leveling on the printer instead, choose **Record manually** before starting it from the printer screen.

> **Safety:** remove models and foreign objects from the bed before leveling. Cancelling capture does not stop the printer's physical calibration or heating. A standard 11 × 11 run updates the printer's saved `default` mesh; the 4 × 4 diagnostic run does not.

### Build from source

Install stable Rust for `x86_64-pc-windows-msvc` and Visual Studio Build Tools with the C++ desktop workload. Then run:

```bat
cd rust
cargo test
cargo build --release
```

The executable is created at `rust\target\release\cc2-bed-mesh.exe`.

## Data and privacy

The application creates `dumps/`, `results/`, `logs/` and optional profile data next to the EXE. Captures remain available for later analysis and receive readable names containing the date, time and known measurement parameters.

Do not publish `settings.json`, captures or logs without reviewing them: they can contain device and local-network details. Profile passwords are encrypted with Windows DPAPI when profile saving is enabled.

## Documentation

- [Installation](docs/INSTALLATION.en.md)
- [Usage and reports](docs/USAGE.en.md)
- [Architecture](docs/ARCHITECTURE.en.md)
- [Troubleshooting](docs/TROUBLESHOOTING.en.md)
- [Changelog](CHANGELOG.en.md)
- [Contributing](CONTRIBUTING.en.md)
- [Security](SECURITY.en.md)

## Project status

This is an independent community tool, not official Elegoo software. The current release is a native Rust application for Windows. The analysis pipeline is covered by reference-grid and regression tests.

## Origin

CC2 Bed Mesh is based on [cc2-bed-mesh-sniffer](https://github.com/Sixth49/cc2-bed-mesh-sniffer), the earlier Python version for bed-map capture and analysis.

## License

Distributed under the [MIT License](LICENSE).
