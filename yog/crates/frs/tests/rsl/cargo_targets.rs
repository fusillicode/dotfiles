use std::fmt::Write;
use std::fs;
use std::process::Command;

use crate::support::assert_complete;
use crate::support::compiler_rule;
use crate::support::item_qualification_command;
use crate::support::project;
use crate::support::run_item_qualification;

const INPUT: &str = "pub fn input(_: std::collections::VecDeque<String>) {}\n";

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_selecting_cargo_members_limits_writes_to_their_modules() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = ['one', 'two']\nresolver = '3'\n",
    )
    .unwrap();

    let mut lock = String::from("version = 4\n");

    for member in ["one", "two"] {
        let dir = root.join(member);
        fs::create_dir_all(dir.join("src")).unwrap();

        fs::write(
            dir.join("Cargo.toml"),
            format!("[package]\nname = '{member}'\nversion = '0.1.0'\nedition = '2024'\n"),
        )
        .unwrap();

        fs::write(dir.join("src/lib.rs"), "pub mod child;\n").unwrap();
        fs::write(dir.join("src/child.rs"), INPUT).unwrap();
        fs::write(dir.join("src/loose.rs"), INPUT).unwrap();
        writeln!(lock, "\n[[package]]\nname = '{member}'\nversion = '0.1.0'").unwrap();
    }

    fs::write(root.join("Cargo.lock"), lock).unwrap();

    fs::write(
        root.join("one/src/lib.rs"),
        "pub mod child;\n#[path = \"../../two/src/loose.rs\"]\npub mod borrowed;\n",
    )
    .unwrap();

    let rewritten = "use std::collections::VecDeque;\npub fn input(_: VecDeque<String>) {}\n";

    let package = run_item_qualification(&root.join("two/src"), &["--package", "one"]).unwrap();

    assert_complete(&package);
    assert_eq!(fs::read_to_string(root.join("one/src/child.rs")).unwrap(), rewritten);
    assert_eq!(fs::read_to_string(root.join("two/src/child.rs")).unwrap(), INPUT);
    assert_eq!(fs::read_to_string(root.join("two/src/loose.rs")).unwrap(), INPUT);

    let workspace = run_item_qualification(root, &["--workspace"]).unwrap();

    assert_complete(&workspace);

    for member in ["one", "two"] {
        assert_eq!(
            fs::read_to_string(root.join(member).join("src/child.rs")).unwrap(),
            rewritten
        );
        assert_eq!(
            fs::read_to_string(root.join(member).join("src/loose.rs")).unwrap(),
            INPUT
        );
    }
}

#[rstest::rstest]
#[case::workspace(&["--workspace"])]
#[case::package(&["--package", "fixture"])]
fn test_rsl_when_a_selected_target_root_is_invalid_reports_the_parse_error(#[case] args: &[&str]) {
    let original = "pub fn broken( {}\n";
    let temp = project(original).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(temp.path())
        .args(["rsl", "--rules", "visibility"])
        .args(args)
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success(), "{output:?}");
    assert!(stderr.contains("Could not parse Rust source"), "{stderr}");
    assert!(stderr.contains("src/lib.rs"), "{stderr}");
    assert_eq!(fs::read_to_string(temp.path().join("src/lib.rs")).unwrap(), original);
}

#[rstest::rstest]
#[case::package_with_paths(&["--package", "fixture", "src/lib.rs"])]
#[case::workspace_with_paths(&["--workspace", "--", "src/lib.rs"])]
#[case::workspace_and_package(&["--workspace", "--package", "fixture"])]
#[case::workspace_and_git(&["--workspace", "--new"])]
#[case::unknown_package(&["--package", "missing"])]
fn test_rsl_when_cargo_selection_is_invalid_rejects_it_before_writing(#[case] args: &[&str]) {
    let temp = project(INPUT).unwrap();

    let output = item_qualification_command(temp.path()).args(args).output().unwrap();

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(temp.path().join("src/lib.rs")).unwrap(), INPUT);
}

