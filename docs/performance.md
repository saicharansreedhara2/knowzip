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
* Not fixed: the 0.9 GB memory cost of the model itself. A smaller or fp16/Core ML build of the model would be the way to reduce it.

## Core ML on Macs (tried, not faster yet)
`E5Options { coreml: true }` runs the embedder through Apple's Core ML (Neural Engine and GPU) and is kept as an opt-in, with the processor path unchanged and still the default. With the current **int8** model it was no faster on an M1 (5.3 and 6.1 passages/s against 5.1 and 6.4 on the processor), because Core ML cannot run int8-quantized operations and hands them back to the processor. Its vectors stay close to the processor's (cosine above 0.98, tested). A real gain would need the larger fp32 or fp16 version of the model, which is a new download and has not been tried. It is not exposed in Settings until it is shown to help.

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

## Not measured yet
Windows and Linux; answer-generation memory with the larger models inside the app (only the CLI and tests were measured); peak memory of a keyword build over multi-gigabyte inputs in the desktop app (the CLI streams a 377 MB archive in 7 MB).
