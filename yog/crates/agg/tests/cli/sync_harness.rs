use std::fs;

use super::agg_command;

#[test]
fn test_sync_harness_when_codex_is_selected_links_configuration_under_home() {
    let dir = tempfile::tempdir().expect("test directory");
    let root = dir.path().canonicalize().expect("resolve test directory");
    let home = root.join("home");
    let source = root.join("source");
    let skill = source.join("skills/review");
    fs::create_dir(&home).expect("create test home");
    fs::create_dir_all(&skill).expect("create source skill");
    fs::write(source.join("AGENTS.md"), "# Instructions\n").expect("write source instructions");
    fs::write(skill.join("SKILL.md"), "# Review\n").expect("write source skill");

    let output = agg_command()
        .env_clear()
        .env("HOME", &home)
        .current_dir(&root)
        .args(["sync-harness", "source", "codex"])
        .output()
        .expect("run sync-harness command");

    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(
        fs::read_link(home.join(".codex/AGENTS.md")).expect("read instructions link"),
        source.join("AGENTS.md"),
    );
    assert_eq!(
        fs::read_link(home.join(".codex/skills/review")).expect("read skill link"),
        skill,
    );
}
