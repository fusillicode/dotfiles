#[test]
fn test_sessiolj_with_an_unknown_session_prints_an_empty_json_array() {
    let dir = tempfile::tempdir().expect("session home");

    let output = crate::agg_command()
        .env("HOME", dir.path())
        .args(["sessiolj", "--session", "codex:missing"])
        .output()
        .expect("run sessiolj");

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.stdout, b"[]\n");
}
