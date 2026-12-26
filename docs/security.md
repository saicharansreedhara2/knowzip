# Security

KnowZIP opens ZIP files that someone else made, so almost everything it reads is untrusted: the ZIP structure, every file inside, the knowledge layer a ZIP carries (manifest, integrity data, SQLite catalog, vectors), and the text a language model writes about it. Everything runs on your computer; the only network use is model downloads you confirm.

## What is protected, and how it was tested

| Threat | Protection | Evidence |
|---|---|---|
| Path traversal (ZIP Slip), absolute paths, drive letters, backslash tricks, NUL bytes | Every entry name is normalized and validated before use; extraction re-checks the final path and canonicalized parent; existing files are never overwritten; symlink entries are never created | `crates/archive/tests/compat.rs` |
| Zip bombs | Per-entry and total size limits, compression-ratio limit, entry-count limit, enforced on declared sizes and again on bytes actually produced (headers can lie) | compat tests; `tests/security/tests/adversarial.rs` |
| Decompression bombs inside Office/spreadsheet files | The ZIP directory is inspected before any parser runs: a part over 64 MB, a container over 256 MB unpacked, or over 20,000 parts is refused | adversarial tests: 100 MB parts and 400 MB containers rejected in 0.00 s with no memory growth |
| Memory/time exhaustion by crafted documents | Extracted text per file is capped (128 MB); chunks are capped at 8 KB; passages per file (20,000) and per archive (500,000) are capped and any truncation is reported; markup nested over 1024 levels is refused | adversarial tests (20 MB single "word", 20 MB table cell, 300k nested tags, 1M-deep JSON/RTF groups); `scaling.rs` shows processing time is linear in input size |
| XML entity expansion and external entities | Entities are never expanded and external entities are never read | billion-laughs and XXE tests |
| Crashes in parsers | Parsers are memory-safe Rust and run under a panic guard that turns a crash into "file not indexed"; the guard is bypassed in tests so panics are bugs | mutation fuzzing (long campaign): 59,000+ corrupted files across PDF, DOCX, PPTX, XLSX, RTF, HTML, XML, JSON, CSV, Markdown, text, plus structure-aware corruption of the XML inside Office files: zero panics, zero slow cases, no output blow-up |
| Hostile knowledge layer | Metadata files are size-capped before being read (manifest 64 MB, vectors 1 GB, catalog 2 GB, streamed to disk); the vector file is parsed with exact-size checks; **the SQLite catalog must have exactly the KnowZIP schema** (no views, triggers, extra tables or altered columns) and is opened read-only with SQLite's defensive mode on and trusted-schema off | 1,200 corrupted or tampered archives (including tampered catalogs and vectors with recomputed integrity hashes), 9,000 corrupted manifest, integrity and vector files, and crafted catalogs |
| Integrity hashes forged | They are not relied on for safety: the integrity file only detects accidental corruption. Everything is validated as hostile even when the hashes match | crafted-catalog tests pass verification and are still rejected |
| Prompt injection from documents | Document text is fenced and stripped of fence/role markers, never placed in the system prompt, and the model is told it is untrusted data. The model has no tools or actions, so injected text cannot do anything except influence wording | prompt tests; citation checks catch invented facts |
| A model inventing facts or citations | Every citation is verified against one sentence or table row of its source (with every number and name present), unverifiable markers are shown as such, conflicting statements anywhere in the archive downgrade the answer, and an answer that shares nothing with the question is capped at Weak | answer tests and the evaluation in `docs/evaluation.md` |
| Compromised model downloads | Pinned to exact repository revisions and verified against SHA-256 before use; HTTPS only; a size cap on what the server sends | model-manager tests |
| Data leaving the computer | No telemetry (ONNX Runtime telemetry is off); generation backends only accept loopback addresses unless explicitly allowed; the UI cannot load remote content (CSP) | desktop tests and settings validation |
| Code injection through the desktop UI | All archive/model text is inserted as text, never HTML; strict Content-Security-Policy; the page has no file-system or dialog permissions | UI tests plant `<img onerror>`, `<script>` and markup in file names, previews and answers |
| Interrupted or failed in-place update (the opt-in "update this ZIP itself") | The long reading and indexing step never touches the file. The short write step first saves the only bytes it will overwrite (the old central directory) plus hashes of everything to a journal, flushed to disk; the result is then fully verified, the original entries are checked to be bit-identical, and on any failure (or after a crash, on the next open) the file is restored byte for byte. An exclusive file lock blocks concurrent updates, a leftover journal blocks new ones, and a journal that fails its checksum is never used to overwrite anything | `crates/archive/tests/inplace.rs`: commit, rollback, crash before accepting, a file cut off mid-write, stale journal after a finished update, corrupt, truncated and mismatched journals |
| Hostile selections when creating a ZIP | Symbolic links are never followed, the output file and OS clutter are excluded, names are validated like archive entries, the same file chosen twice is stored once, and name clashes are renamed visibly instead of overwriting | `crates/indexer/src/selection.rs` tests |
| Memory-unsafe code of our own | None: every crate declares `#![forbid(unsafe_code)]` | compile-time |
| Large archives | Hashing, extraction and indexing stream: a 377 MB archive was inspected, hashed, extracted and indexed with at most 7 MB of extra memory | `tests/security/tests/large_archive.rs` |

