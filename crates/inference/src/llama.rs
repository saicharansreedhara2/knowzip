//! In-process llama.cpp generation for GGUF models (feature `llama`).
//! No server, no network: the model file is loaded straight from disk.

use std::{
    num::NonZeroU32,
    path::Path,
    sync::{Mutex, OnceLock},
};

use knowzip_knowledge::{GenerateError, GenerateRequest, Generator};
use llama_cpp_2::{
    context::params::LlamaContextParams,
    llama_backend::LlamaBackend,
    llama_batch::LlamaBatch,
    model::{params::LlamaModelParams, LlamaChatMessage, LlamaModel},
    sampling::LlamaSampler,
};

use crate::http_gen::strip_think;

/// llama.cpp's backend may only be initialised once per process.
fn backend() -> Result<&'static LlamaBackend, GenerateError> {
    static BACKEND: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();
    BACKEND
        .get_or_init(|| {
            // Keep llama.cpp's and ggml's own logging (Metal shader compilation, model
            // metadata dumps) off the user's terminal. `void_logs` only silences llama.cpp,
            // not ggml, so use the call that sets both, before anything initialises.
            // Set KNOWZIP_LLAMA_LOG=1 to keep llama.cpp's own messages (on stderr) when something goes wrong.
            if std::env::var_os("KNOWZIP_LLAMA_LOG").is_none() {
                llama_cpp_2::send_logs_to_tracing(llama_cpp_2::LogOptions::default().with_logs_enabled(false));
            }
            LlamaBackend::init().map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| GenerateError(format!("cannot start llama.cpp: {e}")))
}

#[derive(Debug, Clone)]
pub struct LlamaOptions {
    /// Largest context window to allocate (prompt + answer), in tokens.
    pub max_context: u32,
    /// Layers to offload to the GPU (Metal, CUDA or Vulkan builds); 0 keeps everything on the CPU.
    pub gpu_layers: u32,
    pub threads: i32,
}

impl Default for LlamaOptions {
    fn default() -> Self {
        Self {
            max_context: 4096,
            gpu_layers: if cfg!(any(feature = "metal", feature = "cuda", feature = "vulkan")) { 999 } else { 0 },
            threads: std::thread::available_parallelism().map_or(4, |n| (n.get() / 2).max(2)) as i32,
        }
    }
}

pub struct LlamaGenerator {
    model: LlamaModel,
    id: String,
    opts: LlamaOptions,
    /// llama.cpp contexts are created per request; one at a time.
    gate: Mutex<()>,
}

impl LlamaGenerator {
    pub fn load(path: &Path, opts: LlamaOptions) -> Result<Self, GenerateError> {
        if !path.is_file() {
            return Err(GenerateError(format!("model file not found: {}", path.display())));
        }
        let backend = backend()?;
        let params = LlamaModelParams::default().with_n_gpu_layers(opts.gpu_layers);
        let model = LlamaModel::load_from_file(backend, path, &params)
            .map_err(|e| GenerateError(format!("cannot load {}: {e}", path.display())))?;
        let id = format!("llama.cpp:{}", path.file_name().map_or_else(|| "model".into(), |n| n.to_string_lossy().into_owned()));
        Ok(Self { model, id, opts, gate: Mutex::new(()) })
    }

    /// Render the conversation with the model's own chat template. Thinking
    /// models (Qwen3) get an empty think block so they answer directly.
    fn prompt(&self, system: &str, user: &str) -> Result<String, GenerateError> {
        let err = |e: &dyn std::fmt::Display| GenerateError(format!("chat template: {e}"));
        let template = self.model.chat_template(None).map_err(|e| err(&e))?;
        let msgs = vec![
            LlamaChatMessage::new("system".into(), system.into()).map_err(|e| err(&e))?,
            LlamaChatMessage::new("user".into(), user.into()).map_err(|e| err(&e))?,
        ];
        let mut prompt = self.model.apply_chat_template(&template, &msgs, true).map_err(|e| err(&e))?;
        if template.to_str().is_ok_and(|t| t.contains("<think>")) {
            prompt.push_str("<think>\n\n</think>\n\n");
        }
        Ok(prompt)
    }
}

/// Emit the longest valid UTF-8 prefix of `pending`, keeping an incomplete
/// trailing character for the next token.
fn take_valid_utf8(pending: &mut Vec<u8>) -> String {
    match std::str::from_utf8(pending) {
        Ok(s) => {
            let out = s.to_string();
            pending.clear();
            out
        }
        Err(e) => {
            let good = e.valid_up_to();
            let out = String::from_utf8_lossy(&pending[..good]).into_owned();
            // An invalid (not merely incomplete) sequence is replaced rather than stalling the stream.
            if e.error_len().is_some() {
                let bad = e.error_len().unwrap_or(1);
                pending.drain(..good + bad);
                return out + "\u{fffd}";
            }
            pending.drain(..good);
            out
        }
    }
}

