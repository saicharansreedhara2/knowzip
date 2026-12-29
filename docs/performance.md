# Performance

All numbers are from one machine: a MacBook Air, Apple M1, 8 GB, macOS, release builds (`cargo tauri build --features metal`). Reproduce with `scripts/bench-app.sh <KnowZIP.app> <folder>`. Treat them as orders of magnitude, not promises: other computers will differ.

## The whole app
| What | Result |
|---|---|
| Time until the window is on screen | 0.26 s (first launch after a build 0.8 s) |
| Memory when idle | about 70 MB, about 0% CPU |
| Keyword-only build, 651 files / 8.9 MB of text | 1.8 s, 44 MB peak memory |
| Search-by-meaning build, same files (4,454 passages) | 26 minutes, 1.5 GB peak (see below) |
| Index size | 4,454 passages: about 4 MB added inside the ZIP (catalog 11.6 MB raw, deflates to about 0.35) |

## Search by meaning is the expensive part
* Speed is about 3 to 6 passages per second on this machine, depending on how dense the text is (code is slower than prose). A 4,454-passage corpus takes about 15 to 26 minutes; the 500,000 passage cap would take more than a day. The estimate shown before building says this, and the app suggests keyword-only for collections over 20,000 passages.
* The model takes about 0.9 GB of memory as soon as it is loaded (a 250,000-word multilingual vocabulary), independent of how much is indexed. That is why models are freed after a few idle minutes.
* ONNX Runtime's default **spin-waiting** made embedding slower and used five times the CPU time (129 CPU-seconds at 2.8 passages/s against 26 at 5.0). It is now off everywhere. More than two threads added almost nothing.
* Thread settings: Efficient 1, Balanced 2, Maximum all cores; vectors are identical whichever is used (tested).
* Batch size stays 1 on purpose: this int8 model quantizes per batch, so larger batches change vectors slightly.
* The model's own memory cost is lower with fp16 (0.8 GB) than with int8 (1.16 GB); a smaller model would reduce it further.

## The fp16 embedding model, and Core ML
Measured on the M1 (downloaded model checked against its published SHA-256):

| | int8 (118 MB file) | fp16 (235 MB file) | fp16 on Core ML |
|---|---|---|---|
| Passages per second (prose / code) | 6.6 / 5.3 | 11.5 / 9.2 | 11.2 / 9.0 |
| Memory once loaded | 1.16 GB | 0.81 GB | 0.51 GB |
| System CPU time for 90 passages | 6.5 s | 0.6 s | 0.5 s |
| Hybrid retrieval, 100 questions, hit@1 / hit@3 / MRR | 63% / 84% / 0.733 | 62% / 80% / 0.719 | not run |

So the **fp16 model is about twice as fast on the plain processor with the same retrieval quality** (the small differences are within the noise of a 100-question test) and uses less memory, for a download twice the size. It is now the recommended variant. Core ML adds no speed on top of it (it lowers memory to 0.5 GB), and with the int8 model it was no faster than the processor either, because Core ML cannot run int8-quantized operations. Core ML stays an opt-in setting; the processor is the default.

Archives record the exact model build that made their vectors, and vectors from different builds cannot be compared. Both variants can be installed side by side: new indexes use the one chosen in Models (the recommended one by default), and an existing archive is searched with the installed model that matches it. If that model is not installed, the app says which one to install and keyword search still works.

## Estimates (shown before building)
Computed from file names and sizes only, so they are instant, and shown as ranges. Checked against the corpus above: passages 4,454 actual against 3,141 to 10,208 predicted; build time with search by meaning 26 minutes actual against 16 to 52 minutes predicted; keyword-only build time under a minute (1.8 s). The ranges lean wide on purpose. Files with many repeated passages (duplicate crate versions here) come out smaller than predicted, because repeats are only found by reading. The speed of embedding is learned from your own builds and used for the next estimate.

## Disk space
* New file: needs roughly the size of the finished ZIP plus the index working copy. Checked before anything is written; the build refuses to start when the disk is known not to have room.
* Entries of an existing ZIP are copied as stored (no recompression, dates and permissions kept).
* Update in place: needs only the index plus a small safety margin.

