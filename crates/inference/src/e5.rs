use std::{
    path::Path,
    sync::{Mutex, OnceLock},
};

use knowzip_knowledge::{EmbedError, Embedder, EmbeddingInfo};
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
    session: Mutex<Session>,
    tokenizer: Tokenizer,
    info: EmbeddingInfo,
    wants_token_type_ids: bool,
    batch_size: usize,
    accel: EmbedAccel,
}

/// ONNX Runtime allows one environment per process, and a model that is freed
/// (idle unloading) must be loadable again, so the environment outlives every
/// embedder. Telemetry is off: inference stays fully local.
fn environment() -> Result<&'static ort::environment::Environment, E5Error> {
    static ENV: OnceLock<Result<ort::environment::Environment, String>> = OnceLock::new();
    ENV.get_or_init(|| ort::environment::init().with_name("knowzip").with_telemetry(false).build().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| E5Error::Load(e.clone()))
}

/// Attach the execution provider for `accel`. Providers that are not built into
/// this binary are an error here, which the caller turns into a processor fallback.
#[allow(unused_variables, unused_mut)]
fn register(mut builder: ort::session::builder::SessionBuilder, accel: EmbedAccel, opts: &E5Options) -> Result<ort::session::builder::SessionBuilder, E5Error> {
    let err = |e: &dyn std::fmt::Display| E5Error::Load(e.to_string());
    match accel {
        EmbedAccel::Cpu => Ok(builder),
        #[cfg(target_os = "macos")]
        EmbedAccel::CoreMl => {
            use ort::ep::{coreml::ComputeUnits, CoreML};
            let mut ep = CoreML::default().with_compute_units(ComputeUnits::All).with_static_input_shapes(false);
            if let Some(dir) = &opts.coreml_cache {
                std::fs::create_dir_all(dir).map_err(|e| err(&e))?;
                ep = ep.with_model_cache_dir(dir.to_string_lossy());
            }
            builder.with_execution_providers([ep.build().error_on_failure()]).map_err(|e| err(&e))
        }
        #[cfg(feature = "ort-cuda")]
        EmbedAccel::Cuda => builder.with_execution_providers([ort::ep::CUDA::default().build().error_on_failure()]).map_err(|e| err(&e)),
        #[cfg(feature = "directml")]
        EmbedAccel::DirectMl => {
            // DirectML requires sequential execution and no memory pattern.
            builder = builder.with_memory_pattern(false).map_err(|e| err(&e))?;
            builder.with_execution_providers([ort::ep::DirectML::default().build().error_on_failure()]).map_err(|e| err(&e))
        }
        other => Err(E5Error::Load(format!("this build of KnowZIP does not include {}", other.label()))),
    }
}

/// SHA-256 of a file, streamed (the model is over 100 MB; do not hold it in memory to hash it).
fn sha256_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = <sha2::Sha256 as sha2::Digest>::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha2::Digest::update(&mut h, &buf[..n]);
    }
    Ok(hex::encode(sha2::Digest::finalize(h)))
}

/// How the embedding model uses the CPU.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct E5Options {
    /// Worker threads; `None` lets ONNX Runtime choose (about one per core).
    pub threads: Option<usize>,
    /// Let idle worker threads spin-wait between operators. Off by default: measured,
    /// it was slower and used about 5x the CPU time (heat, battery) while waiting.
    pub spin_wait: bool,
    /// Where the model runs. Anything that cannot be used (not built in, no
    /// GPU or driver) falls back to the processor, and `E5Embedder::accelerator`
    /// reports what is really in use. Vectors differ very slightly from the processor's.
    pub accel: EmbedAccel,
    /// Where Core ML keeps its compiled copy of the model, so it is compiled once.
    pub coreml_cache: Option<std::path::PathBuf>,
}

/// Hardware the embedding model can run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EmbedAccel {
    /// The processor: the default, works everywhere.
    #[default]
    Cpu,
    /// Apple Neural Engine and GPU through Core ML (Macs).
    CoreMl,
    /// NVIDIA GPU through CUDA (builds with the `cuda` feature).
    Cuda,
    /// Any DirectX 12 GPU on Windows (builds with the `directml` feature).
    DirectMl,
}

impl EmbedAccel {
    pub const ALL: [EmbedAccel; 4] = [Self::Cpu, Self::CoreMl, Self::Cuda, Self::DirectMl];

    /// Whether this build contains the code for it (not whether the hardware exists).
    pub fn is_built_in(self) -> bool {
        match self {
            Self::Cpu => true,
            Self::CoreMl => cfg!(target_os = "macos"),
            Self::Cuda => cfg!(feature = "ort-cuda"),
            Self::DirectMl => cfg!(feature = "directml"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => "Processor",
            Self::CoreMl => "Apple Neural Engine and GPU (Core ML)",
            Self::Cuda => "NVIDIA GPU (CUDA)",
            Self::DirectMl => "Windows GPU (DirectML)",
        }
    }
}

impl E5Embedder {
    pub fn load(dir: &Path) -> Result<Self, E5Error> {
        Self::load_with(dir, E5Options::default())
    }

    pub fn load_with(dir: &Path, opts: E5Options) -> Result<Self, E5Error> {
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
        let digest = sha256_file(&model).map_err(|e| E5Error::Load(e.to_string()))?;
        let env = environment()?;
        let load_err = |e: &dyn std::fmt::Display| E5Error::Load(e.to_string());
        // Try the requested hardware first and fall back to the processor if it cannot be used.
        let build = |accel: EmbedAccel| -> Result<Session, E5Error> {
            let mut builder = Session::builder(env).map_err(|e| load_err(&e))?;
            if let Some(n) = opts.threads {
                builder = builder.with_intra_threads(n.max(1)).map_err(|e| load_err(&e))?;
            }
            builder = builder.with_intra_op_spinning(opts.spin_wait).map_err(|e| load_err(&e))?;
            builder = register(builder, accel, &opts)?;
            builder.commit_from_file(&model).map_err(|e| load_err(&e))
        };
        let (session, used) = match build(opts.accel) {
            Ok(s) => (s, opts.accel),
            Err(_) if opts.accel != EmbedAccel::Cpu => (build(EmbedAccel::Cpu)?, EmbedAccel::Cpu),
            Err(e) => return Err(e),
        };
        let wants_token_type_ids = session.inputs().iter().any(|i| i.name() == "token_type_ids");

        let mut tokenizer = Tokenizer::from_file(tok).map_err(|e| E5Error::Load(e.to_string()))?;
        tokenizer
            .with_truncation(Some(TruncationParams { max_length: MAX_TOKENS, ..Default::default() }))
            .map_err(|e| E5Error::Load(e.to_string()))?;
        tokenizer.with_padding(Some(PaddingParams::default()));

        Ok(Self {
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
            accel: used,
        })
    }

    /// The hardware the model actually runs on (the processor if the requested one was unavailable).
    pub fn accelerator(&self) -> EmbedAccel {
        self.accel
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
