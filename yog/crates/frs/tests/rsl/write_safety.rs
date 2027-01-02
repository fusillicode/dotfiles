use std::fs;
use std::process::Command;

use crate::support::NIGHTLY;
use crate::support::item_qualification_command;
use crate::support::project;
use crate::support::run_item_qualification;

const INPUT: &str = "pub fn input(_: std::collections::VecDeque<String>) {}\n";

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_restores_conflict_reports_each_and_restores_other_files() {
    let temp = project("pub mod first;\npub mod other;\npub fn value(_: std::path::PathBuf) {}\n").unwrap();
    let root = temp.path();
    fs::write(root.join("src/first.rs"), INPUT).unwrap();
    fs::write(root.join("src/other.rs"), INPUT).unwrap();

    fs::write(
        root.join("build.rs"),
        r#"
fn main() {
    println!("cargo:rerun-if-changed=src/lib.rs");
    let source = std::fs::read_to_string("src/lib.rs").unwrap();
    if source.contains("use std::path::PathBuf;") {
        std::fs::write("src/lib.rs", "// external edit\n").unwrap();
        std::fs::write("src/first.rs", "// external edit\n").unwrap();
        panic!("reject edits");
    }
}
"#,
    )
    .unwrap();

    let output = run_item_qualification(root, &["src/lib.rs", "src/first.rs", "src/other.rs"]).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success(), "{output:?}");
    assert!(stderr.contains("Rust source changed during fixing"), "{stderr}");

    for path in ["src/lib.rs", "src/first.rs"] {
        assert!(stderr.contains(path), "{stderr}");
        assert_eq!(fs::read_to_string(root.join(path)).unwrap(), "// external edit\n");
    }

    assert_eq!(fs::read_to_string(root.join("src/other.rs")).unwrap(), INPUT);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_formatting_a_compiler_edit_fails_restores_the_original() {
    let temp = project(INPUT).unwrap();
    let root = temp.path();

    fs::write(
        root.join("build.rs"),
        r#"
fn main() {
    std::fs::write("rustfmt.toml", "max_width = 'invalid'\n").unwrap();
}
"#,
    )
    .unwrap();

    let output = run_item_qualification(root, &["src/lib.rs"]).unwrap();

    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Failed to format code with rustfmt"));
    assert_eq!(fs::read_to_string(root.join("src/lib.rs")).unwrap(), INPUT);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_only_the_formatted_edit_fails_restores_the_original() {
    let original = "pub mod nested {\n    pub fn take(_: std::collections::VecDeque<String>) {}\n}\n";
    let temp = project(original).unwrap();
    let root = temp.path();

    fs::write(
        root.join("build.rs"),
        r#"
fn main() {
    println!("cargo:rerun-if-changed=src/lib.rs");
    let source = std::fs::read_to_string("src/lib.rs").unwrap();
    assert!(!source.contains("use std::collections::VecDeque;\n    pub fn take"), "reject formatted rewrite");
}
"#,
    )
    .unwrap();

    let output = run_item_qualification(root, &["src/lib.rs"]).unwrap();

    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("reject formatted rewrite"),
        "{output:?}"
    );
    assert_eq!(fs::read_to_string(root.join("src/lib.rs")).unwrap(), original);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_rechecking_a_rewrite_fails_restores_the_original() {
    let temp = project(INPUT).unwrap();
    let root = temp.path();

    fs::write(
        root.join("build.rs"),
        r#"
fn main() {
    println!("cargo:rerun-if-changed=src/lib.rs");
    let source = std::fs::read_to_string("src/lib.rs").unwrap();
    assert!(!source.contains("use std::collections::VecDeque;"), "fixture rejects the rewrite");
}
"#,
    )
    .unwrap();

    let output = run_item_qualification(root, &["src/lib.rs"]).unwrap();

    assert!(output.status.success(), "{output:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stderr.contains("incomplete [item-qualification]"), "{stderr}");
    assert!(stderr.contains("fixture rejects the rewrite"), "{stderr}");
    assert_eq!(fs::read_to_string(root.join("src/lib.rs")).unwrap(), INPUT);

    let check_cache = tempfile::tempdir().unwrap();

    for subcommand in ["clippy", "test"] {
        let output = Command::new("cargo")
            .current_dir(root)
            .args([&format!("+{NIGHTLY}"), subcommand, "--locked"])
            .env("CARGO_TARGET_DIR", check_cache.path())
            .env("RUSTC_WRAPPER", "")
            .output()
            .unwrap();

        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
}

#[cfg(unix)]
#[test]
fn test_rsl_when_a_file_has_an_unselected_hard_link_leaves_both_paths_unchanged() {
    let temp = project(INPUT).unwrap();
    let source = temp.path().join("src/lib.rs");
    let alias = temp.path().join("unselected.rs");
    fs::hard_link(&source, &alias).unwrap();

    let output = item_qualification_command(temp.path())
        .arg("src/lib.rs")
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("multiple hard links"),
        "{output:?}"
    );

    for path in [source, alias] {
        assert_eq!(fs::read_to_string(path).unwrap(), INPUT);
    }
}

#[cfg(unix)]
#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_cargo_creates_a_hard_link_stops_before_writing() {
    let temp = project(INPUT).unwrap();
    let root = temp.path();

    fs::write(
        root.join("build.rs"),
        r#"fn main() {
    if !std::path::Path::new("backup.rs").exists() {
        std::fs::hard_link("src/lib.rs", "backup.rs").unwrap();
    }
}"#,
    )
    .unwrap();

    let output = run_item_qualification(root, &["src/lib.rs"]).unwrap();

    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("multiple hard links"),
        "{output:?}"
    );

    for path in ["src/lib.rs", "backup.rs"] {
        assert_eq!(fs::read_to_string(root.join(path)).unwrap(), INPUT);
    }
}
