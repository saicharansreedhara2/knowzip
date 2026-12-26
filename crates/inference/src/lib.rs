//! Model runtimes behind backend-agnostic traits. Currently: ONNX Runtime
//! embeddings (multilingual-e5). Generation backends arrive in Phase 3.

#![forbid(unsafe_code)]

mod e5;
mod http_gen;
#[cfg(feature = "llama")]
mod llama;

pub use e5::{E5Embedder, E5Error, E5Options, EmbedAccel};
pub use http_gen::{strip_think, HttpGenerator, Protocol};

#[cfg(feature = "llama")]
pub use llama::{LlamaGenerator, LlamaOptions};

/// GPU backends compiled into this build for answer generation (llama.cpp).
pub fn generation_backends() -> Vec<&'static str> {
    let mut v = Vec::new();
    if cfg!(feature = "metal") {
        v.push("Metal");
    }
    if cfg!(feature = "cuda") {
        v.push("CUDA");
    }
    if cfg!(feature = "vulkan") {
        v.push("Vulkan");
    }
    v
}

/// Whether this build can run models in-process at all.
pub fn can_generate_in_process() -> bool {
    cfg!(feature = "llama")
}
