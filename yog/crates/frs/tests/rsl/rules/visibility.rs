use std::fs;
use std::path::Path;
use std::process::Command;

use crate::support::Pipeline;
use crate::support::fixture;
use crate::support::report_source_fixture;
use crate::support::repository_with_files;
use crate::support::rewrite_source_fixture;

#[rstest::rstest]
fn test_visibility_when_repeating_rewrite_keeps_the_first_output(
    #[values(Pipeline::SingleRule, Pipeline::AllRules, Pipeline::AllRulesWithRepoConfig)] pipeline: Pipeline,
) {
    rewrite_source_fixture("visibility", "visibility/rewrite", pipeline).unwrap();
}

#[test]
fn test_visibility_when_reporting_preserves_source() {
    report_source_fixture("visibility", "visibility/rewrite").unwrap();
}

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
    let input = fixture("visibility/diagnostics").join("input.rs.in");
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

    insta::with_settings!({ snapshot_path => fixture("visibility/diagnostics"), prepend_module_to_snapshot => false, input_file => input }, {
        insta::assert_snapshot!("rewritten_and_report", format!("{rewritten}\n{stdout}"));
    });

    assert!(!stdout.contains("\n\n"));
    assert_eq!(second, result);
    assert_eq!(fs::read_to_string(path).unwrap(), rewritten);
}

#[test]
fn test_visibility_when_reporting_without_verbose_shows_only_violations_and_preserves_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    let source = include_bytes!("../fixtures/visibility/diagnostics/input.rs.in");
    fs::write(&path, source).unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(dir.path())
        .args(["rsl", "--mode", "report", "--rules", "visibility", "lib.rs"])
        .output()
        .unwrap();

    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert_eq!(result.stderr, b"");
    assert_eq!(fs::read(path).unwrap(), source);
    insta::with_settings!({ snapshot_path => fixture("visibility/diagnostics"), prepend_module_to_snapshot => false }, {
        insta::assert_snapshot!("quiet_report", std::str::from_utf8(&result.stdout).unwrap());
    });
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

#[rstest::rstest]
#[case::default(&[], false)]
#[case::staged(&[], true)]
#[case::selected(&["--rules", "visibility"], false)]
#[case::explicit(&["--rules", "visibility", "lib.rs"], false)]
#[case::report(&["--mode", "report", "--verbose"], false)]
#[case::quiet_report(&["--mode", "report"], false)]
#[case::verbose(&["--verbose"], false)]
fn test_visibility_when_file_is_modified_checks_all_declarations(#[case] args: &[&str], #[case] staged: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let repository = repository_with_files(
        root,
        &[(
            "lib.rs",
            include_str!("../fixtures/visibility/modified_file/committed.rs.in"),
        )],
    )
    .unwrap();

    let path = root.join("lib.rs");
    let source = include_str!("../fixtures/visibility/modified_file/input.rs.in");
    fs::write(&path, source).unwrap();

    if staged {
        let mut index = repository.index().unwrap();
        index.add_path(Path::new("lib.rs")).unwrap();
        index.write().unwrap();
    }

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.current_dir(root).arg("rsl").args(args);

    let result = command.output().unwrap();
    let rewritten = fs::read_to_string(&path).unwrap();
    let repeated = command.output().unwrap();

    let stdout = std::str::from_utf8(&result.stdout)
        .unwrap()
        .replace(&path.canonicalize().unwrap().display().to_string(), "lib.rs");

    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stderr, b"");
    assert_eq!(repeated, result);

    if args.contains(&"report") && args.contains(&"--verbose") {
        insta::with_settings!({ snapshot_path => fixture("visibility/modified_file"), prepend_module_to_snapshot => false }, {
            insta::assert_snapshot!("report", stdout);
        });
    } else {
        assert_eq!(stdout, "");
    }

    if args.contains(&"report") {
        assert_eq!(rewritten, source);
    } else {
        assert_eq!(
            rewritten,
            include_str!("../fixtures/visibility/modified_file/expected.fixed")
        );
    }
}

#[rstest::rstest]
#[case::new_only(&["--new"])]
#[case::other_rule(&["--rules", "blank-lines"])]
fn test_visibility_when_excluded_leaves_new_restrictions_alone(#[case] args: &[&str]) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    repository_with_files(root, &[("lib.rs", "")]).unwrap();
    let path = root.join("lib.rs");
    let source = "pub(crate) fn added() {}\n";
    fs::write(&path, source).unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .arg("rsl")
        .args(args)
        .output()
        .unwrap();

    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"");
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}

#[test]
fn test_visibility_when_import_is_grouped_makes_the_whole_group_public() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    repository_with_files(
        root,
        &[
            ("lib.rs", "pub(crate) use std::fmt::Debug;\n"),
            ("rustfmt.toml", "imports_granularity = \"Preserve\"\n"),
        ],
    )
    .unwrap();

    fs::write(
        root.join("lib.rs"),
        "pub(crate) use std::fmt::{Debug, Display, Write};\n",
    )
    .unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .arg("rsl")
        .output()
        .unwrap();

    let rewritten = fs::read_to_string(root.join("lib.rs")).unwrap();

    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"");
    assert_eq!(result.stderr, b"");
    assert_eq!(rewritten, "pub use std::fmt::{Debug, Display, Write};\n");
}
