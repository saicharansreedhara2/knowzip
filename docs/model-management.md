# Model management

Models are stored once, outside any archive, and shared by every KnowZIP archive. Default folder: `~/.cache/knowzip/models` (override with `$KNOWZIP_MODELS` or `--dir`). Changing the generation model never requires re-indexing; changing the embedding model does.

```
knowzip hardware                       # detected OS, CPU, RAM, GPU, accelerators (JSON)
knowzip models list                    # catalogue, install status, fit on this machine
knowzip models recommend               # conservative pick for this machine
knowzip models download <id>...        # shows size, source and license; asks before downloading
knowzip models verify [id...]          # re-hash against catalogue checksums
knowzip models use <id>                # choose the active model
knowzip models remove <id>
knowzip models import file.gguf "Name" # your own GGUF (license recorded as unknown)
knowzip models export-bundle dir id... # offline bundle
knowzip models import-bundle dir
```

## Catalogue
Built in (`crates/model-manager/src/catalog.json`), generated from the publishers' repositories on 2026-12-25 (license, file sizes, SHA-256 and architecture read from Hugging Face). Every download URL is pinned to an exact repository revision so checksums cannot drift. All current entries are Apache-2.0 (Qwen3, SmolLM3) except the embedding model (MIT base model).

Notes: the official Qwen repositories only publish Q8_0 for 0.6B and 1.7B, so the Q4_K_M files come from Unsloth's third-party quantizations; there is no official `Qwen3.5-4B-GGUF` repository, only Unsloth's, and that architecture is not yet evaluated with KnowZIP; the Xenova ONNX export of multilingual-e5 lists no license of its own (the base model is MIT).

## Recommendations
Memory need = weights + KV cache (`2 x layers x kv_heads x head_dim x 2 bytes x context`) + 10% + 256 MiB. The budget is the RAM the machine can give a model: total minus a reserve for the OS and other apps (at least 3.5 GiB or a quarter of RAM) minus 1 GiB for KnowZIP's own components; on Apple silicon also capped at about two thirds of unified memory; on a CPU machine also capped by the RAM that is free right now; with a dedicated GPU, 90% of VRAM minus 300 MiB. A model is *Comfortable* at or below 65% of the budget (75% for dedicated GPU memory), *Fits* up to 90%, *Tight* up to 100%, otherwise *TooLarge*. The pick is the largest `Default`/`Recommended` model that is Comfortable and fits on disk; `Optional` and unevaluated models are never auto-picked. These are memory estimates, not measured speeds. Hybrid-attention models report an upper bound.

## Downloads
- Nothing downloads without consent: a `DownloadPlan` reports the exact bytes remaining, and `approve(bytes)` fails unless the caller passes back the figure it showed.
- Resumable: partial files (`*.part`) continue with HTTP Range requests; a server that ignores Range restarts the file cleanly; dropped connections are retried (3 times).
- Every file is verified against its catalogue SHA-256 before it is moved into place. A mismatch deletes the partial file. Over-long responses are rejected.
- HTTPS only (plain HTTP only for loopback, used by tests). Free disk space is checked first. Cancelling keeps progress.

## Offline installation and imports
`export-bundle` copies verified models to a folder; `import-bundle` re-verifies every file against the catalogue (not the bundle's own claims) and refuses anything not in the catalogue. Imported GGUF files are checked for the GGUF header only; they are labelled license `unknown` and never presented as verified.

## Not done yet
Generation currently runs through Ollama or an OpenAI-compatible local server. Downloaded GGUF files are not loaded by KnowZIP itself until the native llama.cpp backend lands (it needs cmake and a C++ toolchain).
