use std::{path::Path, sync::Mutex};

use knowzip_knowledge::{sha256_hex, EmbedError, Embedder, EmbeddingInfo};
use ort::{session::Session, value::Tensor};
use tokenizers::{PaddingParams, Tokenizer, TruncationParams};

#[derive(Debug, thiserror::Error)]
pub enum E5Error {
    #[error("model directory is missing {0}")]
    MissingFile(String),
    #[error("cannot load model: {0}")]
    Load(String),
}

const MODEL_ID: &str = "intfloat/multilingual-e5-small";
const MAX_TOKENS: usize = 512;

/// multilingual-e5 via ONNX Runtime. Applies the required `query: ` and
/// `passage: ` prefixes, mean-pools over the attention mask, and L2-normalizes.
///
/// Expects a directory with `model.onnx`, `tokenizer.json`, `config.json`.
pub struct E5Embedder {
    _env: ort::environment::Environment,
    session: Mutex<Session>,
    tokenizer: Tokenizer,
    info: EmbeddingInfo,
    wants_token_type_ids: bool,
    batch_size: usize,
}

impl E5Embedder {
    pub fn load(dir: &Path) -> Result<Self, E5Error> {
        let need = |n: &str| {
            let p = dir.join(n);
            p.is_file().then_some(p).ok_or_else(|| E5Error::MissingFile(n.to_string()))
        };
        let (model, tok, cfg) = (need("model.onnx")?, need("tokenizer.json")?, need("config.json")?);
        let hidden: u32 = serde_json::from_slice::<serde_json::Value>(
            &std::fs::read(cfg).map_err(|e| E5Error::Load(e.to_string()))?,
        )
        .ok()
        .and_then(|v| v["hidden_size"].as_u64())
        .ok_or_else(|| E5Error::Load("config.json has no hidden_size".into()))? as u32;

        // The model file's hash identifies exactly which weights made the vectors.
        let digest = sha256_hex(&std::fs::read(&model).map_err(|e| E5Error::Load(e.to_string()))?);
        // Telemetry off: inference stays fully local.
        let env = ort::environment::init()
            .with_name("knowzip")
            .with_telemetry(false)
            .build()
            .map_err(|e| E5Error::Load(e.to_string()))?;
        let session = Session::builder(&env)
            .and_then(|mut b| b.commit_from_file(&model))
            .map_err(|e| E5Error::Load(e.to_string()))?;
        let wants_token_type_ids = session.inputs().iter().any(|i| i.name() == "token_type_ids");

        let mut tokenizer = Tokenizer::from_file(tok).map_err(|e| E5Error::Load(e.to_string()))?;
        tokenizer
            .with_truncation(Some(TruncationParams { max_length: MAX_TOKENS, ..Default::default() }))
            .map_err(|e| E5Error::Load(e.to_string()))?;
        tokenizer.with_padding(Some(PaddingParams::default()));

        Ok(Self {
            _env: env,
            session: Mutex::new(session),
            tokenizer,
            info: EmbeddingInfo {
                model: MODEL_ID.into(),
                revision: format!("onnx-sha256:{}", &digest[..16]),
                dimensions: hidden,
                normalized: true,
                dtype: "f32".into(),
            },
            wants_token_type_ids,
            batch_size: 1,
        })
    }

    /// Texts per forward pass. Default 1: this int8 model quantizes
    /// activations dynamically per batch, so a chunk's vector would otherwise
    /// vary slightly (cosine ~0.997) with its batch-mates. Larger batches are
    /// ~2x faster but make vectors depend on batch composition.
    pub fn with_batch_size(mut self, n: usize) -> Self {
        self.batch_size = n.max(1);
        self
    }

    fn embed(&self, prefix: &str, texts: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError> {
        let err = |e: &dyn std::fmt::Display| EmbedError(e.to_string());
        let mut out = Vec::with_capacity(texts.len());
        for batch in texts.chunks(self.batch_size) {
            let inputs: Vec<String> = batch.iter().map(|t| format!("{prefix}{t}")).collect();
            let enc = self.tokenizer.encode_batch(inputs, true).map_err(|e| err(&e))?;
            let (b, s) = (enc.len(), enc[0].len());
            let ids: Vec<i64> = enc.iter().flat_map(|e| e.get_ids().iter().map(|&x| x as i64)).collect();
            let mask: Vec<i64> = enc.iter().flat_map(|e| e.get_attention_mask().iter().map(|&x| x as i64)).collect();

            let shape = [b as i64, s as i64];
            let mut feed = vec![
                ("input_ids", Tensor::from_array((shape, ids)).map_err(|e| err(&e))?.into_dyn()),
                ("attention_mask", Tensor::from_array((shape, mask.clone())).map_err(|e| err(&e))?.into_dyn()),
            ];
            if self.wants_token_type_ids {
                let zeros = vec![0i64; b * s];
                feed.push(("token_type_ids", Tensor::from_array((shape, zeros)).map_err(|e| err(&e))?.into_dyn()));
            }
            let mut session = self.session.lock().map_err(|_| EmbedError("model lock poisoned".into()))?;
            let outputs = session.run(feed).map_err(|e| err(&e))?;
            let (dims, hidden) = outputs[0].try_extract_tensor::<f32>().map_err(|e| err(&e))?;
            let h = self.info.dimensions as usize;
            if dims.len() != 3 || dims[2] as usize != h || hidden.len() != b * s * h {
                return Err(EmbedError(format!("unexpected model output shape {dims:?}")));
            }
            for i in 0..b {
                let mut v = vec![0f32; h];
                let mut n = 0f32;
                for t in 0..s {
                    if mask[i * s + t] == 1 {
                        n += 1.0;
                        let row = &hidden[(i * s + t) * h..(i * s + t + 1) * h];
                        v.iter_mut().zip(row).for_each(|(a, b)| *a += b);
                    }
                }
                v.iter_mut().for_each(|a| *a /= n.max(1.0));
                let norm = v.iter().map(|a| a * a).sum::<f32>().sqrt().max(1e-12);
                v.iter_mut().for_each(|a| *a /= norm);
                out.push(v);
            }
        }
        Ok(out)
    }
}

impl Embedder for E5Embedder {
    fn info(&self) -> EmbeddingInfo {
        self.info.clone()
    }

    fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError> {
        self.embed("passage: ", texts)
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, EmbedError> {
        Ok(self.embed("query: ", &[text])?.remove(0))
    }
}
