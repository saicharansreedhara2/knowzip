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

/// Entries above this size (uncompressed) are held to a stricter compression ratio.
const BIG_ENTRY: u64 = 256 << 20;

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
        // Real text and data files shrink 3 to 15 times. A big entry that "shrinks" 200 times is
        // far more likely a bomb, and it is also the one that costs most memory to read.
        let max_ratio = if size > BIG_ENTRY { self.max_ratio.min(50) } else { self.max_ratio };
        if size > self.ratio_min_size && size / compressed.max(1) > max_ratio {
            return Err(LimitExceeded(format!("{name:?} compression ratio exceeds {max_ratio}:1")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Limits;

    #[test]
    fn big_entries_are_held_to_a_stricter_ratio() {
        let l = Limits::default();
        // 100 MB at 150:1 is allowed, 400 MB at 150:1 is not (real data shrinks 3 to 15 times)
        assert!(l.check_entry("a.json", 100 << 20, (100 << 20) / 150).is_ok());
        assert!(l.check_entry("a.json", 400 << 20, (400 << 20) / 150).is_err());
        assert!(l.check_entry("a.json", 400 << 20, (400 << 20) / 20).is_ok());
    }
}