impl Generator for LlamaGenerator {
    fn model_id(&self) -> String {
        self.id.clone()
    }

    fn generate(&self, req: &GenerateRequest, on_token: &mut dyn FnMut(&str) -> bool) -> Result<String, GenerateError> {
        let err = |m: String| GenerateError(m);
        let _one_at_a_time = self.gate.lock().map_err(|_| err("model lock poisoned".into()))?;
        let backend = backend()?;
        let vocab = self.model.vocab();
        let prompt = self.prompt(&req.system, &req.user)?;
        let tokens = vocab.tokenize(prompt.as_bytes(), vocab.should_add_bos(), true);
        if tokens.is_empty() {
            return Err(err("empty prompt".into()));
        }

        let window = self.opts.max_context.min(self.model.n_ctx_train().max(512));
        let wanted = tokens.len() as u32 + req.max_tokens as u32 + 8;
        if tokens.len() as u32 + 16 > window {
            return Err(err(format!(
                "the prompt is {} tokens but the context window is {window}; reduce the context budget or use a model with a longer context",
                tokens.len()
            )));
        }
        let n_ctx = wanted.min(window).max(512);
        let n_batch = n_ctx.min(512);
        let params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(n_ctx))
            .with_n_batch(n_batch)
            .with_n_threads(self.opts.threads)
            .with_n_threads_batch(self.opts.threads);
        let mut ctx = self.model.new_context(backend, params).map_err(|e| err(format!("cannot create context: {e}")))?;

        // Feed the prompt in batches; only the last token needs logits.
        let mut batch = LlamaBatch::new(n_batch as usize, 1);
        let last = tokens.len() - 1;
        let mut pos = 0i32;
        for chunk in tokens.chunks(n_batch as usize) {
            batch.clear();
            for t in chunk {
                batch.add(*t, pos, &[0], pos as usize == last).map_err(|e| err(e.to_string()))?;
                pos += 1;
            }
            ctx.decode(&mut batch).map_err(|e| err(format!("decode failed: {e}")))?;
        }

        let mut sampler = if req.temperature <= 0.0 {
            LlamaSampler::greedy()
        } else {
            LlamaSampler::chain_simple([LlamaSampler::temp(req.temperature), LlamaSampler::dist(req.seed.unwrap_or(7) as u32)])
        };
        let mut full = String::new();
        let mut pending: Vec<u8> = Vec::new();
        let mut cancelled = false;
        for _ in 0..req.max_tokens {
            let token = sampler.sample(&ctx, batch.n_tokens() - 1);
            if vocab.is_eog(token) {
                break;
            }
            pending.extend(vocab.token_to_piece(token, false, None));
            let text = take_valid_utf8(&mut pending);
            if !text.is_empty() {
                full.push_str(&text);
                if !on_token(&text) {
                    cancelled = true;
                    break;
                }
            }
            if pos as u32 >= n_ctx {
                break; // out of context window
            }
            batch.clear();
            batch.add(token, pos, &[0], true).map_err(|e| err(e.to_string()))?;
            pos += 1;
            ctx.decode(&mut batch).map_err(|e| err(format!("decode failed: {e}")))?;
        }
        if !cancelled && !pending.is_empty() {
            let rest = String::from_utf8_lossy(&pending).into_owned();
            full.push_str(&rest);
            on_token(&rest);
        }
        Ok(strip_think(&full))
    }
}

#[cfg(test)]
mod tests {
    use super::take_valid_utf8;

    #[test]
    fn utf8_split_across_tokens_is_reassembled() {
        let euro = "€".as_bytes(); // 3 bytes
        let mut p = vec![b'a'];
        p.extend_from_slice(&euro[..2]);
        assert_eq!(take_valid_utf8(&mut p), "a");
        assert_eq!(p.len(), 2, "incomplete character is kept");
        p.push(euro[2]);
        assert_eq!(take_valid_utf8(&mut p), "€");
        assert!(p.is_empty());
        // invalid bytes do not stall the stream
        let mut bad = vec![b'x', 0xFF, b'y'];
        assert_eq!(take_valid_utf8(&mut bad), "x\u{fffd}");
        assert_eq!(take_valid_utf8(&mut bad), "y");
    }
}
