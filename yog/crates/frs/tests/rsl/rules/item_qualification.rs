use std::fs;
use std::process::Command;

use crate::support::NIGHTLY;
use crate::support::REPO_RUSTFMT;
use crate::support::assert_complete;
use crate::support::fixture;
use crate::support::project;
use crate::support::run_item_qualification;

const INPUT: &str = "pub fn input(_: std::collections::VecDeque<String>) {}\n";

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_compiler_paths_are_unambiguous_previews_and_rewrites_together() {
    let original = concat!(
        "#![deny(warnings)]\n\n",
        "pub fn input(_: std::collections::VecDeque<String>) {}\n\n",
        "pub fn make() -> usize {\n    let path = std::path::PathBuf::new();\n    path.as_os_str().len()\n}\n\n",
        "pub fn value() -> (f64, std::cmp::Ordering) {\n",
        "    (std::f64::consts::PI, std::cmp::Ordering::Equal)\n}\n"
    );

    let temp = project(original).unwrap();
    let root = temp.path();
    let source = root.join("src/lib.rs");
    let manifest = fs::read(root.join("Cargo.toml")).unwrap();
    let lock = fs::read(root.join("Cargo.lock")).unwrap();

    let preview = run_item_qualification(root, &["--mode", "report", "--verbose", "src/lib.rs"]).unwrap();

    assert_complete(&preview);
    assert!(
        String::from_utf8_lossy(&preview.stdout).contains("available [item-qualification]"),
        "{preview:?}"
    );
    assert_eq!(fs::read_to_string(&source).unwrap(), original);

    assert_complete(&run_item_qualification(root, &["src/lib.rs"]).unwrap());

    let rewritten = fs::read_to_string(&source).unwrap();

    for wanted in [
        "use std::cmp::Ordering;",
        "use std::collections::VecDeque;",
        "use std::f64::consts::PI;",
        "use std::path::PathBuf;",
        "pub fn input(_: VecDeque<String>)",
        "    let path = PathBuf::new();\n\n    path.as_os_str().len()",
        "    (PI, Ordering::Equal)",
    ] {
        assert!(rewritten.contains(wanted), "{wanted}\n{rewritten}");
    }

    assert_complete(&run_item_qualification(root, &["src/lib.rs"]).unwrap());
    assert_eq!(fs::read_to_string(source).unwrap(), rewritten);
    assert_eq!(fs::read(root.join("Cargo.toml")).unwrap(), manifest);
    assert_eq!(fs::read(root.join("Cargo.lock")).unwrap(), lock);
    assert!(!root.join("target").exists());
}

