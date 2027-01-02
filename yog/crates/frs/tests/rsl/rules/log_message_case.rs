use std::fs;
use std::process::Command;

use crate::support;

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_log_message_case_when_repeating_rewrite_keeps_the_first_output() {
    support::rewrite_compiler_fixture("log-message-case", "log_message_case/rewrite").unwrap();
}

#[rstest::rstest]
#[case::forwarded_literal("($text:literal) => { $text };")]
#[case::matched_literal(r#"("ready") => { "v1" }; ("Ready") => { "v2" };"#)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_log_message_case_when_a_macro_includes_a_module_file_as_an_expression_preserves_it(
    #[case] expression_arms: &str,
) {
    let project = support::project(&format!(
        r#"
macro_rules! info {{
    ($text:literal) => {{ const _: &str = $text; }};
}}
#[path = "shared.rs"]
mod first;

macro_rules! info {{
    {expression_arms}
}}
macro_rules! load {{
    () => {{ include!("shared.rs") }};
}}

pub const KEY: &str = load!();
"#,
    ))
    .unwrap();

    let path = project.path().join("src/shared.rs");
    let original = "info! { \"ready\" }\n";
    fs::write(&path, original).unwrap();

    let output = support::compiler_rule(project.path(), "log-message-case", &["src/shared.rs"]).unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(path).unwrap(), original);

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stderr.contains("did not confirm every module placement"), "{stderr}");
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_log_message_case_when_test_harness_references_a_module_still_rewrites_it() {
    let project = support::project("").unwrap();
    let target = project.path().join("tests/suite");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("main.rs"), "mod child;\n").unwrap();
    let path = target.join("child.rs");
    let original = "macro_rules! info {\n    ($_:literal) => {};\n}\n\n#[test]\nfn run() {\n    info!(\"ready\");\n}\n";
    fs::write(&path, original).unwrap();

    let output = support::compiler_rule(project.path(), "log-message-case", &["tests/suite/child.rs"]).unwrap();

    support::assert_complete(&output);
    assert_eq!(fs::read_to_string(path).unwrap(), original.replace("ready", "Ready"));
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_reporting_an_available_fix_preserves_a_read_only_file() {
    let original = "macro_rules! info { ($_:literal) => {}; }\nfn run() { info!(\"ready\"); }\n";
    let directory = support::project(original).unwrap();
    let path = directory.path().join("src/lib.rs");
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();

    let output = support::compiler_rule(
        directory.path(),
        "log-message-case",
        &["--mode", "report", "--verbose", "src/lib.rs"],
    )
    .unwrap();

    support::assert_complete(&output);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);

    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(stdout.contains("available [log-message-case]"), "{stdout}");
}

#[rstest::rstest]
#[case::default(&[], true)]
#[case::write(&["--mode", "write"], true)]
#[case::report(&["--mode", "report"], false)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_not_verbose_suppresses_findings_without_changing_the_mode(
    #[case] options: &[&str],
    #[case] writes: bool,
) {
    let original = "macro_rules! info { ($_:literal) => {}; }\nfn run() { info!(\"ready\"); }\n";
    let directory = support::project(original).unwrap();
    let path = directory.path().join("src/lib.rs");

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(directory.path())
        .env("RUSTUP_TOOLCHAIN", support::NIGHTLY)
        .args(["rsl", "--rules", "log-message-case"])
        .args(options)
        .arg(&path)
        .output()
        .unwrap();

    support::assert_complete(&output);
    assert_eq!(output.stdout, Vec::<u8>::new());

    let expected = if writes {
        "macro_rules! info {\n    ($_:literal) => {};\n}\nfn run() {\n    info!(\"Ready\");\n}\n"
    } else {
        original
    };

    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
}
