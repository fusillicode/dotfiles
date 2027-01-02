//! Link `AGENTS.md` from the supplied source dir to agent default locations under home:
//!
//! - `~/.codex/AGENTS.md`
//! - `~/.claude/CLAUDE.md`
//! - `~/.gemini/GEMINI.md`
//! - `~/.config/opencode/AGENTS.md`
//!
//! Require `shared/` and link it beside each linked instruction file.
//!
//! Cursor requires a generated rule at `~/.cursor/rules/agents.mdc` instead. Include
//! the `AGENTS.md` contents, its source dir, and `alwaysApply: true`.
//!
//! Overwrite a different regular rule file; preserve conflicting symlinks and dirs
//! as conflicts.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::path::PathBuf;

use rootcause::prelude::ResultExt;
use rootcause::report;
use ytil_agents::agent::Agent;

use crate::cmds::syncha::common;
use crate::cmds::syncha::common::SyncOutcome;

pub struct AgentsMd {
    path: PathBuf,
    shared: PathBuf,
}

impl AgentsMd {
    pub fn read_from(src_dir: &Path) -> rootcause::Result<Option<Self>> {
        let path = src_dir.join("AGENTS.md");

        match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(report!("Source AGENTS.md must be a file").attach(path.display().to_string())),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(report!(error).attach(path.display().to_string()).into()),
        }

        let shared = src_dir.join("shared");
        let metadata = fs::metadata(&shared)
            .attach_with(|| format!("cannot access required shared directory | path={}", shared.display()))?;
        if !metadata.is_dir() {
            return Err(report!("Required shared path must be a directory").attach(shared.display().to_string()));
        }

        Ok(Some(Self { path, shared }))
    }

    pub fn sync_for_agent(&self, agent: Agent, home: &Path) -> Vec<rootcause::Result<SyncOutcome>> {
        let destination = match target_for_agent(agent, home) {
            AgentsMdTarget::Symlink(destination) => destination,
            AgentsMdTarget::CursorRule(destination) => return vec![write_cursor_rule(&self.path, &destination)],
        };

        let existing_instructions = match common::existing_symlink_outcome(&self.path, &destination) {
            Ok(Some(conflict @ SyncOutcome::Conflict { .. })) => return vec![require_link(conflict, "instructions")],
            Err(error) => return vec![Err(error)],
            Ok(outcome) => outcome,
        };
        let shared = match self.link_shared(&destination.with_file_name("shared")) {
            Ok(outcome) => outcome,
            Err(error) => return vec![Err(error)],
        };
        let instructions = existing_instructions
            .map_or_else(|| common::create_symlink(&self.path, &destination), Ok)
            .and_then(|outcome| require_link(outcome, "instructions"));

        vec![Ok(shared), instructions]
    }

    fn link_shared(&self, destination: &Path) -> rootcause::Result<SyncOutcome> {
        // ACK:A Concurrent syncs creating the same shared link can make one run exit with AlreadyExists.
        // WHY: Local runs are serial, so the race cannot occur in this workflow.
        // WHY: Handling and testing concurrent creation would add maintenance solely for parallel runs.
        // IF: Syncs start running concurrently against the same home.
        require_link(
            common::create_symlink(&self.shared, destination)?,
            "required shared directory",
        )
    }
}

fn require_link(outcome: SyncOutcome, label: &str) -> rootcause::Result<SyncOutcome> {
    if let SyncOutcome::Conflict { destination, .. } = outcome {
        return Err(report!("Cannot link {label} because the destination already exists")
            .attach(destination.display().to_string()));
    }

    Ok(outcome)
}

enum AgentsMdTarget {
    Symlink(PathBuf),
    CursorRule(PathBuf),
}

fn target_for_agent(agent: Agent, home: &Path) -> AgentsMdTarget {
    let config_dir = common::agent_config_dir(home, agent);

    match agent {
        Agent::Claude => AgentsMdTarget::Symlink(config_dir.join("CLAUDE.md")),
        Agent::Codex | Agent::Opencode => AgentsMdTarget::Symlink(config_dir.join("AGENTS.md")),
        Agent::Gemini => AgentsMdTarget::Symlink(config_dir.join("GEMINI.md")),
        Agent::Cursor => AgentsMdTarget::CursorRule(config_dir.join("rules/agents.mdc")),
    }
}

fn write_cursor_rule(agents_md_path: &Path, destination: &Path) -> rootcause::Result<SyncOutcome> {
    let agents_md_contents = fs::read_to_string(agents_md_path)
        .attach_with(|| format!("cannot read AGENTS.md | path={}", agents_md_path.display()))?;

    let description = format!(
        "Personal defaults mirrored from {}; source is authoritative.",
        agents_md_path.display()
    );

    let description = serde_json::to_string(&description)?;
    let header = format!("---\ndescription: {description}\nalwaysApply: true\n---\n\n");

    let src_dir = agents_md_path
        .parent()
        .ok_or_else(|| report!("AGENTS.md has no parent dir"))?;

    let contents = format!(
        "{header}Use Cursor's native skill and subagent invocation syntax for the operations named in the source instructions.\n\
         Resolve relative instruction paths from `{}`.\n\n{agents_md_contents}",
        src_dir.display()
    );

    common::write_generated_file(&contents, destination, "Cursor rule")
}
