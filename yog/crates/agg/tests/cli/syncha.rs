use std::fs;
use std::os::unix::fs::symlink;

#[rstest::rstest]
#[case::fresh_install(false, b"Read [repo work](shared/repo-work.md).\n", b"# Repo work\n")]
#[case::upgrade(true, b"Read [repo work](shared/repo-work.md).\n", b"# Repo work\n")]
#[case::opaque_instructions(false, b"\xff", b"# Repo work\n")]
#[case::opaque_shared_guide(false, b"Read [repo work](shared/repo-work.md).\n", b"\xff")]
fn test_syncha_when_codex_is_selected_links_configuration_under_home(
    #[case] instructions_already_linked: bool,
    #[case] instructions: &[u8],
    #[case] guide: &[u8],
) {
    let dir = tempfile::tempdir().expect("test directory");
    let root = dir.path().canonicalize().expect("resolve test directory");
    let home = root.join("home");
    let source = root.join("source");
    let shared = source.join("shared");
    let skill = source.join("skills/review");
    fs::create_dir(&home).expect("create test home");
    fs::create_dir_all(&skill).expect("create source skill");
    fs::create_dir(&shared).expect("create shared guides directory");
    fs::write(source.join("AGENTS.md"), instructions).expect("write source instructions");
    fs::write(shared.join("repo-work.md"), guide).expect("write shared guide");
    fs::write(skill.join("SKILL.md"), "# Review\n").expect("write source skill");
    if instructions_already_linked {
        fs::create_dir(home.join(".codex")).expect("create existing Codex configuration directory");
        symlink(source.join("AGENTS.md"), home.join(".codex/AGENTS.md")).expect("link existing instructions");
    }

    let output = crate::agg_command()
        .env_clear()
        .env("HOME", &home)
        .current_dir(&root)
        .args(["syncha", "source", "codex"])
        .output()
        .expect("run syncha command");

    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(
        fs::read_link(home.join(".codex/AGENTS.md")).expect("read instructions link"),
        source.join("AGENTS.md"),
    );
    assert_eq!(
        fs::read_link(home.join(".codex/shared")).expect("read shared guides link"),
        shared,
    );
    assert_eq!(
        fs::read(home.join(".codex/shared/repo-work.md")).expect("read installed guide"),
        guide,
    );
    assert_eq!(
        fs::read_link(home.join(".codex/skills/review")).expect("read skill link"),
        skill,
    );
}
