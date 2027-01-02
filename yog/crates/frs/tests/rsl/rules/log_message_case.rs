use std::fs;
use std::process::Command;

use crate::support;
use crate::support::Pipeline;

#[rstest::rstest]
fn test_log_message_case_when_repeating_rewrite_keeps_the_first_output(
    #[values(Pipeline::SingleRule, Pipeline::AllRules, Pipeline::AllRulesWithRepoConfig)] pipeline: Pipeline,
) {
    support::rewrite_source_fixture("log-message-case", "log_message_case/rewrite", pipeline).unwrap();
}

#[test]
fn test_log_message_case_when_reporting_preserves_source() {
    support::report_source_fixture("log-message-case", "log_message_case/rewrite").unwrap();
}

#[test]
fn test_rsl_when_reporting_an_available_fix_preserves_a_read_only_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");
    let original = "fn run() { log::info!(\"ready\"); }\n";
    fs::write(&path, original).unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--mode", "report", "--verbose", "--rules", "log-message-case"])
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);

    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(stdout.contains("available [log-message-case]"), "{stdout}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[rstest::rstest]
#[case::default(&[], true)]
#[case::write(&["--mode", "write"], true)]
#[case::report(&["--mode", "report"], false)]
fn test_rsl_when_not_verbose_suppresses_findings_without_changing_the_mode(
    #[case] options: &[&str],
    #[case] writes: bool,
) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");
    let original = "fn run() { log::info!(\"ready\"); let _ = super::read(); }\n";
    fs::write(&path, original).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "log-message-case"])
        .args(options)
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert_eq!(output.stderr, Vec::<u8>::new());

    let expected = if writes {
        "fn run() {\n    log::info!(\"Ready\");\n    let _ = super::read();\n}\n"
    } else {
        original
    };

    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
}
