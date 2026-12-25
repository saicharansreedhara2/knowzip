# Third-party notices

KnowZIP is MIT licensed (see `LICENSE`). It builds on the following components. This file covers what is not an ordinary Rust crate; the license text of **every** Rust dependency is generated for release builds (see below).

## Native components built into or loaded by the application
| Component | Used for | License |
|---|---|---|
| [llama.cpp](https://github.com/ggml-org/llama.cpp) (via `llama-cpp-2`) | running GGUF language models on your computer (optional feature `llama`/`metal`) | MIT |
| [ONNX Runtime](https://github.com/microsoft/onnxruntime) (via `ort`) | running the embedding model | MIT |
| [SQLite](https://sqlite.org) (bundled by `rusqlite`) | the search index inside each KnowZIP | Public domain |
| [Tauri](https://tauri.app) and the system web view (WebKit / WebView2 / WebKitGTK) | the desktop window | MIT or Apache-2.0 (Tauri); the web view is part of your operating system and is not redistributed |

## Models (downloaded by you, never bundled in this repository or in a ZIP)
| Model | Publisher | License |
|---|---|---|
| Qwen3 0.6B / 1.7B / 4B (GGUF) | Qwen (Alibaba Cloud); some quantizations by Unsloth | Apache-2.0 |
| Qwen3.5 4B (GGUF) | Qwen (Alibaba Cloud); quantization by Unsloth | Apache-2.0 |
| SmolLM3 3B (GGUF) | Hugging Face; GGUF by ggml-org | Apache-2.0 |
| multilingual-e5-small (ONNX, int8) | Microsoft (intfloat); ONNX export by Xenova | MIT (base model). The Xenova export repository lists no license of its own. |

The model manager records each model's license and source revision (`crates/model-manager/src/catalog.json`) and shows them before you download anything. Models you import yourself are labelled license "unknown".

## Rust dependencies
All dependencies are under permissive or weak-copyleft licenses: MIT, Apache-2.0 (with and without the LLVM exception), BSD-2/3-Clause, ISC, Zlib, Unlicense, CC0-1.0, 0BSD, BSL-1.0, MIT-0, Unicode-3.0, CDLA-Permissive-2.0, and MPL-2.0 (file-level copyleft, used unmodified: the Servo HTML/CSS parsing crates). There is no GPL or AGPL code. This is enforced in CI by `cargo deny` using `deny.toml`.

To produce the full text of every dependency's license for a release:
```
cargo install cargo-about --locked --features cli
cargo about generate about.hbs > THIRD_PARTY_LICENSES.html
```
Ship `LICENSE`, this file and `THIRD_PARTY_LICENSES.html` with any binary distribution, because the MIT and Apache licenses require the notices to accompany copies.
