/// Resource limits applied when reading untrusted archives.
///
/// Declared sizes in a ZIP can lie, so limits are enforced both on declared
/// metadata (inspection) and on bytes actually produced (extraction).
#[derive(Debug, Clone)]
pub struct Limits {
    pub max_entries: usize,
    pub max_entry_size: u64,
    pub max_total_size: u64,
    /// Maximum uncompressed/compressed ratio, checked once an entry exceeds
    /// `ratio_min_size` so tiny files do not trip it.
    pub max_ratio: u64,
    pub ratio_min_size: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_entries: 100_000,
            max_entry_size: 4 << 30,
            max_total_size: 16 << 30,
            max_ratio: 200,
            ratio_min_size: 1 << 20,
        }
    }
}

impl Limits {
    /// A copy with a lower per-entry size limit, for reading small metadata
    /// files (manifest, integrity data) into memory.
    pub fn with_max_entry_size(&self, bytes: u64) -> Limits {
        Limits { max_entry_size: bytes.min(self.max_entry_size), ..self.clone() }
    }

    pub(crate) fn check_entry(&self, name: &str, size: u64, compressed: u64) -> crate::Result<()> {
        use crate::Error::LimitExceeded;
        if size > self.max_entry_size {
            return Err(LimitExceeded(format!("{name:?} is {size} bytes")));
        }
        if size > self.ratio_min_size && size / compressed.max(1) > self.max_ratio {
            return Err(LimitExceeded(format!(
                "{name:?} compression ratio exceeds {}:1",
                self.max_ratio
            )));
        }
        Ok(())
    }
}
