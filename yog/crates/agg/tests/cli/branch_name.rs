use std::io;
use std::path::Path;
use std::process::Output;

use ytil_git::Repository;

fn run(repository: &Path, args: &[&str]) -> io::Result<Output> {
    crate::agg_command()
        .current_dir(repository)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env("PATH", "")
        .arg("branch-name")
        .args(args)
        .output()
}

#[rstest::rstest]
#[case::ticket(&["feat", "Add this to that", "--ticket", "PRJ-42"], "feat/PRJ-42-add-this-to-that\n")]
#[case::utf8_ticket(&["feat", "Add this", "--ticket", "Pré-FIX-0042"], "feat/Pré-FIX-0042-add-this\n")]
#[case::no_ticket(&["fix", "  Handle empty INPUT?!  "], "fix/handle-empty-input\n")]
#[case::ci(&["ci", "Update smoke check"], "ci/update-smoke-check\n")]
#[case::feature(&["feature", "Add this", "--ticket", "PRJ-42"], "feature/PRJ-42-add-this\n")]
fn test_branch_name_when_input_is_valid_prints_only_the_name(#[case] args: &[&str], #[case] expected: &str) {
    let directory = tempfile::tempdir().expect("create repository directory");
    let repository = Repository::init(directory.path()).expect("init repository");

    let output = run(directory.path(), args).expect("run branch-name command");

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, expected.as_bytes());
    assert!(output.stderr.is_empty(), "{output:?}");
    assert!(repository.references().expect("enumerate refs").next().is_none());
}

#[rstest::rstest]
#[case::local("refs/heads/feat/add-this-to-that")]
#[case::local_parent("refs/heads/feat")]
#[case::local_child("refs/heads/feat/add-this-to-that/child")]
#[case::remote_tracking("refs/remotes/origin/feat/add-this-to-that")]
fn test_branch_name_when_a_ref_conflicts_reports_the_collision(#[case] reference: &str) {
    let directory = tempfile::tempdir().expect("create repository directory");
    let repository = Repository::init(directory.path()).expect("init repository");
    repository
        .reference_symbolic(reference, "refs/heads/unborn", false, "branch-name test")
        .expect("create conflicting ref");

    let output = run(directory.path(), &["feat", "Add this to that"]).expect("run branch-name command");

    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostic.contains("branch name collision"), "{diagnostic}");
    assert!(diagnostic.contains("feat/add-this-to-that"), "{diagnostic}");
    assert!(diagnostic.contains(reference), "{diagnostic}");
}

#[test]
fn test_branch_name_when_a_loose_ref_alias_exists_reports_the_collision() {
    let directory = tempfile::tempdir().expect("create repository directory");
    let repository = Repository::init(directory.path()).expect("init repository");
    repository
        .reference_symbolic(
            "refs/heads/feat/Add-This",
            "refs/heads/unborn",
            false,
            "branch-name test",
        )
        .expect("create loose ref");
    let aliases_existing_ref = repository.path().join("refs/heads/feat/add-this").is_file();

    let output = run(directory.path(), &["feat", "Add this"]).expect("run branch-name command");

    if aliases_existing_ref {
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(diagnostic.contains("branch name collision"), "{diagnostic}");
    } else {
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"feat/add-this\n");
    }
}

#[test]
fn test_branch_name_when_git_dir_is_set_checks_the_selected_repository() {
    let working_directory = tempfile::tempdir().expect("create working directory");
    Repository::init(working_directory.path()).expect("init working directory repository");
    let selected_directory = tempfile::tempdir().expect("create selected repository directory");
    let selected_repository = Repository::init(selected_directory.path()).expect("init selected repository");
    selected_repository
        .reference_symbolic(
            "refs/heads/feat/add-this",
            "refs/heads/unborn",
            false,
            "branch-name test",
        )
        .expect("create conflicting ref in selected repository");

    let output = crate::agg_command()
        .current_dir(working_directory.path())
        .env("GIT_DIR", selected_repository.path())
        .env_remove("GIT_COMMON_DIR")
        .env("PATH", "")
        .args(["branch-name", "feat", "Add this"])
        .output()
        .expect("run branch-name command");

    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostic.contains("branch name collision"), "{diagnostic}");
}

#[test]
fn test_branch_name_when_remote_name_contains_a_slash_reports_the_collision() {
    let directory = tempfile::tempdir().expect("create repository directory");
    let repository = Repository::init(directory.path()).expect("init repository");
    repository
        .remote("team/origin", "https://example.invalid/repo.git")
        .expect("configure remote");
    repository
        .reference_symbolic(
            "refs/remotes/team/origin/feat/add-this-to-that",
            "refs/heads/unborn",
            false,
            "branch-name test",
        )
        .expect("create conflicting ref");

    let output = run(directory.path(), &["feat", "Add this to that"]).expect("run branch-name command");

    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostic.contains("branch name collision"), "{diagnostic}");
}

#[rstest::rstest]
#[case::type_name(&["FEATURE", "Add this"], "invalid branch type")]
#[case::custom_type(&["spike", "Compare cache implementations"], "invalid branch type")]
#[case::ticket_without_separator(&["feat", "Add this", "--ticket", "42"], "invalid branch ticket")]
#[case::ticket_without_prefix(&["feat", "Add this", "--ticket", "-42"], "invalid branch ticket")]
#[case::ticket_without_number(&["feat", "Add this", "--ticket", "PRJ-"], "invalid branch ticket")]
#[case::ticket_with_non_numeric_suffix(&["feat", "Add this", "--ticket", "PRJ-forty"], "invalid branch ticket")]
#[case::description(&["feat", "?!"], "empty branch slug")]
#[case::unknown_option(&["feat", "--unknown"], "unknown agg branch-name option")]
fn test_branch_name_when_input_is_invalid_returns_an_error(#[case] args: &[&str], #[case] expected: &str) {
    let directory = tempfile::tempdir().expect("create repository directory");
    Repository::init(directory.path()).expect("init repository");

    let output = run(directory.path(), args).expect("run branch-name command");

    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostic.contains(expected), "{diagnostic}");
}
