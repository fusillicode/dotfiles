use super::agg_command;
use super::run_with_input;

#[test]
fn test_tok_when_input_is_piped_prints_token_count() {
    let mut command = agg_command();
    command.args(["tok", "-"]);

    let output = run_with_input(command, b"hello world").expect("run tok command");

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"2\n");
    assert!(output.stderr.is_empty(), "{output:?}");
}
