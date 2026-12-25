/// A text-generation backend (llama.cpp, Ollama, any OpenAI-compatible
/// local server). The RAG pipeline depends only on this trait.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct GenerateError(pub String);

#[derive(Debug, Clone)]
pub struct GenerateRequest {
    pub system: String,
    pub user: String,
    pub temperature: f32,
    pub max_tokens: usize,
    pub seed: Option<u64>,
}

impl Default for GenerateRequest {
    fn default() -> Self {
        Self { system: String::new(), user: String::new(), temperature: 0.0, max_tokens: 400, seed: Some(7) }
    }
}

pub trait Generator: Send + Sync {
    /// Identifier recorded with answers (e.g. `ollama:qwen3:0.6b`).
    fn model_id(&self) -> String;

    /// Generate a reply, calling `on_token` for each text fragment as it
    /// streams in. Returning `false` from `on_token` cancels generation; the
    /// text produced so far is still returned.
    fn generate(
        &self,
        req: &GenerateRequest,
        on_token: &mut dyn FnMut(&str) -> bool,
    ) -> Result<String, GenerateError>;
}
