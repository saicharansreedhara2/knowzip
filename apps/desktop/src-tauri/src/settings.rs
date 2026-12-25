use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// Native llama.cpp when a model is selected, otherwise a local Ollama server.
    #[default]
    Auto,
    Native,
    Ollama,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Performance {
    /// A quarter of the CPU cores: quiet and cool.
    Efficient,
    #[default]
    Balanced,
    /// All cores.
    Maximum,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Gpu {
    /// Use the GPU (Metal) when the build supports it.
    #[default]
    Auto,
    CpuOnly,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Where models are stored; `None` means the default folder.
    pub model_dir: Option<PathBuf>,
    pub backend: Backend,
    pub ollama_model: String,
    pub ollama_endpoint: String,
    /// Token budget for the sources shown to the model.
    pub context_tokens: usize,
    pub max_sources: usize,
    pub max_answer_tokens: usize,
    pub performance: Performance,
    pub gpu: Gpu,
    /// Build semantic search (embeddings) by default when indexing.
    pub embed_by_default: bool,
    pub recent: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            model_dir: None,
            backend: Backend::Auto,
            ollama_model: "qwen3:0.6b".into(),
            ollama_endpoint: "http://127.0.0.1:11434".into(),
            context_tokens: 1800,
            max_sources: 3,
            max_answer_tokens: 300,
            performance: Performance::Balanced,
            gpu: Gpu::Auto,
            embed_by_default: true,
            recent: Vec::new(),
        }
    }
}

impl Settings {
    /// Clamp to sane ranges so a corrupted or hand-edited file cannot break the app.
    pub fn sanitized(mut self) -> Self {
        self.context_tokens = self.context_tokens.clamp(400, 16_000);
        self.max_sources = self.max_sources.clamp(1, 8);
        self.max_answer_tokens = self.max_answer_tokens.clamp(32, 2000);
        self.recent.truncate(10);
        if self.ollama_model.trim().is_empty() {
            self.ollama_model = Settings::default().ollama_model;
        }
        if self.ollama_endpoint.trim().is_empty() {
            self.ollama_endpoint = Settings::default().ollama_endpoint;
        }
        self
    }

    pub fn load(dir: &Path) -> Self {
        std::fs::read(dir.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Settings>(&b).ok())
            .unwrap_or_default()
            .sanitized()
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join("settings.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).expect("settings serialize"))?;
        std::fs::rename(tmp, dir.join("settings.json"))
    }

    pub fn note_recent(&mut self, path: &Path) {
        let p = path.to_string_lossy().into_owned();
        self.recent.retain(|r| *r != p);
        self.recent.insert(0, p);
        self.recent.truncate(10);
    }

    pub fn threads(&self) -> i32 {
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        let n = match self.performance {
            Performance::Efficient => (cores / 4).max(1),
            Performance::Balanced => (cores / 2).max(2),
            Performance::Maximum => cores,
        };
        n as i32
    }
}
