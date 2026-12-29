# Development

## Setup
Rust 1.89 or newer (stable, via rustup; file locking needs 1.89). `cmake` and a C++ toolchain are only needed for the in-process llama.cpp backend. Node 22 is only needed for the UI tests. On Linux the desktop crate needs the Tauri 2 libraries (`libwebkit2gtk-4.1-dev` and friends, see `.github/workflows/ci.yml`).

## Everyday commands
```
cargo test --workspace --exclude knowzip-security-tests   # about 210 tests
cargo clippy --workspace --all-targets                    # must be warning-free
cargo test --release -p knowzip-security-tests            # fuzzers, bombs, hostile catalogs, scaling, large archives
(cd apps/desktop/ui-tests && npm install && npm test)     # UI smoke tests (jsdom, fake backend)
cargo run -p knowzip-cli -- build <folder> out.zip --embed
cargo run -p knowzip-desktop --features metal             # desktop app (macOS GPU); --features llama elsewhere
```
Features: `llama` (in-process llama.cpp, needs cmake), `metal` (llama + Apple GPU) on `knowzip-inference`, the CLI and the desktop app.

## Models for local testing
Tests that need a model skip themselves when it is absent. The embedding model lives in `~/.cache/knowzip/models/multilingual-e5-small-int8` (`knowzip models download multilingual-e5-small-int8`). For generation tests set `KNOWZIP_TEST_GGUF` to a GGUF file, or have Ollama's `qwen3:0.6b` installed.

## Fuzzing and attack tests
`tests/security`: mutation fuzzers (seeded and reproducible; failing inputs are saved to `target/fuzz-failures/`), crafted attacks, scaling and large-archive tests. `KZ_FUZZ_ITERS=3000 cargo test -p knowzip-security-tests --test fuzz_extractors` runs a longer campaign. A watchdog aborts the run if any single case exceeds its time limit, so a hang fails loudly.

## Evaluation
```
cargo run --release -p knowzip-eval -- --distractors 400 --report benchmarks/retrieval/results/x.json
cargo run --release --features metal -p knowzip-eval -- --distractors 400 --answers --gguf <model.gguf>
```
See `docs/evaluation.md` for what is measured and how to read it. Change defaults only with numbers from this harness, and test on a crowded corpus: results on tiny corpora reversed twice.

## Dependencies
`ort` is a release candidate and `llama-cpp-2` is pinned to an exact version (both are pre-1.0 and change often); `tokenizers` is pinned to the 0.23 line. `cargo deny check` (config in `deny.toml`) audits licenses and advisories. The model catalogue (`crates/model-manager/src/catalog.json`) is generated from the publishers' repositories and needs refreshing from time to time.

## Licenses and notices
`cargo deny check` enforces the allowed-license list and checks for known security advisories (CI job `deny`). Before shipping binaries, generate the full dependency license text with `cargo about generate about.hbs > THIRD_PARTY_LICENSES.html` and ship it with `LICENSE` and `THIRD_PARTY_NOTICES.md`.

## Releases
The pip package (`python/`, built with maturin) ships the compiled `knowzip` command as a wheel: `cd python && pip install maturin && maturin build --release --features metal` (macOS Apple silicon; drop `--features` elsewhere), then `pip3 install dist/*.whl` in a fresh virtualenv to test. PyPI currently holds only the 0.0.1 name-reserving placeholder. Publishing a GitHub release runs `.github/workflows/publish.yml` through PyPI Trusted Publishing (no token). Bump `python/pyproject.toml` before each release. The desktop app is built with `cargo tauri build --features metal --bundles app` (see `docs/desktop.md`).
