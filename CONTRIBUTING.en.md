# Contributing

Thank you for your interest in CC2 Bed Mesh. Before you start, read `AGENTS.md` and `DESIGN.md`.

## Bug reports

Create an issue and include:

- the application and Windows versions;
- the printer model and selected grid;
- steps to reproduce the problem;
- the expected and actual result;
- the error text or the relevant log excerpt.

Do not attach passwords, `settings.json` or unreviewed captures. Remove the IP address and other local-network details before submitting.

## Code changes

1. Create a separate branch from `main`.
2. Make one small, focused change.
3. Add or update tests for the changed behavior.
4. From the `rust` directory, run:

```bat
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
cargo build --release
```

5. Update the documentation and both language versions of the README when the user scenario changes.
6. Open a pull request describing the behavior before and after the change, the checks performed and any limitations.

Do not include local builds, captures, logs or confidential data in commits.

## Documentation and images

Keep the established style. Screenshots must be taken from the real current version, contain no personal data and include alt text. Do not create demonstrations of features that do not exist.
