#[test]
fn test_codexomp_compacts_the_configured_database() {
    let dir = tempfile::tempdir().expect("Codex directory");
    let connection = rusqlite::Connection::open(dir.path().join("logs_2.sqlite")).expect("create database");

    connection
        .execute_batch("CREATE TABLE logs (message TEXT);")
        .expect("initialize database");

    drop(connection);

    let output = crate::agg_command()
        .env("CODEX_HOME", dir.path())
        .arg("codexomp")
        .output()
        .expect("run codexomp");

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stdout).contains("Compaction complete:"));
}
