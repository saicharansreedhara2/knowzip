//! `knowzip ... | head` must end quietly: a closed pipe is the reader's choice, not an error.
use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

fn run_and_hang_up_after_one_line(args: &[&str]) -> (std::process::ExitStatus, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_knowzip")).args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut first = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut first).unwrap(); // then the pipe is dropped
    assert!(!first.is_empty(), "the command printed something");
    let out = child.wait_with_output().unwrap();
    (out.status, String::from_utf8_lossy(&out.stderr).into_owned())
}

/// A ZIP with enough files that `info` prints far more than a pipe buffer holds,
/// so hanging up after one line really does cause a broken pipe.
fn big_listing(dir: &std::path::Path) -> std::path::PathBuf {
    let src = dir.join("many");
    std::fs::create_dir_all(&src).unwrap();
    for i in 0..4000 {
        std::fs::write(src.join(format!("file-number-{i:05}-with-a-fairly-long-name.txt")), format!("note {i}")).unwrap();
    }
    let out = dir.join("many.zip");
    let st = Command::new(env!("CARGO_BIN_EXE_knowzip")).args(["build"]).arg(&src).arg("-o").arg(&out).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
    assert!(st.success());
    out
}

#[test]
fn a_closed_pipe_is_a_quiet_normal_exit() {
    let d = tempfile::tempdir().unwrap();
    let zip = big_listing(d.path());
    let zip = zip.to_str().unwrap();
    for args in [&["--help"][..], &["info", zip][..]] {
        let (status, stderr) = run_and_hang_up_after_one_line(args);
        assert!(status.success(), "{args:?}: exit {status:?}, stderr: {stderr}");
        assert!(!stderr.contains("panicked") && !stderr.contains("Broken pipe"), "{args:?}: {stderr}");
    }
}
