use std::fmt::Write;
use std::fs;
use std::iter;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Output;

const NIGHTLY: &str = "nightly-2026-12-26";
const INPUT: &str = "pub fn input(_: std::collections::VecDeque<String>) {}\n";

fn project(source: &str) -> std::io::Result<tempfile::TempDir> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir(root.join("src"))?;

    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = 'fixture'\nversion = '0.1.0'\nedition = '2024'\n[workspace]\n",
    )?;

    fs::write(root.join("src/lib.rs"), source)?;

    fs::write(
        root.join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
    )?;

    Ok(temp)
}

fn live(root: &Path, args: &[&str]) -> std::io::Result<Output> {
    if std::env::var_os("FRS_RSL_DYLINT_LIB").is_none() {
        return Err(std::io::Error::other("Set FRS_RSL_DYLINT_LIB before running this test"));
    }

    rsl(root).args(args).output()
}

fn rsl(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));

    command
        .current_dir(root)
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .args(["rsl", "--rules", "item-qualification"]);

    command
}

fn assert_complete(output: &Output) {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn prepare_ordering_snapshot(root: &Path) -> std::io::Result<()> {
    let manifest = root.join("Cargo.toml");
    let mut cargo = fs::read_to_string(&manifest)?;
    cargo.push_str("\n[features]\nfirst = []\n\n[dev-dependencies]\nrstest = '0.29.1'\n");
    fs::write(manifest, cargo)?;

    for path in [
        "exceptions/conditional_macro_imports/after",
        "exceptions/conditional_macro_imports/before",
        "exceptions/conditional_macro_imports/between",
        "exceptions/conditional_macro_imports/first",
        "exceptions/conditional_macro_imports/second",
        "exceptions/imported_macros/macros",
        "exceptions/imported_then_local_macro/macros",
        "inline_module_placement/external",
        "production/declarations/child",
        "production/declarations/tests",
        "production/private_external",
        "production/public_external",
        "test_module_placement/external_declarations/checks",
        "test_module_placement/external_declarations/test",
        "test_module_placement/external_declarations/tests",
    ] {
        let file = root.join("src").join(path).with_extension("rs");

        let directory = file
            .parent()
            .ok_or_else(|| std::io::Error::other("Missing fixture directory"))?;

        fs::create_dir_all(directory)?;

        let source = if path.ends_with("/macros") {
            "macro_rules! m { () => {} }"
        } else {
            ""
        };

        fs::write(file, source)?;
    }

    fixture_cargo(root, &["generate-lockfile", "--offline"])
}

#[rstest::rstest]
#[case::anchoring("path-anchoring", "path_anchoring")]
#[case::ordering("item-ordering", "item_ordering")]
#[case::returns("early-return", "early_return")]
#[case::trace("early-return", "early_return_trace")]
#[case::ordinary_calls("call-qualification", "call_qualification")]
#[case::ordinary_aliases("import-aliasing", "import_aliasing")]
#[case::calls("call-qualification", "resolved_imports__call_qualification")]
#[case::aliases("import-aliasing", "resolved_imports__import_aliasing")]
#[case::together(
    "call-qualification,import-aliasing,item-qualification",
    "resolved_imports__combined"
)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_using_compiler_rules_only_rewrites_selected_rules(#[case] rules: &str, #[case] snapshot: &str) {
    let name = snapshot.split("__").next().unwrap();
    let input = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/snapshots/{name}.rs.in"));
    let temp = project(&fs::read_to_string(&input).unwrap()).unwrap();
    let root = temp.path();
    let path = root.join("src/lib.rs");
    fs::write(root.join("rustfmt.toml"), include_str!("../../../.rustfmt.toml")).unwrap();
    fs::write(root.join("src/child.rs"), "pub fn unrelated() {}\n").unwrap();

    if name == "item_ordering" {
        prepare_ordering_snapshot(root).unwrap();
    }

    let run = |mode: &str| {
        Command::new(env!("CARGO_BIN_EXE_frs"))
            .current_dir(root)
            .env("RUSTUP_TOOLCHAIN", NIGHTLY)
            .args(["rsl", "--rules", rules, "--mode", mode, "--verbose", "src/lib.rs"])
            .output()
            .unwrap()
    };

    let preview = run("report");

    assert_complete(&preview);

    let report = String::from_utf8(preview.stdout).unwrap();

    for rule in rules.split(',') {
        assert!(report.contains(&format!("available [{rule}]")), "{report}");
    }

    assert_eq!(fs::read(&path).unwrap(), fs::read(&input).unwrap());
    assert_complete(&run("write"));

    let rewritten = fs::read_to_string(&path).unwrap();

    assert_complete(&run("write"));
    assert_eq!(fs::read_to_string(&path).unwrap(), rewritten);
    assert_eq!(
        fs::read_to_string(root.join("src/child.rs")).unwrap(),
        "pub fn unrelated() {}\n"
    );

    if name == "item_ordering" {
        fixture_cargo(root, &["check", "--locked", "--tests", "--features", "first"]).unwrap();
    }

    insta::with_settings!({ prepend_module_to_snapshot => false, input_file => input }, {
        insta::assert_snapshot!(snapshot, rewritten);
    });
}

