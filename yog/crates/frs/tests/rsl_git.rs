use std::fs;
use std::path::Path;
use std::process::Command;

use git2::Repository;
use git2::Signature;

const ORIGINAL: &str = "fn run() {\n    log::info!(\"ready\");\n}\n";
const REWRITTEN: &str = "fn run() {\n    log::info!(\"Ready\");\n}\n";

fn repository_with_files(root: &Path, files: &[(&str, &str)]) -> rootcause::Result<Repository> {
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

#[cfg(unix)]
#[test]
fn test_rsl_when_new_paths_exceed_one_command_formats_every_file() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    Repository::init(root).unwrap();
    let nested = root.join(vec!["x".repeat(180); 4].join("/"));
    fs::create_dir_all(&nested).unwrap();

    let files: Vec<_> = (0..1_400).map(|i| nested.join(format!("{i}.rs"))).collect();

    for file in &files {
        fs::write(file, "fn  run(){}\n").unwrap();
    }

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .args(["rsl", "--new", "--rules", "blank-lines"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");

    for file in files {
        assert_eq!(fs::read_to_string(file).unwrap(), "fn run() {}\n");
    }
}

#[test]
fn test_rsl_when_new_selects_only_added_paths_and_keeps_staged_content() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let repository = repository_with_files(root, &[("existing.rs", "fn old() {}\n"), ("old.rs", ORIGINAL)]).unwrap();
    fs::rename(root.join("old.rs"), root.join("renamed.rs")).unwrap();
    fs::write(root.join("added.rs"), "fn staged() {}\n").unwrap();
    let mut index = repository.index().unwrap();
    index.remove_path(Path::new("old.rs")).unwrap();
    index.add_path(Path::new("renamed.rs")).unwrap();
    index.add_path(Path::new("added.rs")).unwrap();
    index.write().unwrap();
    let index_before = fs::read(repository.path().join("index")).unwrap();
    fs::create_dir(root.join("nested")).unwrap();

    for file in ["existing.rs", "added.rs", "nested/untracked.rs"] {
        fs::write(root.join(file), ORIGINAL).unwrap();
    }

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root.join("nested"))
        .args(["rsl", "--new"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(root.join("existing.rs")).unwrap(), ORIGINAL);
    assert_eq!(fs::read_to_string(root.join("renamed.rs")).unwrap(), ORIGINAL);
    assert_eq!(fs::read_to_string(root.join("added.rs")).unwrap(), REWRITTEN);
    assert_eq!(fs::read_to_string(root.join("nested/untracked.rs")).unwrap(), REWRITTEN);
    assert_eq!(fs::read(repository.path().join("index")).unwrap(), index_before);
}

#[test]
fn test_rsl_when_a_rename_becomes_an_addition_reclassifies_the_destination() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    repository_with_files(root, &[("old.rs", ORIGINAL)]).unwrap();
    let original = root.join("old.rs");
    let destination = root.join("new.rs");
    fs::rename(&original, &destination).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.current_dir(root).arg("rsl");

    let first = command.output().unwrap();

    assert!(first.status.success(), "{first:?}");
    assert_eq!(fs::read_to_string(&destination).unwrap(), ORIGINAL);

    // Restoring the source makes the addition unambiguous without relying on a similarity threshold.
    fs::write(original, ORIGINAL).unwrap();

    let second = command.output().unwrap();

    assert!(second.status.success(), "{second:?}");
    assert_eq!(fs::read_to_string(destination).unwrap(), REWRITTEN);
}

#[test]
fn test_rsl_when_selecting_fixtures_applies_the_usual_git_rules() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let fixtures = root.join("tests/snapshots");
    fs::create_dir_all(&fixtures).unwrap();
    repository_with_files(root, &[("tests/snapshots/existing.rs", "fn old() {}\n")]).unwrap();
    let existing = fixtures.join("existing.rs");
    let added = fixtures.join("new.rs");
    let data = fixtures.join("input.rs.in");
    let input = "fn  run(){log::info!(\"ready\");}\n";

    for path in [&existing, &added, &data] {
        fs::write(path, input).unwrap();
    }

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .arg("rsl")
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(existing).unwrap(), ORIGINAL);
    assert_eq!(fs::read_to_string(added).unwrap(), REWRITTEN);
    assert_eq!(fs::read_to_string(data).unwrap(), input);
}