## Memory and battery
* Models are freed after 5 idle minutes by default (setting; 0 = never) and never while a job is running; they reload on demand (a bug that prevented reloading was found and fixed while testing this).
* On battery power or in low power mode, indexing uses one core unless that option is turned off.
* Power detection: macOS (`pmset`) and Linux (`/sys/class/power_supply`). On Windows the power source is reported as unknown and nothing is throttled.

## Can embedding go faster? (measured 2026-12-29, M1 Air, fp16 model, 160 to 240 passages of 700 to 1500 characters)
Short answer: not on this machine with this model. Measured with `crates/inference/examples/embed_batch_bench.rs` and `embed_parallel_bench.rs`.
| Idea | Result |
|---|---|
| One text per forward pass (what we do) | 17 to 18 passages per second |
| Batching 2, 4, 8, 16 texts per pass | **Slower**: 17, 15, 12, 9 per second. Vectors of the fp16 model do not change with batching (cosine 1.00000), so nothing is lost, but nothing is gained. The int8 model is slower still (7/s at batch 1) and its vectors drift (cosine 0.997) |
| Sorting by length before batching | Still slower than batch 1 |
| Several model copies working at once (1 to 8 workers, 1 to 8 threads each) | 16 to 20 per second in every combination. The processor is already the limit, so more parallelism only adds memory |
| fp32 model (470 MB) instead of fp16 | **4x slower**: 4.5 per second against 16 to 19 for fp16, on repeated runs. Several copies made it worse (3.9, then 1.6), which points to memory bandwidth, not arithmetic, as the limit. Vectors match fp16 (cosine above 0.999), so it is not a quality gain either |
| Core ML with fixed-length input, ML Program format, Neural Engine only or GPU only | **Slower**: 3 to 9 per second |

Keyword-only indexing is single threaded and takes about 1.6 s for 4 MB, so it needs no change.

## Large single files (measured 2026-12-29)
A 101 MB JSON with 45,458 documents (Gandhi collected works): keyword index in 42 s, 654 MB peak memory, 135,544 passages, finished ZIP 145 MB (the index is larger than the 34 MB source because it keeps the text and a search index). Opening it for search takes about 2 s in the command line. Search by meaning for that many passages would take 2 to 7 hours, which is what the estimate says. Files over the limit are stored but not searchable, and the estimate and the build say so. Memory is roughly 6 times the file size for JSON, which is why the limit is not higher.

## File size limits (how they are chosen and changed)
* One setting drives the rest: the **largest file to make searchable**. Bigger files are still stored in the ZIP, only not searchable. Text allowed per file and passages allowed scale with it (never below 128 MB of text and 500,000 passages).
* **Default:** a 32nd of the computer's memory, rounded down to 64, 128, 256, 512 MB or 1, 2, 4 GB (256 MB on an 8 GB computer, 2 GB on 64 GB, 4 GB from 128 GB up).
* **Override:** `--max-file-size 2GB` on `build`, `index` and `estimate`; in the app, Settings > "Largest file to make searchable". The app lists only values this computer can handle.
* **Safety:** a request is refused, with the numbers, when the biggest common type (JSON, about 7 times its size in memory) would need more than 75% of the computer's memory. 4 GB is the ceiling whatever the memory, because that is the per-entry limit KnowZIP accepts from a ZIP. A ZIP made by someone else is held to 256 MB unless you set the limit yourself. With search by meaning, an archive holds at most about 695,000 passages (the vector file the reader accepts is 1 GB), and the estimate warns before that matters. The ZIP safety limits (compression ratio, entry counts) are not overridable.
* **At build time**, a file over 64 MB is only read when its expected memory need fits in the memory that is free right now; otherwise it is skipped with a plain reason instead of risking the computer.
* **Estimates** name every file over the limit and the memory it would need, before anything is built.
* Memory need by type (multiples of the file size, measured for JSON and text, cautious for the rest): JSON and XML 7, HTML 6, Office and PDF 10, other text 4, plus 64 MB.

## Not measured yet
Windows and Linux; answer-generation memory with the larger models inside the app (only the CLI and tests were measured); peak memory of a keyword build over multi-gigabyte inputs in the desktop app (the CLI streams a 377 MB archive in 7 MB).
