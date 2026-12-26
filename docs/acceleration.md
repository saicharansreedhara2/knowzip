# GPU and accelerator support

Two different models can use hardware: the **answer model** (llama.cpp) and the **embedding model** (ONNX Runtime, search by meaning). They are set up separately. The processor always works and is always the fallback: if the chosen hardware is not in the build, not present, or fails to start, KnowZIP loads on the processor and says so.

| Hardware | Answers (llama.cpp) | Embeddings (ONNX Runtime) | Build with | Status |
|---|---|---|---|---|
| Processor | yes | yes | default | tested daily |
| Apple GPU (Metal) | yes | n/a | `--features metal` | tested on an M1 |
| Apple Neural Engine / GPU (Core ML) | n/a | yes | macOS builds | works, vectors match; **not faster** than the processor with either the int8 or the fp16 model (it lowers memory); the fp16 model is what speeds things up, see `docs/performance.md` |
| NVIDIA (CUDA) | yes | yes | `--features cuda` | compiles in CI; **not run on real hardware** |
| Any GPU with Vulkan (Windows, Linux) | yes | n/a | `--features vulkan` | compiles in CI; **not run on real hardware** |
| Windows GPU (DirectML) | n/a | yes | `--features directml` | compiles in CI; **not run on real hardware** |

## How a choice is made
* Answers: GPU layers are offloaded when the build contains a GPU backend and Settings > Graphics processor is "use it when available". Otherwise the processor runs them.
* Embeddings: Settings > "Search by meaning runs on" (or `knowzip --embed-accel cpu|coreml|cuda|directml`, or `KNOWZIP_EMBED_ACCEL`). Options the build or the computer cannot use are shown disabled with the reason. Settings also tells you when your computer has a GPU that this build cannot use.
* Vectors from different hardware differ very slightly (cosine above 0.98 for Core ML in a test). An archive built on one is searched with the same stored vectors on any other; only new query vectors come from the local hardware.

## Honest limits
* A CUDA or Vulkan build is a **separate download**. llama.cpp links the GPU runtime at start-up, so one universal program cannot also start on a computer that lacks it. The plan is one build per backend, not one build with everything.
* CUDA builds need NVIDIA's runtime libraries on the user's computer; their licence limits redistribution, so they are not bundled.
* Nothing in the GPU rows other than Metal and Core ML has run on real hardware. The CI job `accelerator builds` only checks that the code compiles with each toolchain; run each build once on a real machine (and fix what that finds) before offering it to anyone.
* Speed gains are not guaranteed: for this small embedding model, moving work to a GPU can be slower than the processor (Core ML was).
