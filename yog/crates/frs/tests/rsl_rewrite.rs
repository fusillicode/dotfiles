use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

const INPUTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots");

fn fixture_path(filename: &str) -> PathBuf {
    let path = Path::new(INPUTS).join(filename);

    if path.with_extension("rs.in").is_file() {
        path.with_extension("rs.in")
    } else {
        path
    }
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
#[case::call_qualification("call-qualification", "call_qualification")]
#[case::item_qualification("item-qualification", "item_qualification")]
#[case::import_aliasing("import-aliasing", "import_aliasing")]
#[case::path_anchoring("path-anchoring", "path_anchoring")]
#[case::visibility("visibility", "visibility")]
#[case::early_return("early-return", "early_return")]
#[case::early_return_trace("early-return", "early_return_trace")]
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

    if matches!(rule, "path-anchoring" | "call-qualification" | "early-return") {
        let crate_root = if rule == "call-qualification" {
            fs::write(
                directory.path().join("lib.rs"),
                r#"
                    #[path = "call_qualification.rs"]
                    mod fixture;
                "#,
            )
            .unwrap();

            "lib"
        } else {
            name
        };

        fs::write(
            directory.path().join("Cargo.toml"),
            format!(
                r#"
                    [package]
                    name = "rsl-fixture"
                    version = "0.1.0"
                    edition = "2024"
                    [lib]
                    path = "{crate_root}.rs"
                    [workspace]
                "#
            ),
        )
        .unwrap();
    }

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
#[case::selected(&["--rules", "item-qualification"])]
fn test_rsl_when_rewriting_applies_edits_then_formats_and_spaces_once(#[case] options: &[&str]) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");

    fs::write(
        &path,
        "fn run(p:std::path::PathBuf)->bool{let exists=p.exists();exists}\n",
    )
    .unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.arg("rsl").args(options).arg(&path);

    let output = command.output().unwrap();

    assert!(output.status.success(), "{output:?}");

    let expected =
        "use std::path::PathBuf;\nfn run(p: PathBuf) -> bool {\n    let exists = p.exists();\n\n    exists\n}\n";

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
#[case::call_qualification("call-qualification")]
#[case::item_qualification("item-qualification")]
#[case::import_aliasing("import-aliasing")]
#[case::path_anchoring("path-anchoring")]
#[case::visibility("visibility")]
#[case::early_return("early-return")]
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
        .args(["rsl", "--rules", "item-qualification"])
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
    let original = "fn  run(_: std::path::PathBuf){}\n";
    fs::create_dir(&nested).unwrap();

    for path in [&first, &second, &third, &last] {
        fs::write(path, original).unwrap();
    }

    fs::write(nested.join("rustfmt.toml"), "max_width = 'invalid'\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "item-qualification"])
        .args([&first, &second, &third, &last])
        .output()
        .unwrap();

    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Failed to format code with rustfmt"));
    assert_eq!(
        fs::read_to_string(first).unwrap(),
        "use std::path::PathBuf;\nfn run(_: PathBuf) {}\n"
    );

    for path in [second, third] {
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            "use std::path::PathBuf;\nfn  run(_: PathBuf){}\n"
        );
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

#[rstest::rstest]
#[case::parent_alias(
    "use super as parent;",
    "parent::Thing",
    "use crate as parent;\n    use parent::Thing;",
    "Thing"
)]
#[case::root_alias(
    "use crate as root;",
    "root::Thing",
    "use crate as root;\n    use root::Thing;",
    "Thing"
)]
#[case::relative_import("use self::super::Thing;", "Thing", "use crate::Thing;", "Thing")]
#[case::rustfmt_ungroups_parent("use self::{super::Thing};", "Thing", "use crate::Thing;", "Thing")]
#[case::relative_path(
    "use self::super as root;",
    "self::super::Thing",
    "use crate as root;",
    "crate::Thing"
)]
#[case::grouped_parents(
    "use self::{super as parent, super::Thing};",
    "Thing",
    "use self::{super as parent, super::Thing};",
    "Thing"
)]
fn test_rsl_when_paths_reach_the_crate_root_preserves_required_aliases_and_anchors_paths(
    #[case] import: &str,
    #[case] ty: &str,
    #[case] expected_import: &str,
    #[case] expected_type: &str,
) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("lib.rs");

    fs::write(
        directory.path().join("Cargo.toml"),
        "[package]\nname='sample'\nversion='0.1.0'\nedition='2024'\n[lib]\npath='lib.rs'\n[workspace]\n",
    )
    .unwrap();

    fs::write(
        &path,
        format!("struct Thing; mod inner {{ {import} fn run(_: {ty}) {{}} }}"),
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .arg("rsl")
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");

    let expected =
        format!("struct Thing;\nmod inner {{\n    {expected_import}\n    fn run(_: {expected_type}) {{}}\n}}\n");

    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}

