# CI

- macOS checks run only for a new major version (X.0.0), or when a run is started by hand with "macos" ticked. macOS runners queue long and hold up every other result. `.github/plan.py` decides this; do not add macOS jobs that run on every pull request.
- The macOS build job runs only when `src/`, `Cargo.toml` or `Cargo.lock` change, because it produces the macOS binaries users download.
- Documentation alone does not run CI. Do not add jobs that repeat work another job does: build once and share the artifact.
- Merge on green Linux and Windows results.
