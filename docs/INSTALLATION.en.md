# Installation

## Ready-to-run application

1. On the printer, enable `Settings → Network → LAN Only Mode → ON`.
2. Make sure the computer with 64-bit Windows 10/11 and the printer are on the same local network.
3. Download `CC2-Bed-Mesh.exe` from the [latest release](https://github.com/Sixth49/CC2_BED_MESH/releases/latest).
4. Place the EXE in a separate writable folder and run it.

Python, PyInstaller and additional libraries are not required. Windows may show SmartScreen because the application is not digitally signed.

Data is created next to the EXE:

```text
dumps/                    Source MQTT captures and metadata
results/                  Maps, comparisons and exported reports
logs/                     Operation logs
settings.json             Optional printer profiles
measurement_timings.json  Duration statistics for completed measurements
```

## Building from source

Stable Rust with the `stable-x86_64-pc-windows-msvc` toolchain and Visual Studio Build Tools with the **Desktop development with C++** workload are required.

```bat
git clone https://github.com/Sixth49/CC2_BED_MESH.git
cd CC2_BED_MESH\rust
cargo test
cargo build --release
```

The result is `rust\target\release\cc2-bed-mesh.exe`. The `.cargo/config.toml` configuration enables static CRT linking.

## Updating

Close the application and replace the EXE with the file from the new release. Do not delete `dumps/`, `results/` or `settings.json` if you want to keep data and profiles. Check the release notes before updating.
