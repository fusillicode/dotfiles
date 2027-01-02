use std::fs;
use std::process::Command;

use crate::support;
use crate::support::NIGHTLY;
use crate::support::REPO_RUSTFMT;
use crate::support::assert_complete;
use crate::support::fixture;
use crate::support::project;
use crate::support::run_item_qualification;

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rule_interactions_when_rewriting_resolved_imports_matches_fixed_source() {
    support::rewrite_compiler_fixture(
        "call-qualification,import-aliasing,item-qualification",
        "rule_interactions/resolved_imports",
    )
    .unwrap();
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_imports_have_other_users_or_shadowed_names_keeps_them() {
    let original = r"use std::path::PathBuf as Location;

pub mod child;

pub fn exists(path: Location) -> bool {
    std::fs::metadata(path).is_ok()
}

pub mod local {
    use std::fs::*;
    use std::time::Duration as Delay;

    pub fn only_use(path: &str, _: Delay) -> bool {
        metadata(path).is_ok()
    }

    pub fn other() {
        let _ = stringify!(Delay);
    }
}
";

    let temp = project(original).unwrap();
    let root = temp.path();

    fs::write(
        root.join("src/child.rs"),
        "use super::*;\npub fn check(_: Location) {}\n#[cfg(test)] pub fn test() { fs::do_work(); }\n",
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .args(["rsl", "--rules", "call-qualification,import-aliasing", "src/lib.rs"])
        .output()
        .unwrap();

    assert_complete(&output);
    assert_eq!(fs::read_to_string(root.join("src/lib.rs")).unwrap(), original);
}

#[rstest::rstest]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_all_rules_run_stabilizes_after_one_write(
    #[values("branches", "drop_order")] name: &str,
    #[values("edition = '2024'", REPO_RUSTFMT)] config: &str,
) {
    let source = fs::read_to_string(fixture(&format!("early_return/{name}")).join("input.rs.in")).unwrap();
    let temp = project(&source).unwrap();
    let root = temp.path();
    fs::write(root.join("rustfmt.toml"), config).unwrap();
    let path = root.join("src/lib.rs");
    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));

    command
        .current_dir(root)
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .args(["rsl", "src/lib.rs"]);

    let first = command.output().unwrap();
    let rewritten = fs::read_to_string(&path).unwrap();
    let second = command.output().unwrap();

    assert_complete(&first);
    assert_complete(&second);
    assert!(rewritten.contains("return Ok("), "{rewritten}");
    assert_eq!(fs::read_to_string(path).unwrap(), rewritten);
}

#[rstest::rstest]
#[case::active("", true)]
#[case::inactive("#[cfg(any())]", false)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_modules_share_a_file_requires_every_placement(#[case] attribute: &str, #[case] complete: bool) {
    let temp = project(&format!(
        r#"
        #[path = "shared.rs"] pub mod first;
        {attribute}
        #[path = "shared.rs"] pub mod second;
    "#
    ))
    .unwrap();

    let root = temp.path();
    let path = root.join("src/shared.rs");
    let input = fixture("rule_interactions/shared_imports").join("input.rs.in");
    fs::copy(&input, &path).unwrap();
    fs::write(root.join("rustfmt.toml"), "edition = '2024'\n").unwrap();

    let run = |mode: &str| {
        run_item_qualification(
            root,
            &[
                "--rules",
                "call-qualification,import-aliasing",
                "--mode",
                mode,
                "--verbose",
                "src/shared.rs",
            ],
        )
        .unwrap()
    };

    let preview = run("report");

    assert_eq!(fs::read(&path).unwrap(), fs::read(&input).unwrap());

    let write = run("write");

    if !complete {
        for output in [preview, write] {
            assert!(output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("incomplete"),
                "{output:?}"
            );
            assert!(output.stdout.is_empty(), "{output:?}");
        }

        assert_eq!(fs::read(&path).unwrap(), fs::read(&input).unwrap());

        return;
    }

    assert_complete(&preview);
    assert_complete(&write);

    let report = String::from_utf8(preview.stdout).unwrap();

    for rule in ["call-qualification", "import-aliasing", "item-qualification"] {
        assert_eq!(report.matches(&format!("available [{rule}]")).count(), 1, "{report}");
    }

    let rewritten = fs::read_to_string(&path).unwrap();

    assert_eq!(
        rewritten,
        fs::read_to_string(fixture("rule_interactions/shared_imports").join("expected.fixed")).unwrap()
    );

    assert_complete(&run("write"));
    assert_eq!(fs::read_to_string(path).unwrap(), rewritten);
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
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_rewrites_expose_earlier_rules_stabilizes_in_one_invocation(
    #[case] source: &str,
    #[case] expected: &str,
) {
    let directory = project(source).unwrap();
    fs::write(directory.path().join("rustfmt.toml"), "edition = '2024'\n").unwrap();
    let path = directory.path().join("src/lib.rs");

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.arg("rsl").arg(&path);

    for _ in 0..2 {
        let output = command.output().unwrap();

        assert_complete(&output);
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    }
}

