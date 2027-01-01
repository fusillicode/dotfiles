use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

const INPUTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots");

fn fixture_path(filename: &str) -> PathBuf {
    Path::new(INPUTS).join(format!("{filename}.in"))
}

#[derive(Debug)]
enum Pipeline {
    SingleRule,
    AllRules,
    AllRulesWithRepoConfig,
}

#[rstest::rstest]
#[case::error_message_case("error-message-case", "error_message_case")]
#[case::log_message_case("log-message-case", "log_message_case")]
#[case::blank_lines("blank-lines", "blank_lines")]
#[case::item_ordering("item-ordering", "item_ordering")]
#[case::visibility("visibility", "visibility")]
fn test_rsl_when_repeated_keeps_the_first_output(
    #[case] rule: &str,
    #[case] name: &str,
    #[values(Pipeline::SingleRule, Pipeline::AllRules, Pipeline::AllRulesWithRepoConfig)] pipeline: Pipeline,
) {
    let directory = tempfile::tempdir().unwrap();
    let filename = format!("{name}.rs");
    let path = directory.path().join(&filename);
    let input = fixture_path(&filename);
    fs::copy(&input, &path).unwrap();

    let config = match pipeline {
        Pipeline::SingleRule | Pipeline::AllRules => "edition = '2024'\n",
        Pipeline::AllRulesWithRepoConfig => include_str!("../../../.rustfmt.toml"),
    };

    fs::write(directory.path().join("rustfmt.toml"), config).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.arg("rsl");

    if matches!(pipeline, Pipeline::SingleRule) {
        command.args(["--rules", rule]);
    }

    command.arg(&path);

    let output = command.output().unwrap();

    assert!(output.status.success(), "{output:?}");

    let rewritten = fs::read_to_string(&path).unwrap();

    if matches!(pipeline, Pipeline::SingleRule) {
        insta::with_settings!({ prepend_module_to_snapshot => false, input_file => input }, {
            insta::assert_snapshot!(name, &rewritten);
        });
    }

    let output = command.output().unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), rewritten);
}

#[rstest::rstest]
#[case::macro_then_binding("assert!(output.status.success());")]
#[case::helper("assert_artifact(path);")]
#[case::qualified_helper("helpers::assert_artifact(path);")]
#[case::method("output.assert_success();")]
#[case::fallible_helper("assert_success(&output)?;\n    assert!(ready());")]
#[case::async_method("assert!(ready());\n    output.assert_success().await;")]
#[case::fallible_async_helper("helpers::assert_success(&output).await?;")]
#[case::mixed_group("assert_eq!(path, expected);\n    assert_artifact(path);\n    assert!(ready());")]
fn test_rsl_when_assertions_are_between_statements_separates_only_the_group(#[case] assertions: &str) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");
    fs::write(directory.path().join("rustfmt.toml"), "edition = '2024'\n").unwrap();
    let before = "async fn check() {\n    let output = run();";
    let after = "    let stdout = output.stdout;\n    inspect(stdout);\n}\n";
    fs::write(&path, format!("{before}\n    {assertions}\n{after}")).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.args(["rsl", "--rules", "blank-lines"]).arg(&path);

    let first = command.output().unwrap();
    let formatted = fs::read_to_string(&path).unwrap();
    let second = command.output().unwrap();

    assert!(first.status.success(), "{first:?}");
    assert!(second.status.success(), "{second:?}");
    assert_eq!(formatted, format!("{before}\n\n    {assertions}\n\n{after}"));
    assert_eq!(fs::read_to_string(path).unwrap(), formatted);
}

#[rstest::rstest]
#[case::default(&[])]
#[case::blank_lines(&["--rules", "blank-lines"])]
fn test_rsl_when_assertion_comments_follow_a_trailing_comment_stabilizes_in_one_run(#[case] options: &[&str]) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");
    // Older rustfmt styles align consecutive comments with the trailing comment.
    fs::write(directory.path().join("rustfmt.toml"), "edition = '2021'\n").unwrap();

    let input = "fn check() {
    let expected = 42; // expected
    // Verify
    // the result.
    assert_eq!(actual, expected);
}
";

    fs::write(&path, input).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.arg("rsl").args(options).arg(&path);

    let first = command.output().unwrap();
    let formatted = fs::read_to_string(&path).unwrap();
    let second = command.output().unwrap();

    assert!(first.status.success(), "{first:?}");
    assert!(second.status.success(), "{second:?}");
    assert_eq!(formatted, input.replace("// expected\n", "// expected\n\n"));
    assert_eq!(fs::read_to_string(path).unwrap(), formatted);
}

#[rstest::rstest]
#[case::default(&[])]
#[case::selected(&["--rules", "log-message-case"])]
fn test_rsl_when_rewriting_applies_edits_then_formats_and_spaces_once(#[case] options: &[&str]) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");

    fs::write(&path, "fn run()->bool{log::info!(\"ready\");let exists=true;exists}\n").unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.arg("rsl").args(options).arg(&path);

    let output = command.output().unwrap();

    assert!(output.status.success(), "{output:?}");

    let expected = "fn run() -> bool {\n    log::info!(\"Ready\");\n    let exists = true;\n\n    exists\n}\n";

    assert_eq!(fs::read_to_string(&path).unwrap(), expected);

    let repeated = command.output().unwrap();

    assert!(repeated.status.success(), "{repeated:?}");
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}

