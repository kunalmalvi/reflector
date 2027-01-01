# Contributing to Reflector

Thank you for helping. Small fixes and large features are both welcome.

## Ways to help

- **Try a beta harness** (Cursor, Devin, Augment, Amp, Factory Droid, and the Kiro IDE) and [report what happens](https://github.com/kunalmalvi/reflector/issues/new?template=harness_report.yml). Nobody has been able to run these yet.
- **Report a bug** with the [bug template](https://github.com/kunalmalvi/reflector/issues/new?template=bug_report.yml). The output of `/reflector report` or `reflector doctor` helps a lot. Check it for anything private first.
- **Improve detection.** A correction that Reflector missed, or a normal message it mistook for one, is a great test case.
- **Improve the docs.**

For larger changes, please open an issue first so we can agree on the approach.

## Set up

You need Rust 1.89 or newer and Python 3.

```bash
git clone https://github.com/kunalmalvi/reflector
cd reflector
cargo test
```

## Before you open a pull request

```bash
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
python3 scripts/smoke.py
```

- Add a test for every behaviour change.
- Update `README.md` and `CHANGELOG.md` when users will notice the change.
- Do not commit `dist/`. Maintainers build the programs from CI.
- Keep changes focused. One topic per pull request.

## Principles

- **Never block the agent.** Hooks exit successfully even when something goes wrong.
- **Stay local.** No network calls and no telemetry.
- **Redact before writing.** Anything stored goes through `redact()`.
- **Keep the user's settings.** `install` adds only its own entries, and `uninstall` removes only those.

## The instruction detector

A small model inside the program tells standing instructions from other messages. It learns from `data/intent/train.tsv` (`1` for an instruction or `0`, a tab, the message):

```bash
cargo run --release --example train_intent           # rewrites src/intent.bin
cargo test --release --test intent -- --nocapture    # prints the figures
```

Add lines to `train.tsv`, never to `test.tsv` or `test-more.tsv`, which only score it. A message it gets wrong is a welcome report.

## Adding a harness

[`.claude/CLAUDE.md`](.claude/CLAUDE.md) describes the architecture. In short:

1. Add the entry, with what the harness allows, in `src/harness.rs`.
2. Add its configuration files in `src/install.rs`.
3. Record real hook payloads in `tests/harness.rs`.
4. Add it to `tests/e2e/harnesses.py` and, in `.github/plan.py`, how CI installs it.

To run one harness end to end (with its CLI installed):

```bash
cargo build --release
E2E_REFLECTOR=target/release/reflector python3 tests/e2e/harnesses.py <name>
```

To measure it with a real model (26 messages, which cost credits), install Kiro CLI, set `KIRO_API_KEY` and run `python3 tests/e2e/live.py`. Maintainers can also run the `Live model` workflow, which reads the key from a repository secret.

## Continuous integration

Pull requests run on Linux, Windows and macOS. A change to documentation alone runs nothing.

## Releases

Maintainers bump the version in `Cargo.toml` and both plugin manifests, run CI, copy the built programs into `dist/` with `scripts/vendor.sh`, merge, and publish a GitHub release.

By contributing you agree that your work is released under the [MIT license](LICENSE) and that you follow the [Code of Conduct](CODE_OF_CONDUCT.md).