#[rstest::rstest]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_one_example_requires_features_keeps_other_examples_unaffected(
    #[values("path-anchoring", "item-ordering", "error-message-case", "log-message-case")] rule: &str,
) {
    let temp = project("").unwrap();
    let root = temp.path();
    let manifest = root.join("Cargo.toml");
    let mut cargo = fs::read_to_string(&manifest).unwrap();

    cargo.push_str(
        r"
[features]
default = ['base']
base = []
extra = []
unused = []

[[example]]
name = 'gated'
required-features = ['extra']
",
    );

    fs::write(manifest, cargo).unwrap();
    fs::create_dir(root.join("examples")).unwrap();
    let gated = root.join("examples/gated.rs");
    let ordinary = root.join("examples/ordinary.rs");
    let guard = "const _: () = assert!(cfg!(feature = \"base\") && !cfg!(feature = \"unused\"));\n";
    let isolated = "const _: () = assert!(!cfg!(feature = \"extra\"));\n";
    let relative = "pub struct Marker;\npub fn relative(_: self::Marker) {}\n";

    let main = match rule {
        "error-message-case" => "macro_rules! bail { ($_:literal) => {}; }\nfn main() { bail!(\"ready\"); }\n",
        "log-message-case" => "macro_rules! info { ($_:literal) => {}; }\nfn main() { info!(\"ready\"); }\n",
        _ => "fn main() {}\n",
    };

    fs::write(&gated, format!("{INPUT}{relative}{main}{guard}")).unwrap();
    fs::write(&ordinary, format!("{INPUT}{relative}{main}{isolated}")).unwrap();

    let first = run_item_qualification(root, &["--workspace", "--rules", rule]).unwrap();
    let sources = [&gated, &ordinary].map(|path| fs::read_to_string(path).unwrap());
    let second = run_item_qualification(root, &["--workspace", "--rules", rule]).unwrap();

    assert_complete(&first);
    assert_complete(&second);

    for source in &sources {
        assert!(source.contains("pub fn input(_: VecDeque<String>)"), "{source}");

        if rule == "path-anchoring" {
            assert!(source.contains("pub fn relative(_: crate::Marker)"), "{source}");
        } else if matches!(rule, "error-message-case" | "log-message-case") {
            assert!(source.contains("\"Ready\""), "{source}");
        } else {
            assert!(
                source.starts_with("use std::collections::VecDeque;\nconst _: ()"),
                "{source}"
            );
            assert!(source.contains("pub fn relative(_: self::Marker)"), "{source}");
        }
    }

    assert_eq!(
        [&gated, &ordinary].map(|path| fs::read_to_string(path).unwrap()),
        sources
    );
}

