use std::fs;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use super::agg_command;
use super::run_with_input;

#[rstest::rstest]
#[case::with_ticket(Some("PROJ-42"), "PROJ-42_")]
#[case::without_ticket(None, "")]
fn test_artifact_when_destination_is_generated_names_and_writes_file(
    #[case] ticket: Option<&str>,
    #[case] prefix: &str,
) {
    let dir = tempfile::tempdir().expect("artifact directory");
    let mut command = artifact_command(dir.path());
    command.args(["--dir", ".", "--kind", "plan", "--slug", "retry-flow", "--ext", "md"]);
    if let Some(ticket) = ticket {
        command.args(["--ticket", ticket]);
    }

    let output = run_with_input(command, b"# Plan\n").expect("run artifact command");

    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).expect("artifact path");
    let path = Path::new(stdout.trim_end_matches('\n'));
    let filename = path.file_name().expect("filename").to_str().expect("UTF-8 filename");
    let timestamp = filename
        .strip_prefix(prefix)
        .and_then(|name| name.strip_suffix("_plan_retry-flow.md"))
        .expect("generated filename");
    let parsed = jiff::civil::DateTime::strptime("%Y%m%d-%H%M", timestamp).expect("local minute timestamp");
    assert_eq!(parsed.strftime("%Y%m%d-%H%M").to_string(), timestamp);
    assert_eq!(fs::read(dir.path().join(path)).expect("read artifact"), b"# Plan\n");
}

#[rstest::rstest]
#[case::with_space("chosen name.html")]
#[case::named_like_help_flag("--help")]
fn test_artifact_when_explicit_path_is_available_writes_exact_file(#[case] filename: &str) {
    let dir = tempfile::tempdir().expect("artifact directory");
    let mut command = artifact_command(dir.path());
    command.args(["--path", filename]);

    let output = run_with_input(command, b"<p>Test</p>\n").expect("run artifact command");

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, format!("{filename}\n").as_bytes());
    assert_eq!(
        fs::read(dir.path().join(filename)).expect("read artifact"),
        b"<p>Test</p>\n"
    );
}

#[test]
fn test_artifact_when_explicit_path_is_occupied_rejects_before_reading_stdin() {
    let dir = tempfile::tempdir().expect("artifact directory");
    let path = dir.path().join("chosen.md");
    fs::write(&path, b"original").expect("seed existing file");
    let mut command = artifact_command(dir.path());
    command
        .args(["--path", "chosen.md"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command.spawn().expect("run artifact command");
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().expect("poll artifact command").is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    let exited_with_stdin_open = child.try_wait().expect("poll artifact command").is_some();
    let output = child.wait_with_output().expect("collect artifact command output");

    assert!(exited_with_stdin_open, "artifact command waited for stdin to close");
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("artifact path is occupied"));
    assert_eq!(fs::read(&path).expect("read original"), b"original");
    assert_eq!(fs::read_dir(dir.path()).expect("read directory").count(), 1);
}

#[test]
fn test_artifact_when_generated_component_contains_separator_rejects_path() {
    let dir = tempfile::tempdir().expect("artifact directory");
    let mut command = artifact_command(dir.path());
    command.args(["--dir", ".", "--kind", "plan", "--slug", "subdir/plan", "--ext", "md"]);

    let output = command.output().expect("run artifact command");

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"");
    assert_eq!(fs::read_dir(dir.path()).expect("read directory").count(), 0);
}

fn artifact_command(dir: &Path) -> Command {
    let mut command = agg_command();
    command.current_dir(dir).args(["artifact", "create"]);
    command
}