#[rstest::rstest]
#[case::call_rewrite_leaves_a_single_grouped_parent_import(
    r"pub struct Thing;
mod inner {
    use self::{super::Thing, utils::run};
    fn check(_: Thing) {
        run();
    }
    mod utils {
        pub fn run() {}
    }
}
",
    r"pub struct Thing;
mod inner {
    use crate::Thing;
    fn check(_: Thing) {
        utils::run();
    }
    mod utils {
        pub fn run() {}
    }
}
"
)]
#[case::child_call_rewrite_frees_the_parent_alias(
    r#"use std::fs::read_to_string as read;
fn load() {
    let _ = ["a"].map(read);
}
mod child {
    use std::fs::read_to_string as read;
    fn load() {
        let _ = read("b");
    }
}
"#,
    r#"use std::fs::read_to_string;
fn load() {
    let _ = ["a"].map(read_to_string);
}
mod child {
    use std::fs;

    fn load() {
        let _ = fs::read_to_string("b");
    }
}
"#
)]
fn test_rsl_when_rewrites_expose_earlier_rules_stabilizes_in_one_invocation(
    #[case] source: &str,
    #[case] expected: &str,
) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let path = root.join("lib.rs");

    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='sample'\nversion='0.1.0'\nedition='2024'\n[lib]\npath='lib.rs'\n[workspace]\n",
    )
    .unwrap();

    fs::write(root.join("rustfmt.toml"), "edition = '2024'\n").unwrap();
    fs::write(&path, source).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.arg("rsl").arg(&path);

    for _ in 0..2 {
        let output = command.output().unwrap();

        assert!(output.status.success(), "{output:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    }
}

#[test]
fn test_rsl_when_rustfmt_expands_try_qualifies_the_exposed_call_in_one_run() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");

    fs::write(
        directory.path().join("rustfmt.toml"),
        "edition = '2024'\nuse_try_shorthand = true\n",
    )
    .unwrap();

    fs::write(
        &path,
        r#"fn load() -> std::io::Result<()> { let _ = r#try!(std::fs::read("a")); Ok(()) }"#,
    )
    .unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.args(["rsl", "--rules", "call-qualification"]).arg(&path);

    let first = command.output().unwrap();
    let rewritten = fs::read_to_string(&path).unwrap();
    let second = command.output().unwrap();

    assert!(first.status.success(), "{first:?}");
    assert!(second.status.success(), "{second:?}");
    assert_eq!(
        rewritten,
        "use std::fs;\nfn load() -> std::io::Result<()> {\n    let _ = fs::read(\"a\")?;\n\n    Ok(())\n}\n"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), rewritten);
}

