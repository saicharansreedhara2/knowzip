//! Turns "these files and folders" into the list of files and names that a new
//! ZIP will contain. One planner serves the size estimate, the preview the
//! user confirms, and the builder, so they cannot disagree.
//!
//! Layout rules:
//! * One folder: its contents are stored at the top level (as always).
//! * One file: stored under its own name.
//! * Several items: stored relative to the closest folder that contains all of
//!   them, so a chosen folder keeps its name and loose files sit beside it.
//!   Items on different drives (no shared folder) keep just their own names.
//! * The same file reached twice (picked directly and inside a picked folder)
//!   is stored once. Names that still collide are never overwritten: the later
//!   one is renamed `name (2).ext` and the rename is reported.
//! * Symbolic links, unreadable files, OS clutter (`.DS_Store`, `Thumbs.db`,
//!   `desktop.ini`) and the output file itself are skipped and reported.

use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    path::{Component, Path, PathBuf},
};

use knowzip_archive::{is_knowzip_path, normalize_entry_name};
use walkdir::WalkDir;

#[derive(Debug, Clone)]
pub struct PlannedFile {
    /// Name inside the new ZIP.
    pub rel: String,
    pub path: PathBuf,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct SkippedFile {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct SelectionPlan {
    pub files: Vec<PlannedFile>,
    pub skipped: Vec<SkippedFile>,
    /// `(wanted name, name used)` for collisions that were resolved.
    pub renamed: Vec<(String, String)>,
    /// Files reached more than once and stored once.
    pub duplicates_ignored: usize,
    pub total_bytes: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    #[error("choose at least one file or folder")]
    Nothing,
    #[error("{0} does not exist or cannot be read")]
    Missing(PathBuf),
    #[error("none of the chosen items contain a file that can be included")]
    NoFiles,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

const CLUTTER: [&str; 4] = [".DS_Store", "Thumbs.db", "desktop.ini", ".localized"];

fn absolute(p: &Path) -> std::io::Result<PathBuf> {
    // Resolve `.` and `..` lexically; do not follow links (symlinks are skipped, not resolved).
    let abs = std::path::absolute(p)?;
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    Ok(out)
}

/// The closest folder that contains all of `dirs` (None when they only share a drive root).
pub fn common_ancestor(dirs: &[PathBuf]) -> Option<PathBuf> {
    let mut it = dirs.iter();
    let mut common: Vec<Component> = it.next()?.components().collect();
    for d in it {
        let n = common.iter().zip(d.components()).take_while(|(a, b)| **a == *b).count();
        common.truncate(n);
    }
    let p: PathBuf = common.into_iter().collect();
    // A bare root ("/" or "C:\") is not a useful shared folder.
    (p.parent().is_some()).then_some(p)
}

fn rel_string(p: &Path) -> String {
    p.components().filter_map(|c| match c { Component::Normal(s) => Some(s.to_string_lossy().into_owned()), _ => None }).collect::<Vec<_>>().join("/")
}

/// Plan the ZIP for `sources`. `out` (if given) is never included.
pub fn plan_selection(sources: &[PathBuf], out: Option<&Path>) -> Result<SelectionPlan, PlanError> {
    if sources.is_empty() {
        return Err(PlanError::Nothing);
    }
    let sources: Vec<PathBuf> = sources.iter().map(|s| absolute(s)).collect::<Result<_, _>>()?;
    for s in &sources {
        if std::fs::symlink_metadata(s).is_err() {
            return Err(PlanError::Missing(s.clone()));
        }
    }
    let out_paths: HashSet<PathBuf> = out
        .map(|o| {
            let o = absolute(o).unwrap_or_else(|_| o.to_path_buf());
            let mut tmp = o.as_os_str().to_owned();
            tmp.push(".tmp");
            [o, PathBuf::from(tmp)].into_iter().collect()
        })
        .unwrap_or_default();

    // How names are derived from a file's location.
    enum Base {
        /// Relative to this folder.
        Folder(PathBuf),
        /// Each source contributes its own name only (items from different drives).
        OwnName,
    }
    let base = match sources.as_slice() {
        [one] if std::fs::metadata(one).map(|m| m.is_dir()).unwrap_or(false) => Base::Folder(one.clone()),
        [one] => Base::Folder(one.parent().map(Path::to_path_buf).unwrap_or_default()),
        many => {
            let parents: Vec<PathBuf> = many.iter().map(|s| s.parent().map(Path::to_path_buf).unwrap_or_default()).collect();
            common_ancestor(&parents).map_or(Base::OwnName, Base::Folder)
        }
    };

    let mut plan = SelectionPlan::default();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    let mut candidates: Vec<(String, PathBuf, u64)> = Vec::new();

    for src in &sources {
        let meta = std::fs::symlink_metadata(src)?;
        if meta.file_type().is_symlink() {
            plan.skipped.push(SkippedFile { path: src.clone(), reason: "symbolic link (not followed)".into() });
            continue;
        }
        let top_name = || src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let name_for = |file: &Path| -> String {
            match &base {
                Base::Folder(b) => rel_string(file.strip_prefix(b).unwrap_or(file)),
                Base::OwnName => {
                    // `top_name()/<path below the source>`; a loose file is just its name.
                    match file.strip_prefix(src) {
                        Ok(rest) if rest.as_os_str().is_empty() => top_name(),
                        Ok(rest) => format!("{}/{}", top_name(), rel_string(rest)),
                        Err(_) => rel_string(file),
                    }
                }
            }
        };
        let mut take = |file: PathBuf, size: u64, plan: &mut SelectionPlan| {
            let fname = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if CLUTTER.contains(&fname.as_str()) {
                plan.skipped.push(SkippedFile { path: file, reason: "system clutter file".into() });
                return;
            }
            if out_paths.contains(&file) {
                plan.skipped.push(SkippedFile { path: file, reason: "this is the file being created".into() });
                return;
            }
            if !seen_paths.insert(file.clone()) {
                plan.duplicates_ignored += 1;
                return;
            }
            let rel = name_for(&file);
            match normalize_entry_name(&rel) {
                Ok(name) if !is_knowzip_path(&name) => {
                    if File::open(&file).is_err() {
                        plan.skipped.push(SkippedFile { path: file, reason: "cannot be read (permissions?)".into() });
                    } else {
                        candidates.push((name, file, size));
                    }
                }
                Ok(_) => plan.skipped.push(SkippedFile { path: file, reason: "the .knowzip folder is reserved for KnowZIP itself".into() }),
                Err(_) => plan.skipped.push(SkippedFile { path: file, reason: "the name cannot be stored in a ZIP".into() }),
            }
        };
        if meta.is_file() {
            take(src.clone(), meta.len(), &mut plan);
        } else if meta.is_dir() {
            for e in WalkDir::new(src).sort_by_file_name().min_depth(1) {
                let e = match e {
                    Ok(e) => e,
                    Err(err) => {
                        let path = err.path().map(Path::to_path_buf).unwrap_or_else(|| src.clone());
                        plan.skipped.push(SkippedFile { path, reason: format!("cannot be read ({err})") });
                        continue;
                    }
                };
                if e.path_is_symlink() {
                    plan.skipped.push(SkippedFile { path: e.path().to_path_buf(), reason: "symbolic link (not followed)".into() });
                } else if e.file_type().is_file() {
                    match e.metadata() {
                        Ok(m) => take(e.path().to_path_buf(), m.len(), &mut plan),
                        Err(err) => plan.skipped.push(SkippedFile { path: e.path().to_path_buf(), reason: format!("cannot be read ({err})") }),
                    }
                }
            }
        } else {
            plan.skipped.push(SkippedFile { path: src.clone(), reason: "not a regular file or folder".into() });
        }
    }

    // Deterministic order, then resolve name collisions without overwriting anything.
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut used: BTreeMap<String, ()> = BTreeMap::new();
    for (name, path, size) in candidates {
        let mut final_name = name.clone();
        let mut n = 2;
        while used.contains_key(&final_name.to_lowercase()) {
            final_name = numbered(&name, n);
            n += 1;
        }
        if final_name != name {
            plan.renamed.push((name, final_name.clone()));
        }
        used.insert(final_name.to_lowercase(), ());
        plan.total_bytes += size;
        plan.files.push(PlannedFile { rel: final_name, path, size });
    }
    if plan.files.is_empty() {
        return Err(PlanError::NoFiles);
    }
    Ok(plan)
}

/// `dir/name.ext` -> `dir/name (2).ext`
fn numbered(name: &str, n: usize) -> String {
    let (dir, file) = name.rsplit_once('/').map_or(("", name), |(d, f)| (d, f));
    let (stem, ext) = match file.rfind('.') {
        Some(i) if i > 0 => (&file[..i], &file[i..]),
        _ => (file, ""),
    };
    let f = format!("{stem} ({n}){ext}");
    if dir.is_empty() { f } else { format!("{dir}/{f}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn names(p: &SelectionPlan) -> Vec<&str> {
        p.files.iter().map(|f| f.rel.as_str()).collect()
    }

    fn tree(d: &Path) {
        for f in ["Reports/q1.txt", "Reports/deep/q2.txt", "Photos/a.jpg", "loose.txt", "Other/loose.txt"] {
            let p = d.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, f).unwrap();
        }
    }

    #[test]
    fn one_folder_keeps_the_old_layout_and_one_file_its_own_name() {
        let d = tempfile::tempdir().unwrap();
        tree(d.path());
        let p = plan_selection(&[d.path().join("Reports")], None).unwrap();
        assert_eq!(names(&p), ["deep/q2.txt", "q1.txt"]);
        let p = plan_selection(&[d.path().join("loose.txt")], None).unwrap();
        assert_eq!(names(&p), ["loose.txt"]);
    }

    #[test]
    fn several_items_are_stored_relative_to_their_common_folder() {
        let d = tempfile::tempdir().unwrap();
        tree(d.path());
        let p = plan_selection(&[d.path().join("Reports"), d.path().join("loose.txt"), d.path().join("Photos/a.jpg")], None).unwrap();
        assert_eq!(names(&p), ["Photos/a.jpg", "Reports/deep/q2.txt", "Reports/q1.txt", "loose.txt"]);
        assert!(p.renamed.is_empty());
        assert_eq!(p.total_bytes, p.files.iter().map(|f| f.size).sum::<u64>());
    }

    #[test]
    fn the_same_file_twice_is_stored_once_and_clashing_names_are_never_overwritten() {
        let d = tempfile::tempdir().unwrap();
        tree(d.path());
        // folder + a file inside it
        let p = plan_selection(&[d.path().join("Reports"), d.path().join("Reports/q1.txt")], None).unwrap();
        assert_eq!(p.files.len(), 2);
        assert_eq!(p.duplicates_ignored, 1);
        // numbered(): collisions get a visible suffix
        assert_eq!(numbered("a/b.txt", 2), "a/b (2).txt");
        assert_eq!(numbered("noext", 3), "noext (3)");
        assert_eq!(numbered(".hidden", 2), ".hidden (2)");
    }

    #[test]
    fn clutter_links_the_output_and_reserved_names_are_skipped_with_reasons() {
        let d = tempfile::tempdir().unwrap();
        tree(d.path());
        fs::write(d.path().join("Reports/.DS_Store"), "x").unwrap();
        fs::create_dir_all(d.path().join("Reports/.knowzip")).unwrap();
        fs::write(d.path().join("Reports/.knowzip/manifest.json"), "{}").unwrap();
        let out = d.path().join("Reports/result.zip");
        fs::write(&out, "partial").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(d.path().join("loose.txt"), d.path().join("Reports/link.txt")).unwrap();
        let p = plan_selection(&[d.path().join("Reports")], Some(&out)).unwrap();
        assert_eq!(names(&p), ["deep/q2.txt", "q1.txt"]);
        let reasons: Vec<&str> = p.skipped.iter().map(|s| s.reason.as_str()).collect();
        assert!(reasons.iter().any(|r| r.contains("clutter")));
        assert!(reasons.iter().any(|r| r.contains("being created")));
        assert!(reasons.iter().any(|r| r.contains("reserved")));
        #[cfg(unix)]
        assert!(reasons.iter().any(|r| r.contains("symbolic")));
    }

    #[test]
    fn errors_are_plain() {
        assert!(matches!(plan_selection(&[], None), Err(PlanError::Nothing)));
        assert!(matches!(plan_selection(&[PathBuf::from("/definitely/not/here")], None), Err(PlanError::Missing(_))));
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("empty")).unwrap();
        assert!(matches!(plan_selection(&[d.path().join("empty")], None), Err(PlanError::NoFiles)));
    }

    #[test]
    fn items_without_a_shared_folder_keep_their_own_names() {
        // Simulated: two roots with only "/" in common are handled by common_ancestor returning None.
        assert!(common_ancestor(&[PathBuf::from("/a/b"), PathBuf::from("/c/d")]).is_none());
        assert_eq!(common_ancestor(&[PathBuf::from("/a/b"), PathBuf::from("/a/c")]), Some(PathBuf::from("/a")));
    }
}
