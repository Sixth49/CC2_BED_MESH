# Architecture

## Data flow

```mermaid
flowchart LR
    P[Elegoo CC2] -->|MQTT| C[capture.rs]
    C --> D[config_dump.jsonl]
    D --> M[mesh.rs]
    M --> G[geometry.rs]
    G --> O[output.rs]
    O --> R[CSV · JSON · PNG · HTML]
    M --> U[ui.rs + mesh_view.rs]
    U --> V[3D and heatmap]
```

The application subscribes to MQTT and stores messages with local timestamps. Analysis finds the most suitable contact phase, rejects service movements and checks the expected mesh for completeness. The source capture is not modified.

## Main modules

| Module | Responsibility |
|---|---|
| `capture.rs` | MQTT recording, metadata, automatic completion, library and timing statistics |
| `printer.rs` | Printer state, discovery and service G-code launch |
| `mesh.rs` | Contact recovery and mesh validation |
| `geometry.rs` | Plane, shape, anomalies and adjustment guidance |
| `core.rs` | Application paths, hashes and result reuse |
| `output.rs` | CSV, JSON, PNG and HTML |
| `profiles.rs` | Profiles and Windows DPAPI |
| `ui.rs` | Screen interface and background tasks |
| `mesh_view.rs` | Built-in 3D and 2D views |

## Storage and repeated analysis

The source capture's SHA-256 links it to the completed result. Reopening an unchanged file reuses the existing result. The `operation.json` metadata contains recording state, date, display name and known measurement parameters.

## Checks

`rust/tests/reference_grids.json` contains reference heights from the Python implementation. Unit and regression tests cover service lifts, boundary contacts, mesh completeness, geometry, comparison, profiles and result reuse.
