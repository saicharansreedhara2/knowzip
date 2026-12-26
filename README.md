# KnowZIP

Standard ZIP archives with an embedded RAG knowledge layer (`.knowzip/`), explored through local AI models.

Spec: `docs/spec.txt` (original RTF in `docs/KnowZip-spec.rtf`).

## Status
- Phase 1 (ZIP foundation): done. `knowzip-archive`: build, inspect, safe extract, 10 compatibility/security tests.
- Phase 2 (knowledge layer), slice A: done. Manifest + integrity, extractors (text/code, Markdown, CSV/TSV, JSON), chunker, SQLite catalog with FTS5, verifier, BM25 search, CLI.
- Phase 2, slice B (part 1): done. PDF (page-aware), DOCX, PPTX, XLSX/XLS/ODS, HTML, XML extractors; indexing an existing plain ZIP (`knowzip index`); large files stream instead of loading into memory.
- Phase 2, slice B (part 2): done. Embeddings via ONNX Runtime (multilingual-e5-small int8), exact vector store, model-identity checks, hybrid BM25 + vector retrieval with RRF, `--embed` and `search --mode`.
- Evaluation harness: done. 106 questions over 11 documents in 10 formats, optional distractors, fusion weight sweep. See `docs/evaluation.md` (key finding: hybrid beats vector only once the corpus is crowded; cross-lingual is weak).
- Phase 4 (model manager): hardware detection, verified model catalogue, memory-aware recommendations, consent-gated resumable checksum-verified downloads, offline bundles, GGUF import. See `docs/model-management.md`.
- Native llama.cpp backend (Metal on macOS) behind the `llama`/`metal` features.
- Desktop app (Tauri 2, vanilla UI): open/create/index ZIPs, browse and search, cited answers with evidence ratings, model manager, settings. See `docs/desktop.md`.
- Summaries, entities, relations (catalog index version 2), entity retrieval, archive-wide conflict detection, RTF extractor, PDF header/footer removal. Findings in `docs/evaluation.md`.
- Next:, RTF/other extractors, then Phase 3 (query router, LLM generation, citation validation, evidence confidence).

## Embedding model (not in the repo)
Models are cached globally, never inside archives. Dev setup used `~/.cache/knowzip/models/multilingual-e5-small-int8/` (model.onnx, tokenizer.json, config.json from Xenova/multilingual-e5-small, a quantized export of the MIT-licensed intfloat/multilingual-e5-small; SHA-256 of model.onnx `f80102d3...c193`). Override with `--model-dir` or `KNOWZIP_MODEL_DIR`. Tests that need the model skip themselves when it is absent.

## Try it
```
cargo run -p knowzip-cli -- estimate <folder-or-files...> [--embed]   # size, time and disk space, nothing written
cargo run -p knowzip-cli -- build <folder-or-files...> -o out.zip     # any mix of files and folders
cargo run -p knowzip-cli -- index existing.zip indexed.zip   # add a layer to a plain ZIP (new file, entries copied as stored)
cargo run -p knowzip-cli -- index existing.zip --in-place    # opt-in: update the ZIP itself (journaled, verified, rolled back on failure)
cargo run -p knowzip-cli -- recover existing.zip             # finish or undo an interrupted in-place update
cargo run -p knowzip-cli -- info out.zip
cargo run -p knowzip-cli -- verify out.zip --full
cargo run -p knowzip-cli -- build <folder> out.zip --embed   # adds semantic search
cargo run -p knowzip-cli -- search out.zip "your query" [--mode hybrid|keyword|vector]
```
The command on your PATH: in the desktop app, Settings > Command line > Install (a link to the app, no administrator password), or `cargo install --path apps/cli --features metal`.
Evaluation: `cargo run --release -p knowzip-eval -- --distractors 400 --sweep`.
Format details: `docs/archive-spec.md`. Performance measurements: `docs/performance.md`. Results: `docs/evaluation.md`.

## Security
KnowZIP treats every ZIP and every file in it as hostile. What is protected, how it was tested (fuzzing, decompression bombs, crafted catalogs), the vulnerabilities that testing found and fixed, and what is still not protected are in `docs/security.md`.

## License
MIT, Copyright (c) 2026 Saicharan Sreedhara. You may use, modify and redistribute KnowZIP, including commercially, as long as the copyright notice and the license text in `LICENSE` stay with copies of the code. Third-party components (llama.cpp, ONNX Runtime, the Rust crates and the models) keep their own licenses; see `docs/model-management.md` for the models.
