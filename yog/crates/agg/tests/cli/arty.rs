use std::fs;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

fn arty_command(dir: &Path) -> Command {
    let mut command = crate::agg_command();
    command.current_dir(dir).env("HOME", dir).arg("arty");

    command
}

fn assert_artifact(path: &Path, expected_name: &str) {
    let content = fs::read(path).ok();

    assert_eq!(path.file_name(), Some(std::ffi::OsStr::new(expected_name)));
    assert_eq!(content.as_deref(), Some(b"# Plan\n".as_slice()));
}

#[rstest::rstest]
#[case::with_ticket(Some("PRJ-42"), "plan_PRJ-42_retry-flow.md")]
#[case::without_ticket(None, "plan_retry-flow.md")]
fn test_arty_when_outside_git_omits_repository_from_filename(
    #[case] ticket: Option<&str>,
    #[case] expected_name: &str,
) {
    let dir = tempfile::tempdir().expect("artifact directory");
    let destination = dir.path().join("chosen");
    fs::create_dir(&destination).expect("create output directory");
    let mut command = arty_command(dir.path());

    command
        .arg("--dir")
        .arg(&destination)
        .args(["--kind", "plan", "--slug", "retry-flow", "--ext", "md"]);

    if let Some(ticket) = ticket {
        command.args(["--ticket", ticket]);
    }

    let output = crate::run_with_input(command, b"# Plan\n").expect("run arty command");

    assert!(output.status.success(), "{output:?}");

    let stdout = String::from_utf8(output.stdout).expect("artifact path");
    let path = Path::new(stdout.trim_end_matches('\n'));

    assert_eq!(path.parent(), Some(destination.as_path()));
    assert_artifact(path, expected_name);
}

#[test]
fn test_arty_when_directory_is_omitted_creates_artifact_under_home() {
    let home = tempfile::tempdir().expect("temporary home");
    let checkout = home.path().join("sample");
    git2::Repository::init(&checkout).expect("init repository");
    let mut command = arty_command(&checkout);

    command
        .env("HOME", home.path())
        .args(["--kind", "plan", "--slug", "retry-flow", "--ext", "md"]);

    let output = crate::run_with_input(command, b"# Plan\n").expect("run arty command");

    assert!(output.status.success(), "{output:?}");

    let stdout = String::from_utf8(output.stdout).expect("artifact path");
    let path = Path::new(stdout.trim_end_matches('\n'));

    assert_eq!(path.parent(), Some(home.path().join("ai-artifacts").as_path()));
    assert_artifact(path, "plan_sample_retry-flow.md");
}

#[rstest::rstest]
#[case::empty("")]
#[case::relative("relative")]
fn test_arty_when_home_is_not_absolute_rejects_default_destination_without_writing(#[case] home: &str) {
    let dir = tempfile::tempdir().expect("working directory");
    let mut command = arty_command(dir.path());

    command
        .env("HOME", home)
        .args(["--kind", "plan", "--slug", "retry-flow", "--ext", "md"]);

    let output = command.output().expect("run arty command");

    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("HOME must be absolute"));
    assert_eq!(output.stdout, b"");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[rstest::rstest]
#[case::ordinary("sample")]
#[case::hidden("..sample")]
fn test_arty_when_in_main_and_linked_checkouts_uses_same_visible_repository_name(#[case] name: &str) {
    let dir = tempfile::tempdir().expect("temporary home");
    let main = dir.path().join(name);
    let linked = dir.path().join("worktrees/sample-review-feature");
    let repo = git2::Repository::init(&main).expect("init repository");
    let author = git2::Signature::now("Test", "test@example.org").expect("author");

    let tree = repo
        .find_tree(repo.treebuilder(None).unwrap().write().unwrap())
        .unwrap();

    repo.commit(Some("HEAD"), &author, &author, "initial", &tree, &[])
        .expect("initial commit");

    fs::create_dir(dir.path().join("worktrees")).unwrap();
    repo.worktree("feature", &linked, None).expect("linked checkout");

    for checkout in [main, linked] {
        let nested = checkout.join("src");
        fs::create_dir(&nested).unwrap();
        let mut command = arty_command(&nested);

        command.args([
            "--dir",
            ".",
            "--kind",
            "plan",
            "--slug",
            "retry-flow",
            "--ext",
            "md",
            "--ticket",
            "PRJ-42",
        ]);

        let output = crate::run_with_input(command, b"# Plan\n").expect("run arty command");

        assert!(output.status.success(), "{output:?}");

        let stdout = String::from_utf8(output.stdout).expect("artifact path");
        let path = Path::new(stdout.trim_end_matches('\n'));

        assert_eq!(path.parent(), Some(Path::new(".")));
        assert_artifact(&nested.join(path), "plan_sample_PRJ-42_retry-flow.md");
    }
}