#[rstest::rstest]
#[case::module_alias(
    "use std::fs as files;\nuse files::read;\nfn load(){let _=read(\"a\");}",
    "use std::fs;\nfn load() {\n    let _ = fs::read(\"a\");\n}\n"
)]
#[case::occupied_module_name(
    "use std::fs as files;\nuse files::read;\nfn load(){let _=read(\"a\");}\nmod fs {}",
    "use std::fs as files;\nfn load() {\n    let _ = files::read(\"a\");\n}\nmod fs {}\n"
)]
#[case::callback(
    "use std::fs::read_to_string as read_file;\nuse std::io::read_to_string;\nfn run(){let _=[\"a\"].map(read_file);let _=read_to_string(&b\"\"[..]);}",
    "use std::fs::read_to_string;\nuse std::io;\nfn run() {\n    let _ = [\"a\"].map(read_to_string);\n    let _ = io::read_to_string(&b\"\"[..]);\n}\n"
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
    "use std::sync as threads;\nuse threads::mpsc;\nfn load() {\n    let _ = mpsc::channel::<i32>();\n}\n"
)]
#[case::shadowed_call(
    "use std::fs as files;\nuse files::read;\nfn load(){struct files;let _=read(\"a\");}",
    "use files::read;\nuse std::fs as files;\nfn load() {\n    struct files;\n    let _ = read(\"a\");\n}\n"
)]
#[case::grouped_import(
    "use std::fs as files;\nuse files::{read, write};\nfn load(){let _=read(\"a\");let _=write(\"a\", \"b\");}",
    "use std::fs;\nfn load() {\n    let _ = fs::read(\"a\");\n    let _ = fs::write(\"a\", \"b\");\n}\n"
)]
#[case::module_and_function_share_name(
    "use crate::outer::task::task as Task;\nuse std::fs::read as Read;\nfn run(){Task();let _=Read(\"a\");}\nmod outer{pub mod task{pub fn task(){}}}",
    "use crate::outer::task;\nuse std::fs;\n\nfn run() {\n    task::task();\n    let _ = fs::read(\"a\");\n}\nmod outer {\n    pub mod task {\n        pub fn task() {}\n    }\n}\n"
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
    "pub use std::fs as files;\nfn load() {\n    let _ = files::read(\"a\");\n}\n"
)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_aliases_and_calls_interact_finishes_in_one_write(
    #[case] source: &str,
    #[case] expected: &str,
    #[values(&[] as &[&str], &["--rules", "import-aliasing,call-qualification"])] options: &[&str],
) {
    let directory = project("").unwrap();
    let path = directory.path().join("src/lib.rs");
    fs::write(&path, source).unwrap();
    fs::write(directory.path().join("rustfmt.toml"), "edition = '2024'\n").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.arg("rsl").args(options).arg(&path);

    for _ in 0..2 {
        let output = command.output().unwrap();

        assert_complete(&output);
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    }
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_reporting_multiple_rules_inspects_the_same_snapshot() {
    let directory = project("").unwrap();
    let path = directory.path().join("src/lib.rs");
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

    assert_complete(&output);
    assert_eq!(fs::read_to_string(&path).unwrap(), source);

    let reported = String::from_utf8(output.stdout).unwrap();

    assert!(reported.contains("available [import-aliasing]"), "{reported}");
    assert!(reported.contains("available [call-qualification]"), "{reported}");
}

#[rstest::rstest]
#[case::default(&[])]
#[case::selected(&["--rules", "log-message-case"])]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_rewriting_applies_edits_then_formats_and_spaces_once(#[case] options: &[&str]) {
    let directory = project("macro_rules! info { ($_:literal) => {}; }\nmod input;\n").unwrap();
    let path = directory.path().join("src/input.rs");

    fs::write(&path, "fn run()->bool{info!(\"ready\");let exists=true;exists}\n").unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));

    command
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .arg("rsl")
        .args(options)
        .arg(&path);

    let output = command.output().unwrap();

    assert_complete(&output);

    let expected = "fn run() -> bool {\n    info!(\"Ready\");\n    let exists = true;\n\n    exists\n}\n";

    assert_eq!(fs::read_to_string(&path).unwrap(), expected);

    let repeated = command.output().unwrap();

    assert_complete(&repeated);
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_using_default_rules_capitalizes_errors_and_logs() {
    let directory = project(
        "macro_rules! report { ($_:literal) => {}; }\nmacro_rules! warn { ($($tokens:tt)*) => {}; }\nmod input;\n",
    )
    .unwrap();

    let path = directory.path().join("src/input.rs");

    fs::write(
        &path,
        "fn run() { report!(\"bad input\"); warn!(id = %id, \"try again\"); }",
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .arg("rsl")
        .arg(&path)
        .output()
        .unwrap();

    assert_complete(&output);
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "fn run() {\n    report!(\"Bad input\");\n    warn!(id = %id, \"Try again\");\n}\n"
    );
}