fn fixture_cargo(root: &Path, args: &[&str]) -> std::io::Result<()> {
    let output = Command::new("cargo")
        .current_dir(root)
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .env("RUSTC_WRAPPER", "")
        .args(args)
        .output()?;

    if output.status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(String::from_utf8_lossy(&output.stderr)))
    }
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

    let package = live(&root.join("two/src"), &["--package", "one"]).unwrap();

    assert_complete(&package);
    assert_eq!(fs::read_to_string(root.join("one/src/child.rs")).unwrap(), rewritten);
    assert_eq!(fs::read_to_string(root.join("two/src/child.rs")).unwrap(), INPUT);
    assert_eq!(fs::read_to_string(root.join("two/src/loose.rs")).unwrap(), INPUT);

    let workspace = live(root, &["--workspace"]).unwrap();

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

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_one_binary_fails_still_checks_the_other_selected_binary() {
    let temp = project("").unwrap();
    let root = temp.path();
    fs::create_dir(root.join("src/bin")).unwrap();
    let good = root.join("src/bin/good.rs");
    let bad = root.join("src/bin/bad.rs");

    fs::write(
        &good,
        format!("{INPUT}fn main() {{ let _ = std::env::current_dir(); }}\n"),
    )
    .unwrap();

    let broken = "#[path = \"bad/child.rs\"]\nmod child;\nfn main() {\n    missing();\n}\n";
    fs::create_dir(root.join("src/bin/bad")).unwrap();
    fs::write(root.join("src/bin/bad/child.rs"), INPUT).unwrap();
    fs::write(&bad, broken).unwrap();

    let output = live(
        root,
        &[
            "--rules",
            "call-qualification",
            "src/bin/good.rs",
            "src/bin/bad.rs",
            "src/bin/bad/child.rs",
        ],
    )
    .unwrap();

    assert!(output.status.success(), "{output:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(stderr.matches("cannot find function").count(), 1, "{stderr}");
    assert!(stderr.contains("files=2, rules=2, checks=4"), "{stderr}");
    assert!(stderr.contains("src/bin/bad.rs"), "{stderr}");
    assert!(stderr.contains("src/bin/bad/child.rs"), "{stderr}");
    assert!(!stderr.contains("src/bin/good.rs"), "{stderr}");
    assert_eq!(fs::read_to_string(bad).unwrap(), broken);
    assert_eq!(
        fs::read_to_string(good).unwrap(),
        "use std::collections::VecDeque;\nuse std::env;\npub fn input(_: VecDeque<String>) {}\nfn main() {\n    let _ = env::current_dir();\n}\n"
    );
}

#[rstest::rstest]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_all_rules_run_stabilizes_after_one_write(
    #[values("early_return", "early_return_trace")] name: &str,
    #[values("edition = '2024'", include_str!("../../../.rustfmt.toml"))] config: &str,
) {
    let source =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/snapshots/{name}.rs.in")))
            .unwrap();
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

    let output = rsl(temp.path()).args(args).output().unwrap();

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(temp.path().join("src/lib.rs")).unwrap(), INPUT);
}

