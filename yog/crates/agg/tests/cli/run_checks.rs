use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize, Eq, PartialEq)]
struct Receipt {
    check: usize,
    log: PathBuf,
    exit_code: Option<i32>,
    start_error: Option<String>,
}

fn parse_receipts(stdout: &[u8]) -> rootcause::Result<Vec<Receipt>> {
    let text = std::str::from_utf8(stdout)?;
    text.lines()
        .map(|line| serde_json::from_str(line).map_err(Into::into))
        .collect()
}

#[test]
fn test_run_checks_when_launcher_passes_an_extra_descriptor_keeps_it_out_of_the_check() {
    let dir = tempfile::tempdir().expect("check directory");
    let commands = json!([[
        "/bin/sh",
        "-c",
        "if ( : <&9 ) 2>/dev/null; then exit 7; fi; printf 'descriptor closed'"
    ]])
    .to_string();

    let output = Command::new("/bin/sh")
        .current_dir(dir.path())
        .args(["-c", r#"exec 9</dev/null; exec "$@""#, "check"])
        .arg(crate::agg_command().get_program())
        .args(["run-checks", ".", &commands])
        .output()
        .expect("run checks");

    assert!(output.status.success(), "{output:?}");
    let receipts = parse_receipts(&output.stdout).expect("parse check receipts");
    let [receipt] = receipts.as_slice() else {
        panic!("expected one check receipt: {receipts:?}");
    };
    assert_eq!(fs::read(&receipt.log).expect("read check log"), b"descriptor closed");
}

#[test]
fn test_run_checks_when_umask_is_022_creates_a_private_batch_directory() {
    let dir = tempfile::tempdir().expect("check directory");
    let commands = json!([["/bin/sh", "-c", "printf 'check output'"]]).to_string();

    let output = Command::new("/bin/sh")
        .current_dir(dir.path())
        .args(["-c", r#"umask 022; exec "$@""#, "check"])
        .arg(crate::agg_command().get_program())
        .args(["run-checks", ".", &commands])
        .output()
        .expect("run checks");

    assert!(output.status.success(), "{output:?}");
    let receipts = parse_receipts(&output.stdout).expect("parse check receipts");
    let [receipt] = receipts.as_slice() else {
        panic!("expected one check receipt: {receipts:?}");
    };
    let batch = receipt.log.parent().expect("batch log directory");
    let mode = fs::metadata(batch).expect("batch metadata").permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    assert_eq!(fs::read(&receipt.log).expect("read check log"), b"check output");
}

#[test]
fn test_run_checks_when_batch_has_failures_records_each_check_and_returns_first_failure() {
    let dir = tempfile::tempdir().expect("check directory");
    let logs = dir.path().join("--help");
    fs::create_dir(&logs).expect("create log parent");
    let commands = json!([
        [
            "sh",
            "-c",
            "printf '%s\\n' \"$1\" \"$2\" \"$3\"; printf 'warning\\n' >&2",
            "check",
            "$(printf changed)",
            "--help",
            ""
        ],
        ["sh", "-c", "printf 'error\\n' >&2; exit 7"],
        ["./missing-check"],
        ["sh", "-c", "printf 'ran after failure\\n'; exit 3"],
    ]);

    let output = crate::agg_command()
        .current_dir(dir.path())
        .args(["run-checks", "--help", &commands.to_string()])
        .output()
        .expect("run checks");

    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let actual = parse_receipts(&output.stdout).expect("parse check receipts");
    let [first, second, missing, last] = actual.as_slice() else {
        panic!("expected four check receipts: {actual:?}");
    };
    let batch = first.log.parent().expect("batch log directory");
    assert_eq!(
        batch.parent(),
        Some(logs.canonicalize().expect("canonical log parent").as_path())
    );
    assert_eq!(
        fs::read_to_string(&first.log).expect("read first log"),
        "$(printf changed)\n--help\n\nwarning\n"
    );
    assert_eq!(fs::read_to_string(&second.log).expect("read second log"), "error\n");
    assert_eq!(
        fs::read_to_string(&last.log).expect("read last log"),
        "ran after failure\n"
    );
    let start_error = fs::read_to_string(&missing.log).expect("read launch error log");
    assert_ne!(start_error.trim_end(), "");
    assert_eq!(
        actual,
        vec![
            Receipt {
                check: 1,
                log: batch.join("1.log"),
                exit_code: Some(0),
                start_error: None
            },
            Receipt {
                check: 2,
                log: batch.join("2.log"),
                exit_code: Some(7),
                start_error: None
            },
            Receipt {
                check: 3,
                log: batch.join("3.log"),
                exit_code: None,
                start_error: Some(start_error.trim_end().to_owned()),
            },
            Receipt {
                check: 4,
                log: batch.join("4.log"),
                exit_code: Some(3),
                start_error: None
            },
        ],
    );
}

#[rstest::rstest]
#[case::invalid_json("not-json".to_owned())]
#[case::empty_batch("[]".to_owned())]
#[case::empty_command(json!([["sh", "-c", "touch started"], []]).to_string())]
#[case::empty_program(json!([["sh", "-c", "touch started"], [""]]).to_string())]
#[case::nul_argument(json!([["sh", "-c", "touch started"], ["sh", "\0"]]).to_string())]
#[case::unpaired_surrogate(r#"[["sh","-c","touch started"],["sh","\udcff"]]"#.to_owned())]
#[case::invalid_argument(json!([["sh", "-c", "touch started"], ["sh", 1]]).to_string())]
fn test_run_checks_when_batch_is_invalid_rejects_before_running_any_check(#[case] commands: String) {
    let dir = tempfile::tempdir().expect("check directory");

    let output = crate::agg_command()
        .current_dir(dir.path())
        .args(["run-checks", ".", &commands])
        .output()
        .expect("run checks");

    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(fs::read_dir(dir.path()).expect("read check directory").count(), 0);
}

#[test]
fn test_run_checks_when_log_parent_is_missing_rejects_before_running_any_check() {
    let dir = tempfile::tempdir().expect("check directory");
    let commands = json!([["sh", "-c", "touch started"]]).to_string();

    let output = crate::agg_command()
        .current_dir(dir.path())
        .args(["run-checks", "absent", &commands])
        .output()
        .expect("run checks");

    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(fs::read_dir(dir.path()).expect("read check directory").count(), 0);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[rstest::rstest]
#[case::explicit_path("./plain-check")]
#[case::path_lookup("plain-check")]
fn test_run_checks_when_executable_format_is_invalid_records_launch_failure(#[case] program: &str) {
    let dir = tempfile::tempdir().expect("check directory");
    let check = dir.path().join("plain-check");
    fs::write(&check, ": > ran\n").expect("write fixture");
    fs::set_permissions(&check, fs::Permissions::from_mode(0o700)).expect("make fixture executable");
    let commands = json!([[program]]).to_string();

    let output = crate::agg_command()
        .current_dir(dir.path())
        .env("PATH", dir.path())
        .args(["run-checks", ".", &commands])
        .output()
        .expect("run checks");

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!dir.path().join("ran").exists());
    let actual = parse_receipts(&output.stdout).expect("parse check receipts");
    let [receipt] = actual.as_slice() else {
        panic!("expected one check receipt: {actual:?}");
    };
    let log = &receipt.log;
    let error = fs::read_to_string(log).expect("read launch error log");
    assert_ne!(error.trim_end(), "");
    assert_eq!(
        actual,
        vec![Receipt {
            check: 1,
            log: log.parent().expect("batch log directory").join("1.log"),
            exit_code: None,
            start_error: Some(error.trim_end().to_owned())
        }],
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn test_run_checks_when_path_has_a_later_valid_script_runs_it_with_unicode_arguments() {
    let dir = tempfile::tempdir().expect("check directory");
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    fs::create_dir(&first).expect("create first PATH entry");
    fs::create_dir(&second).expect("create second PATH entry");
    let plain = first.join("fixture-check");
    let script = second.join("fixture-check");
    fs::write(&plain, ": > ran\n").expect("write plain fixture");
    fs::write(&script, "#!/bin/sh\nprintf '%s\\n' \"$1\"\n").expect("write script");
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o700)).expect("make plain fixture executable");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).expect("make script executable");
    let path = std::env::join_paths([first, second]).expect("join PATH entries");
    let commands = json!([["fixture-check", "caffè ☕"]]).to_string();

    let output = crate::agg_command()
        .current_dir(dir.path())
        .env("PATH", path)
        .args(["run-checks", ".", &commands])
        .output()
        .expect("run checks");

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(!dir.path().join("ran").exists());
    let actual = parse_receipts(&output.stdout).expect("parse check receipts");
    let [receipt] = actual.as_slice() else {
        panic!("expected one check receipt: {actual:?}");
    };
    let log = &receipt.log;
    assert_eq!(fs::read_to_string(log).expect("read check log"), "caffè ☕\n");
    assert_eq!(
        actual,
        vec![Receipt {
            check: 1,
            log: log.parent().expect("batch log directory").join("1.log"),
            exit_code: Some(0),
            start_error: None
        }],
    );
}

#[test]
fn test_run_checks_when_child_is_signaled_records_signal_and_returns_shell_status() {
    let dir = tempfile::tempdir().expect("check directory");
    let commands = json!([["sh", "-c", "kill -TERM $$"]]).to_string();
    let output = crate::agg_command()
        .current_dir(dir.path())
        .args(["run-checks", ".", &commands])
        .output()
        .expect("run checks");

    assert_eq!(output.status.code(), Some(143), "{output:?}");
    let actual = parse_receipts(&output.stdout).expect("parse check receipts");
    let [receipt] = actual.as_slice() else {
        panic!("expected one check receipt: {actual:?}");
    };
    let batch = receipt.log.parent().expect("batch log directory");
    assert_eq!(
        actual,
        vec![Receipt {
            check: 1,
            log: batch.join("1.log"),
            exit_code: Some(-15),
            start_error: None
        }],
    );
}
