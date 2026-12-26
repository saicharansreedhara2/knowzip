# Contributing to KnowZIP

Thank you for helping. The most valuable contributions right now are **hands-on testing on systems the author does not have** (Windows, Linux, Intel Macs, NVIDIA/AMD/Intel GPUs, screen readers) and **fixes for whatever that testing turns up**. Bug reports, suggestions and ideas are welcome too, rough ones included.

## Reporting a bug or a test result
Open a GitHub issue (templates are provided) with:
- operating system and version, computer model, GPU
- how you installed (`pip3 install knowzip`, built the desktop app, `cargo install`)
- the output of `knowzip hardware`
- the steps you took, what you expected, what happened (screenshots and error text help)

A report that something **works** is useful too, especially for GPU options and other platforms.

Security problems: do not open a public issue; see `docs/security.md`.

## Sending a pull request
1. Fork, branch, and keep the change focused.
2. Build and test:
   ```bash
   cargo test --workspace --exclude knowzip-security-tests
   cargo test --release -p knowzip-security-tests            # fuzzing and attack tests
   (cd apps/desktop/ui-tests && npm install && npm test)     # interface and accessibility tests
   cargo clippy --workspace --all-targets -- -D warnings
   cargo deny check
   ```
   Tests that need a downloaded model skip themselves when it is missing.
3. Add a test for what you fixed when you can. Platform-specific fixes that cannot be tested in automation: say how you tested them and on what.
4. Explain *what was wrong and how you know it is fixed* in the pull request.

## Ground rules
- **Privacy first:** nothing may send a user's files, questions or answers anywhere, and downloads must show their size and be confirmed first.
- **Untrusted input:** treat every ZIP and every file inside it as hostile. No `unsafe` code (every crate forbids it).
- **Honest wording:** user-facing text and docs say what was actually tested. Do not claim a platform or GPU works until someone has run it.
- **Plain language:** user-facing text should be understandable by non-experts. No em dashes in user-facing text.

Where things live: see the project layout in `README.md`, `docs/architecture.md` and `docs/development.md`. GPU status is tracked in `docs/acceleration.md`.

By contributing you agree that your contribution is licensed under the project's MIT license.