#[rstest::rstest]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_rewriting_the_documented_example_matches_the_explanation(
    #[values(
        "item-qualification",
        "call-qualification",
        "import-aliasing",
        "early-return",
        "item-ordering"
    )]
    rule: &str,
) {
    let temp = project("").unwrap();
    let root = temp.path();
    let path = root.join("src/lib.rs");

    let explanation = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .args(["rsl", "explain", rule])
        .output()
        .unwrap();

    assert_complete(&explanation);

    let docs = String::from_utf8(explanation.stdout).unwrap();

    let mut examples = docs
        .split("```rust\n")
        .skip(1)
        .map(|block| block.split_once("```").unwrap().0);

    let before = examples.next().unwrap();
    let after = examples.next().unwrap();
    fs::write(&path, before).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .args(["rsl", "--rules", rule, "src/lib.rs"])
        .output()
        .unwrap();

    assert_complete(&output);
    assert_eq!(fs::read_to_string(path).unwrap(), after);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_installed_in_a_custom_directory_finds_its_private_tools() {
    let temp = project(INPUT).unwrap();
    let root = temp.path();
    let bins = root.join("custom bin");
    let install = bins.join("frs-rsl");
    let library = PathBuf::from(std::env::var_os("FRS_RSL_DYLINT_LIB").unwrap());
    fs::create_dir_all(install.join("bin")).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_frs"), bins.join("frs")).unwrap();
    fs::copy(&library, install.join(library.file_name().unwrap())).unwrap();

    let tool = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("cargo-dylint"))
        .find(|path| path.is_file())
        .unwrap();

    fs::copy(tool, install.join("bin/cargo-dylint")).unwrap();
    // Fail if frs picks a different cargo-dylint from PATH.
    fs::copy("/usr/bin/false", bins.join("cargo-dylint")).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(iter::once(bins.clone()).chain(std::env::split_paths(&path))).unwrap();

    let output = Command::new(bins.join("frs"))
        .current_dir(root)
        .env_remove("FRS_RSL_DYLINT_LIB")
        .env("PATH", path)
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .args(["rsl", "--rules", "item-qualification", "src/lib.rs"])
        .output()
        .unwrap();

    assert_complete(&output);
    assert_eq!(
        fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        "use std::collections::VecDeque;\npub fn input(_: VecDeque<String>) {}\n"
    );
}

#[rstest::rstest]
#[case::items("item-qualification", INPUT)]
#[case::calls(
    "call-qualification",
    "pub fn load() {\n    let _ = std::env::var_os(\"HOME\");\n}\n"
)]
#[case::aliases("import-aliasing", "use std::path::PathBuf as Location;\npub fn f(_: Location) {}\n")]
fn test_rsl_when_the_lint_is_unconfigured_reports_incomplete_without_failing(#[case] rule: &str, #[case] source: &str) {
    let temp = project(source).unwrap();
    let root = temp.path();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .args(["rsl", "--rules", rule])
        .env_remove("FRS_RSL_DYLINT_LIB")
        .arg("src/lib.rs")
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stderr.contains(&format!("src/lib.rs: incomplete [{rule}]")), "{stderr}");
    assert!(stderr.contains("FRS_RSL_DYLINT_LIB"), "{stderr}");
    assert_eq!(fs::read_to_string(root.join("src/lib.rs")).unwrap(), source);
}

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

    let preview = live(root, &["--mode", "report", "--verbose", "src/lib.rs"]).unwrap();

    assert_complete(&preview);
    assert!(
        String::from_utf8_lossy(&preview.stdout).contains("available [item-qualification]"),
        "{preview:?}"
    );
    assert_eq!(fs::read_to_string(&source).unwrap(), original);

    assert_complete(&live(root, &["src/lib.rs"]).unwrap());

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

    assert_complete(&live(root, &["src/lib.rs"]).unwrap());
    assert_eq!(fs::read_to_string(source).unwrap(), rewritten);
    assert_eq!(fs::read(root.join("Cargo.toml")).unwrap(), manifest);
    assert_eq!(fs::read(root.join("Cargo.lock")).unwrap(), lock);
    assert!(!root.join("target").exists());
}

