//! "Install the `knowzip` command": a link named `knowzip` that points at this
//! app's own executable. The app checks its start-up name and, when it was
//! started as `knowzip`, behaves as the command line tool instead of opening a
//! window. No second program is shipped, nothing needs administrator rights,
//! and the link is removed again from the same place.

use std::{
    io,
    path::{Path, PathBuf},
};

pub const COMMAND: &str = "knowzip";

/// True when this process was started under the command's name.
pub fn started_as_command(argv0: Option<&std::ffi::OsStr>) -> bool {
    argv0.map(Path::new).and_then(|p| p.file_stem()).is_some_and(|s| s == COMMAND)
}

/// Where the link can go, best first: a folder every shell already searches,
/// then one in the home folder (which may need a PATH line).
pub fn candidate_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("/usr/local/bin")];
    if let Some(h) = home {
        v.push(h.join(".local/bin"));
    }
    v
}

fn is_ours(link: &Path) -> bool {
    std::fs::read_link(link)
        .map(|t| t.file_name().is_some_and(|n| n.to_string_lossy().starts_with("knowzip-desktop")))
        .unwrap_or(false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub link: PathBuf,
    /// The link points at the running app (false: it points at an older or moved copy).
    pub current: bool,
}

/// Find a link we created in any of `dirs`.
pub fn find(dirs: &[PathBuf], exe: &Path) -> Option<Installed> {
    dirs.iter().map(|d| d.join(COMMAND)).find(|l| is_ours(l)).map(|link| {
        let current = std::fs::read_link(&link).is_ok_and(|t| t == exe) && exe.exists();
        Installed { link, current }
    })
}

fn writable_dir(d: &Path) -> bool {
    d.is_dir() && std::fs::metadata(d).is_ok_and(|m| !m.permissions().readonly()) && {
        let probe = d.join(".knowzip-write-test");
        let ok = std::fs::write(&probe, b"").is_ok();
        let _ = std::fs::remove_file(&probe);
        ok
    }
}

/// Create (or refresh) the link in the first suitable folder of `dirs`.
#[cfg(unix)]
pub fn install(dirs: &[PathBuf], exe: &Path) -> io::Result<PathBuf> {
    if exe.to_string_lossy().contains("/AppTranslocation/") {
        return Err(io::Error::other("move KnowZIP to your Applications folder first, then try again"));
    }
    let dir = dirs
        .iter()
        .find(|d| writable_dir(d))
        .cloned()
        .or_else(|| dirs.last().filter(|d| std::fs::create_dir_all(d).is_ok()).cloned())
        .ok_or_else(|| io::Error::other("no folder for the command is writable"))?;
    let link = dir.join(COMMAND);
    match std::fs::symlink_metadata(&link) {
        Ok(m) if m.file_type().is_symlink() && is_ours(&link) => std::fs::remove_file(&link)?,
        Ok(_) => return Err(io::Error::other(format!("{} already exists and is not a link made by KnowZIP; it was left alone", link.display()))),
        Err(_) => {}
    }
    std::os::unix::fs::symlink(exe, &link)?;
    Ok(link)
}

#[cfg(not(unix))]
pub fn install(_dirs: &[PathBuf], _exe: &Path) -> io::Result<PathBuf> {
    Err(io::Error::other("installing the command is only available on macOS and Linux"))
}

/// Remove a link we made; anything else named `knowzip` is never touched.
pub fn remove(dirs: &[PathBuf]) -> io::Result<bool> {
    let mut removed = false;
    for d in dirs {
        let l = d.join(COMMAND);
        if is_ours(&l) {
            std::fs::remove_file(l)?;
            removed = true;
        }
    }
    Ok(removed)
}

/// A shell line to add when the chosen folder is not searched by default.
pub fn path_hint(link: &Path) -> Option<String> {
    let dir = link.parent()?;
    (dir != Path::new("/usr/local/bin")).then(|| format!("export PATH=\"{}:$PATH\"", dir.display().to_string().replacen(&std::env::var("HOME").unwrap_or_default(), "$HOME", 1)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn fake_exe(d: &Path) -> PathBuf {
        let p = d.join("KnowZIP.app/Contents/MacOS/knowzip-desktop");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        p
    }

    #[test]
    fn recognizes_the_command_name_however_it_is_invoked() {
        use std::ffi::OsStr;
        assert!(started_as_command(Some(OsStr::new("knowzip"))));
        assert!(started_as_command(Some(OsStr::new("/usr/local/bin/knowzip"))));
        assert!(!started_as_command(Some(OsStr::new("/Applications/KnowZIP.app/Contents/MacOS/knowzip-desktop"))));
        assert!(!started_as_command(None));
    }

    #[test]
    fn install_find_refresh_and_remove() {
        let d = tempfile::tempdir().unwrap();
        let (exe, bin) = (fake_exe(d.path()), d.path().join("bin"));
        std::fs::create_dir_all(&bin).unwrap();
        let dirs = vec![bin.clone()];
        assert_eq!(find(&dirs, &exe), None);
        let link = install(&dirs, &exe).unwrap();
        assert_eq!(link, bin.join("knowzip"));
        assert_eq!(find(&dirs, &exe), Some(Installed { link: link.clone(), current: true }));
        // the app moves: the old link is reported stale, and installing again repairs it
        let moved = fake_exe(&d.path().join("elsewhere"));
        assert!(!find(&dirs, &moved).unwrap().current);
        install(&dirs, &moved).unwrap();
        assert!(find(&dirs, &moved).unwrap().current);
        assert!(remove(&dirs).unwrap());
        assert!(!bin.join("knowzip").exists());
        assert!(!remove(&dirs).unwrap());
    }

    #[test]
    fn another_program_called_knowzip_is_never_overwritten_or_removed() {
        let d = tempfile::tempdir().unwrap();
        let (exe, bin) = (fake_exe(d.path()), d.path().join("bin"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("knowzip"), "someone else's tool").unwrap();
        let dirs = vec![bin.clone()];
        let e = install(&dirs, &exe).unwrap_err().to_string();
        assert!(e.contains("left alone"), "{e}");
        assert!(!remove(&dirs).unwrap());
        assert_eq!(std::fs::read_to_string(bin.join("knowzip")).unwrap(), "someone else's tool");
        // a link to some other program is also left alone
        std::fs::remove_file(bin.join("knowzip")).unwrap();
        std::os::unix::fs::symlink("/bin/ls", bin.join("knowzip")).unwrap();
        assert!(install(&dirs, &exe).is_err());
        assert!(!remove(&dirs).unwrap());
    }

    #[test]
    fn falls_back_to_the_second_folder_and_explains_the_path_line() {
        let d = tempfile::tempdir().unwrap();
        let exe = fake_exe(d.path());
        let dirs = vec![d.path().join("missing/bin"), d.path().join("home/.local/bin")];
        let link = install(&dirs, &exe).unwrap();
        assert_eq!(link, d.path().join("home/.local/bin/knowzip"));
        assert!(path_hint(&link).unwrap().starts_with("export PATH="));
        assert_eq!(path_hint(Path::new("/usr/local/bin/knowzip")), None);
        let translocated = Path::new("/private/var/folders/x/AppTranslocation/ABC/d/KnowZIP.app/Contents/MacOS/knowzip-desktop");
        assert!(install(&dirs, translocated).unwrap_err().to_string().contains("Applications"));
    }
}
