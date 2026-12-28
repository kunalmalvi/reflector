# CI

- macOS checks run only for a new major version (X.0.0), or when a run is started by hand with "macos" ticked. macOS runners queue long and hold up every other result. `.github/plan.py` decides this; do not add macOS jobs that run on every pull request.
- The one macOS build job always runs, because it produces the macOS binaries users download.
- Merge on green Linux and Windows results.
