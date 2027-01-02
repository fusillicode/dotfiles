use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;
use std::process::Output;

use crate::support::NIGHTLY;
use crate::support::assert_complete;
use crate::support::project;

fn rsl(root: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .arg("rsl")
        .args(args)
        .output()
}

#[test]
fn test_rsl_when_outside_git_explains_every_listed_rule() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let source = root.join("lib.rs");

    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = 'example'\nversion = '0.1.0'\nedition = '2024'\n[lib]\npath = 'lib.rs'\n[workspace]\n",
    )
    .unwrap();

    let list = rsl(root, &["list"]).unwrap();
    let listing = String::from_utf8(list.stdout).unwrap();

    assert!(list.status.success(), "{:?}", list.stderr);
    assert_ne!(listing, "");

    for line in listing.lines() {
        let (id, summary) = line.split_once(' ').unwrap();

        let explanation = rsl(root, &["explain", id]).unwrap();
        let docs = String::from_utf8(explanation.stdout).unwrap();

        assert!(explanation.status.success(), "{id}: {:?}", explanation.stderr);
        assert_eq!(docs.lines().next(), Some(summary.trim()), "{id}");

        let mut examples = docs
            .split("```rust\n")
            .skip(1)
            .map(|block| block.split_once("```").unwrap().0);

        let before = examples.next().unwrap();
        let after = examples.next().unwrap();

        assert_ne!(before, after, "{id}");

        // The compiler-backed rewrite example runs with the other Dylint CLI fixtures.
        if matches!(
            id,
            "item-qualification"
                | "call-qualification"
                | "import-aliasing"
                | "early-return"
                | "path-anchoring"
                | "item-ordering"
                | "error-message-case"
                | "log-message-case"
        ) {
            continue;
        }

        fs::write(&source, before).unwrap();

        let output = rsl(root, &["--rules", id, "--", "lib.rs"]).unwrap();

        assert!(output.status.success(), "{id}: {output:?}");
        assert_eq!(fs::read_to_string(&source).unwrap(), after, "{id}");
    }
}

#[rstest::rstest]
#[case::unknown_rule(&["explain", "unknown"], "Unknown rsl rule")]
#[case::missing_rule(&["explain"], "frs rsl explain ID")]
#[case::extra_rule(&["explain", "blank-lines", "extra"], "frs rsl explain ID")]
#[case::extra_argument(&["list", "extra"], "frs rsl list")]
fn test_rsl_when_documentation_arguments_are_invalid_reports_error(#[case] args: &[&str], #[case] message: &str) {
    let directory = tempfile::tempdir().unwrap();

    let output = rsl(directory.path(), args).unwrap();

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains(message), "{output:?}");
    assert_eq!(output.stdout, b"");
}

#[rstest::rstest]
#[case::list("list")]
#[case::explain("explain")]
fn test_rsl_when_command_follows_separator_treats_it_as_a_path(#[case] name: &str) {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join(name);
    fs::write(&source, "fn  run(){}\n").unwrap();

    let output = rsl(directory.path(), &["--", name]).unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(source).unwrap(), "fn run() {}\n");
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