#[rstest::rstest]
#[case::paths("path-anchoring", "use self::Child;")]
#[case::calls("call-qualification", "fn run() { crate::run(); }")]
fn test_rsl_when_an_unrelated_module_is_unreadable_only_fails_on_lookup(
    #[case] rule: &str,
    #[case] lookup: &str,
    #[values("report", "write")] mode: &str,
) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let lib = root.join("lib.rs");

    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='sample'\nversion='0.1.0'\nedition='2024'\n[lib]\npath='lib.rs'\n[workspace]\n",
    )
    .unwrap();

    // A directory in place of a module fails even when the test runs as root.
    fs::create_dir(root.join("broken.rs")).unwrap();
    fs::write(&lib, "mod broken;\n").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.args(["rsl", "--mode", mode, "--rules", rule]).arg(&lib);

    let without_lookup = command.output().unwrap();
    let source = format!("mod broken;\n{lookup}\n");
    fs::write(&lib, &source).unwrap();
    let with_lookup = command.output().unwrap();

    assert!(without_lookup.status.success(), "{without_lookup:?}");
    assert!(!with_lookup.status.success(), "{with_lookup:?}");
    assert!(String::from_utf8_lossy(&with_lookup.stderr).contains("Could not discover Rust modules"));
    assert_eq!(fs::read_to_string(lib).unwrap(), source);
}

#[test]
fn test_rsl_when_packages_share_a_source_preserves_conflicting_paths() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();

    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers=['a','b']\nresolver='3'\n",
    )
    .unwrap();

    for package in ["a", "b"] {
        let dir = root.join(package);
        fs::create_dir(&dir).unwrap();

        fs::write(
            dir.join("Cargo.toml"),
            format!("[package]\nname='{package}'\nversion='0.1.0'\nedition='2024'\n[lib]\npath='lib.rs'\n"),
        )
        .unwrap();
    }

    fs::write(root.join("a/lib.rs"), "#[path = \"shared.rs\"] mod first;").unwrap();
    fs::write(root.join("b/lib.rs"), "#[path = \"../a/shared.rs\"] mod second;").unwrap();
    let shared = root.join("a/shared.rs");
    let source = "pub struct Child;\npub fn run(_: self::Child) {}\n";
    fs::write(&shared, source).unwrap();

    for mode in ["report", "write"] {
        let output = Command::new(env!("CARGO_BIN_EXE_frs"))
            .args(["rsl", "--verbose", "--mode", mode, "--rules", "path-anchoring"])
            .arg(&shared)
            .output()
            .unwrap();

        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("path-anchoring/conflicting-module-contexts"));
        assert_eq!(fs::read_to_string(&shared).unwrap(), source);
    }
}

#[test]
fn test_rsl_when_a_file_has_multiple_modules_only_anchors_agreed_paths() {
    let directory = tempfile::tempdir().unwrap();

    fs::write(
        directory.path().join("Cargo.toml"),
        r#"
            [package]
            name = "shared-module-fixture"
            version = "0.1.0"
            edition = "2024"
            [lib]
            path = "lib.rs"
            [workspace]
        "#,
    )
    .unwrap();

    let root = directory.path().join("lib.rs");

    let root_source = r#"
            #[path = "shared.rs"]
            mod first;
            #[path = "shared.rs"]
            mod second;
        "#;

    fs::write(&root, root_source).unwrap();

    let path = directory.path().join("shared.rs");

    let original = r"
            use super::Root;
            use self::Child;

            mod nested {
                use super::Child;
            }
        ";

    fs::write(&path, original).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));

    command
        .args(["rsl", "--verbose", "--rules", "path-anchoring"])
        .arg(&path);

    let report = command.args(["--mode", "report"]).output().unwrap();

    assert!(report.status.success(), "{report:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), original);

    let findings = String::from_utf8(report.stdout).unwrap();

    assert_eq!(findings.matches("available [path-anchoring]").count(), 1);

    assert_eq!(
        findings.matches("path-anchoring/conflicting-module-contexts").count(),
        2
    );

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "path-anchoring"])
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");

    let expected = "\nuse self::Child;\nuse crate::Root;\n\nmod nested {\n    use super::Child;\n}\n";

    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    assert_eq!(fs::read_to_string(&root).unwrap(), root_source);
}

