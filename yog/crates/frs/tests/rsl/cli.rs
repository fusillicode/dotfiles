use std::fs;
use std::process::Command;

#[rstest::rstest]
#[case::unknown(&["--mode", "unknown"])]
#[case::new_with_paths(&["--new"])]
#[case::missing(&["--mode"])]
#[case::repeated(&["--mode", "write", "--mode", "report"])]
fn test_rsl_when_the_mode_is_invalid_rejects_it_without_writing(#[case] options: &[&str]) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");
    let original = "fn run(_: std::path::PathBuf) {}\n";
    fs::write(&path, original).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .arg("rsl")
        .arg(&path)
        .args(options)
        .output()
        .unwrap();

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(path).unwrap(), original);
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert_ne!(output.stderr, Vec::<u8>::new());
}

#[test]
fn test_rsl_when_not_verbose_still_reports_parse_errors() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");
    let original = "fn broken(\n";
    fs::write(&path, original).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .arg("rsl")
        .arg(&path)
        .output()
        .unwrap();

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert!(!output.stderr.is_empty(), "{output:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}