#[rstest::rstest]
#[case::single_rule(true, "edition = '2024'\n")]
#[case::all_rules(false, "edition = '2024'\n")]
#[case::repo_config(false, REPO_RUSTFMT)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_rewriting_item_qualification_matches_fixed_source(#[case] single_rule: bool, #[case] config: &str) {
    let temp = project(include_str!("../fixtures/item_qualification/rewrite/support.rs.in")).unwrap();
    let root = temp.path();
    let input = fixture("item_qualification/rewrite").join("input.rs.in");
    let relative_path = "src/item_qualification.rs";
    let path = root.join(relative_path);
    fs::copy(&input, &path).unwrap();
    fs::write(root.join("rustfmt.toml"), config).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.current_dir(root).env("RUSTUP_TOOLCHAIN", NIGHTLY).arg("rsl");

    if single_rule {
        command.args(["--rules", "item-qualification"]);
    }

    command.arg(relative_path);

    let first = command.output().unwrap();
    let rewritten = fs::read_to_string(&path).unwrap();
    let second = command.output().unwrap();

    assert_complete(&first);
    assert_complete(&second);
    assert_eq!(fs::read_to_string(&path).unwrap(), rewritten);

    if single_rule {
        assert_eq!(
            rewritten,
            fs::read_to_string(fixture("item_qualification/rewrite").join("expected.fixed")).unwrap()
        );
    }
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_a_child_uses_a_glob_preserves_its_names() {
    let temp = project(
        r#"#[path = "consumer.rs"]
mod child;
pub fn run(_: std::cmp::Ordering, _: std::path::PathBuf) {}
"#,
    )
    .unwrap();

    let root = temp.path();
    let child = root.join("src/consumer.rs");
    let original = "use super::*;\nuse std::sync::atomic::*;\nfn check(_: Ordering) {}\n";
    fs::write(&child, original).unwrap();

    let output = run_item_qualification(root, &["src/lib.rs"]).unwrap();
    let rewritten = fs::read_to_string(root.join("src/lib.rs")).unwrap();
    let unchanged = fs::read_to_string(child).unwrap();

    assert_complete(&output);
    assert_eq!(unchanged, original);
    insta::assert_snapshot!(rewritten, @r#"
    use std::path::PathBuf;

    #[path = "consumer.rs"]
    mod child;
    pub fn run(_: std::cmp::Ordering, _: PathBuf) {}
    "#);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_a_comment_needs_manual_action_still_reports_incomplete_sources() {
    let original = "pub fn input(_: std /* preserve */ ::path::PathBuf) {}\n";
    let temp = project(original).unwrap();
    let loose = tempfile::tempdir().unwrap();
    let standalone = loose.path().join("loose.rs");
    fs::write(&standalone, INPUT).unwrap();

    let output = run_item_qualification(
        temp.path(),
        &["--mode", "report", "src/lib.rs", standalone.to_str().unwrap()],
    )
    .unwrap();

    assert_eq!(output.status.code(), Some(1), "{output:?}");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stdout.contains("src/lib.rs:1:17: [item-qualification]"), "{stdout}");
    assert!(stdout.contains("move the comment"), "{stdout}");
    assert!(stderr.contains("loose.rs: incomplete [item-qualification]"), "{stderr}");
    assert!(stderr.contains("No owning Cargo target"), "{stderr}");
    assert_eq!(fs::read_to_string(temp.path().join("src/lib.rs")).unwrap(), original);
    assert_eq!(fs::read_to_string(standalone).unwrap(), INPUT);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_reexports_depend_on_cfg_preserves_qualified_paths() {
    let temp = project(
        r"mod api {
    #[cfg(not(test))]
    pub use std::path::PathBuf;
    #[cfg(test)]
    pub use std::time::Instant as PathBuf;
    #[cfg_attr(test, cfg(any()))]
    pub use std::time::Duration;
    pub use std::cmp::Ordering;
}
use api::PathBuf;
use api::*;
pub fn run(_: std::path::PathBuf, _: std::time::Duration, _: std::cmp::Ordering) {}
",
    )
    .unwrap();

    let output = run_item_qualification(temp.path(), &["src/lib.rs"]).unwrap();
    let source = fs::read_to_string(temp.path().join("src/lib.rs")).unwrap();

    assert_complete(&output);
    insta::assert_snapshot!(source, @r"
    mod api {
        pub use std::cmp::Ordering;
        #[cfg(not(test))]
        pub use std::path::PathBuf;
        #[cfg_attr(test, cfg(any()))]
        pub use std::time::Duration;
        #[cfg(test)]
        pub use std::time::Instant as PathBuf;
    }
    use api::PathBuf;
    use api::*;
    pub fn run(_: std::path::PathBuf, _: std::time::Duration, _: Ordering) {}
    ");
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_a_value_shares_a_trait_name_preserves_method_lookup() {
    let temp = project(
        r"pub struct Record;
impl Record {
    pub fn label(&self) -> u8 { 1 }
}
mod api {
    pub trait Flag { fn label(self) -> u8; }
    impl Flag for super::Record {
        fn label(self) -> u8 { 2 }
    }
    pub const Flag: u8 = 10;
    pub const LIMIT: u8 = 3;
}
mod other {
    pub use super::api::Flag as Mode;
}
pub fn value() -> u8 { api::Flag + other::Mode + Record.label() + api::LIMIT }
",
    )
    .unwrap();

    let output = run_item_qualification(temp.path(), &["src/lib.rs"]).unwrap();
    let source = fs::read_to_string(temp.path().join("src/lib.rs")).unwrap();

    assert_complete(&output);
    assert!(source.contains("use api::LIMIT;"), "{source}");
    assert!(
        source.contains("api::Flag + other::Mode + Record.label() + LIMIT"),
        "{source}"
    );
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_one_file_has_two_module_scopes_preserves_both_resolutions() {
    let temp = project(
        r#"mod a {
    pub use std::path::PathBuf;
    #[path = "../shared.rs"]
    pub mod child;
}
mod b {
    pub use std::time::Instant as PathBuf;
    #[path = "../shared.rs"]
    pub mod child;
}
"#,
    )
    .unwrap();

    let root = temp.path();
    fs::create_dir(root.join("src/a")).unwrap();
    fs::create_dir(root.join("src/b")).unwrap();
    let shared = root.join("src/shared.rs");
    let original = "use super::*;\npub fn size() -> usize {\n    std::mem::size_of::<std::path::PathBuf>()\n}\n";
    fs::write(&shared, original).unwrap();

    let output = run_item_qualification(root, &["src/shared.rs"]).unwrap();

    assert_complete(&output);
    assert_eq!(fs::read_to_string(shared).unwrap(), original);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_imports_need_indentation_checks_only_the_formatted_rewrite() {
    let temp = project("pub mod nested {\n    pub fn take(_: std::collections::VecDeque<String>) {}\n}\n").unwrap();
    let root = temp.path();

    fs::write(
        root.join("build.rs"),
        r#"
fn main() {
    println!("cargo:rerun-if-changed=src/lib.rs");
    let source = std::fs::read_to_string("src/lib.rs").unwrap();
    if source.contains("use std::collections::VecDeque;") {
        assert!(source.contains("use std::collections::VecDeque;\n    pub fn take"));
    }
}
"#,
    )
    .unwrap();

    let output = run_item_qualification(root, &["src/lib.rs"]).unwrap();

    assert_complete(&output);
    assert_eq!(
        fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        "pub mod nested {\n    use std::collections::VecDeque;\n    pub fn take(_: VecDeque<String>) {}\n}\n"
    );
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_a_new_import_could_change_resolution_preserves_the_qualified_paths() {
    let original = r"
pub mod active {
    pub struct PathBuf;

    pub fn path(_: std::path::PathBuf) {}
}

pub mod local {
    pub fn path() -> bool {
        struct PathBuf;
        std::path::PathBuf::new().is_absolute() || std::mem::size_of::<PathBuf>() > 0
    }
}

pub mod inactive {
    #[cfg(any())]
    pub struct PathBuf;

    pub fn path(_: std::path::PathBuf) {}
}

pub mod conditional {
    #[cfg(all())]
    pub fn conditionally_used(_: std::path::PathBuf) {}
}

pub mod conflict {
    pub fn order(
        _: std::cmp::Ordering,
        _: std::sync::atomic::Ordering,
    ) {}
}

pub mod traits {
    pub fn bound<T: std::io::Read>() {}
}

pub mod unselected_by_policy {
    pub fn common(_: std::string::String) {}
}
";

    let temp = project(original).unwrap();

    let output = run_item_qualification(temp.path(), &["src/lib.rs"]).unwrap();

    assert_complete(&output);

    let source = fs::read_to_string(temp.path().join("src/lib.rs")).unwrap();

    assert_eq!(source.matches("std::path::PathBuf").count(), 4, "{source}");
    assert!(
        source.contains("std::cmp::Ordering, _: std::sync::atomic::Ordering"),
        "{source}"
    );
    assert!(source.contains("T: std::io::Read"), "{source}");
    assert!(source.contains("std::string::String"), "{source}");
    assert!(!source.contains("use "), "{source}");
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_a_trait_is_already_imported_can_use_its_alias() {
    let temp = project(
        "use std::io::Read as Input;\n\npub fn process<T: std::io::Read>() {}\n\npub fn takes<T: Input>() {}\n",
    )
    .unwrap();

    let source = temp.path().join("src/lib.rs");

    let output = run_item_qualification(temp.path(), &["src/lib.rs"]).unwrap();

    assert_complete(&output);

    let source = fs::read_to_string(source).unwrap();

    assert!(source.contains("use std::io::Read as Input;"), "{source}");
    assert!(source.contains("fn process<T: Input>()"), "{source}");
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_either_path_depends_on_cfg_preserves_qualification() {
    let temp = project(
        r"mod api {
    #[cfg(not(test))]
    pub use std::path::PathBuf;
    #[cfg(test)]
    pub use std::time::Instant as PathBuf;
}
use std::path::PathBuf;
pub fn original(_: api::PathBuf, _: PathBuf) {}

mod consumer {
    mod real {
        pub use std::path::PathBuf;
    }
    mod mock {
        pub use std::time::Instant as PathBuf;
    }
    #[cfg(not(test))]
    use real as backend;
    #[cfg(test)]
    use mock as backend;
    use backend::PathBuf;
    pub fn replacement(_: std::path::PathBuf, _: PathBuf) {}
}
",
    )
    .unwrap();

    let output = run_item_qualification(temp.path(), &["src/lib.rs"]).unwrap();
    let source = fs::read_to_string(temp.path().join("src/lib.rs")).unwrap();

    assert_complete(&output);
    insta::assert_snapshot!(source, @r"
    mod api {
        #[cfg(not(test))]
        pub use std::path::PathBuf;
        #[cfg(test)]
        pub use std::time::Instant as PathBuf;
    }
    use std::path::PathBuf;
    pub fn original(_: api::PathBuf, _: PathBuf) {}

    mod consumer {
        mod real {
            pub use std::path::PathBuf;
        }
        mod mock {
            pub use std::time::Instant as PathBuf;
        }
        use backend::PathBuf;
        #[cfg(test)]
        use mock as backend;
        #[cfg(not(test))]
        use real as backend;
        pub fn replacement(_: std::path::PathBuf, _: PathBuf) {}
    }
    ");
}
