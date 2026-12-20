use std::collections::HashMap;
use std::fmt::Display;
use std::fmt::Formatter;
use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;
use std::sync::Arc;

use jiff::Timestamp;
use owo_colors::OwoColorize;
use rootcause::prelude::ResultExt;
use rootcause::report;
use strum::EnumIter;
use strum::IntoEnumIterator;
use ytil_agents::agent::Agent;
use ytil_agents::agent::session::Session;
use ytil_agents::agent::session_loader;
use ytil_ext::path_ext::PathExt;
use ytil_ext::string_ext::StringExt as _;

mod delete;

pub fn run(home_dir: &Path, stdout: &mut impl Write) -> rootcause::Result<()> {
    let sessions = load_sorted_sessions()?;

    if sessions.is_empty() {
        writeln!(stdout, "No sessions")?;

        return Ok(());
    }

    let renderable_sessions = RenderableSession::from_sessions(sessions, home_dir);
    let searchable_sessions = SearchableSession::preload(renderable_sessions)?;

    let Some(selected) = ytil_tui::minimal_multi_select_with_raw_search(
        searchable_sessions,
        |entry| entry.renderable.to_string(),
        |entry| entry.renderable.preview(),
        |entry| Arc::clone(&entry.contents),
    )?
    else {
        writeln!(stdout, "No sessions selected")?;

        return Ok(());
    };

    let selected: Vec<_> = selected.into_iter().map(|entry| entry.renderable).collect();

    let Some(op) = ytil_tui::minimal_select::<Op>(Op::iter().collect())? else {
        writeln!(stdout, "No action selected")?;

        return Ok(());
    };

    match op {
        Op::Resume => ytil_tui::require_single(&selected, "sessions").and_then(launch_session),
        Op::Delete => delete::delete_selected_sessions(&selected, home_dir, stdout),
    }
}

#[cfg_attr(test, derive(Debug, Eq, PartialEq))]
pub(super) struct RenderableSession {
    pub(super) session: Session,
    branch: Option<String>,
    home_dir: PathBuf,
}

impl RenderableSession {
    #[cfg(test)]
    pub(super) const fn for_test(session: Session, home_dir: PathBuf) -> Self {
        Self {
            session,
            branch: None,
            home_dir,
        }
    }

    pub(super) fn from_sessions(sessions: Vec<Session>, home_dir: &Path) -> Vec<Self> {
        let mut timestamps_by_workspace = HashMap::<PathBuf, Vec<(usize, Timestamp)>>::new();

        for (index, session) in sessions.iter().enumerate() {
            timestamps_by_workspace
                .entry(session.workspace.clone())
                .or_default()
                .push((index, session.created_at));
        }

        let mut branches = vec![None; sessions.len()];

        for (workspace, timestamp_entries) in timestamps_by_workspace {
            let timestamps: Vec<Timestamp> = timestamp_entries.iter().map(|(_, timestamp)| *timestamp).collect();

            for ((index, _), branch) in timestamp_entries
                .into_iter()
                .zip(ytil_git::branch::get_at_many(&workspace, &timestamps))
            {
                if let Some(branch_slot) = branches.get_mut(index) {
                    *branch_slot = branch;
                }
            }
        }

        sessions
            .into_iter()
            .zip(branches)
            .map(|(session, branch)| Self {
                session,
                branch,
                home_dir: home_dir.to_path_buf(),
            })
            .collect()
    }

    pub(super) fn plain_summary(&self) -> String {
        let path_label = self.session.workspace.short_path(&self.home_dir);
        let session_name = self.session.name.trim_end_at_with(42, None);
        let updated_label = self.session.updated_at.strftime("%d/%m/%Y-%H:%M").to_string();
        let created_label = self.session.created_at.strftime("%d/%m/%Y-%H:%M").to_string();
        let agent = self.session.agent.short_name();

        self.branch().map_or_else(
            || {
                format!(
                    "{agent} {path_label}{} {session_name} {updated_label} {created_label}",
                    self.workspace_status()
                )
            },
            |branch| {
                format!(
                    "{agent} {path_label} {branch}{} {session_name} {updated_label} {created_label}",
                    self.workspace_status()
                )
            },
        )
    }

    fn can_resume(&self) -> bool {
        self.session.workspace.is_dir()
    }

    fn workspace_status(&self) -> &'static str {
        if self.can_resume() { "" } else { " [missing workspace]" }
    }

    fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }

    fn colored_agent_name(&self) -> String {
        match self.session.agent {
            Agent::Claude => self.session.agent.short_name().red().bold().to_string(),
            Agent::Codex => self.session.agent.short_name().green().bold().to_string(),
            Agent::Cursor => self.session.agent.short_name().bright_black().bold().to_string(),
            Agent::Gemini | Agent::Opencode => self.session.agent.short_name().bold().to_string(),
        }
    }

    fn preview(&self) -> String {
        let first_prompt = self.session.name.as_str();
        let last_prompt = self.session.last_user_prompt.as_deref().unwrap_or("N/A");
        let updated = self.session.updated_at.strftime("%d/%m/%Y-%H:%M");
        let created = self.session.created_at.strftime("%d/%m/%Y-%H:%M");

        format!(
            "\n{}\n{}\n{}\n\n{}\n\n{}",
            self.session.id.white().bold(),
            updated.blue(),
            created.blue(),
            first_prompt.white(),
            last_prompt.white()
        )
    }
}

