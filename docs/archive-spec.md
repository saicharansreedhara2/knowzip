# KnowZIP archive format, version 1

A KnowZIP is an ordinary ZIP file. Original files are stored unchanged at their normal paths. All knowledge-layer data lives under the reserved top-level directory `.knowzip/` (matched case-insensitively). Tools that ignore it see a normal archive.

```
.knowzip/manifest.json    format version, counts, content hashes, unsupported-file report
.knowzip/catalog.sqlite   files, chunks (with provenance), FTS5 index
.knowzip/integrity.json   SHA-256 of the other metadata files
```
Optional: `.knowzip/vectors/embeddings.bin` (when built with embeddings). Planned: `vectors/ann.index`, `summaries/`, `facts/`.

## Versioning and compatibility
- `format_version`: layout written by the producer. `min_reader_version`: oldest reader that can interpret it safely.
- A reader with `FORMAT_VERSION < min_reader_version` reports "incompatible" and still exposes the original files.
- Readers ignore unknown manifest fields (forward compatible). Producers only raise `min_reader_version` for changes old readers cannot handle.
- `index_version` (catalog schema and chunking semantics) must match exactly; otherwise the index must be rebuilt.

## Trust model
Everything in `.knowzip/` is untrusted input. Verification (`knowzip verify`):
- Quick: manifest parses and validates; metadata files match `integrity.json`.
- Full: additionally, every original file's SHA-256 matches `manifest.content_hashes` (detects an index gone stale because files changed).
`integrity.json` detects corruption and accidental edits. It is not a signature and does not defend against a deliberate forger who rewrites the hashes.

## Catalog
- `files(path, sha256, size, kind, status, detail)`: status is `indexed`, `unsupported`, or `failed`. Unsupported files are listed, never silently dropped.
- `chunks(file_id, ordinal, location, heading, text, hash, byte_start, byte_end)`: `location` is JSON (`document`, `section`, `rows`, `page`, `slide`, `sheet`). `byte_start..byte_end` index the extracted segment text. `hash` is SHA-256 of `text`.
- `chunks_fts`: FTS5 over `text` and `heading`, BM25 ranking, `unicode61` tokenizer with diacritic folding.

## Chunking (v1)
About 200 target / 250 max estimated tokens (4/3 tokens per word), 25-token overlap, paragraph-aligned (chosen by evaluation: 200 beat 400 on hybrid hit@1 62% vs 57% and hit@5 83% vs 79%); oversized paragraphs use overlapping word windows. Chunks repeated verbatim (after whitespace and case normalization) across the archive are indexed once.

## Embeddings (optional)
- `manifest.embedding` records model id, revision, dimensions, normalization and dtype. The revision includes the SHA-256 prefix of the ONNX weights, so vectors are only used with the exact same model build. A different model is refused (`ModelMismatch`) rather than silently producing wrong rankings; the archive must be re-indexed.
- `vectors/embeddings.bin` (little-endian): magic `KZVEC001` | dims u32 | count u32 | chunk ids i64 x count | vectors f32 x (count x dims). Vectors are L2-normalized, so dot product is cosine. Search is exact (brute force); an ANN index is deferred until benchmarks justify it.
- Optional paragraph vectors (`--paragraph-vectors`, off by default): a negative id `-n` is an extra vector for one paragraph of chunk `n`; search folds it onto chunk `n` by max similarity. It triples build time and size, and hurt hybrid ranking in evaluation, so it is opt-in.
- Passage text embedded is `heading + "\n" + text`. E5 prefixes (`passage: `, `query: `) are applied by the embedder, not stored.
- Changing the generation model never requires re-indexing. Changing the embedding model does.
- Default batch size is 1: the int8 model quantizes activations per batch, so batching changes a chunk's vector slightly (cosine about 0.997).

## Hybrid retrieval
Keyword (FTS5/BM25, English stopwords dropped, input quoted so it cannot be parsed as FTS syntax) and vector results are fused with Reciprocal Rank Fusion (k = 10; evaluation showed k=5..10 beats the usual 60). A chunk found by both lists outranks one found by a single list.