#[rstest::rstest]
#[case::default_rules(&[], ORIGINAL)]
#[case::selected_rule(&["--rules", "log-message-case"], REWRITTEN)]
fn test_rsl_when_git_selects_all_uncommitted_files_and_preserves_the_index(
    #[case] options: &[&str],
    #[case] existing: &str,
) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();

    let repository = repository_with_files(
        root,
        &[
            ("modified.rs", "fn old() {}\n"),
            ("staged.rs", "fn old() {}\n"),
            ("partial.rs", "fn old() {}\n"),
            ("clean.rs", ORIGINAL),
            ("deleted.rs", "fn deleted() {}\n"),
            ("renamed.rs", "fn  moved(){log::info!(\"ready\");}\n"),
            ("staged-rename.rs", "fn  staged_move(){log::info!(\"ready\");}\n"),
            ("staged-delete.rs", "fn staged_delete() {}\n"),
            (".gitignore", "ignored.rs\nignored-dir/\n"),
        ],
    )
    .unwrap();

    fs::write(root.join("staged.rs"), ORIGINAL).unwrap();
    fs::write(root.join("partial.rs"), "fn staged() {}\n").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new("staged.rs")).unwrap();
    index.add_path(Path::new("partial.rs")).unwrap();
    fs::write(root.join("added.rs"), ORIGINAL).unwrap();
    index.add_path(Path::new("added.rs")).unwrap();
    fs::rename(root.join("staged-rename.rs"), root.join("staged-new-name.rs")).unwrap();
    index.remove_path(Path::new("staged-rename.rs")).unwrap();
    index.add_path(Path::new("staged-new-name.rs")).unwrap();
    fs::remove_file(root.join("staged-delete.rs")).unwrap();
    index.remove_path(Path::new("staged-delete.rs")).unwrap();
    index.write().unwrap();
    let index_before = fs::read(repository.path().join("index")).unwrap();
    fs::write(root.join("modified.rs"), ORIGINAL).unwrap();
    fs::write(root.join("partial.rs"), ORIGINAL).unwrap();
    fs::remove_file(root.join("deleted.rs")).unwrap();
    fs::rename(root.join("renamed.rs"), root.join("new name.rs")).unwrap();
    fs::create_dir(root.join("nested")).unwrap();
    fs::write(root.join("nested/untracked.rs"), ORIGINAL).unwrap();
    fs::write(root.join("ignored.rs"), "invalid Rust").unwrap();
    fs::create_dir(root.join("ignored-dir")).unwrap();
    fs::write(root.join("ignored-dir/input.rs"), "invalid Rust").unwrap();
    fs::write(root.join("other.txt"), "invalid Rust").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root.join("nested"))
        .arg("rsl")
        .args(options)
        .env_remove("FRS_RSL_DYLINT_LIB")
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, Vec::<u8>::new());

    if options.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);

        assert!(stderr.contains("added.rs: incomplete [item-qualification]"), "{stderr}");
        assert!(!stderr.contains("modified.rs:"), "{stderr}");
    } else {
        assert!(output.stderr.is_empty(), "{output:?}");
    }

    for file in ["modified.rs", "staged.rs", "partial.rs"] {
        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), existing, "{file}");
    }

    for (file, name) in [("staged-new-name.rs", "staged_move"), ("new name.rs", "moved")] {
        let expected = existing.replace("fn run", &format!("fn {name}"));

        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), expected, "{file}");
    }

    for file in ["added.rs", "nested/untracked.rs"] {
        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), REWRITTEN, "{file}");
    }

    assert_eq!(fs::read_to_string(root.join("clean.rs")).unwrap(), ORIGINAL);

    for file in ["ignored.rs", "ignored-dir/input.rs", "other.txt"] {
        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), "invalid Rust", "{file}");
    }

    assert!(!root.join("deleted.rs").exists());
    assert!(!root.join("renamed.rs").exists());
    assert!(!root.join("staged-rename.rs").exists());
    assert!(!root.join("staged-delete.rs").exists());
    assert_eq!(fs::read(repository.path().join("index")).unwrap(), index_before);
}

