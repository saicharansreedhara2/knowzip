# Architecture

A KnowZIP is a normal ZIP. Original files are stored untouched; a hidden `.knowzip/` folder holds everything needed to search and question them. Models are never stored inside a ZIP.

```
                 build / index                                  ask
folder or  ──▶ extractor ──▶ chunker ──▶ catalog (SQLite, FTS5) ──▶ router ──▶ retrieval ──▶ context ──▶ model ──▶ verify ──▶ evidence
plain ZIP      per format    ~200 tok     files, chunks, summaries,     rules      keyword +      sources     (Ollama or   claims vs    Strong …
                             + entities   entities, relations           kind →     vector +       + neighbors llama.cpp)   sentences    Insufficient
                             + summaries  vectors (optional)            weights    entity (RRF)   [S1] …                   + conflicts
```

## Crates
| Crate | Job |
|---|---|
| `archive` | Standard ZIP create / inspect / safe extract / stream; limits and name validation |
| `extractor` | Text out of txt, code, Markdown, CSV, JSON, XML, HTML, RTF, DOCX, PPTX, XLSX/XLS/ODS, PDF, with locations (page, slide, sheet range, section, rows). Decodes UTF-8, UTF-16 and, with declared or detected charsets, other encodings; refuses what does not read as text |
| `knowledge` | Manifest, chunk and location types, SQLite catalog (schema, hardening), vector store format, `Embedder` and `Generator` traits |
| `indexer` | Chunker, entity/relation/summary extraction, the build pipeline (progress, cancel, verify-after-write, a self-check that opens the result with the reader's caps), and the file-size limit policy (`limits.rs`: default from memory, safe maximum, derived caps) |
| `verifier` | Manifest and integrity checks, quick and full |
| `retrieval` | FTS5 keyword search, vector search, entity/relation search, conflict detection, rank fusion, query router |
| `answer` | Context assembly, grounded prompts, citation verification, evidence rating, `ask()` |
| `inference` | ONNX Runtime e5 embedder; Ollama / OpenAI-compatible and in-process llama.cpp generators |
| `model-manager` | Verified model catalogue, hardware-aware recommendations, resumable checksum-verified downloads, offline bundles, GGUF import |
| `hardware-detection` | OS, CPU, RAM, GPU, accelerators, free disk |
| `apps/cli` | `knowzip` command |
| `apps/desktop` | Tauri 2 app: `core.rs` (all behavior, no GUI), `commands.rs` (thin wrappers), vanilla HTML/JS UI |
| `benchmarks/retrieval` | Evaluation harness (retrieval and answer quality) |
| `tests/security` | Fuzzers and attack tests |

## Design rules
- **ZIP compatibility:** another ZIP tool extracts the originals unchanged. The knowledge layer is additive and versioned (`docs/archive-spec.md`).
- **Model independence:** nothing in an archive depends on a generation model. Only the embedding model is recorded, and a different one is refused.
- **Deterministic enrichment:** summaries, entities and relations are rule-based, so they never invent content and need no model.
- **Evidence over confidence:** answers are rated by verification (citations, coverage, conflicts, topicality), never by vector similarity or the model's own certainty.
- **Local first:** no account, no telemetry, loopback-only inference servers.
- **Untrusted input everywhere:** see `docs/security.md`.

## Where the numbers come from
Defaults (200-token chunks, RRF constant 10, three sources for small models, entity retrieval off except for relationship questions) were each chosen by measurement; see `docs/evaluation.md`.
