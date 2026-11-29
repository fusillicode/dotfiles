#[test]
fn test_tok_when_input_is_piped_prints_token_count() {
    let mut command = crate::agg_command();
    command.args(["tok", "-"]);

    let output = crate::run_with_input(command, b"hello world").expect("run tok command");

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"2\n");
    assert!(output.stderr.is_empty(), "{output:?}");
}