#[test]
fn test_rsl_when_git_mixes_modified_and_new_files_only_additions_get_all_rules() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    repository_with_files(root, &[("existing.rs", "fn old() {}\n")]).unwrap();
    let existing = root.join("existing.rs");
    let added = root.join("new.rs");
    let source = "fn run()->bool{log::info!(\"ready\");let exists=true;exists}\n";
    fs::write(&existing, source).unwrap();
    fs::write(&added, source).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.current_dir(root).arg("rsl");

    let output = command.output().unwrap();

    assert!(output.status.success(), "{output:?}");

    let formatted = "fn run() -> bool {\n    log::info!(\"ready\");\n    let exists = true;\n    exists\n}\n";

    let rewritten = "fn run() -> bool {\n    log::info!(\"Ready\");\n    let exists = true;\n\n    exists\n}\n";

    assert_eq!(fs::read_to_string(&existing).unwrap(), formatted);
    assert_eq!(fs::read_to_string(&added).unwrap(), rewritten);

    let repeated = command.output().unwrap();

    assert!(repeated.status.success(), "{repeated:?}");
    assert_eq!(fs::read_to_string(existing).unwrap(), formatted);
    assert_eq!(fs::read_to_string(added).unwrap(), rewritten);
}

#[test]
fn test_rsl_when_reporting_git_defaults_reports_log_message_case_only_for_new_files() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    repository_with_files(root, &[("existing.rs", "fn old() {}\n")]).unwrap();
    let existing = root.join("existing.rs");
    let added = root.join("new.rs");
    fs::write(&existing, ORIGINAL).unwrap();
    fs::write(&added, ORIGINAL).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .args(["rsl", "--mode", "report", "--verbose"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");

    let stdout = String::from_utf8(output.stdout).unwrap();

    assert!(stdout.contains("new.rs:"), "{stdout}");
    assert!(!stdout.contains("existing.rs:"), "{stdout}");
    assert_eq!(fs::read_to_string(existing).unwrap(), ORIGINAL);
    assert_eq!(fs::read_to_string(added).unwrap(), ORIGINAL);
}

#[test]
fn test_rsl_when_given_an_existing_path_applies_all_rules_only_to_that_file() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    repository_with_files(root, &[("existing.rs", "fn old() {}\n")]).unwrap();
    fs::write(root.join("existing.rs"), ORIGINAL).unwrap();
    fs::write(root.join("new.rs"), ORIGINAL).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .args(["rsl", "--", "existing.rs"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(root.join("existing.rs")).unwrap(), REWRITTEN);
    assert_eq!(fs::read_to_string(root.join("new.rs")).unwrap(), ORIGINAL);
}

#[rstest::rstest]
#[case::quiet_untracked(&[], false, false)]
#[case::verbose_untracked(&["--verbose"], true, false)]
#[case::quiet_staged(&[], false, true)]
#[case::verbose_staged(&["--verbose"], true, true)]
fn test_rsl_when_git_report_preserves_files(#[case] options: &[&str], #[case] reports: bool, #[case] staged: bool) {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let path = directory.path().join("input.rs");
    fs::write(&path, ORIGINAL).unwrap();

    if staged {
        let mut index = repository.index().unwrap();
        index.add_path(Path::new("input.rs")).unwrap();
        index.write().unwrap();
    }

    let index_before = fs::read(repository.path().join("index")).ok();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(directory.path())
        .args(["rsl", "--mode", "report", "--rules", "log-message-case"])
        .args(options)
        .env_remove("FRS_RSL_DYLINT_LIB")
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(path).unwrap(), ORIGINAL);

    if reports {
        let stdout = String::from_utf8(output.stdout).unwrap();

        assert!(stdout.contains("available [log-message-case]"), "{stdout}");
    } else {
        assert_eq!(output.stdout, Vec::<u8>::new());
    }

    assert_eq!(output.stderr, Vec::<u8>::new());
    assert_eq!(fs::read(repository.path().join("index")).ok(), index_before);
}

