//! Model runtimes behind backend-agnostic traits. Currently: ONNX Runtime
//! embeddings (multilingual-e5). Generation backends arrive in Phase 3.

#![forbid(unsafe_code)]

mod e5;
mod http_gen;
#[cfg(feature = "llama")]
mod llama;

pub use e5::{E5Embedder, E5Error};
pub use http_gen::{strip_think, HttpGenerator, Protocol};

#[cfg(feature = "llama")]
pub use llama::{LlamaGenerator, LlamaOptions};