impl Display for RenderableSession {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let agent_name = self.colored_agent_name();
        let path_label = self.session.workspace.short_path(&self.home_dir);
        let updated_label = self.session.updated_at.strftime("%d/%m/%Y-%H:%M").to_string();
        let created_label = self.session.created_at.strftime("%d/%m/%Y-%H:%M").to_string();

        if let Some(branch) = self.branch() {
            write!(
                f,
                "{agent_name} {} {} {} {}",
                path_label.cyan().bold(),
                branch.dimmed().bold(),
                updated_label.blue(),
                created_label.blue(),
            )
        } else {
            write!(
                f,
                "{agent_name} {} {} {}",
                path_label.cyan().bold(),
                updated_label.blue(),
                created_label.blue()
            )
        }
    }
}

pub(super) fn sort_sessions(sessions: &mut [Session]) {
    sessions.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.id.cmp(&b.id))
    });
}

#[cfg_attr(test, derive(Debug, Eq, PartialEq))]
struct SearchableSession {
    renderable: RenderableSession,
    contents: Arc<[String]>,
}

impl SearchableSession {
    fn preload(sessions: Vec<RenderableSession>) -> rootcause::Result<Vec<Self>> {
        sessions
            .into_iter()
            .map(|renderable| {
                let path = &renderable.session.path;

                let paths = if renderable.session.agent == Agent::Cursor {
                    [path.join("meta.json"), path.join("prompt_history.json")]
                        .into_iter()
                        .filter(|path| path.is_file())
                        .collect()
                } else {
                    vec![path.clone()]
                };

                let contents = paths
                    .into_iter()
                    .map(|path| -> rootcause::Result<String> {
                        Ok(fs::read_to_string(&path)
                            .context("failed to preload session file for search")
                            .attach_with(|| format!("path={}", path.display()))?)
                    })
                    .collect::<rootcause::Result<Vec<_>>>()?;

                Ok(Self {
                    renderable,
                    contents: contents.into(),
                })
            })
            .collect()
    }
}

fn load_sorted_sessions() -> rootcause::Result<Vec<Session>> {
    let mut sessions = Vec::new();
    sessions.extend(session_loader::load_sessions()?);
    sort_sessions(&mut sessions);

    Ok(sessions)
}

#[derive(Debug, EnumIter)]
enum Op {
    Resume,
    Delete,
}

impl Display for Op {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Resume => write!(f, "{}", "Resume".green().bold()),
            Self::Delete => write!(f, "{}", "Delete".red().bold()),
        }
    }
}

