use std::io;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cancelled")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("ZIP error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("unsafe entry path {0:?}")]
    UnsafePath(String),
    #[error("duplicate entry {0:?}")]
    DuplicateEntry(String),
    #[error("entry {0:?} not found")]
    NotFound(String),
    #[error("limit exceeded: {0}")]
    LimitExceeded(String),
    #[error("destination already exists: {0}")]
    AlreadyExists(String),
    #[error("{0:?} is reserved for KnowZIP metadata")]
    ReservedPath(String),
    #[error("an earlier in-place update of this file was interrupted (journal: {0}); run recovery first")]
    JournalPending(std::path::PathBuf),
    #[error("{0} is in use by another update")]
    Locked(std::path::PathBuf),
    #[error("in-place update journal problem: {0}")]
    Journal(String),
}

/// The number in "(os error N)", which the standard library puts in every operating system error.
fn os_error_code(message: &str) -> Option<i32> {
    let i = message.rfind("(os error ")?;
    message[i + 10..].split(')').next()?.trim().parse().ok()
}

/// Rewrite a low-level error message in plain words for the person using the
/// app. The original text is kept in brackets so a bug report still has it.
/// Messages that are already plain (they do not match a known low-level
/// pattern) are returned unchanged.
///
/// Operating system errors are recognised by their number, and the wording is only
/// matched against the message with file paths taken out, so a folder called
/// "corrupt-backups" cannot change what the message means.
pub fn plain_error(message: &str) -> String {
    let scrubbed: String = message.split_whitespace().filter(|w| !w.contains('/') && !w.contains('\\') && !w.to_lowercase().ends_with(".zip")).collect::<Vec<_>>().join(" ");
    let m = scrubbed.to_lowercase();
    let code = os_error_code(message);
    let unix = cfg!(unix);
    let plain = if m.contains("changed while it was being added") {
        "A file changed while it was being added (something was still writing to it). Try again when nothing is using it."
    } else if m.contains("could not find eocd") || m.contains("invalid zip archive") || m.contains("invalid zip header") {
        "This is not a complete ZIP file. It may be damaged, cut short (an interrupted download?), or not a ZIP at all."
    } else if m.contains("larger than its declared uncompressed size") || m.contains("checksum") || m.contains("invalid deflate") || m.contains("corrupt") {
        "The ZIP is damaged: some of its contents do not match what the file says they should be."
    } else if m.contains("is a directory") || (!unix && code == Some(21)) {
        "That is a folder, not a ZIP file."
    } else if m.contains("no such file or directory") || m.contains("cannot find the file") || m.contains("cannot find the path") || (unix && code == Some(2)) || (!unix && matches!(code, Some(2 | 3))) {
        "That file was not found. It may have been moved, renamed or deleted."
    } else if m.contains("no space left") || m.contains("not enough space on the disk") || (unix && code == Some(28)) || (!unix && matches!(code, Some(39 | 112))) {
        "The disk is full."
    } else if m.contains("read-only file system") || (unix && code == Some(30)) {
        "That location is read-only. Choose another place to save."
    } else if m.contains("operation not permitted") || (cfg!(target_os = "macos") && code == Some(1)) {
        "macOS did not allow KnowZIP to use that location. For Desktop, Documents and Downloads, allow access in System Settings > Privacy & Security > Files and Folders (or Full Disk Access), or pick another folder."
    } else if m.contains("permission denied") || m.contains("access is denied") || (unix && code == Some(13)) || (!unix && code == Some(5)) {
        "KnowZIP is not allowed to read or write there. Check the file's permissions or pick another place."
    } else {
        return message.to_string();
    };
    format!("{plain} [{message}]")
}

#[cfg(test)]
mod plain_error_tests {
    use super::plain_error;

    #[test]
    fn known_low_level_messages_are_explained() {
        let e = plain_error("ZIP error: invalid Zip archive: Could not find EOCD");
        assert!(e.starts_with("This is not a complete ZIP file") && e.contains("Could not find EOCD"));
        assert!(plain_error("I/O error: No such file or directory (os error 2)").starts_with("That file was not found"));
        assert_eq!(plain_error("e.zip already exists"), "e.zip already exists");
        // a path that happens to contain a trigger word does not change the meaning
        assert_eq!(plain_error("/Users/x/corrupt-backups/out.zip already exists"), "/Users/x/corrupt-backups/out.zip already exists");
        // permission problems, by code and by words
        assert!(plain_error("I/O error: Permission denied (os error 13)").starts_with("KnowZIP is not allowed"));
        if cfg!(target_os = "macos") {
            assert!(plain_error("I/O error: Operation not permitted (os error 1)").contains("Privacy & Security"));
        }
        assert!(plain_error("I/O error: Read-only file system (os error 30)").starts_with("That location is read-only") || !cfg!(unix));
        assert!(plain_error("I/O error: No space left on device (os error 28)").starts_with("The disk is full"));
        // a file that changed during a build is not "a damaged ZIP"
        assert!(plain_error("report.log changed while it was being added").starts_with("A file changed"));
        assert!(plain_error("I/O error: File is larger than its declared uncompressed size").starts_with("The ZIP is damaged"));
    }
}
