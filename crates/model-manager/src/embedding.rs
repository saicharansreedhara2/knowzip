//! Embedding model variants. An archive records exactly which build of the
//! model made its vectors (the hash of `model.onnx`), and vectors from
//! different builds cannot be compared, so several variants can be installed
//! side by side and the right one is picked per archive.

use crate::{Catalog, Kind, ModelEntry, ModelStore, Status};

/// The variant offered first to new installs.
pub const RECOMMENDED_EMBEDDING: &str = "multilingual-e5-small-fp16";

impl ModelEntry {
    /// The revision string an embedder reports for this model's `model.onnx`
    /// (`onnx-sha256:` and the first 16 hex digits of its SHA-256), known from
    /// the catalogue without loading anything.
    pub fn onnx_revision(&self) -> Option<String> {
        let f = self.files.iter().find(|f| f.name == "model.onnx")?;
        (self.kind == Kind::Embedding).then(|| format!("onnx-sha256:{}", &f.sha256[..16]))
    }
}

fn usable(store: &ModelStore, m: &ModelEntry) -> bool {
    matches!(store.status(m), Status::Installed | Status::Present)
}

/// The installed embedding model to use for **new** work: the one chosen as
/// active, else the recommended one, else any installed one.
pub fn preferred_embedding<'a>(store: &ModelStore, catalog: &'a Catalog) -> Option<&'a ModelEntry> {
    let active = store.active(Kind::Embedding).and_then(|id| catalog.get(&id)).filter(|m| usable(store, m));
    active
        .or_else(|| catalog.get(RECOMMENDED_EMBEDDING).filter(|m| usable(store, m)))
        .or_else(|| catalog.of_kind(Kind::Embedding).find(|m| usable(store, m)))
}

/// The installed embedding model whose build made vectors with this `revision`.
pub fn embedding_for_revision<'a>(store: &ModelStore, catalog: &'a Catalog, revision: &str) -> Option<&'a ModelEntry> {
    catalog.of_kind(Kind::Embedding).find(|m| m.onnx_revision().as_deref() == Some(revision) && usable(store, m))
}

/// The catalogue entry (installed or not) whose build made vectors with this `revision`.
pub fn catalog_entry_for_revision<'a>(catalog: &'a Catalog, revision: &str) -> Option<&'a ModelEntry> {
    catalog.of_kind(Kind::Embedding).find(|m| m.onnx_revision().as_deref() == Some(revision))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants_have_distinct_revisions_and_known_ids() {
        let c = Catalog::builtin();
        let ids: Vec<_> = c.of_kind(Kind::Embedding).map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["multilingual-e5-small-fp16", "multilingual-e5-small-int8"]);
        let revs: Vec<_> = c.of_kind(Kind::Embedding).map(|m| m.onnx_revision().unwrap()).collect();
        assert_ne!(revs[0], revs[1]);
        assert_eq!(revs[1], "onnx-sha256:f80102d3f2a1229f", "the 8-bit build earlier archives record");
        assert!(c.get(RECOMMENDED_EMBEDDING).is_some());
        assert_eq!(catalog_entry_for_revision(&c, &revs[0]).unwrap().id, "multilingual-e5-small-fp16");
        assert!(catalog_entry_for_revision(&c, "onnx-sha256:0000").is_none());
    }

    #[test]
    fn nothing_installed_means_nothing_preferred() {
        let d = tempfile::tempdir().unwrap();
        let store = ModelStore::new(d.path());
        let c = Catalog::builtin();
        assert!(preferred_embedding(&store, &c).is_none());
        assert!(embedding_for_revision(&store, &c, "onnx-sha256:f80102d3f2a1229f").is_none());
    }
}
