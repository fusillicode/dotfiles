use std::fs;
use std::path::Path;
use std::process::Command;

#[rstest::rstest]
#[case::untracked(&[], false)]
#[case::staged(&["--new"], true)]
#[case::explicit(&["lib.rs"], false)]
#[case::verbose(&["--verbose"], false)]
fn test_visibility_when_attributes_protect_items_reports_only_protected_items(
    #[case] args: &[&str],
    #[case] staged: bool,
) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let repo = git2::Repository::init(root).unwrap();
    let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/visibility_diagnostics.rs.in");
    let path = root.join("lib.rs");
    fs::copy(&input, &path).unwrap();

    if staged {
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("lib.rs")).unwrap();
        index.write().unwrap();
    }

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));

    command
        .current_dir(root)
        .env_remove("FRS_RSL_DYLINT_LIB")
        .arg("rsl")
        .args(args);

    let result = command.output().unwrap();
    let rewritten = fs::read_to_string(&path).unwrap();

    let stdout = std::str::from_utf8(&result.stdout)
        .unwrap()
        .replace(&path.canonicalize().unwrap().display().to_string(), "lib.rs");

    let second = command.output().unwrap();

    assert_eq!(result.status.code(), Some(1), "{result:?}");

    let stderr = String::from_utf8_lossy(&result.stderr);

    assert!(stderr.contains("lib.rs: incomplete [item-qualification]"), "{stderr}");
    assert!(stderr.contains("lib.rs: incomplete [item-ordering]"), "{stderr}");

    insta::with_settings!({ prepend_module_to_snapshot => false, input_file => input }, {
        insta::assert_snapshot!("visibility_diagnostics", format!("{rewritten}\n{stdout}"));
    });

    assert!(!stdout.contains("\n\n"));
    assert_eq!(second, result);
    assert_eq!(fs::read_to_string(path).unwrap(), rewritten);
}

#[test]
fn test_visibility_when_reporting_without_verbose_shows_only_violations_and_preserves_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    let source = include_bytes!("snapshots/visibility_diagnostics.rs.in");
    fs::write(&path, source).unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(dir.path())
        .args(["rsl", "--mode", "report", "--rules", "visibility", "lib.rs"])
        .output()
        .unwrap();

    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert_eq!(result.stderr, b"");
    assert_eq!(fs::read(path).unwrap(), source);
    insta::assert_snapshot!("quiet_report", std::str::from_utf8(&result.stdout).unwrap());
}

#[test]
fn test_visibility_when_only_automatic_fixes_remain_is_silent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    git2::Repository::init(dir.path()).unwrap();
    fs::write(&path, "pub(self) fn helper() {}\n").unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(dir.path())
        .args(["rsl", "--rules", "visibility"])
        .output()
        .unwrap();

    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"");
    assert_eq!(result.stderr, b"");
    assert_eq!(fs::read_to_string(path).unwrap(), "fn helper() {}\n");
}