#[rstest::rstest]
#[case::single_rule(true, "edition = '2024'\n")]
#[case::all_rules(false, "edition = '2024'\n")]
#[case::repo_config(false, include_str!("../../../.rustfmt.toml"))]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_rewriting_item_qualification_preserves_snapshot_coverage(
    #[case] single_rule: bool,
    #[case] config: &str,
) {
    let temp = project(include_str!("snapshots/item_qualification_support.rs.in")).unwrap();
    let root = temp.path();
    let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/item_qualification.rs.in");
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
        insta::with_settings!({ prepend_module_to_snapshot => false, input_file => input }, {
            insta::assert_snapshot!("item_qualification", &rewritten);
        });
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

    let output = live(root, &["src/lib.rs"]).unwrap();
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
fn test_rsl_when_git_selects_an_active_module_preserves_other_sources_and_the_index() {
    let temp = project("pub mod active;\npub mod outside;\n#[cfg(any())]\npub mod inactive;\n").unwrap();
    let root = temp.path();
    let repo = git2::Repository::init(root).unwrap();
    let mut index = repo.index().unwrap();
    let outside = root.join("src/outside.rs");
    let active = root.join("src/active.rs");
    let inactive = root.join("src/inactive.rs");

    for path in [&active, &outside, &inactive] {
        fs::write(path, INPUT).unwrap();
        index.add_path(path.strip_prefix(root).unwrap()).unwrap();
    }

    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("RSL fixture", "rsl@example.invalid").unwrap();

    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
        .unwrap();

    let original_index = fs::read(repo.path().join("index")).unwrap();
    fs::write(&active, "pub fn input(_: std::path::PathBuf) {}\n").unwrap();
    fs::write(&inactive, "pub fn input(_: std::path::PathBuf) {}\n").unwrap();

    let ordinary = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .arg("rsl")
        .output()
        .unwrap();

    assert_complete(&ordinary);
    assert_eq!(
        fs::read_to_string(&active).unwrap(),
        "pub fn input(_: std::path::PathBuf) {}\n"
    );

    let output = live(root, &[]).unwrap();

    assert!(output.status.success(), "{output:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        stderr.contains("src/inactive.rs: incomplete [item-qualification]"),
        "{stderr}"
    );
    assert!(stderr.contains("did not visit"), "{stderr}");
    assert!(fs::read_to_string(active).unwrap().contains("use std::path::PathBuf;"));
    assert_eq!(
        fs::read_to_string(inactive).unwrap(),
        "pub fn input(_: std::path::PathBuf) {}\n"
    );
    assert_eq!(fs::read_to_string(outside).unwrap(), INPUT);
    assert_eq!(fs::read(repo.path().join("index")).unwrap(), original_index);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_a_comment_needs_manual_action_still_reports_incomplete_sources() {
    let original = "pub fn input(_: std /* preserve */ ::path::PathBuf) {}\n";
    let temp = project(original).unwrap();
    let loose = tempfile::tempdir().unwrap();
    let standalone = loose.path().join("loose.rs");
    fs::write(&standalone, INPUT).unwrap();

    let output = live(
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
fn test_rsl_when_cargo_fails_leaves_compiler_paths_as_written() {
    let original = format!("{INPUT}\npub fn broken() {{ missing(); }}\n");
    let temp = project(&original).unwrap();

    let output = live(temp.path(), &["src/lib.rs"]).unwrap();

    assert!(output.status.success(), "{output:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stderr.contains("incomplete [item-qualification]"), "{stderr}");
    assert!(stderr.contains("cannot find function"), "{stderr}");

    let source = fs::read_to_string(temp.path().join("src/lib.rs")).unwrap();

    assert!(source.contains(INPUT), "{source}");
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

    let output = live(temp.path(), &["src/lib.rs"]).unwrap();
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

    let output = live(temp.path(), &["src/lib.rs"]).unwrap();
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

    let output = live(root, &["src/lib.rs", "src/first.rs", "src/other.rs"]).unwrap();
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

    let output = live(root, &["src/shared.rs"]).unwrap();

    assert_complete(&output);
    assert_eq!(fs::read_to_string(shared).unwrap(), original);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_only_one_suggestion_agrees_applies_it_once() {
    let temp = project(
        r#"
        mod a {
            pub use std::path::PathBuf as First;
            #[path = "../shared.rs"] pub mod child;
        }
        mod b {
            pub use std::path::PathBuf as Second;
            #[path = "../shared.rs"] pub mod child;
        }
    "#,
    )
    .unwrap();

    let root = temp.path();

    for dir in ["src/a", "src/b"] {
        fs::create_dir(root.join(dir)).unwrap();
    }

    let path = root.join("src/shared.rs");
    let original = "use super::*;\nuse std::time::Duration as Delay;\n\npub fn f(_: std::path::PathBuf, _: Delay) {}\n";
    fs::write(&path, original).unwrap();

    let preview = live(
        root,
        &[
            "--rules",
            "import-aliasing",
            "--mode",
            "report",
            "--verbose",
            "src/shared.rs",
        ],
    )
    .unwrap();

    assert_complete(&preview);

    let report = String::from_utf8(preview.stdout).unwrap();

    assert_eq!(report.matches("available [import-aliasing]").count(), 1, "{report}");
    assert!(!report.contains("item-qualification"), "{report}");

    let output = live(root, &["--rules", "import-aliasing", "src/shared.rs"]).unwrap();

    assert_complete(&output);

    let rewritten = fs::read_to_string(path).unwrap();

    assert!(
        rewritten.contains("pub fn f(_: std::path::PathBuf, _: Duration)"),
        "{rewritten}"
    );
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
    let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/shared_imports.rs.in");
    fs::copy(&input, &path).unwrap();
    fs::write(root.join("rustfmt.toml"), "edition = '2024'\n").unwrap();

    let run = |mode: &str| {
        live(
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

    insta::with_settings!({ prepend_module_to_snapshot => false, input_file => input }, {
        insta::assert_snapshot!("shared_imports", rewritten);
    });

    assert_complete(&run("write"));
    assert_eq!(fs::read_to_string(path).unwrap(), rewritten);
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

    let output = live(root, &["src/lib.rs"]).unwrap();

    assert_complete(&output);
    assert_eq!(
        fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        "pub mod nested {\n    use std::collections::VecDeque;\n    pub fn take(_: VecDeque<String>) {}\n}\n"
    );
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

    let output = live(root, &["src/lib.rs"]).unwrap();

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

    let output = live(root, &["src/lib.rs"]).unwrap();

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

    let output = live(root, &["src/lib.rs"]).unwrap();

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

    let output = live(temp.path(), &["src/lib.rs"]).unwrap();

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

    let output = live(temp.path(), &["src/lib.rs"]).unwrap();

    assert_complete(&output);

    let source = fs::read_to_string(source).unwrap();

    assert!(source.contains("use std::io::Read as Input;"), "{source}");
    assert!(source.contains("fn process<T: Input>()"), "{source}");
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_cargo_metadata_fails_reports_incomplete() {
    let temp = project(INPUT).unwrap();
    fs::write(temp.path().join("Cargo.toml"), "invalid manifest").unwrap();

    let output = live(temp.path(), &["src/lib.rs"]).unwrap();

    assert!(output.status.success(), "{output:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stderr.contains("incomplete [item-qualification]"), "{stderr}");
    assert!(
        stderr.contains("Could not determine the owning Cargo target"),
        "{stderr}"
    );
    assert_eq!(fs::read_to_string(temp.path().join("src/lib.rs")).unwrap(), INPUT);
}

#[cfg(unix)]
#[test]
fn test_rsl_when_a_file_has_an_unselected_hard_link_leaves_both_paths_unchanged() {
    let temp = project(INPUT).unwrap();
    let source = temp.path().join("src/lib.rs");
    let alias = temp.path().join("unselected.rs");
    fs::hard_link(&source, &alias).unwrap();

    let output = rsl(temp.path()).arg("src/lib.rs").output().unwrap();

    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("multiple hard links"),
        "{output:?}"
    );

    for path in [source, alias] {
        assert_eq!(fs::read_to_string(path).unwrap(), INPUT);
    }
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

    let output = live(temp.path(), &["src/lib.rs"]).unwrap();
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

    let output = live(root, &["src/lib.rs"]).unwrap();

    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("multiple hard links"),
        "{output:?}"
    );

    for path in ["src/lib.rs", "backup.rs"] {
        assert_eq!(fs::read_to_string(root.join(path)).unwrap(), INPUT);
    }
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

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_rustfmt_expands_try_qualifies_the_exposed_call_in_one_run() {
    let directory = project("").unwrap();
    let path = directory.path().join("src/lib.rs");

    fs::write(
        directory.path().join("rustfmt.toml"),
        "edition = '2024'\nuse_try_shorthand = true\n",
    )
    .unwrap();

    fs::write(
        &path,
        r#"fn load() -> std::io::Result<()> { let _ = r#try!(std::fs::read("a")); Ok(()) }"#,
    )
    .unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.args(["rsl", "--rules", "call-qualification"]).arg(&path);

    let first = command.output().unwrap();
    let rewritten = fs::read_to_string(&path).unwrap();
    let second = command.output().unwrap();

    assert_complete(&first);
    assert_complete(&second);
    assert_eq!(
        rewritten,
        "use std::fs;\nfn load() -> std::io::Result<()> {\n    let _ = fs::read(\"a\")?;\n\n    Ok(())\n}\n"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), rewritten);
}

#[rstest::rstest]
#[case::multiple_occurrences(
    r#"
        #[path = "shared.rs"]
        mod first;
        #[path = "shared.rs"]
        mod second;
    "#,
    "crate::first::helper"
)]
#[case::opaque_module_macro(
    r#"
        macro_rules! make_modules {
            () => {};
        }
        make_modules!();
        #[path = "shared.rs"]
        mod first;
    "#,
    "helper"
)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_macros_or_shared_files_are_present_uses_visible_module_identity(
    #[case] root_source: &str,
    #[case] expected_call: &str,
) {
    let directory = project(root_source).unwrap();
    fs::write(directory.path().join("src/child.rs"), "").unwrap();
    let path = directory.path().join("src/shared.rs");

    let original = r"
            mod child;

            pub(crate) fn helper() {}

            fn run() {
                crate::first::helper();
            }
        ";

    fs::write(&path, original).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "call-qualification"])
        .arg(&path)
        .output()
        .unwrap();

    assert_complete(&output);

    let expected = format!("mod child;\n\npub(crate) fn helper() {{}}\n\nfn run() {{\n    {expected_call}();\n}}\n");

    assert_eq!(fs::read_to_string(path).unwrap().trim_start(), expected);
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

#[rstest::rstest]
#[case::independent(
    "use std::fs::read;",
    "use std::fs;\n\nfn load() {\n    let _ = fs::read(\"a\");\n}\n",
    "    use std::fs;\n\n    fn load() {\n        let _ = fs::read(\"b\");\n    }\n"
)]
#[case::parent_import(
    "use super::read;",
    "use std::fs::read;\nfn load() {\n    let _ = read(\"a\");\n}\n",
    "\n    fn load() {\n        let _ = super::read(\"b\");\n    }\n"
)]
#[case::parent_glob(
    "use super::*;",
    "use std::fs::read;\nfn load() {\n    let _ = read(\"a\");\n}\n",
    "    use super::*;\n    fn load() {\n        let _ = read(\"b\");\n    }\n"
)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_parent_and_child_call_the_same_name_preserves_only_needed_imports(
    #[case] child_import: &str,
    #[case] parent: &str,
    #[case] child: &str,
    #[values(&[] as &[&str], &["--rules", "call-qualification"])] options: &[&str],
) {
    let directory = project("").unwrap();
    let path = directory.path().join("src/lib.rs");

    let source = format!(
        "use std::fs::read;\nfn load(){{let _=read(\"a\");}}\nmod child {{\n    {child_import}\n    fn load(){{let _=read(\"b\");}}\n}}"
    );

    fs::write(&path, source).unwrap();

    let child = if options.is_empty() {
        child.replace("super::", "crate::")
    } else {
        child.to_owned()
    };

    let expected = format!("{parent}mod child {{\n{child}}}\n");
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
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_one_example_requires_features_keeps_other_examples_unaffected(
    #[values("path-anchoring", "item-ordering")] rule: &str,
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
    fs::write(&gated, format!("{INPUT}{relative}fn main() {{}}\n{guard}")).unwrap();
    fs::write(&ordinary, format!("{INPUT}{relative}fn main() {{}}\n{isolated}")).unwrap();

    let first = live(root, &["--workspace", "--rules", rule]).unwrap();
    let sources = [&gated, &ordinary].map(|path| fs::read_to_string(path).unwrap());
    let second = live(root, &["--workspace", "--rules", rule]).unwrap();

    assert_complete(&first);
    assert_complete(&second);

    for source in &sources {
        assert!(source.contains("pub fn input(_: VecDeque<String>)"), "{source}");

        if rule == "path-anchoring" {
            assert!(source.contains("pub fn relative(_: crate::Marker)"), "{source}");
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
    #[values("path-anchoring", "item-ordering")] rule: &str,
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

    let (original, expected) = if rule == "path-anchoring" {
        (
            "pub struct Child;\npub fn run(_: super::Root, _: self::Child) {}\n",
            "pub struct Child;\npub fn run(_: crate::Root, _: self::Child) {}\n",
        )
    } else {
        (
            "fn helper() {}\npub fn run() {\n    helper();\n}\n",
            "pub fn run() {\n    helper();\n}\nfn helper() {}\n",
        )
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
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_target_cannot_compile_leaves_source_as_written(
    #[values("path-anchoring", "item-ordering")] rule: &str,
) {
    let original = "fn helper() {}\npub struct Item;\npub fn run(_: self::Item) {\n    helper();\n    missing();\n}\n";
    let temp = project(original).unwrap();
    let root = temp.path();
    let loose = tempfile::tempdir().unwrap();
    let standalone = loose.path().join("loose.rs");
    let valid_source = "fn helper() {}\npub struct Item;\npub fn run(_: self::Item) {}\n";
    fs::write(&standalone, valid_source).unwrap();

    let output = compiler_rule(root, rule, &["src/lib.rs", standalone.to_str().unwrap()]).unwrap();

    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stderr.contains("cannot find function"), "{stderr}");
    assert!(stderr.contains("No owning Cargo target"), "{stderr}");
    assert_eq!(fs::read_to_string(root.join("src/lib.rs")).unwrap(), original);
    assert_eq!(fs::read_to_string(standalone).unwrap(), valid_source);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_item_ordering_when_macro_scope_depends_on_a_feature_preserves_the_inactive_binding() {
    let source = r#"mod clean {
    fn helper() {}

    pub fn run() {
        helper();
    }
}

#[cfg_attr(feature = "alternate", cfg_attr(all(), macro_use))]
mod zebra {
    macro_rules! value {
        () => {
            1
        };
    }
}

#[cfg(feature = "alternate")]
mod alpha {
    const _: () = assert!(value!() == 1);
}
"#;

    let temp = project(source).unwrap();
    let root = temp.path();
    let manifest = root.join("Cargo.toml");
    let mut cargo = fs::read_to_string(&manifest).unwrap();
    cargo.push_str("\n[features]\nalternate = []\n");
    fs::write(manifest, cargo).unwrap();

    let first = compiler_rule(root, "item-ordering", &["--verbose", "src/lib.rs"]).unwrap();
    let path = root.join("src/lib.rs");
    let rewritten = fs::read_to_string(&path).unwrap();
    let second = compiler_rule(root, "item-ordering", &["src/lib.rs"]).unwrap();

    assert_complete(&first);
    assert_complete(&second);
    assert!(rewritten.starts_with("mod clean {\n    pub fn run()"), "{rewritten}");
    assert!(rewritten.find("mod zebra").unwrap() < rewritten.find("mod alpha").unwrap());
    assert_eq!(fs::read_to_string(path).unwrap(), rewritten);

    fixture_cargo(root, &["check", "--locked", "--features", "alternate"]).unwrap();
}

#[rstest::rstest]
#[case::lf("\n")]
#[case::crlf("\r\n")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_item_ordering_when_moving_items_preserves_scope_comments_and_line_endings(#[case] newline: &str) {
    let header = "#![allow(dead_code)] // scope comment\n";
    let helper = "// helper comment\nfn helper() {} // trailing comment\n";
    let run = "/// Run documentation.\npub fn run() {\n    helper();\n}\n";
    let source = format!("{header}{helper}\n{run}").replace('\n', newline);
    let expected = format!("{header}{run}\n{helper}").replace('\n', newline);
    let temp = project(&source).unwrap();
    let root = temp.path();
    let path = root.join("src/lib.rs");

    let first = compiler_rule(root, "item-ordering", &["src/lib.rs"]).unwrap();
    let rewritten = fs::read_to_string(&path).unwrap();
    let second = compiler_rule(root, "item-ordering", &["src/lib.rs"]).unwrap();

    assert_complete(&first);
    assert_complete(&second);
    assert_eq!(rewritten, expected);
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}

#[rstest::rstest]
#[case::interleaved(
    "#[cfg(test)]\nmod zebra;\nmod production;\n#[cfg(test)]\nmod tests;\n",
    "mod production;\n\n#[cfg(test)]\nmod tests;\n#[cfg(test)]\nmod zebra;\n",
    false
)]
#[case::inherited_separator(
    "#[cfg(test)]\nmod zebra;\nmod zz_production;\n\n#[cfg(test)]\nmod tests;\n",
    "mod zz_production;\n\n#[cfg(test)]\nmod tests;\n#[cfg(test)]\nmod zebra;\n",
    false
)]
#[case::deliberate_test_separator(
    "#[cfg(test)]\nmod zebra;\n\n#[cfg(test)]\nmod tests;\n\nmod production;\n",
    "mod production;\n\n#[cfg(test)]\nmod zebra;\n\n#[cfg(test)]\nmod tests;\n",
    false
)]
#[case::missing_separator(
    "mod production;\n#[cfg(test)]\nmod tests;\n#[cfg(test)]\nmod zebra;\n",
    "mod production;\n\n#[cfg(test)]\nmod tests;\n#[cfg(test)]\nmod zebra;\n",
    false
)]
#[case::inline(
    "#[cfg(test)]\nmod checks {}\nmod production {}\nmod tests {}\n",
    "mod production {}\nmod tests {}\n\n#[cfg(test)]\nmod checks {}\n",
    true
)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_item_ordering_when_modules_are_test_only_groups_them_after_other_modules(
    #[case] source: &str,
    #[case] expected: &str,
    #[case] inline: bool,
) {
    let temp = project(source).unwrap();
    let root = temp.path();
    let path = root.join("src/lib.rs");
    fs::write(root.join("rustfmt.toml"), include_str!("../../../.rustfmt.toml")).unwrap();

    if !inline {
        for module in ["production", "tests", "zebra", "zz_production"] {
            fs::write(root.join(format!("src/{module}.rs")), "").unwrap();
        }
    }

    let first = compiler_rule(root, "item-ordering", &["src/lib.rs"]).unwrap();
    let rewritten = fs::read_to_string(&path).unwrap();
    let second = compiler_rule(root, "item-ordering", &["src/lib.rs"]).unwrap();

    assert_complete(&first);
    assert_complete(&second);
    assert_eq!(rewritten, expected);
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}

