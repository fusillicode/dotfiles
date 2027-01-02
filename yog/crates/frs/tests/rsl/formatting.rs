use std::fs;
use std::process::Command;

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