#[rstest::rstest]
#[case::clean(false)]
#[case::non_rust(true)]
fn test_rsl_when_git_has_no_matching_files_succeeds_silently(#[case] non_rust: bool) {
    let directory = tempfile::tempdir().unwrap();
    repository_with_files(directory.path(), &[("clean.rs", ORIGINAL)]).unwrap();

    if non_rust {
        fs::write(directory.path().join("notes.txt"), "notes").unwrap();
    }

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(directory.path())
        .args(["rsl", "--verbose"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert_eq!(output.stderr, Vec::<u8>::new());
    assert_eq!(fs::read_to_string(directory.path().join("clean.rs")).unwrap(), ORIGINAL);
}

#[rstest::rstest]
#[case::bare_path(&["git"], &["git"])]
#[case::bare_path_first(&["git", "input.rs"], &["git", "input.rs"])]
#[case::bare_path_last(&["input.rs", "git"], &["git", "input.rs"])]
#[case::separator_after_git(&["git", "--", "input.rs"], &["git", "input.rs"])]
#[case::after_separator(&["--", "git"], &["git"])]
#[case::relative_path(&["./git"], &["git"])]
#[case::file_list(&["--", "git", "input.rs"], &["git", "input.rs"])]
#[case::mixed_separator(&["input.rs", "--", "git"], &["git", "input.rs"])]
fn test_rsl_when_git_is_a_literal_path_rewrites_only_explicit_files(
    #[case] targets: &[&str],
    #[case] rewritten: &[&str],
) {
    let directory = tempfile::tempdir().unwrap();
    Repository::init(directory.path()).unwrap();

    for file in ["git", "input.rs", "other.rs"] {
        fs::write(directory.path().join(file), ORIGINAL).unwrap();
    }

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(directory.path())
        .args(["rsl", "--rules", "log-message-case"])
        .args(targets)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert_eq!(output.stderr, Vec::<u8>::new());

    for file in ["git", "input.rs", "other.rs"] {
        let expected = if rewritten.contains(&file) { REWRITTEN } else { ORIGINAL };

        assert_eq!(
            fs::read_to_string(directory.path().join(file)).unwrap(),
            expected,
            "{file}"
        );
    }
}

#[test]
fn test_rsl_when_git_flag_is_supplied_rejects_it_without_writing() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("input.rs"), ORIGINAL).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(directory.path())
        .args(["rsl", "--git"])
        .output()
        .unwrap();

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(output.stdout, Vec::<u8>::new());

    let stderr = String::from_utf8(output.stderr).unwrap();

    assert!(stderr.contains("Unknown rsl option"), "{stderr}");
    assert_eq!(fs::read_to_string(directory.path().join("input.rs")).unwrap(), ORIGINAL);
}

#[rstest::rstest]
#[case::outside_repository(false)]
#[case::bare_repository(true)]
fn test_rsl_when_git_has_no_worktree_reports_an_error(#[case] bare: bool) {
    let directory = tempfile::tempdir().unwrap();

    if bare {
        Repository::init_bare(directory.path()).unwrap();
    }

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(directory.path())
        .args(["rsl"])
        .output()
        .unwrap();

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(output.stdout, Vec::<u8>::new());

    let stderr = String::from_utf8(output.stderr).unwrap();

    let expected = if bare {
        "Git selection requires a working tree"
    } else {
        "could not discover Git repository"
    };

    assert!(stderr.contains(expected), "{stderr}");
}

