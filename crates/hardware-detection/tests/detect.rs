use knowzip_hardware_detection::*;

#[test]
fn detects_this_machine_sanely() {
    let hw = detect(&std::env::temp_dir());
    assert!(hw.total_ram_bytes >= 512 << 20, "{hw:?}");
    assert!(hw.available_ram_bytes <= hw.total_ram_bytes);
    assert!(hw.logical_cores >= 1 && hw.physical_cores >= 1 && hw.physical_cores <= hw.logical_cores);
    assert!(!hw.os.is_empty() && !hw.arch.is_empty());
    assert!(hw.free_disk_bytes > 0, "free disk should be found for the temp dir");
    if hw.is_apple_silicon() {
        assert!(hw.accelerators.contains(&Accelerator::Metal) && hw.gpus[0].unified_memory);
    }
    // serializes for UI/diagnostics
    let json = serde_json::to_string(&hw).unwrap();
    assert_eq!(serde_json::from_str::<Hardware>(&json).unwrap(), hw);
}

#[test]
fn free_disk_works_for_paths_that_do_not_exist_yet() {
    let p = std::env::temp_dir().join("knowzip-not-created/models/deep");
    assert!(free_disk_for(&p) > 0);
}

#[test]
fn parses_nvidia_smi_output() {
    let out = "NVIDIA GeForce RTX 4070, 12282\nNVIDIA A100-SXM4-40GB, 40960\n";
    let g = parse_nvidia_smi(out);
    assert_eq!(g.len(), 2);
    assert_eq!(g[0].name, "NVIDIA GeForce RTX 4070");
    assert_eq!(g[0].vram_bytes, Some(12282 * 1024 * 1024));
    assert!(!g[0].unified_memory);
    // commas inside the name are tolerated; garbage lines are skipped
    assert_eq!(parse_nvidia_smi("Tesla T4, Rev A, 15360")[0].name, "Tesla T4, Rev A");
    assert!(parse_nvidia_smi("NVIDIA-SMI has failed\n\nx, notanumber").is_empty());
}
