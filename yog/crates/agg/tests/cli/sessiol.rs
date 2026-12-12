#[rstest::rstest]
#[case::bare(&[])]
#[case::explicit(&["sessiol"])]
fn test_sessiol_with_no_sessions_exits_without_opening_a_picker(#[case] args: &[&str]) {
    let dir = tempfile::tempdir().expect("session home");

    let output = crate::agg_command()
        .env("HOME", dir.path())
        .args(args)
        .output()
        .expect("run sessiol");

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.stdout, b"No sessions\n");
}