#[rstest::rstest]
#[case::with_ticket(Some("PRJ-42"), "dive_sample_PRJ-42_retry-flow")]
#[case::without_ticket(None, "dive_sample_retry-flow")]
fn test_arty_when_folder_name_repeats_preserves_each_brief(#[case] ticket: Option<&str>, #[case] stem: &str) {
    let home = tempfile::tempdir().expect("temporary home");
    let repo = home.path().join(".sample");
    git2::Repository::init(&repo).expect("init repository");
    let root = home.path().join("ai-artifacts");

    for (suffix, body) in [("", "# First"), ("_002", "# Second")] {
        let mut command = arty_command(&repo);

        command
            .env("HOME", home.path())
            .args(["--kind", "dive", "--slug", "retry-flow", "--folder"]);

        if let Some(key) = ticket {
            command.args(["--ticket", key]);
        }

        let directory = root.join(format!("{stem}{suffix}"));
        let path = directory.join("dive.md");

        let output = crate::run_with_input(command, body.as_bytes()).expect("create dive");

        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, format!("{}\n", path.display()).as_bytes());
        assert_eq!(fs::read_to_string(&path).expect("read brief"), body);
        assert!(!directory.join("slices").exists());
    }

    assert_eq!(
        fs::read_to_string(root.join(stem).join("dive.md")).expect("read original"),
        "# First"
    );
}

#[test]
fn test_arty_when_outside_git_skips_occupied_artifact_folders() {
    let dir = tempfile::tempdir().expect("working directory");
    let existing = dir.path().join("report_PRJ-42_topic");
    fs::create_dir(&existing).expect("empty existing folder");
    let mut command = arty_command(dir.path());

    command.args([
        "--dir", ".", "--folder", "--kind", "report", "--slug", "topic", "--ticket", "PRJ-42", "--ext", "html",
    ]);

    let output = crate::run_with_input(command, b"report").expect("create report");

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"./report_PRJ-42_topic_002/report.html\n");
    assert_eq!(fs::read_dir(existing).expect("read original directory").count(), 0);
    assert_eq!(
        fs::read(dir.path().join("report_PRJ-42_topic_002/report.html")).expect("read report"),
        b"report"
    );
}

#[rstest::rstest]
#[case::invalid_topic(&["--folder", "--kind", "plan", "--slug", "../escape"])]
#[case::invalid_ticket(&["--folder", "--kind", "plan", "--slug", "topic", "--ticket", "a/b"])]
#[case::explicit_path(&["--path", "file", "--folder"])]
#[case::missing_file_extension(&["--kind", "plan", "--slug", "topic"])]
fn test_arty_when_naming_arguments_are_invalid_writes_nothing(#[case] args: &[&str]) {
    let dir = tempfile::tempdir().expect("working directory");
    let mut command = arty_command(dir.path());
    command.args(args);

    let output = command.output().expect("run arty command");

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"");
    assert_eq!(fs::read_dir(dir.path()).expect("read directory").count(), 0);
}

#[rstest::rstest]
#[case::with_space("chosen name.html")]
#[case::named_like_help_flag("--help")]
fn test_arty_when_explicit_path_is_available_writes_exact_file(#[case] filename: &str) {
    let dir = tempfile::tempdir().expect("artifact directory");
    let mut command = arty_command(dir.path());
    command.args(["--path", filename]);

    let output = crate::run_with_input(command, b"<p>Test</p>\n").expect("run arty command");

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, format!("{filename}\n").as_bytes());
    assert_eq!(
        fs::read(dir.path().join(filename)).expect("read artifact"),
        b"<p>Test</p>\n"
    );
}

#[test]
fn test_arty_when_explicit_path_is_occupied_rejects_before_reading_stdin() {
    let dir = tempfile::tempdir().expect("artifact directory");
    let path = dir.path().join("chosen.md");
    fs::write(&path, b"original").expect("seed existing file");
    let mut command = arty_command(dir.path());

    command
        .args(["--path", "chosen.md"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command.spawn().expect("run arty command");
    let deadline = Instant::now() + Duration::from_secs(5);

    while child.try_wait().expect("poll arty command").is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }

    let exited_with_stdin_open = child.try_wait().expect("poll arty command").is_some();
    let output = child.wait_with_output().expect("collect arty command output");

    assert!(exited_with_stdin_open, "arty command waited for stdin to close");
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Artifact path is occupied"));
    assert_eq!(fs::read(&path).expect("read original"), b"original");
    assert_eq!(fs::read_dir(dir.path()).expect("read directory").count(), 1);
}

#[test]
fn test_arty_when_generated_component_contains_separator_rejects_path() {
    let dir = tempfile::tempdir().expect("artifact directory");
    let mut command = arty_command(dir.path());
    command.args(["--dir", ".", "--kind", "plan", "--slug", "subdir/plan", "--ext", "md"]);

    let output = command.output().expect("run arty command");

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"");
    assert_eq!(fs::read_dir(dir.path()).expect("read directory").count(), 0);
}
