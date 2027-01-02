use std::fs;
use std::process::Command;

use crate::support;
use crate::support::Pipeline;

#[rstest::rstest]
fn test_blank_lines_when_repeating_rewrite_keeps_the_first_output(
    #[values(Pipeline::SingleRule, Pipeline::AllRules, Pipeline::AllRulesWithRepoConfig)] pipeline: Pipeline,
) {
    support::rewrite_source_fixture("blank-lines", "blank_lines/rewrite", pipeline).unwrap();
}

#[test]
fn test_blank_lines_when_reporting_preserves_source() {
    support::report_source_fixture("blank-lines", "blank_lines/rewrite").unwrap();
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
