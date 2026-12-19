use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use jiff::Timestamp;
use rootcause::prelude::ResultExt;
use rootcause::report;
use serde::Serialize;
use ytil_agents::agent::session::Session;
use ytil_agents::agent::session::SessionKey;
use ytil_agents::agent::session_loader;

use crate::cmds::sessiol;
use crate::cmds::sessiol::RenderableSession;

pub fn run(
    args: &[String],
    home_dir: &Path,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> rootcause::Result<()> {
    let session_keys = match parse_json_session_keys(args) {
        Ok(session_keys) => session_keys,
        Err(error) => {
            writeln!(stderr, "{}", crate::cmds::Help::Sessiolj.text())?;

            return Err(error);
        }
    };

    let sessions = load_sorted_sessions_by_key(&session_keys)?;

    let rows = RenderableSession::from_sessions(sessions, home_dir)
        .into_iter()
        .map(|session| JsonSession::new(&session))
        .collect::<rootcause::Result<Vec<_>>>()?;

    writeln!(
        stdout,
        "{}",
        serde_json::to_string(&rows).context("failed to serialize sessions")?
    )?;

    Ok(())
}

fn parse_json_session_keys(args: &[String]) -> rootcause::Result<Vec<SessionKey>> {
    let mut session_keys = Vec::new();
    let mut args = args.iter();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--session" => {
                let Some(key) = args.next() else {
                    return Err(report!("Missing --session value"));
                };

                session_keys.push(key.parse()?);
            }
            unexpected => {
                return Err(report!("Unknown agg sessiolj arg").attach(format!("arg={unexpected}")));
            }
        }
    }

    if session_keys.is_empty() {
        return Err(report!("Pass at least one --session to agg sessiolj"));
    }

    session_keys.sort();
    session_keys.dedup();

    Ok(session_keys)
}

fn load_sorted_sessions_by_key(keys: &[SessionKey]) -> rootcause::Result<Vec<Session>> {
    let mut sessions = session_loader::load_sessions_by_key(keys)?;
    sessiol::sort_sessions(&mut sessions);

    Ok(sessions)
}

#[derive(Debug, Serialize)]
struct JsonSession {
    agent: &'static str,
    workspace: PathBuf,
    session_id: String,
    summary: String,
    display: String,
    search: String,
    updated_at: Timestamp,
    resume_program: String,
    resume_args: Vec<String>,
}

impl JsonSession {
    fn new(session: &RenderableSession) -> rootcause::Result<Self> {
        let display = session.plain_summary();
        let search = search_corpus(&display, &session.session.search_text);
        let (resume_program, resume_args) = session.session.build_resume_command()?;

        Ok(Self {
            agent: session.session.agent.name(),
            workspace: session.session.workspace.clone(),
            session_id: session.session.id.clone(),
            summary: session.session.name.clone(),
            display,
            search,
            updated_at: session.session.updated_at,
            resume_program: resume_program.to_string(),
            resume_args,
        })
    }
}

fn search_corpus(display_text: &str, hidden_search: &str) -> String {
    let visible_match_text = normalize_search(display_text);
    let hidden_search = normalize_search(hidden_search);

    if hidden_search.is_empty() || hidden_search == visible_match_text {
        visible_match_text
    } else {
        format!("{visible_match_text} {hidden_search}")
    }
}

fn normalize_search(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;
    use test_that::prelude::*;
    use ytil_agents::agent::Agent;

    use super::*;

    #[test]
    fn test_search_corpus_matches_agg_visible_plus_hidden_filtering() {
        let display = "cx  ~/repo   branch   session name  09/05/2026-10:00";
        let hidden = "first user prompt\nassistant reply";

        let search = search_corpus(display, hidden);

        assert_that!(
            search,
            eq("cx ~/repo branch session name 09/05/2026-10:00 first user prompt assistant reply")
        );
    }

    #[test]
    fn test_parse_json_session_keys_requires_at_least_one_session_key() {
        assert_that!(
            (parse_json_session_keys(&[])).map(|_| ()),
            err(displays_as(contains_substring(
                "Pass at least one --session to agg sessiolj"
            )))
        );
    }

    #[test]
    fn test_parse_json_session_keys_parses_and_dedupes_requested_session_keys() {
        assert_that!(
            parse_json_session_keys(&[
                String::from("--session"),
                String::from("codex:target"),
                String::from("--session"),
                String::from("codex:target"),
            ]),
            ok(eq([
                SessionKey::new(Agent::Codex, "target").expect("test value should be valid")
            ]))
        );
    }

    #[test]
    fn test_json_session_renders_plain_agg_summary_and_resume_command() {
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
            workspace: workspace.clone(),
            path: dir.path().join("session.jsonl"),
            created_at,
            updated_at,
        };

        let renderable_sessions = RenderableSession::from_sessions(vec![session], dir.path());
        let renderable = &renderable_sessions[0];

        assert_that!(
            JsonSession::new(renderable),
            ok(all!(
                result_of!(
                    |row: &JsonSession| row.display.as_str(),
                    starts_with("cx ~/repo fix issue")
                ),
                result_of!(
                    |row: &JsonSession| row.search.as_str(),
                    contains_substring("hidden prompt")
                ),
                result_of!(|row: &JsonSession| row.agent, eq("codex")),
                result_of!(|row: &JsonSession| &row.workspace, points_to(eq(workspace))),
                result_of!(|row: &JsonSession| row.session_id.as_str(), eq("session-id")),
                result_of!(|row: &JsonSession| row.summary.as_str(), eq("fix issue")),
                result_of!(|row: &JsonSession| row.updated_at, eq(updated_at)),
                result_of!(|row: &JsonSession| row.resume_program.as_str(), eq("codex")),
                result_of!(
                    |row: &JsonSession| row.resume_args.first().map(String::as_str),
                    eq(Some("resume"))
                ),
            ))
        );
    }
}