#[rstest::rstest]
#[case::inherited_separator("mod zz_production;\n\n", "mod zz_production;\n\n")]
#[case::shifted_separator("\nmod aaa;\nmod aab;\n", "mod aaa;\n\nmod aab;\n\n")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_item_ordering_when_grouping_test_modules_preserves_conditional_macro_scope(
    #[case] production_between_tests: &str,
    #[case] production_before_tests: &str,
) {
    let root_macro = "macro_rules! value {\n    () => {\n        1\n    };\n}\n\n";
    let consumer = "#[cfg(test)]\nmod zebra;\n";
    let importer = "#[cfg(test)]\n#[cfg_attr(test, macro_use)]\nmod apple;\n";
    let source = format!("{root_macro}{consumer}{production_between_tests}{importer}");
    let expected = format!("{root_macro}{production_before_tests}{consumer}\n{importer}");
    let temp = project(&source).unwrap();
    let root = temp.path();
    let path = root.join("src/lib.rs");
    fs::write(root.join("rustfmt.toml"), include_str!("../../../.rustfmt.toml")).unwrap();
    fs::write(root.join("src/apple.rs"), "macro_rules! value { () => { 2 }; }\n").unwrap();
    fs::write(
        root.join("src/zebra.rs"),
        "#[test]\nfn sees_root_binding() { assert_eq!(value!(), 1); }\n",
    )
    .unwrap();

    for module in ["aaa", "aab", "zz_production"] {
        fs::write(root.join(format!("src/{module}.rs")), "").unwrap();
    }

    fixture_cargo(root, &["test", "--locked", "--lib"]).unwrap();
    let first = compiler_rule(root, "item-ordering", &["src/lib.rs"]).unwrap();
    assert_complete(&first);
    fixture_cargo(root, &["test", "--locked", "--lib"]).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), expected);

    let second = compiler_rule(root, "item-ordering", &["src/lib.rs"]).unwrap();
    assert_complete(&second);
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_item_ordering_when_a_case_calls_a_method_only_moves_the_free_function_argument() {
    let declarations = "use case_attr::case;

struct Service;

impl Service {
    fn helper(self, value: u8) -> u8 {
        value
    }
}

fn helper() {}

";

    let caller = "#[case(Service.helper(argument()))]\nfn caller() {}\n";
    let argument = "fn argument() -> u8 {\n    1\n}\n";
    let temp = project(&format!("{declarations}{argument}\n{caller}")).unwrap();
    let root = temp.path();
    let manifest = root.join("Cargo.toml");
    let mut cargo = fs::read_to_string(&manifest).unwrap();
    cargo.push_str("\n[dependencies]\ncase_attr = { path = 'case_attr' }\n");
    fs::write(manifest, cargo).unwrap();
    fs::create_dir_all(root.join("case_attr/src")).unwrap();

    fs::write(
        root.join("case_attr/Cargo.toml"),
        "[package]\nname = 'case_attr'\nversion = '0.1.0'\nedition = '2024'\n[lib]\nproc-macro = true\n",
    )
    .unwrap();

    fs::write(
        root.join("case_attr/src/lib.rs"),
        "extern crate proc_macro;\nuse proc_macro::TokenStream;\n\n\
         #[proc_macro_attribute]\npub fn case(_: TokenStream, input: TokenStream) -> TokenStream { input }\n",
    )
    .unwrap();

    fixture_cargo(root, &["generate-lockfile", "--offline"]).unwrap();

    let output = compiler_rule(root, "item-ordering", &["src/lib.rs"]).unwrap();

    assert_complete(&output);
    assert_eq!(
        fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        format!("{declarations}{caller}\n{argument}")
    );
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
    #[values("path-anchoring", "item-ordering")] rule: &str,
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

    let original =
        "fn helper() {}\npub struct Item;\npub fn get() -> self::Item {\n    helper();\n\n    self::Item\n}\n";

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

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_path_anchoring_when_tests_are_active_preserves_private_parent_globs() {
    let temp = project("").unwrap();
    let root = temp.path();
    fs::create_dir(root.join("tests")).unwrap();
    let path = root.join("tests/globs.rs");

    fs::write(
        &path,
        r"
pub struct Root;
#[cfg(test)]
mod tests {
    use super::*;
    mod nested {
        use super::*;
        fn run(_: super::Root) {}
    }
}
",
    )
    .unwrap();

    let output = compiler_rule(root, "path-anchoring", &["tests/globs.rs"]).unwrap();

    assert_complete(&output);
    insta::assert_snapshot!(fs::read_to_string(path).unwrap(), @r"
    pub struct Root;
    #[cfg(test)]
    mod tests {
        use super::*;

        mod nested {
            use super::*;
            fn run(_: crate::tests::Root) {}
        }
    }
    ");
}

fn compiler_rule(root: &Path, rule: &str, args: &[&str]) -> std::io::Result<Output> {
    if std::env::var_os("FRS_RSL_DYLINT_LIB").is_none() {
        return Err(std::io::Error::other("Set FRS_RSL_DYLINT_LIB before running this test"));
    }

    Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .args(["rsl", "--rules", rule])
        .args(args)
        .output()
}
