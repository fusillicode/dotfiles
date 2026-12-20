//! Session management commands for `muxr`.

use std::fmt;
use std::io::Write;

use fmt::Formatter;
use muxr_client::SessionDeleteOutcome;
use muxr_core::SessionName;
use owo_colors::OwoColorize;
use rootcause::report;
use strum::EnumIter;
use strum::IntoEnumIterator;

use crate::cmds::start;

pub fn run(stdout: &mut impl Write, stderr: &mut impl Write) -> rootcause::Result<()> {
    let sessions = muxr_client::list_sessions()?;

    if sessions.is_empty() {
        start::run(&SessionName::default_name()?, None)?;

        return Ok(());
    }

    let Some(selected) = ytil_tui::minimal_multi_select(
        sessions,
        muxr_client::ListedSession::display_text,
        muxr_client::ListedSession::search_text,
    )?
    else {
        writeln!(stdout, "No sessions selected")?;

        return Ok(());
    };

    let Some(action) = ytil_tui::minimal_select::<SessionAction>(SessionAction::iter().collect())? else {
        writeln!(stdout, "No action selected")?;

        return Ok(());
    };

    let sessions = selected
        .iter()
        .map(|session| session.name().clone())
        .collect::<Vec<_>>();

    execute_session_action(action, &sessions, stdout, stderr)
}

#[derive(Clone, Copy, Debug, EnumIter, Eq, PartialEq)]
enum SessionAction {
    Attach,
    Delete,
}

impl fmt::Display for SessionAction {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Attach => write!(f, "{}", "Attach".green().bold()),
            Self::Delete => write!(f, "{}", "Delete".red().bold()),
        }
    }
}

fn execute_session_action(
    action: SessionAction,
    selected: &[SessionName],
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> rootcause::Result<()> {
    match action {
        SessionAction::Attach => {
            let session = ytil_tui::require_single(selected, "sessions")?;

            start::run(session, None)
        }
        SessionAction::Delete => delete_selected_sessions(selected, muxr_client::delete_session, stdout, stderr),
    }
}

fn delete_selected_sessions<F>(
    selected: &[SessionName],
    mut delete_session: F,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> rootcause::Result<()>
where
    F: FnMut(&SessionName) -> rootcause::Result<SessionDeleteOutcome>,
{
    let mut failures = Vec::new();

    for session in selected {
        match delete_session(session) {
            Ok(outcome) => writeln!(stdout, "{}", self::delete_session_message(session, outcome))?,
            Err(error) => {
                // Batch delete must attempt every selected session so one corrupt entry cannot block cleanup.
                writeln!(stderr, "{}", self::delete_session_failure_message(session, &error))?;
                failures.push(format!("{session}: {error}"));
            }
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(report!("Failed to delete selected muxr sessions").attach(failures.join("\n")))
    }
}

fn delete_session_message(session: &SessionName, outcome: SessionDeleteOutcome) -> String {
    let deleted = format!("{}", "Deleted".red().bold());

    match outcome {
        SessionDeleteOutcome::LiveDeleted => {
            format!("{deleted} {session}; stopped live server and removed state")
        }
        SessionDeleteOutcome::LiveVanishedForced => {
            format!("{deleted} {session}; live server vanished, force-removed selected session files")
        }
        SessionDeleteOutcome::StoppedRemoved => {
            format!("{deleted} {session}; removed stopped session state")
        }
        SessionDeleteOutcome::UnknownForced => {
            format!("{deleted} {session}; force-removed unknown session files")
        }
    }
}

fn delete_session_failure_message(session: &SessionName, error: impl fmt::Display) -> String {
    let failed = format!("{}", "Failed".red().bold());

    format!("{failed} to delete session {session}: {error}")
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use test_that::prelude::*;

    use super::*;

    #[rstest]
    #[case::attach(SessionAction::Attach, format!("{}", "Attach".green().bold()))]
    #[case::delete(SessionAction::Delete, format!("{}", "Delete".red().bold()))]
    fn test_session_action_display_when_action_varies_matches_zj_style(
        #[case] action: SessionAction,
        #[case] expected: String,
    ) {
        assert_that!(action.to_string(), eq(expected));
    }

    #[test]
    fn test_delete_selected_sessions_when_one_delete_fails_still_attempts_all() -> rootcause::Result<()> {
        let selected = ["ok", "bad", "later"]
            .into_iter()
            .map(str::parse)
            .collect::<rootcause::Result<Vec<SessionName>>>()?;

        let mut attempted = Vec::new();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let result = delete_selected_sessions(
            &selected,
            |session| {
                attempted.push(session.to_string());

                if session.as_ref() == "bad" {
                    Err(report!("Delete failed"))
                } else {
                    Ok(muxr_client::SessionDeleteOutcome::StoppedRemoved)
                }
            },
            &mut stdout,
            &mut stderr,
        );

        assert_that!(result, err(anything()));
        assert_that!(attempted, eq(vec!["ok", "bad", "later"]));

        let stdout = String::from_utf8(stdout)?;
        let stderr = String::from_utf8(stderr)?;
        let deleted = format!("{}", "Deleted".red().bold());

        assert_that!(
            stdout,
            eq(format!(
                "{deleted} ok; removed stopped session state\n{deleted} later; removed stopped session state\n"
            ))
        );
        assert_that!(stderr, contains_substring("to delete session bad:"));
        assert_that!(stderr, contains_substring("Delete failed"));

        Ok(())
    }

    #[test]
    fn test_execute_session_action_when_attach_has_multiple_sessions_returns_error() -> rootcause::Result<()> {
        let sessions = vec![listed_session("work")?, listed_session("notes")?];

        let error = execute_session_action(SessionAction::Attach, &sessions, &mut Vec::new(), &mut Vec::new())
            .expect_err("expected attach multi-selection error");

        assert_that!(error.to_string(), contains_substring("Expected exactly one selection"));

        Ok(())
    }

    #[rstest]
    #[case::live_deleted(
        muxr_client::SessionDeleteOutcome::LiveDeleted,
        format!("{} work; stopped live server and removed state", "Deleted".red().bold())
    )]
    #[case::live_vanished_forced(
        muxr_client::SessionDeleteOutcome::LiveVanishedForced,
        format!("{} work; live server vanished, force-removed selected session files", "Deleted".red().bold())
    )]
    #[case::stopped_removed(
        muxr_client::SessionDeleteOutcome::StoppedRemoved,
        format!("{} work; removed stopped session state", "Deleted".red().bold())
    )]
    #[case::unknown_forced(
        muxr_client::SessionDeleteOutcome::UnknownForced,
        format!("{} work; force-removed unknown session files", "Deleted".red().bold())
    )]
    fn test_delete_session_message_when_outcome_varies_reports_behavior(
        #[case] outcome: muxr_client::SessionDeleteOutcome,
        #[case] expected: String,
    ) -> rootcause::Result<()> {
        assert_that!(delete_session_message(&listed_session("work")?, outcome), eq(expected));

        Ok(())
    }

    #[test]
    fn test_delete_session_failure_message_colors_failure_prefix() -> rootcause::Result<()> {
        let error = report!("Delete failed");
        let message = delete_session_failure_message(&listed_session("work")?, &error);

        assert_that!(
            message,
            starts_with(format!("{} to delete session work:", "Failed".red().bold()))
        );
        assert_that!(message, contains_substring("Delete failed"));

        Ok(())
    }

    fn listed_session(raw: &str) -> rootcause::Result<SessionName> {
        raw.parse()
    }
}