#[rstest::rstest]
#[case::same_target("", "")]
#[case::two_targets("fn main() {}\n", "")]
#[case::inactive_placement("", "#[cfg(any())]\n")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_source_is_shared_applies_only_agreed_suggestions(
    #[case] other_target: &str,
    #[case] second_cfg: &str,
    #[values("path-anchoring", "item-ordering", "error-message-case", "log-message-case")] rule: &str,
) {
    let second = format!("{second_cfg}#[path = \"shared.rs\"] mod second;\n");
    let mut first = String::from("pub struct Root;\n#[path = \"shared.rs\"] mod first;\n");

    if other_target.is_empty() {
        first.push_str(&second);
    }

    let temp = project(&first).unwrap();
    let root = temp.path();

    if !other_target.is_empty() {
        fs::write(
            root.join("src/main.rs"),
            format!("{other_target}pub struct Root;\n{second}"),
        )
        .unwrap();
    }

    let shared = root.join("src/shared.rs");

    let (original, expected) = match rule {
        "path-anchoring" => (
            "pub struct Child;\npub fn run(_: super::Root, _: self::Child) {}\n",
            "pub struct Child;\npub fn run(_: crate::Root, _: self::Child) {}\n",
        ),
        "error-message-case" => (
            "macro_rules! bail {\n    ($_:literal) => {};\n}\npub fn run() {\n    bail!(\"ready\");\n}\n",
            "macro_rules! bail {\n    ($_:literal) => {};\n}\npub fn run() {\n    bail!(\"Ready\");\n}\n",
        ),
        "log-message-case" => (
            "macro_rules! info {\n    ($_:literal) => {};\n}\npub fn run() {\n    info!(\"ready\");\n}\n",
            "macro_rules! info {\n    ($_:literal) => {};\n}\npub fn run() {\n    info!(\"Ready\");\n}\n",
        ),
        _ => (
            "fn helper() {}\npub fn run() {\n    helper();\n}\n",
            "pub fn run() {\n    helper();\n}\nfn helper() {}\n",
        ),
    };

    fs::write(&shared, original).unwrap();

    let preview = compiler_rule(root, rule, &["--mode", "report", "--verbose", "src/shared.rs"]).unwrap();
    let after_preview = fs::read_to_string(&shared).unwrap();
    let write = compiler_rule(root, rule, &["src/shared.rs"]).unwrap();

    assert_eq!(after_preview, original);
    assert_eq!(fs::read_to_string(root.join("src/lib.rs")).unwrap(), first);

    if second_cfg.is_empty() {
        assert_complete(&preview);
        assert_complete(&write);
        assert_eq!(
            String::from_utf8_lossy(&preview.stdout)
                .matches(&format!("available [{rule}]"))
                .count(),
            1
        );
        assert_eq!(fs::read_to_string(shared).unwrap(), expected);
    } else {
        for output in [preview, write] {
            assert!(output.status.success(), "{output:?}");
            assert!(output.stdout.is_empty(), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stderr).contains("did not confirm every module placement"));
        }

        assert_eq!(fs::read_to_string(shared).unwrap(), original);
    }
}

#[rstest::rstest]
#[case::external_module(r#"#[path = "shared.rs"] pub mod second;"#, "declare_second!();")]
#[case::nested_external_module(
    r#"pub mod nested { #[path = "../shared.rs"] pub mod second; }"#,
    "declare_second!();"
)]
#[case::inline_include(r#"pub mod second { include!("shared.rs"); }"#, "declare_second!();")]
#[case::local_include(r#"include!("shared.rs");"#, "pub fn check() { mod second { declare_second!(); } }")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_a_macro_loads_a_shared_file_preserves_its_source(
    #[case] expansion: &str,
    #[case] invocation: &str,
    #[values("path-anchoring", "item-ordering", "log-message-case")] rule: &str,
) {
    let temp = project(&format!(
        r#"
#[path = "shared.rs"]
pub mod first;

macro_rules! declare_second {{
    () => {{ {expansion} }};
}}

{invocation}
"#
    ))
    .unwrap();

    let root = temp.path();
    fs::create_dir(root.join("src/nested")).unwrap();
    let path = root.join("src/shared.rs");

    let original = if rule == "log-message-case" {
        "macro_rules! info {\n    ($_:literal) => {};\n}\npub fn run() {\n    info!(\"ready\");\n}\n"
    } else {
        "fn helper() {}\npub struct Item;\npub fn get() -> self::Item {\n    helper();\n\n    self::Item\n}\n"
    };

    fs::write(&path, original).unwrap();

    let preview = compiler_rule(root, rule, &["--mode", "report", "--verbose", "src/shared.rs"]).unwrap();
    let write = compiler_rule(root, rule, &["src/shared.rs"]).unwrap();

    assert_eq!(fs::read_to_string(path).unwrap(), original);

    for output in [preview, write] {
        assert!(output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");

        let stderr = String::from_utf8_lossy(&output.stderr);

        assert!(stderr.contains("did not confirm every module placement"), "{stderr}");
    }
}