## Vulnerabilities found by this testing and fixed
1. A catalog containing a view named `chunks` with an infinite recursive query **hung the application** on the first search, and passed integrity verification because the attacker recomputes the hashes. Fixed by exact-schema validation plus SQLite defensive settings.
2. A spreadsheet with a 400 MB sheet used about 1 GB of memory and produced 419 MB of text. Fixed by the container-size checks and the extracted-text cap.
3. 300,000 nested `<div>` tags kept the HTML extractor busy for more than three minutes (quadratic behavior). Fixed by refusing nesting over 1024 levels.
4. A 20 MB single "word" or 50 MB table cell became one gigantic chunk sent whole to the embedder. Fixed by the 8 KB chunk cap.
5. Repeated-header removal in PDFs treated "Invoice 1001", "Invoice 1002"... as boilerplate and deleted them. Fixed: only exact repeats and recognizable page numbers are removed.
6. A very large manifest entry was read fully into memory. Fixed by per-file caps on metadata.

## What is NOT protected
- **In-place updates change your file.** They are opt-in, journaled and verified, but a disk that lies about having flushed data, or an application that edits the same ZIP while it is being updated, can still defeat any journal. The default (a new file) never has this risk.
- **No process isolation.** Parsers run inside the application. They cannot be killed mid-parse, so a pathological file can still occupy a CPU core until it finishes (time is linear in size and files over 64 MB are not parsed); the indexing job can be cancelled between files.
- **Native components.** SQLite (bundled C), ONNX Runtime and llama.cpp (C++) parse data in memory-unsafe languages. The catalog is schema-validated first, and model files come only from the catalogue (checksum-verified) or are imported by you. A hostile model file you import yourself is your risk: imported models are labelled unverified.
- **Authenticity.** `integrity.json` detects corruption, not forgery. KnowZIP archives are not signed, so "this archive came from X" is not established.
- **Weak guarantees about model text.** The verifier checks that statements are supported by the files, but a small model can still write a misleading answer from true passages. Evidence ratings are a floor on reliability for the tested corpus, not a guarantee.
- **PDFs with hostile compressed streams** use up to a few hundred MB while being rejected (measured +224 MB for a 200 MB Flate bomb).
- Windows and Linux were not run (CI is configured for them but unverified at the time of writing).

## Reporting a problem
Open a private vulnerability report on the GitHub repository (Security tab → Report a vulnerability) rather than a public issue.
