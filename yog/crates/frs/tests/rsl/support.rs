use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Output;

use git2::Repository;
use git2::Signature;
use tempfile::TempDir;

pub const NIGHTLY: &str = "nightly-2026-12-26";

pub const REPO_RUSTFMT: &str = include_str!("../../../../.rustfmt.toml");

pub fn empty_project() -> std::io::Result<TempDir> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir(root.join("src"))?;

    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = 'fixture'\nversion = '0.1.0'\nedition = '2024'\n[workspace]\n",
    )?;

    fs::write(
        root.join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
    )?;

    Ok(temp)
}

pub fn assert_complete(output: &Output) {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
}

pub fn compiler_rule(root: &Path, rule: &str, args: &[&str]) -> std::io::Result<Output> {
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

pub fn project(source: &str) -> std::io::Result<TempDir> {
    let temp = empty_project()?;
    fs::write(temp.path().join("src/lib.rs"), source)?;

    Ok(temp)
}

pub fn run_item_qualification(root: &Path, args: &[&str]) -> std::io::Result<Output> {
    if std::env::var_os("FRS_RSL_DYLINT_LIB").is_none() {
        return Err(std::io::Error::other("Set FRS_RSL_DYLINT_LIB before running this test"));
    }

    item_qualification_command(root).args(args).output()
}

pub fn item_qualification_command(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));

    command
        .current_dir(root)
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .args(["rsl", "--rules", "item-qualification"]);

    command
}

pub fn repository_with_files(root: &Path, files: &[(&str, &str)]) -> rootcause::Result<Repository> {
    let repository = Repository::init(root)?;
    let mut index = repository.index()?;

    for (path, contents) in files {
        fs::write(root.join(path), contents)?;
        index.add_path(Path::new(path))?;
    }

    index.write()?;
    let tree_id = index.write_tree()?;
    let signature = Signature::now("RSL fixture", "rsl@example.invalid")?;

    {
        let tree = repository.find_tree(tree_id)?;
        repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])?;
    }

    Ok(repository)
}

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/rsl/fixtures")
        .join(name)
}

#[derive(Clone, Copy, Debug)]
pub enum Pipeline {
    SingleRule,
    AllRules,
    AllRulesWithRepoConfig,
}

pub fn rewrite_source_fixture(rule: &str, name: &str, pipeline: Pipeline) -> rootcause::Result<()> {
    let fixture = fixture(name);
    let temp = tempfile::tempdir()?;
    let path = temp.path().join(format!("{}.rs", rule.replace('-', "_")));
    fs::copy(fixture.join("input.rs.in"), &path)?;

    let config = match pipeline {
        Pipeline::SingleRule | Pipeline::AllRules => "edition = '2024'\n",
        Pipeline::AllRulesWithRepoConfig => REPO_RUSTFMT,
    };

    fs::write(temp.path().join("rustfmt.toml"), config)?;

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.arg("rsl");

    if matches!(pipeline, Pipeline::SingleRule) {
        command.args(["--rules", rule]);
    }

    command.arg(&path);

    require_success(&command.output()?)?;
    let actual = fs::read_to_string(&path)?;

    if matches!(pipeline, Pipeline::SingleRule) {
        compare_source(&actual, &fs::read_to_string(fixture.join("expected.fixed"))?, name)?;
    }

    require_success(&command.output()?)?;

    compare_source(&fs::read_to_string(path)?, &actual, name)
}

pub fn report_source_fixture(rule: &str, name: &str) -> rootcause::Result<()> {
    let original = fs::read_to_string(fixture(name).join("input.rs.in"))?;
    let temp = tempfile::tempdir()?;
    let path = temp.path().join(format!("{}.rs", rule.replace('-', "_")));
    fs::write(&path, &original)?;

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--mode", "report", "--verbose", "--rules", rule])
        .arg(&path)
        .output()?;

    require_success(&output)?;

    if !String::from_utf8(output.stdout)?.contains(&format!("[{rule}")) {
        return Err(rootcause::report!("{name} did not report {rule}"));
    }

    compare_source(&fs::read_to_string(path)?, &original, name)
}

pub fn rewrite_compiler_fixture(rules: &str, name: &str) -> rootcause::Result<()> {
    let fixture = fixture(name);
    let original = fs::read_to_string(fixture.join("input.rs.in"))?;
    let expected = fs::read_to_string(fixture.join("expected.fixed"))?;
    let temp = project(&original)?;
    let root = temp.path();

    if fixture.join("Cargo.toml.in").is_file() {
        fs::copy(fixture.join("Cargo.toml.in"), root.join("Cargo.toml"))?;
        fs::copy(fixture.join("Cargo.lock"), root.join("Cargo.lock"))?;
    }

    let path = root.join("src/lib.rs");
    let child = root.join("src/child.rs");
    let unrelated = "pub fn unrelated() {}\n";
    fs::write(&child, unrelated)?;
    fs::write(root.join("rustfmt.toml"), REPO_RUSTFMT)?;
    let run = |mode: &str| compiler_rule(root, rules, &["--mode", mode, "--verbose", "src/lib.rs"]);

    let preview = run("report")?;

    assert_complete(&preview);

    let report = String::from_utf8(preview.stdout)?;

    for rule in rules.split(',') {
        if !report.contains(&format!("available [{rule}]")) {
            return Err(rootcause::report!("{name} did not report {rule}").attach(report));
        }
    }

    compare_source(&fs::read_to_string(&path)?, &original, name)?;

    assert_complete(&run("write")?);

    compare_source(&fs::read_to_string(&path)?, &expected, name)?;

    let modified = fs::metadata(&path)?.modified()?;

    assert_complete(&run("write")?);

    compare_source(&fs::read_to_string(&path)?, &expected, name)?;

    if fs::metadata(path)?.modified()? != modified {
        return Err(rootcause::report!("{name} was written again"));
    }

    compare_source(&fs::read_to_string(child)?, unrelated, name)
}

fn require_success(output: &Output) -> rootcause::Result<()> {
    if !output.status.success() {
        return Err(rootcause::report!("Frs rsl failed").attach(format!("{output:?}")));
    }

    Ok(())
}

fn compare_source(actual: &str, expected: &str, name: &str) -> rootcause::Result<()> {
    if actual != expected {
        return Err(rootcause::report!("{name} differs from the expected source")
            .attach(format!("Expected:\n{expected}\nActual:\n{actual}")));
    }

    Ok(())
}