#[test]
fn test_rsl_when_git_file_is_conflicted_preserves_it() {
    let directory = tempfile::tempdir().unwrap();
    let repository = repository_with_files(directory.path(), &[("conflict.rs", ORIGINAL)]).unwrap();
    let mut index = repository.index().unwrap();
    let mut entry = index.get_path(Path::new("conflict.rs"), 0).unwrap();
    index.remove(Path::new("conflict.rs"), 0).unwrap();
    entry.flags |= 0x2000;
    index.add(&entry).unwrap();
    index.write().unwrap();
    let index_before = fs::read(repository.path().join("index")).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(directory.path())
        .args(["rsl"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert_eq!(output.stderr, Vec::<u8>::new());

    assert_eq!(
        fs::read_to_string(directory.path().join("conflict.rs")).unwrap(),
        ORIGINAL
    );

    assert_eq!(fs::read(repository.path().join("index")).unwrap(), index_before);
}

#[test]
fn test_rsl_when_git_runs_in_a_linked_worktree_rewrites_only_that_worktree() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("main");
    let repository = repository_with_files(&root, &[("input.rs", ORIGINAL)]).unwrap();
    let linked = directory.path().join("linked");
    repository.worktree("linked", &linked, None).unwrap();
    fs::write(linked.join("new.rs"), ORIGINAL).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(&linked)
        .args(["rsl", "--rules", "log-message-case"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert_eq!(output.stderr, Vec::<u8>::new());
    assert_eq!(fs::read_to_string(linked.join("new.rs")).unwrap(), REWRITTEN);
    assert_eq!(fs::read_to_string(linked.join("input.rs")).unwrap(), ORIGINAL);
    assert_eq!(fs::read_to_string(root.join("input.rs")).unwrap(), ORIGINAL);
}

#[cfg(unix)]
#[rstest::rstest]
#[case::untracked(false)]
#[case::staged(true)]
fn test_rsl_when_git_names_are_unusual_preserves_paths_and_skips_symlinks(#[case] staged: bool) {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let repository = Repository::init(root).unwrap();
    let names = ["--git.rs", "space and\nnewline.rs", "città.rs"];

    for name in &names {
        fs::write(root.join(name), ORIGINAL).unwrap();
    }

    let external = tempfile::tempdir().unwrap();
    let target = external.path().join("target.rs");
    fs::write(&target, ORIGINAL).unwrap();
    symlink(&target, root.join("link.rs")).unwrap();

    if staged {
        let mut index = repository.index().unwrap();

        for name in names.iter().chain(std::iter::once(&"link.rs")) {
            index.add_path(Path::new(name)).unwrap();
        }

        index.write().unwrap();
    }

    let index_before = fs::read(repository.path().join("index")).ok();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .args(["rsl", "--rules", "log-message-case"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, Vec::<u8>::new());
    assert_eq!(output.stderr, Vec::<u8>::new());

    for name in names {
        assert_eq!(fs::read_to_string(root.join(name)).unwrap(), REWRITTEN);
    }

    assert_eq!(fs::read_to_string(target).unwrap(), ORIGINAL);
    assert_eq!(fs::read(repository.path().join("index")).ok(), index_before);

    assert!(
        fs::symlink_metadata(root.join("link.rs"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[rstest::rstest]
#[case::default(&[], false)]
#[case::staged(&[], true)]
#[case::selected(&["--rules", "visibility"], false)]
#[case::explicit(&["--rules", "visibility", "lib.rs"], false)]
#[case::report(&["--mode", "report", "--verbose"], false)]
#[case::quiet_report(&["--mode", "report"], false)]
#[case::verbose(&["--verbose"], false)]
fn test_visibility_when_file_is_modified_checks_all_declarations(#[case] args: &[&str], #[case] staged: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let repository = repository_with_files(
        root,
        &[("lib.rs", "pub(crate) fn existing() {}\npub(self) fn helper() {}\n")],
    )
    .unwrap();

    let path = root.join("lib.rs");
    let source = "pub(crate) fn existing() {}\npub(crate) fn new() {}\npub(self) fn helper() {}\n";
    fs::write(&path, source).unwrap();

    if staged {
        let mut index = repository.index().unwrap();
        index.add_path(Path::new("lib.rs")).unwrap();
        index.write().unwrap();
    }

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.current_dir(root).arg("rsl").args(args);

    let result = command.output().unwrap();
    let rewritten = fs::read_to_string(&path).unwrap();
    let repeated = command.output().unwrap();

    let stdout = std::str::from_utf8(&result.stdout)
        .unwrap()
        .replace(&path.canonicalize().unwrap().display().to_string(), "lib.rs");

    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stderr, b"");
    assert_eq!(repeated, result);

    if args.contains(&"report") && args.contains(&"--verbose") {
        insta::assert_snapshot!("modified_visibility", stdout);
    } else {
        assert_eq!(stdout, "");
    }

    if args.contains(&"report") {
        assert_eq!(rewritten, source);
    } else {
        insta::assert_snapshot!("modified_visibility_rewrite", rewritten);
    }
}

#[rstest::rstest]
#[case::new_only(&["--new"])]
#[case::other_rule(&["--rules", "blank-lines"])]
fn test_visibility_when_excluded_leaves_new_restrictions_alone(#[case] args: &[&str]) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    repository_with_files(root, &[("lib.rs", "")]).unwrap();
    let path = root.join("lib.rs");
    let source = "pub(crate) fn added() {}\n";
    fs::write(&path, source).unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .arg("rsl")
        .args(args)
        .output()
        .unwrap();

    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"");
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}

#[test]
fn test_visibility_when_import_is_grouped_makes_the_whole_group_public() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    repository_with_files(
        root,
        &[
            ("lib.rs", "pub(crate) use std::fmt::Debug;\n"),
            ("rustfmt.toml", "imports_granularity = \"Preserve\"\n"),
        ],
    )
    .unwrap();

    fs::write(
        root.join("lib.rs"),
        "pub(crate) use std::fmt::{Debug, Display, Write};\n",
    )
    .unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_frs"))
        .current_dir(root)
        .arg("rsl")
        .output()
        .unwrap();

    let rewritten = fs::read_to_string(root.join("lib.rs")).unwrap();

    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"");
    assert_eq!(result.stderr, b"");
    assert_eq!(rewritten, "pub use std::fmt::{Debug, Display, Write};\n");
}

#[rstest::rstest]
#[case::defaults(&[], false)]
#[case::selected(&["--rules"], true)]
#[case::other(&["--rules", "blank-lines"], false)]
#[case::explicit(&["lib.rs"], true)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_compiler_rule_when_file_is_modified_respects_selection(
    #[case] args: &[&str],
    #[case] enabled: bool,
    #[values("early-return", "item-ordering")] rule: &str,
) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _repo = repository_with_files(root, &[("lib.rs", "fn run() {}")]).unwrap();
    let path = root.join("lib.rs");

    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\n[package]\nname='fixture'\nversion='0.1.0'\nedition='2024'\n[lib]\npath='lib.rs'",
    )
    .unwrap();

    fs::write(
        root.join("Cargo.lock"),
        "version = 4\n[[package]]\nname='fixture'\nversion='0.1.0'",
    )
    .unwrap();

    let input = if rule == "early-return" {
        "fn f() {} fn g() {} fn run(a:bool) { if a { f(); } else { g(); } }"
    } else {
        "fn helper() {}\npub fn run() { helper(); }\n"
    };

    fs::write(&path, format!("mod added; {input}")).unwrap();
    let added = root.join("added.rs");
    fs::write(&added, input).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.current_dir(root).arg("rsl").args(args);

    if args == ["--rules"] {
        command.arg(rule);
    }

    let result = command.output().unwrap();

    let modified = fs::read_to_string(path).unwrap();
    let new_file = fs::read_to_string(added).unwrap();

    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{}", String::from_utf8_lossy(&result.stderr));

    let rewritten = |source: &str| {
        if rule == "early-return" {
            source.contains("return;")
        } else {
            source.find("fn run").unwrap() < source.find("fn helper").unwrap()
        }
    };

    assert_eq!(rewritten(&modified), enabled);
    assert_eq!(rewritten(&new_file), args.is_empty() || args == ["--rules"]);
}