#[rstest::rstest]
#[case::multiple_occurrences(
    r#"
        #[path = "shared.rs"]
        mod first;
        #[path = "shared.rs"]
        mod second;
    "#,
    "crate::first::helper"
)]
#[case::opaque_module_macro(
    r#"
        macro_rules! make_modules {
            () => {};
        }
        make_modules!();
        #[path = "shared.rs"]
        mod first;
    "#,
    "helper"
)]
fn test_rsl_when_macros_or_shared_files_are_present_uses_visible_module_identity(
    #[case] root_source: &str,
    #[case] expected_call: &str,
) {
    let directory = tempfile::tempdir().unwrap();

    fs::write(
        directory.path().join("Cargo.toml"),
        r#"
            [package]
            name = "uncertain-module-fixture"
            version = "0.1.0"
            edition = "2024"
            [lib]
            path = "lib.rs"
            [workspace]
        "#,
    )
    .unwrap();

    fs::write(directory.path().join("lib.rs"), root_source).unwrap();
    fs::write(directory.path().join("child.rs"), "").unwrap();

    let path = directory.path().join("shared.rs");

    let original = r"
            mod child;

            pub(crate) fn helper() {}

            fn run() {
                crate::first::helper();
            }
        ";

    fs::write(&path, original).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "call-qualification"])
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");

    let expected = format!("\nmod child;\n\npub(crate) fn helper() {{}}\n\nfn run() {{\n    {expected_call}();\n}}\n");

    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}

