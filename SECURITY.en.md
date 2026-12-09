# Security

## Supported version

Security fixes are prepared for the current release from the `main` branch. The version is listed in `rust/Cargo.toml` and on the Releases page.

## Reporting a vulnerability

Contact the repository owner through GitHub without publishing confidential details in public discussions. Describe the affected version, reproduction scenario and possible impact. Do not include live passwords or tokens.

## Local data

- `settings.json` can contain the printer IP address and encrypted profile passwords.
- Captures and logs can contain device and local-network details.
- Do not send these files to issues, pull requests or releases without reviewing them first.
- Saved passwords are protected by the current user's Windows DPAPI; this does not replace protection of the Windows account.

## Safe printer operation

Remove objects from the bed before automatic leveling. Cancelling capture in the application does not stop the printer calibration or heating. A standard 11 × 11 measurement updates the saved `default` mesh; the diagnostic 4 × 4 run does not execute `SAVE_CONFIG`.
