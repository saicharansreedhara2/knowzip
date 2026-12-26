use knowzip_hardware_detection::{Accelerator, Gpu, Hardware};
use knowzip_model_manager::*;

const GIB: u64 = 1 << 30;

fn hw(os: &str, arch: &str, ram_gib: u64, avail_gib: u64, gpus: Vec<Gpu>) -> Hardware {
    Hardware {
        os: os.into(), os_version: String::new(), arch: arch.into(), cpu_brand: "test".into(),
        physical_cores: 4, logical_cores: 8, total_ram_bytes: ram_gib * GIB, available_ram_bytes: avail_gib * GIB,
        accelerators: if gpus.is_empty() { vec![] } else { vec![Accelerator::Cuda] }, gpus, free_disk_bytes: 100 * GIB,
    }
}
fn mac(ram: u64) -> Hardware {
    let mut h = hw("macOS", "aarch64", ram, ram * 6 / 10, vec![Gpu { name: "Apple".into(), vram_bytes: None, unified_memory: true }]);
    h.accelerators = vec![Accelerator::Metal];
    h
}

#[test]
fn builtin_catalog_is_valid_and_complete() {
    let c = Catalog::builtin();
    assert!(c.validate().is_ok());
    assert!(c.of_kind(Kind::Generation).count() >= 5);
    assert!(c.get("multilingual-e5-small-int8").is_some_and(|m| m.kind == Kind::Embedding && m.license == "mit"));
    assert!(c.get("multilingual-e5-small-fp16").is_some_and(|m| m.kind == Kind::Embedding && m.license == "mit"));
    let d: Vec<_> = c.models.iter().filter(|m| m.tier == Tier::Default && m.kind == Kind::Generation).collect();
    assert_eq!(d.len(), 1, "exactly one default generation model");
    assert!(d[0].id.starts_with("qwen3-0.6b"));
    for m in &c.models {
        assert!(!m.license.is_empty() && (m.verified == "2026-12-25" || m.verified == "2026-12-26"));
        for f in &m.files {
            assert!(f.url.contains(&m.source.revision), "{} must be pinned to its revision", f.name);
        }
    }
}

#[test]
fn catalog_rejects_unsafe_or_unpinned_entries() {
    let base = include_str!("../src/catalog.json");
    let mut v: serde_json::Value = serde_json::from_str(base).unwrap();
    let with = |f: &dyn Fn(&mut serde_json::Value)| {
        let mut x = v.clone();
        f(&mut x["models"][0]);
        Catalog::from_json(&x.to_string())
    };
    assert!(with(&|m| m["files"][0]["name"] = "../evil".into()).is_err());
    assert!(with(&|m| m["files"][0]["sha256"] = "abc".into()).is_err());
    assert!(with(&|m| m["files"][0]["url"] = "http://example.com/resolve/abc/x".into()).is_err());
    assert!(with(&|m| m["files"][0]["url"] = "https://huggingface.co/x/resolve/main/x.gguf".into()).is_err(), "unpinned revision");
    assert!(with(&|m| m["license"] = "".into()).is_err());
    assert!(with(&|m| m["arch"] = serde_json::Value::Null).is_err());
    let first = v["models"][0].clone();
    v["models"].as_array_mut().unwrap().push(first);
    assert!(Catalog::from_json(&v.to_string()).is_err(), "duplicate id");
    assert!(Catalog::from_json("{").is_err());
}

#[test]
fn kv_cache_and_memory_estimates() {
    let c = Catalog::builtin();
    let q06 = c.get("qwen3-0.6b-q4_k_m").unwrap();
    // 2 (K,V) * 28 layers * 8 kv heads * 128 dim * 2 bytes = 114688 bytes per token
    assert_eq!(kv_cache_bytes(q06, 1000), 114_688_000);
    assert!(memory_required(q06, 4096) > q06.download_bytes() + kv_cache_bytes(q06, 4096));
    // context beyond the model's maximum is capped, not extrapolated
    assert_eq!(kv_cache_bytes(q06, 10_000_000), kv_cache_bytes(q06, 40_960));
    assert_eq!(kv_cache_bytes(c.get("multilingual-e5-small-int8").unwrap(), 4096), 0);
}

#[test]
fn recommendations_scale_with_hardware_and_stay_conservative() {
    let c = Catalog::builtin();
    let pick = |h: &Hardware| recommend(&c, h, 4096).pick;
    // 8 GB Apple silicon (this development machine): small model, never the 4B
    let p8 = pick(&mac(8)).unwrap();
    assert!(p8 == "qwen3-1.7b-q4_k_m" || p8 == "qwen3-0.6b-q4_k_m", "{p8}");
    let r8 = recommend(&c, &mac(8), 4096);
    let four_b = r8.ranked.iter().find(|a| a.id == "qwen3-4b-q4_k_m").unwrap();
    assert!(four_b.verdict <= Verdict::Tight, "a 4B model must not be called comfortable on 8 GB: {four_b:?}");
    // 16 GB and 64 GB machines get bigger models
    assert_eq!(pick(&mac(16)).as_deref(), Some("qwen3-4b-q4_k_m"));
    assert_eq!(pick(&mac(64)).as_deref(), Some("qwen3-4b-q4_k_m"), "optional models are never auto-picked");
    // a 4 GB laptop gets the 0.6B default or nothing, never something that does not fit
    let tiny = hw("Linux", "x86_64", 4, 2, vec![]);
    let r = recommend(&c, &tiny, 4096);
    assert!(matches!(r.pick.as_deref(), None | Some("qwen3-0.6b-q4_k_m")), "{:?}", r.pick);
    // dedicated GPU: weights must fit in VRAM
    let gpu6 = hw("Linux", "x86_64", 32, 24, vec![Gpu { name: "RTX".into(), vram_bytes: Some(6 * GIB), unified_memory: false }]);
    let r = recommend(&c, &gpu6, 4096);
    assert_eq!(r.budget.placement, Placement::Gpu);
    assert_eq!(r.pick.as_deref(), Some("qwen3-4b-q4_k_m"));
    // low free RAM on a CPU machine shrinks the budget
    let busy = hw("Windows", "x86_64", 16, 3, vec![]);
    let idle = hw("Windows", "x86_64", 16, 12, vec![]);
    assert!(budget(&busy).bytes < budget(&idle).bytes);
}

#[test]
fn verdict_thresholds_and_disk_check() {
    assert_eq!(verdict(50, 100), Verdict::Comfortable);
    assert_eq!(verdict(80, 100), Verdict::Fits);
    assert_eq!(verdict(95, 100), Verdict::Tight);
    assert_eq!(verdict(101, 100), Verdict::TooLarge);
    assert_eq!(verdict(1, 0), Verdict::TooLarge);
    let c = Catalog::builtin();
    let mut h = mac(16);
    h.free_disk_bytes = GIB; // 1 GiB free
    let b = budget(&h);
    let a = assess(c.get("qwen3-4b-q4_k_m").unwrap(), &h, 4096, &b, false);
    assert!(!a.enough_disk && a.notes.iter().any(|n| n.contains("disk")));
    assert!(assess(c.get("qwen3-4b-q4_k_m").unwrap(), &h, 4096, &b, true).enough_disk, "installed models need no download space");
    let hybrid = assess(c.get("smollm3-3b-q4_k_m").unwrap(), &h, 4096, &b, true);
    assert!(hybrid.notes.iter().any(|n| n.contains("upper bound")));
}