fn launch_session(session: &RenderableSession) -> rootcause::Result<()> {
    if !session.can_resume() {
        return Err(report!("Cannot resume session because its workspace is missing")
            .attach(format!("workspace={}", session.session.workspace.display()))
            .attach(format!("session_id={}", session.session.id)));
    }

    let session = &session.session;
    let (program, args) = session.build_resume_command()?;

    let mut cmd = Command::new(program);

    cmd.args(args)
        .current_dir(&session.workspace)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    #[cfg(unix)]
    {
        let error = cmd.exec();

        Err(report!("Failed to exec agent CLI")
            .attach(format!("error={error}"))
            .attach(format!("agent={}", session.agent.name()))
            .attach(format!("workspace={}", session.workspace.display()))
            .attach(format!("session_id={}", session.id)))
    }

    #[cfg(not(unix))]
    {
        let status = cmd
            .status()
            .context("failed to launch agent CLI")
            .attach_with(|| format!("agent={}", session.agent.name()))
            .attach_with(|| format!("workspace={}", session.workspace.display()))
            .attach_with(|| format!("session_id={}", session.id))?;

        if !status.success() {
            return Err(report!("Agent CLI exited with non-zero status")
                .attach_with(|| format!("agent={}", session.agent.name()))
                .attach_with(|| format!("workspace={}", session.workspace.display()))
                .attach_with(|| format!("session_id={}", session.id))
                .attach_with(|| format!("status={status}")));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use tempfile::tempdir;
    use test_that::prelude::*;

    use super::*;

    #[test]
    fn test_preload_when_file_has_unindexed_fields_preserves_complete_raw_snapshot() {
        let dir = tempdir().expect("tempdir should be created");
        let path = dir.path().join("session.jsonl");

        let raw = format!(
            r#"{{"unknown_tool_output":"{}late-token  café\n"}}"#,
            "x".repeat(300_000)
        );

        fs::write(&path, &raw).expect("raw file should be written");
        let session = preload_fixture(Agent::Codex, path.clone(), dir.path());

        let actual = SearchableSession::preload(vec![session]).expect("complete file should preload");
        fs::write(&path, "changed after preload").expect("source file should change");

        assert_eq!(
            actual,
            vec![SearchableSession {
                renderable: preload_fixture(Agent::Codex, path, dir.path()),
                contents: vec![raw].into(),
            }]
        );
    }

    #[rstest::rstest]
    #[case(false)]
    #[case(true)]
    fn test_preload_when_cursor_uses_sidecar_files_keeps_available_files_separate(#[case] has_history: bool) {
        let dir = tempdir().expect("tempdir should be created");
        let path = dir.path().join("cursor-session");
        fs::create_dir(&path).expect("session directory should be created");
        let metadata = r#"{"unknown":"metadata token"}"#.to_owned();
        let history = r#"["history token"]"#.to_owned();
        fs::write(path.join("meta.json"), &metadata).expect("metadata should be written");
        let mut contents = vec![metadata];

        if has_history {
            fs::write(path.join("prompt_history.json"), &history).expect("history should be written");
            contents.push(history);
        }

        let session = preload_fixture(Agent::Cursor, path.clone(), dir.path());

        let actual = SearchableSession::preload(vec![session]).expect("sidecars should preload");

        assert_eq!(
            actual,
            vec![SearchableSession {
                renderable: preload_fixture(Agent::Cursor, path, dir.path()),
                contents: contents.into(),
            }]
        );
    }

    #[rstest::rstest]
    #[case::missing(None)]
    #[case::invalid_utf8(Some(b"\xff".as_slice()))]
    fn test_preload_when_file_cannot_be_loaded_returns_path_diagnostic(#[case] bytes: Option<&[u8]>) {
        let dir = tempdir().expect("tempdir should be created");
        let path = dir.path().join("unreadable-session.jsonl");

        if let Some(bytes) = bytes {
            fs::write(&path, bytes).expect("invalid text file should be written");
        }

        let session = preload_fixture(Agent::Codex, path, dir.path());

        let error = SearchableSession::preload(vec![session]).expect_err("loading errors must propagate");

        assert_eq!(
            error.format_current_context().to_string(),
            "failed to preload session file for search"
        );
        assert!(format!("{error:?}").contains("unreadable-session.jsonl"));
    }

    #[test]
    fn test_sessiol_renders_listing_and_preview() {
        let dir = tempdir().expect("tempdir should be created");
        let workspace = dir.path().join("repo");
        std::fs::create_dir_all(&workspace).expect("workspace should be created");
        let created_at = Timestamp::from_second(1_700_000_000).expect("test timestamp should be valid");
        let updated_at = Timestamp::from_second(1_700_000_100).expect("test timestamp should be valid");

        let session = Session {
            id: "session-id".to_string(),
            agent: Agent::Codex,
            name: "fix issue".to_string(),
            last_user_prompt: Some("finish the fix".to_string()),
            search_text: "hidden prompt".to_string(),
            workspace,
            path: dir.path().join("session.jsonl"),
            created_at,
            updated_at,
        };

        let renderable_sessions = RenderableSession::from_sessions(vec![session], dir.path());

        assert_that!(renderable_sessions.len(), eq(1));

        let renderable = &renderable_sessions[0];

        assert_renderable_session_agg_listing(renderable);

        assert_that!(
            renderable.preview(),
            all!(
                contains_substring("session-id"),
                contains_substring("fix issue"),
                contains_substring("finish the fix")
            )
        );

        let cursor_preview = RenderableSession {
            session: Session {
                agent: Agent::Cursor,
                last_user_prompt: None,
                ..renderable.session.clone()
            },
            branch: None,
            home_dir: renderable.home_dir.clone(),
        }
        .preview();

        assert_that!(cursor_preview, all!(contains_substring("N/A")));

        let prompt = "x".repeat(43);

        let full_prompt_preview = RenderableSession {
            session: Session {
                name: prompt.clone(),
                last_user_prompt: Some(prompt.clone()),
                ..renderable.session.clone()
            },
            branch: None,
            home_dir: renderable.home_dir.clone(),
        }
        .preview();

        assert_that!(full_prompt_preview, all!(contains_substring(prompt)));
    }

    fn preload_fixture(agent: Agent, path: PathBuf, home: &Path) -> RenderableSession {
        let session = Session::new(
            agent,
            "session-id".to_owned(),
            home.join("workspace"),
            path,
            Some("summary-only".to_owned()),
            Timestamp::from_second(1).expect("valid timestamp"),
        );

        RenderableSession::for_test(session, home.to_path_buf())
    }

    fn assert_renderable_session_agg_listing(renderable: &RenderableSession) {
        let display = RenderableSession {
            session: renderable.session.clone(),
            branch: Some("main".to_string()),
            home_dir: renderable.home_dir.clone(),
        }
        .to_string();

        assert_that!(
            display,
            all!(
                contains_substring("cx"),
                contains_substring("main"),
                contains_substring("14/11/2023-22:15"),
                contains_substring("14/11/2023-22:13"),
                contains_substring("~/repo"),
                not(contains_substring("fix issue"))
            )
        );
    }
}
