//! Hardware detection for model recommendations: OS, CPU, memory, GPUs,
//! available accelerator backends, and free disk space. Detection is
//! read-only and local; nothing is sent anywhere.

#![forbid(unsafe_code)]

mod power;
pub use power::{detect_power, parse_pmset_lowpower, parse_pmset_ps, read_sysfs, PowerState, Source as PowerSource};

use std::{path::Path, process::Command};

use serde::{Deserialize, Serialize};
use sysinfo::{Disks, System};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Accelerator {
    /// Apple GPU via Metal (llama.cpp's Apple backend).
    Metal,
    /// Core ML / Apple Neural Engine (embedding and classification models).
    CoreMl,
    Cuda,
    DirectMl,
    Vulkan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gpu {
    pub name: String,
    /// Dedicated video memory in bytes. `None` for unified-memory GPUs, which
    /// share system RAM, or when it could not be determined.
    pub vram_bytes: Option<u64>,
    pub unified_memory: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hardware {
    pub os: String,
    pub os_version: String,
    pub arch: String,
    pub cpu_brand: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub total_ram_bytes: u64,
    /// RAM the OS reports as available right now (includes reclaimable cache).
    pub available_ram_bytes: u64,
    pub gpus: Vec<Gpu>,
    pub accelerators: Vec<Accelerator>,
    /// Free space on the volume holding `model_dir`.
    pub free_disk_bytes: u64,
}

impl Hardware {
    pub fn is_apple_silicon(&self) -> bool {
        self.os == "macOS" && self.arch == "aarch64"
    }

    /// Dedicated GPU memory usable for weights, if a discrete GPU exists.
    pub fn best_vram_bytes(&self) -> Option<u64> {
        self.gpus.iter().filter_map(|g| g.vram_bytes).max()
    }
}

/// Parse `nvidia-smi --query-gpu=name,memory.total --format=csv,noheader,nounits`
/// (memory in MiB), e.g. `NVIDIA GeForce RTX 4070, 12282`.
pub fn parse_nvidia_smi(output: &str) -> Vec<Gpu> {
    output
        .lines()
        .filter_map(|l| {
            let (name, mem) = l.rsplit_once(',')?;
            let mib: u64 = mem.trim().parse().ok()?;
            let name = name.trim();
            (!name.is_empty()).then(|| Gpu { name: name.to_string(), vram_bytes: Some(mib * 1024 * 1024), unified_memory: false })
        })
        .collect()
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn os_label() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    }
}

/// Windows `canonicalize` returns `\\?\C:\...`, which never starts with a drive's mount point
/// (`C:\`), so drop the `\\?\` prefix. Other systems are unchanged.
fn plain_path(p: std::path::PathBuf) -> std::path::PathBuf {
    let text = p.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return std::path::PathBuf::from(format!(r"\\{rest}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) => std::path::PathBuf::from(rest),
        None => p,
    }
}

/// Free bytes on the disk that contains `path` (nearest existing ancestor).
pub fn free_disk_for(path: &Path) -> u64 {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let probe = plain_path(probe.canonicalize().unwrap_or(probe));
    let Ok(disks) = Disks::new_with_refreshed_list() else { return 0 };
    (&disks)
        .into_iter()
        .filter(|d| probe.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map_or(0, |d| d.available_space())
}

/// Total and currently available memory in bytes, without the slower GPU
/// probing `detect` does. `(0, 0)` if it cannot be read.
pub fn memory() -> (u64, u64) {
    let Ok(mut sys) = System::new() else { return (0, 0) };
    sys.refresh_memory();
    (sys.total_memory(), sys.available_memory())
}

/// Inspect this machine. `model_dir` is where models will be stored (used
/// for the free-disk figure).
pub fn detect(model_dir: &Path) -> Hardware {
    let Ok(mut sys) = System::new() else {
        return fallback(model_dir);
    };
    sys.refresh_memory();
    sys.refresh_cpu_all();
    let cpu_brand = sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default();
    let os = os_label();
    let arch = std::env::consts::ARCH.to_string();
    let apple = os == "macOS" && arch == "aarch64";

    let mut gpus = Vec::new();
    let mut accelerators = Vec::new();
    if apple {
        gpus.push(Gpu { name: cpu_brand.clone(), vram_bytes: None, unified_memory: true });
        accelerators.extend([Accelerator::Metal, Accelerator::CoreMl]);
    }
    if let Some(out) = run("nvidia-smi", &["--query-gpu=name,memory.total", "--format=csv,noheader,nounits"]) {
        let found = parse_nvidia_smi(&out);
        if !found.is_empty() {
            accelerators.push(Accelerator::Cuda);
            gpus.extend(found);
        }
    }
    if os == "Windows" {
        accelerators.push(Accelerator::DirectMl);
    }
    if os == "Linux" && run("vulkaninfo", &["--summary"]).is_some() {
        accelerators.push(Accelerator::Vulkan);
    }

    Hardware {
        os: os.to_string(),
        os_version: System::long_os_version().unwrap_or_default(),
        arch,
        cpu_brand,
        physical_cores: System::physical_core_count().unwrap_or_else(|_| sys.cpus().len()).max(1),
        logical_cores: sys.cpus().len(),
        total_ram_bytes: sys.total_memory(),
        available_ram_bytes: sys.available_memory(),
        gpus,
        accelerators,
        free_disk_bytes: free_disk_for(model_dir),
    }
}

/// Minimal result when the OS refuses to report system information.
fn fallback(model_dir: &Path) -> Hardware {
    Hardware {
        os: os_label().to_string(),
        os_version: String::new(),
        arch: std::env::consts::ARCH.to_string(),
        cpu_brand: String::new(),
        physical_cores: 1,
        logical_cores: 1,
        total_ram_bytes: 0,
        available_ram_bytes: 0,
        gpus: vec![],
        accelerators: vec![],
        free_disk_bytes: free_disk_for(model_dir),
    }
}

pub fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0 * 1024.0)
}

#[cfg(test)]
mod plain_path_tests {
    use super::plain_path;
    use std::path::PathBuf;

    #[test]
    fn verbatim_prefixes_are_dropped() {
        assert_eq!(plain_path(PathBuf::from(r"\\?\C:\Users\a")), PathBuf::from(r"C:\Users\a"));
        assert_eq!(plain_path(PathBuf::from(r"\\?\UNC\srv\share\a")), PathBuf::from(r"\\srv\share\a"));
        assert_eq!(plain_path(PathBuf::from("/tmp/a")), PathBuf::from("/tmp/a"));
    }
}
