use std::fs;
use std::iter;
use std::path::PathBuf;
use std::process::Command;

use crate::support::NIGHTLY;
use crate::support::assert_complete;
use crate::support::compiler_rule;
use crate::support::project;
use crate::support::run_item_qualification;

const INPUT: &str = "pub fn input(_: std::collections::VecDeque<String>) {}\n";

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_one_binary_fails_still_checks_the_other_selected_binary() {
    let temp = project("").unwrap();
    let root = temp.path();
    fs::create_dir(root.join("src/bin")).unwrap();
    let good = root.join("src/bin/good.rs");
    let bad = root.join("src/bin/bad.rs");

    fs::write(
        &good,
        format!("{INPUT}fn main() {{ let _ = std::env::current_dir(); }}\n"),
    )
    .unwrap();

    let broken = "#[path = \"bad/child.rs\"]\nmod child;\nfn main() {\n    missing();\n}\n";
    fs::create_dir(root.join("src/bin/bad")).unwrap();
    fs::write(root.join("src/bin/bad/child.rs"), INPUT).unwrap();
    fs::write(&bad, broken).unwrap();

    let output = run_item_qualification(
        root,
        &[
            "--rules",
            "call-qualification",
            "src/bin/good.rs",
            "src/bin/bad.rs",
            "src/bin/bad/child.rs",
        ],
    )
    .unwrap();

    assert!(output.status.success(), "{output:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(stderr.matches("cannot find function").count(), 1, "{stderr}");
    assert!(stderr.contains("files=2, rules=2, checks=4"), "{stderr}");
    assert!(stderr.contains("src/bin/bad.rs"), "{stderr}");
    assert!(stderr.contains("src/bin/bad/child.rs"), "{stderr}");
    assert!(!stderr.contains("src/bin/good.rs"), "{stderr}");
    assert_eq!(fs::read_to_string(bad).unwrap(), broken);
    assert_eq!(
        fs::read_to_string(good).unwrap(),
        "use std::collections::VecDeque;\nuse std::env;\npub fn input(_: VecDeque<String>) {}\nfn main() {\n    let _ = env::current_dir();\n}\n"
    );
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_installed_in_a_custom_directory_finds_its_private_tools() {
    let temp = project(INPUT).unwrap();
    let root = temp.path();
    let bins = root.join("custom bin");
    let install = bins.join("frs-rsl");
    let library = PathBuf::from(std::env::var_os("FRS_RSL_DYLINT_LIB").unwrap());
    fs::create_dir_all(install.join("bin")).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_frs"), bins.join("frs")).unwrap();
    fs::copy(&library, install.join(library.file_name().unwrap())).unwrap();

    let tool = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("cargo-dylint"))
        .find(|path| path.is_file())
        .unwrap();

    fs::copy(tool, install.join("bin/cargo-dylint")).unwrap();
    // Fail if frs picks a different cargo-dylint from PATH.
    fs::copy("/usr/bin/false", bins.join("cargo-dylint")).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(iter::once(bins.clone()).chain(std::env::split_paths(&path))).unwrap();

    let output = Command::new(bins.join("frs"))
        .current_dir(root)
        .env_remove("FRS_RSL_DYLINT_LIB")
        .env("PATH", path)
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .args(["rsl", "--rules", "item-qualification", "src/lib.rs"])
        .output()
        .unwrap();

    assert_complete(&output);
    assert_eq!(
        fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        "use std::collections::VecDeque;\npub fn input(_: VecDeque<String>) {}\n"
    );
}

#[rstest::rstest]
#[case::items("item-qualification", INPUT)]
#[case::calls(
    "call-qualification",
    "pub fn load() {\n    let _ = std::env::var_os(\"HOME\");\n}\n"
)]
#[case::aliases("import-aliasing", "use std::path::PathBuf as Location;\npub fn f(_: Location) {}\n")]
#[case::error("error-message-case", "fn run() {\n    bail!(\"ready\");\n}\n")]
#[case::log("log-message-case", "fn run() {\n    info!(\"ready\");\n}\n")]
fn test_rsl_when_the_lint_is_unconfigured_reports_incomplete_without_failing(#[case] rule: &str, #[case] source: &str) {
    let temp = project(source).unwrap();
    let root = temp.path();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .args(["rsl", "--rules", rule])
        .env_remove("FRS_RSL_DYLINT_LIB")
        .arg("src/lib.rs")
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stderr.contains(&format!("src/lib.rs: incomplete [{rule}]")), "{stderr}");
    assert!(stderr.contains("FRS_RSL_DYLINT_LIB"), "{stderr}");
    assert_eq!(fs::read_to_string(root.join("src/lib.rs")).unwrap(), source);
}

#[rstest::rstest]
#[case::qualification("item-qualification", INPUT)]
#[case::error(
    "error-message-case",
    "macro_rules! bail {\n    ($_:literal) => {};\n}\nfn run() {\n    bail!(\"ready\");\n}\n"
)]
#[case::log(
    "log-message-case",
    "macro_rules! info {\n    ($_:literal) => {};\n}\nfn run() {\n    info!(\"ready\");\n}\n"
)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_cargo_fails_leaves_source_as_written(#[case] rule: &str, #[case] input: &str) {
    let original = format!("{input}\npub fn broken() {{\n    missing();\n}}\n");
    let temp = project(&original).unwrap();

    let output = compiler_rule(temp.path(), rule, &["src/lib.rs"]).unwrap();

    assert!(output.status.success(), "{output:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stderr.contains(&format!("incomplete [{rule}]")), "{stderr}");
    assert!(stderr.contains("cannot find function"), "{stderr}");

    let source = fs::read_to_string(temp.path().join("src/lib.rs")).unwrap();

    assert_eq!(source, original);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_cargo_metadata_fails_reports_incomplete() {
    let temp = project(INPUT).unwrap();
    fs::write(temp.path().join("Cargo.toml"), "invalid manifest").unwrap();

    let output = run_item_qualification(temp.path(), &["src/lib.rs"]).unwrap();

    assert!(output.status.success(), "{output:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stderr.contains("incomplete [item-qualification]"), "{stderr}");
    assert!(
        stderr.contains("Could not determine the owning Cargo target"),
        "{stderr}"
    );
    assert_eq!(fs::read_to_string(temp.path().join("src/lib.rs")).unwrap(), INPUT);
}

#[rstest::rstest]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_target_cannot_compile_leaves_source_as_written(
    #[values("path-anchoring", "item-ordering")] rule: &str,
) {
    let original = "fn helper() {}\npub struct Item;\npub fn run(_: self::Item) {\n    helper();\n    missing();\n}\n";
    let temp = project(original).unwrap();
    let root = temp.path();
    let loose = tempfile::tempdir().unwrap();
    let standalone = loose.path().join("loose.rs");
    let valid_source = "fn helper() {}\npub struct Item;\npub fn run(_: self::Item) {}\n";
    fs::write(&standalone, valid_source).unwrap();

    let output = compiler_rule(root, rule, &["src/lib.rs", standalone.to_str().unwrap()]).unwrap();

    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stderr.contains("cannot find function"), "{stderr}");
    assert!(stderr.contains("No owning Cargo target"), "{stderr}");
    assert_eq!(fs::read_to_string(root.join("src/lib.rs")).unwrap(), original);
    assert_eq!(fs::read_to_string(standalone).unwrap(), valid_source);
}