#[test]
fn test_rsl_when_reporting_an_available_fix_preserves_a_read_only_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");
    let original = "fn run(_: std::path::PathBuf) {}\n";
    fs::write(&path, original).unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--mode", "report", "--verbose", "--rules", "item-qualification"])
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);

    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!(
            "{}:1:11: available [item-qualification]: replace `std::path::PathBuf` with `PathBuf`\n  \
                 Help: Run with --mode write to apply this change.\n",
            path.display(),
        ),
    );

    assert_eq!(output.stderr, Vec::<u8>::new());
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
    let original = "fn run(_: std::path::PathBuf) { let _ = super::read(); }\n";
    fs::write(&path, original).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .arg("rsl")
        .args(options)
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert_eq!(output.stderr, Vec::<u8>::new());

    let expected = if writes {
        "use std::path::PathBuf;\nfn run(_: PathBuf) {\n    let _ = super::read();\n}\n"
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
#[case::default(&["--verbose"])]
#[case::explicit(&["--mode", "write", "--verbose"])]
fn test_rsl_when_writing_reports_only_findings_at_final_locations(#[case] options: &[&str]) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");

    fs::write(
        &path,
        "fn hidden() { let _ = super::read(); }\npub fn entry(_: std::path::PathBuf) {}\n",
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .arg("rsl")
        .args(options)
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");

    let rewritten = fs::read_to_string(&path).unwrap();

    assert_eq!(
        rewritten,
        "use std::path::PathBuf;\npub fn entry(_: PathBuf) {}\nfn hidden() {\n    let _ = super::read();\n}\n"
    );

    assert_eq!(
        String::from_utf8(output.stdout.clone()).unwrap(),
        format!(
            "{}:4:13: skipped [path-anchoring/parent-module-unknown]: replace parent-module reference `super`\n  \
                 Reason: The required crate or parent-module context is outside this file.\n  \
                 Help: Use the correct crate:: path after checking the surrounding modules.\n",
            path.display(),
        ),
    );

    let report = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--mode", "report", "--verbose"])
        .arg(&path)
        .output()
        .unwrap();

    assert!(report.status.success(), "{report:?}");
    assert_eq!(report.stdout, output.stdout);
    assert_eq!(fs::read_to_string(&path).unwrap(), rewritten);
    assert_eq!(output.stderr, Vec::<u8>::new());
    assert_eq!(report.stderr, Vec::<u8>::new());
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

#[rstest::rstest]
#[case::name_conflict(
    "item-qualification",
    r"
            struct PathBuf;

            fn run(_: std::path::PathBuf) {}
        ",
    "<file>:4:23: skipped [item-qualification/name-conflict]: replace `std::path::PathBuf` with `PathBuf`\n  \
         Reason: The name `PathBuf` may refer to another item or local binding.\n  \
         Help: Keep the existing spelling, or rename the conflicting item.\n"
)]
#[case::path_comments(
    "path-anchoring",
    "use super /* keep */ ::super::Thing;\n",
    "<file>:1:5: skipped [path-anchoring/comments]: replace parent-module reference `super /* keep */ ::super`\n  \
         Reason: The change could remove comments inside the affected code.\n  \
         Help: Move or preserve the comments before making this change manually.\n"
)]
#[case::comments(
    "item-qualification",
    r"
            fn run(_: std /* keep */ ::path::PathBuf) {}
        ",
    "<file>:2:23: skipped [item-qualification/comments]: replace `std::path::PathBuf` with `PathBuf`\n  \
         Reason: The change could remove comments inside the affected code.\n  \
         Help: Move or preserve the comments before making this change manually.\n"
)]
#[case::unknown_imports(
    "item-qualification",
    r"
            use other::*;

            fn run(_: std::path::PathBuf) {}
        ",
    "<file>:4:23: skipped [item-qualification/unknown-imports]: replace `std::path::PathBuf` with `PathBuf`\n  \
         Reason: An import leaves names unresolved, or this path depends on a conditional import.\n  \
         Help: Use explicit imports so the names available in this module can be checked.\n"
)]
#[case::conditional_item(
    "item-qualification",
    r"
            #[cfg(test)]
            fn run(_: std::path::PathBuf) {}
        ",
    "<file>:3:23: skipped [item-qualification/conditional-code]: replace `std::path::PathBuf` with `PathBuf`\n  \
         Reason: Conditional code may need different imports in different builds.\n  \
         Help: Check the paths and imports in each supported configuration before changing them together.\n"
)]
#[case::trait_import(
    "item-qualification",
    r"
            fn run<T: external::Inspect>() {}
        ",
    "<file>:2:23: skipped [item-qualification/trait-import]: replace `external::Inspect` with `Inspect`\n  \
         Reason: Importing this trait could change how existing method calls are resolved.\n  \
         Help: Keep the qualified trait path to preserve method lookup in this scope.\n"
)]
#[case::unknown_item_kind(
    "item-qualification",
    r"
            fn run() {
                external::Factory::make();
            }
        ",
    "<file>:3:17: skipped [item-qualification/unknown-item-kind]: replace `external::Factory` with `Factory`\n  \
         Reason: This associated path could refer to a trait or a type.\n  \
         Help: Keep the qualified path unless the item is known to be a type or is already imported.\n"
)]
#[case::exported_alias(
    "import-aliasing",
    r"
            pub use std::path::PathBuf as Buffer;
        ",
    "<file>:2:43: skipped [import-aliasing/exported-alias]: replace alias `Buffer` with `PathBuf`\n  \
         Reason: Other code may depend on the name exported by this import.\n  \
         Help: Keep this exported name unless its callers can also be updated.\n"
)]
#[case::module_import_capture(
    "call-qualification",
    r#"
            fn other(value: &str) {
                str::len(value);
            }

            fn run() {
                std::str::from_utf8(b"x");
            }
        "#,
    "<file>:7:17: skipped [call-qualification/import-capture]: replace `std::str::from_utf8` with `str::from_utf8`\n  \
         Reason: Adding an import named `str` could change existing references.\n  \
         Help: Check the existing references before introducing this module import.\n"
)]
#[case::module_import_external_references(
    "call-qualification",
    r#"
            mod child;

            fn run() {
                std::fs::read_to_string("x");
            }
        "#,
    "<file>:5:17: skipped [call-qualification/external-modules]: replace `std::fs::read_to_string` with `fs::read_to_string`\n  \
         Reason: A child module in another file may observe the new module import.\n  \
         Help: Check child-module references before introducing this import.\n"
)]
fn test_rsl_when_a_change_is_blocked_reports_its_exact_cause(
    #[case] rule: &str,
    #[case] source: &str,
    #[case] expected: &str,
) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");
    fs::write(&path, source).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--mode", "report", "--verbose", "--rules", rule])
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), source);

    let reported = String::from_utf8(output.stdout)
        .unwrap()
        .replace(path.to_str().unwrap(), "<file>");

    assert_eq!(reported, expected);
    assert_eq!(output.stderr, Vec::<u8>::new());
}