#[rstest::rstest]
#[case::error_message_case("error-message-case")]
#[case::log_message_case("log-message-case")]
#[case::blank_lines("blank-lines")]
#[case::item_ordering("item-ordering")]
#[case::visibility("visibility")]
fn test_rsl_when_reporting_each_rule_preserves_the_source(#[case] rule: &str) {
    let directory = tempfile::tempdir().unwrap();
    let filename = format!("{}.rs", rule.replace('-', "_"));
    let path = directory.path().join(&filename);
    fs::copy(fixture_path(&filename), &path).unwrap();
    let original = fs::read(&path).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--mode", "report", "--verbose", "--rules", rule])
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!output.stdout.is_empty(), "{output:?}");
    assert!(String::from_utf8(output.stdout).unwrap().contains(&format!("[{rule}")));
}

#[test]
fn test_rsl_when_using_default_rules_capitalizes_errors_and_logs() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");

    fs::write(
        &path,
        "fn run() { report!(\"bad input\"); warn!(id = %id, \"try again\"); }",
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .arg("rsl")
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "fn run() {\n    report!(\"Bad input\");\n    warn!(id = %id, \"Try again\");\n}\n"
    );
}

#[test]
fn test_rsl_when_selecting_one_rule_formats_only_the_input_before_spacing() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join("lib.rs");
    let child = root.join("child.rs");
    let untouched = "fn  child( ){}\n";
    fs::write(&child, untouched).unwrap();
    fs::write(root.join("rustfmt.toml"), "tab_spaces = 2\n").unwrap();

    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='sample'\nversion='0.1.0'\nedition='2021'\n[lib]\npath='lib.rs'\n[workspace]\n",
    )
    .unwrap();

    fs::write(&path, "mod child;\nasync fn gen()->u8{let x=1;x}\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "log-message-case"])
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "mod child;\nasync fn gen() -> u8 {\n  let x = 1;\n\n  x\n}\n"
    );
    assert_eq!(fs::read_to_string(child).unwrap(), untouched);
}

#[rstest::rstest]
#[case::root("lib.rs")]
#[case::child("child.rs")]
#[case::shared_child("shared.rs")]
fn test_rsl_when_target_overrides_package_edition_formats_with_target_edition(#[case] filename: &str) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join(filename);

    fs::write(
        root.join("Cargo.toml"),
        r#"
        [package]
        name = "sample"
        version = "0.1.0"
        edition = "2024"

        [lib]
        path = "lib.rs"
        edition = "2021"

        [[bin]]
        name = "app"
        path = "main.rs"
        edition = "2021"

        [workspace]
        "#,
    )
    .unwrap();

    fs::write(root.join("lib.rs"), "mod child;\nmod shared;\n").unwrap();
    fs::write(root.join("main.rs"), "mod shared;\nfn main() {}\n").unwrap();
    fs::write(root.join("child.rs"), "").unwrap();
    fs::write(root.join("shared.rs"), "").unwrap();
    fs::write(&path, "async fn gen(){}\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "blank-lines"])
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(path).unwrap(), "async fn gen() {}\n");
}

#[test]
fn test_rsl_when_targets_use_different_editions_formats_each_separately() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let lib = root.join("lib.rs");
    let bin = root.join("main.rs");

    fs::write(
        root.join("Cargo.toml"),
        r#"
        [package]
        name = "sample"
        version = "0.1.0"
        edition = "2024"
        [lib]
        path = "lib.rs"
        edition = "2015"
        [[bin]]
        name = "app"
        path = "main.rs"
        [workspace]
        "#,
    )
    .unwrap();

    fs::write(&lib, "fn legacy(){}\n").unwrap();
    fs::write(&bin, "async fn main(){}\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "blank-lines"])
        .args([&lib, &bin])
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(lib).unwrap(), "fn legacy() {}\n");
    assert_eq!(fs::read_to_string(bin).unwrap(), "async fn main() {}\n");
}

#[test]
fn test_rsl_when_rustfmt_fails_keeps_edits_for_the_whole_batch() {
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first.rs");
    let nested = directory.path().join("nested");
    let second = nested.join("second.rs");
    let third = nested.join("third.rs");
    let last = directory.path().join("last.rs");
    let original = "fn  run(){log::info!(\"ready\");}\n";
    fs::create_dir(&nested).unwrap();

    for path in [&first, &second, &third, &last] {
        fs::write(path, original).unwrap();
    }

    fs::write(nested.join("rustfmt.toml"), "max_width = 'invalid'\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "log-message-case"])
        .args([&first, &second, &third, &last])
        .output()
        .unwrap();

    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Failed to format code with rustfmt"));
    assert_eq!(
        fs::read_to_string(first).unwrap(),
        "fn run() {\n    log::info!(\"Ready\");\n}\n"
    );

    for path in [second, third] {
        assert_eq!(fs::read_to_string(path).unwrap(), "fn  run(){log::info!(\"Ready\");}\n");
    }

    assert_eq!(fs::read_to_string(last).unwrap(), original);
}

#[rstest::rstest]
#[case::unix("Unix", "\n")]
#[case::windows("Windows", "\r\n")]
fn test_rsl_when_outside_cargo_uses_configured_edition_and_line_endings(#[case] style: &str, #[case] newline: &str) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");

    fs::write(
        directory.path().join("rustfmt.toml"),
        format!("edition = '2021'\nnewline_style = '{style}'\n"),
    )
    .unwrap();

    fs::write(&path, "async fn gen()->i32{let x=1;x}\r\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "blank-lines"])
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");

    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "async fn gen() -> i32 {\n    let x = 1;\n\n    x\n}\n".replace('\n', newline)
    );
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
