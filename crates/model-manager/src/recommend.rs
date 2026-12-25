//! Conservative model recommendations. RAM alone is not enough: the budget
//! subtracts OS overhead and the other KnowZIP components, and a model's
//! need is weights + KV cache for the chosen context + runtime buffers.

use knowzip_hardware_detection::Hardware;
use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, Kind, ModelEntry, Tier};

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const MIB: u64 = 1024 * 1024;

/// KV cache bytes for `ctx` tokens at f16 (2 bytes) for keys and values.
pub fn kv_cache_bytes(m: &ModelEntry, ctx: u64) -> u64 {
    m.arch.as_ref().map_or(0, |a| 2 * a.layers * a.kv_heads * a.head_dim * 2 * ctx.min(a.max_context))
}

/// Estimated resident memory to run `m` with `ctx` tokens of context:
/// weights, KV cache, and ~10% plus 256 MiB for compute buffers.
pub fn memory_required(m: &ModelEntry, ctx: u64) -> u64 {
    let weights = m.download_bytes();
    weights + kv_cache_bytes(m, ctx) + weights / 10 + 256 * MIB
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Placement {
    /// Weights live in dedicated GPU memory.
    Gpu,
    /// Unified memory (Apple silicon): GPU and CPU share RAM.
    Unified,
    Cpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Verdict {
    TooLarge,
    /// Would fit but leaves almost no headroom.
    Tight,
    Fits,
    Comfortable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Budget {
    pub placement: Placement,
    /// Memory this machine can give to a generation model.
    pub bytes: u64,
    /// A model is "comfortable" at or below this share of the budget.
    pub comfortable_ratio: f64,
    pub explanation: String,
}

/// Memory KnowZIP keeps for itself while a model runs: the embedding model,
/// the open index, and the app.
const RESERVED_FOR_APP: u64 = 1024 * MIB;

pub fn budget(hw: &Hardware) -> Budget {
    let total = hw.total_ram_bytes;
    // The OS and other applications: at least 3.5 GiB (macOS with a few apps
    // open uses about 4 GiB) or a quarter of RAM, but never more than half.
    let os_reserve = ((3.5 * GIB) as u64).max(total / 4).min(total / 2);
    let ram_budget = total.saturating_sub(os_reserve).saturating_sub(RESERVED_FOR_APP);
    // Only memory that is actually free right now can be used without swapping.
    let live_cap = hw.available_ram_bytes.saturating_sub(RESERVED_FOR_APP / 2);

    if let Some(vram) = hw.best_vram_bytes() {
        let bytes = (vram as f64 * 0.9) as u64;
        return Budget {
            placement: Placement::Gpu,
            bytes: bytes.saturating_sub(300 * MIB),
            comfortable_ratio: 0.75, // dedicated memory: the OS does not compete for it
            explanation: format!("{:.1} GiB of GPU memory, keeping 10% and 300 MiB free", vram as f64 / GIB),
        };
    }
    if hw.is_apple_silicon() {
        // macOS lets the GPU wire roughly two thirds of unified memory.
        let gpu_cap = (total as f64 * 0.66) as u64;
        let bytes = ram_budget.min(gpu_cap);
        return Budget {
            placement: Placement::Unified,
            bytes,
            comfortable_ratio: 0.65,
            explanation: format!(
                "{:.1} GiB RAM minus {:.1} GiB for macOS and other apps minus {:.1} GiB for KnowZIP itself (GPU limit {:.1} GiB)",
                total as f64 / GIB, os_reserve as f64 / GIB, RESERVED_FOR_APP as f64 / GIB, gpu_cap as f64 / GIB
            ),
        };
    }
    Budget {
        placement: Placement::Cpu,
        bytes: ram_budget.min(live_cap.max(ram_budget / 2)),
        comfortable_ratio: 0.65,
        explanation: format!("{:.1} GiB RAM minus {:.1} GiB for the OS and other apps minus {:.1} GiB for KnowZIP itself", total as f64 / GIB, os_reserve as f64 / GIB, RESERVED_FOR_APP as f64 / GIB),
    }
}

pub fn verdict(required: u64, budget: u64) -> Verdict {
    verdict_with(required, budget, 0.65)
}

pub fn verdict_with(required: u64, budget: u64, comfortable_ratio: f64) -> Verdict {
    if budget == 0 || required > budget {
        Verdict::TooLarge
    } else if required as f64 > 0.9 * budget as f64 {
        Verdict::Tight
    } else if required as f64 > comfortable_ratio * budget as f64 {
        Verdict::Fits
    } else {
        Verdict::Comfortable
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assessment {
    pub id: String,
    pub required_bytes: u64,
    pub verdict: Verdict,
    pub enough_disk: bool,
    pub notes: Vec<String>,
}

pub fn assess(m: &ModelEntry, hw: &Hardware, ctx: u64, b: &Budget, already_installed: bool) -> Assessment {
    let required = memory_required(m, ctx);
    let mut notes = Vec::new();
    if m.arch.as_ref().is_some_and(|a| a.hybrid) {
        notes.push("memory estimate is an upper bound (hybrid attention)".to_string());
    }
    if m.arch.as_ref().is_some_and(|a| ctx > a.max_context) {
        notes.push(format!("context capped at the model's maximum of {}", m.arch.as_ref().unwrap().max_context));
    }
    let enough_disk = already_installed || hw.free_disk_bytes >= m.download_bytes() + m.download_bytes() / 5;
    if !enough_disk {
        notes.push("not enough free disk space to download".to_string());
    }
    Assessment { id: m.id.clone(), required_bytes: required, verdict: verdict_with(required, b.bytes, b.comfortable_ratio), enough_disk, notes }
}

/// Quality ordering: more parameters first, then higher-fidelity quantization.
fn quality_key(m: &ModelEntry) -> (u64, u64) {
    let quant_rank = match m.quantization.as_str() {
        "Q8_0" => 3,
        "Q6_K" => 2,
        _ => 1,
    };
    ((m.params_billion * 100.0) as u64, quant_rank)
}

#[derive(Debug, Clone)]
pub struct Recommendation {
    pub budget: Budget,
    /// The best model that fits comfortably, if any.
    pub pick: Option<String>,
    /// Every generation model with its assessment, best first.
    pub ranked: Vec<Assessment>,
}

/// Recommend a generation model: the highest-quality catalogue entry that
/// fits *comfortably* (at most 65% of the budget, 75% for dedicated GPU memory) and whose download fits on
/// disk. Models marked `Optional` are never auto-picked over a
/// `Default`/`Recommended` one of similar size, and an unevaluated model
/// (hybrid attention) is never auto-picked.
pub fn recommend(catalog: &Catalog, hw: &Hardware, ctx: u64) -> Recommendation {
    let b = budget(hw);
    let mut ranked: Vec<(&ModelEntry, Assessment)> =
        catalog.of_kind(Kind::Generation).map(|m| (m, assess(m, hw, ctx, &b, false))).collect();
    ranked.sort_by_key(|(m, _)| std::cmp::Reverse(quality_key(m)));
    let pick = ranked
        .iter()
        .filter(|(m, a)| a.verdict == Verdict::Comfortable && a.enough_disk && m.tier != Tier::Optional)
        .map(|(m, _)| m.id.clone())
        .next()
        .or_else(|| {
            // Nothing recommended fits comfortably: fall back to the smallest model that fits at all.
            ranked.iter().rev().find(|(_, a)| a.verdict >= Verdict::Fits && a.enough_disk).map(|(m, _)| m.id.clone())
        });
    Recommendation { budget: b, pick, ranked: ranked.into_iter().map(|(_, a)| a).collect() }
}