#[rstest::rstest]
#[case::module_alias(
    "use std::fs as files;\nuse files::read;\nfn load(){let _=read(\"a\");}",
    "use std::fs;\n\nfn load() {\n    let _ = fs::read(\"a\");\n}\n"
)]
#[case::occupied_module_name(
    "use std::fs as files;\nuse files::read;\nfn load(){let _=read(\"a\");}\nmod fs {}",
    "use std::fs as files;\n\nfn load() {\n    let _ = files::read(\"a\");\n}\nmod fs {}\n"
)]
#[case::callback(
    "use std::fs::read_to_string as read_file;\nuse std::io::read_to_string;\nfn run(){let _=[\"a\"].map(read_file);let _=read_to_string(&b\"\"[..]);}",
    "use std::fs::read_to_string;\nuse std::io;\n\nfn run() {\n    let _ = [\"a\"].map(read_to_string);\n    let _ = io::read_to_string(&b\"\"[..]);\n}\n"
)]
#[case::uppercase_alias(
    "use std::fs::read as Read;\nfn load(){let _=Read(\"a\");}",
    "use std::fs;\n\nfn load() {\n    let _ = fs::read(\"a\");\n}\n"
)]
#[case::both_directions(
    "use std::fs::read_to_string as ReadFile;\nuse std::io::read_to_string;\nfn run(){let _=ReadFile(\"file\");let _=read_to_string(&b\"\"[..]);}",
    "use std::fs;\nuse std::io;\n\nfn run() {\n    let _ = fs::read_to_string(\"file\");\n    let _ = io::read_to_string(&b\"\"[..]);\n}\n"
)]
#[case::required_by_new_import(
    "use std::sync as threads;\nuse threads::mpsc::channel;\nfn load(){let _=channel::<i32>();}",
    "use std::sync as threads;\nuse threads::mpsc;\n\nfn load() {\n    let _ = mpsc::channel::<i32>();\n}\n"
)]
#[case::shadowed_call(
    "use std::fs as files;\nuse files::read;\nfn load(){struct files;let _=read(\"a\");}",
    "use files::read;\nuse std::fs as files;\nfn load() {\n    struct files;\n    let _ = read(\"a\");\n}\n"
)]
#[case::grouped_import(
    "use std::fs as files;\nuse files::{read, write};\nfn load(){let _=read(\"a\");let _=write(\"a\", \"b\");}",
    "use std::fs;\n\nfn load() {\n    let _ = fs::read(\"a\");\n    let _ = fs::write(\"a\", \"b\");\n}\n"
)]
#[case::cycle_keeps_only_the_conflicting_sites(
    "use crate::outer::task::task as Task;\nuse std::fs::read as Read;\nfn run(){Task();let _=Read(\"a\");}\nmod outer{pub mod task{pub fn task(){}}}",
    "use crate::outer::task::task as Task;\nuse std::fs;\n\nfn run() {\n    Task();\n    let _ = fs::read(\"a\");\n}\nmod outer {\n    pub mod task {\n        pub fn task() {}\n    }\n}\n"
)]
#[case::constructor(
    "use std::option::Option::Some as make;\nfn run(){let _=make(3);}",
    "use std::option::Option::Some;\nfn run() {\n    let _ = Some(3);\n}\n"
)]
#[case::macro_reference(
    "use std::fs::read as Read;\nfn load(){let _=Read(\"a\");let _=stringify!(Read);}",
    "use std::fs::read as Read;\nfn load() {\n    let _ = Read(\"a\");\n    let _ = stringify!(Read);\n}\n"
)]
#[case::exported_alias(
    "pub use std::fs as files;\nuse files::read;\nfn load(){let _=read(\"a\");}",
    "pub use std::fs as files;\n\nfn load() {\n    let _ = files::read(\"a\");\n}\n"
)]
fn test_rsl_when_aliases_and_calls_interact_finishes_in_one_write(
    #[case] source: &str,
    #[case] expected: &str,
    #[values(&[] as &[&str], &["--rules", "import-aliasing,call-qualification"])] options: &[&str],
) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("lib.rs");
    fs::write(&path, source).unwrap();
    fs::write(directory.path().join("rustfmt.toml"), "edition = '2024'\n").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.arg("rsl").args(options).arg(&path);

    for _ in 0..2 {
        let output = command.output().unwrap();

        assert!(output.status.success(), "{output:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    }
}

#[rstest::rstest]
#[case::independent(
    "use std::fs::read;",
    "use std::fs;\n\nfn load() {\n    let _ = fs::read(\"a\");\n}\n",
    "    use std::fs;\n\n    fn load() {\n        let _ = fs::read(\"b\");\n    }\n"
)]
#[case::parent_import(
    "use super::read;",
    "use std::fs::read;\nfn load() {\n    let _ = read(\"a\");\n}\n",
    "\n    fn load() {\n        let _ = super::read(\"b\");\n    }\n"
)]
#[case::parent_glob(
    "use super::*;",
    "use std::fs::read;\nfn load() {\n    let _ = read(\"a\");\n}\n",
    "    use super::*;\n    fn load() {\n        let _ = read(\"b\");\n    }\n"
)]
fn test_rsl_when_parent_and_child_call_the_same_name_preserves_only_needed_imports(
    #[case] child_import: &str,
    #[case] parent: &str,
    #[case] child: &str,
    #[values(&[] as &[&str], &["--rules", "call-qualification"])] options: &[&str],
) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("lib.rs");

    let source = format!(
        "use std::fs::read;\nfn load(){{let _=read(\"a\");}}\nmod child {{\n    {child_import}\n    fn load(){{let _=read(\"b\");}}\n}}"
    );

    fs::write(&path, source).unwrap();
    let expected = format!("{parent}mod child {{\n{child}}}\n");
    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.arg("rsl").args(options).arg(&path);

    for _ in 0..2 {
        let output = command.output().unwrap();

        assert!(output.status.success(), "{output:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    }
}

#[test]
fn test_rsl_when_reporting_multiple_rules_inspects_the_same_snapshot() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("input.rs");
    let source = "use std::fs::read_to_string as read;\nfn run() { read(\"x\"); }\n";
    fs::write(&path, source).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args([
            "rsl",
            "--mode",
            "report",
            "--verbose",
            "--rules",
            "import-aliasing,call-qualification",
        ])
        .arg(&path)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), source);

    let reported = String::from_utf8(output.stdout)
        .unwrap()
        .replace(path.to_str().unwrap(), "<file>");

    assert_eq!(
        reported,
        "<file>:1:32: available [import-aliasing]: replace alias `read` with `read_to_string`\n  \
             Help: Run with --mode write to apply this change.\n\
             <file>:2:12: available [call-qualification]: replace `read` with `fs::read_to_string`\n  \
             Help: Run with --mode write to apply this change.\n",
    );
}
