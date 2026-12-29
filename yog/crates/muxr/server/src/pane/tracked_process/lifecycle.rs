//! Apply signals in order. Redraw only the latest state. Resolved questions leave no reminders.
//!
//! # Pane indicator
//!
//! | Event | Focused | Unfocused |
//! |---|---|---|
//! | Work starts or resumes | `Busy` | `Busy` |
//! | New block, completion or error | `Seen` | `Unseen` |
//! | Root clear or terminal reset | `Seen` | `Seen` |
//!
//! - **Focus** acknowledges every request in this pane, including hidden ones. Leaving, repeated reports and title
//!   animations never rearm them.
//! - **Completion** for Cursor and Gemini requires a working-to-ready transition. Repeated ready titles preserve
//!   acknowledgement.
//! - **Unread results** survive `idle` after `done` or `error` until focus, resumed work or reset.
//!
//! # Native agents
//!
//! OSC 7501 uses the foreground agent when `app` is absent. Otherwise it must match.
//! Claude Code accepts `claude` and `claude-code`.
//!
//! **Codex and Claude Code** give blocked children priority over the root.
//! `OpenCode` summarizes children at the root, so muxr ignores child reports to avoid duplicate alerts.
//!
//! | Event | Effect |
//! |---|---|
//! | Child stops blocking | Remove its block without announcing completion |
//! | Child `clear` | Remove its subtree |
//! | Last block removed | Restore root state and acknowledgement |
//! | 64 blocked children | Bound memory by ignoring new IDs until space opens |
//! | OSC 133 `A` or `N` | Clear work and blocks. Preserve unread results. No completion |
//! | Root `clear` or terminal reset | Drop all records |
use std::collections::HashMap;

use muxr_config::TrackedProcessId;
use muxr_core::TrackedProcessState;
use rio_vt::event::ProgramState;
use rio_vt::event::ProgramStatus;

use crate::terminal::AgentSignal;

const MAX_BLOCKED_CHILDREN: usize = 64;

#[derive(Debug, Default)]
pub(super) struct Lifecycle {
    phase: Phase,
    attention: Attention,
    blocked: HashMap<String, Attention>,
}

impl Lifecycle {
    pub(super) fn state(&self) -> TrackedProcessState {
        if self.blocked.values().any(|attention| *attention == Attention::Unseen) {
            return TrackedProcessState::Unseen;
        }

        if !self.blocked.is_empty() {
            return TrackedProcessState::Seen;
        }

        match (self.phase, self.attention) {
            (Phase::Working, _) => TrackedProcessState::Busy,
            (_, Attention::Unseen) => TrackedProcessState::Unseen,
            (_, Attention::Seen) => TrackedProcessState::Seen,
        }
    }

    pub(super) fn acknowledge(&mut self) {
        self.attention = Attention::Seen;

        for attention in self.blocked.values_mut() {
            *attention = Attention::Seen;
        }
    }

    pub(super) fn apply(&mut self, agent: TrackedProcessId, signal: AgentSignal, focused: bool) {
        match signal {
            AgentSignal::Reset => *self = Self::default(),
            AgentSignal::Status(report) => self.report(agent, report, focused),
            AgentSignal::Prompt => {
                if matches!(agent, TrackedProcessId::Cursor | TrackedProcessId::Gemini) {
                    return;
                }

                self.blocked.clear();

                if matches!(self.phase, Phase::Blocked | Phase::Working) {
                    *self = Self::default();
                }
            }
            // Only OSC 0 carries activity for Cursor and Gemini.
            AgentSignal::WindowTitle(_) => {}
            AgentSignal::Title(title) | AgentSignal::ActivityOnlyTitle(title) => {
                let phase = match agent {
                    TrackedProcessId::Cursor => cursor_phase(&title),
                    TrackedProcessId::Gemini => gemini_phase(&title),
                    TrackedProcessId::Claude | TrackedProcessId::Codex | TrackedProcessId::Opencode => None,
                };

                let Some(phase) = phase else {
                    return;
                };

                if phase == Phase::Idle && matches!(self.phase, Phase::Working | Phase::Done) {
                    self.transition(Phase::Done, focused);

                    return;
                }

                self.transition(phase, focused);
            }
        }
    }

    fn report(&mut self, agent: TrackedProcessId, report: ProgramStatus, focused: bool) {
        let matches = match agent {
            TrackedProcessId::Claude => matches!(report.app.as_deref(), None | Some("claude" | "claude-code")),
            TrackedProcessId::Codex => matches!(report.app.as_deref(), None | Some("codex")),
            TrackedProcessId::Opencode => matches!(report.app.as_deref(), None | Some("opencode")),
            TrackedProcessId::Cursor | TrackedProcessId::Gemini => false,
        };

        if !matches {
            return;
        }

        // Codex CLI 0.180.0 emits no OSC 7501 `blocked` for request_user_input_async.
        // An unfocused pane stays Busy until the turn ends and `done` requests attention.
        if let Some(id) = report.id {
            if agent != TrackedProcessId::Opencode {
                self.child(id, report.state, focused);
            }

            return;
        }

        let phase = match report.state {
            ProgramState::Idle => Phase::Idle,
            ProgramState::Working => Phase::Working,
            ProgramState::Blocked => Phase::Blocked,
            ProgramState::Done => Phase::Done,
            ProgramState::Error => Phase::Error,
            ProgramState::Clear => {
                *self = Self::default();

                return;
            }
        };

        self.transition(phase, focused);
    }

    fn transition(&mut self, next: Phase, focused: bool) {
        if self.phase == next {
            return;
        }

        self.attention = match next {
            Phase::Blocked | Phase::Done | Phase::Error => Attention::request(focused),
            // Producers can report idle before the user visits an unread result.
            Phase::Idle if matches!(self.phase, Phase::Done | Phase::Error) => self.attention,
            Phase::Idle | Phase::Working => Attention::Seen,
        };

        self.phase = next;
    }

    fn child(&mut self, id: String, state: ProgramState, focused: bool) {
        match state {
            ProgramState::Blocked => {
                if self.blocked.len() < MAX_BLOCKED_CHILDREN {
                    self.blocked.entry(id).or_insert_with(|| Attention::request(focused));
                }
            }
            ProgramState::Clear => self
                .blocked
                .retain(|key, _| key != &id && !key.strip_prefix(&id).is_some_and(|suffix| suffix.starts_with('/'))),
            ProgramState::Idle | ProgramState::Working | ProgramState::Done | ProgramState::Error => {
                self.blocked.remove(&id);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Phase {
    #[default]
    Idle,
    Working,
    Blocked,
    Done,
    Error,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Attention {
    #[default]
    Seen,
    Unseen,
}

impl Attention {
    const fn request(focused: bool) -> Self {
        if focused { Self::Seen } else { Self::Unseen }
    }
}

fn cursor_phase(title: &str) -> Option<Phase> {
    let (name, status) = without_context(title).rsplit_once(" - ")?;

    if name.trim().is_empty() {
        return None;
    }

    match status {
        "📤 Moving to cloud"
        | "📂 Loading conversation"
        | "🔄 Reconnecting"
        | "⌨️ Running shell command"
        | "🧭 Planning"
        | "📋 Queued"
        | "⏳ Working"
        | "⏳ Working ···"
        | "⏳ Working .··"
        | "⏳ Working ..·"
        | "⏳ Working ..." => Some(Phase::Working),
        "❓ Waiting for you" | "🔐 Waiting for confirmation" => Some(Phase::Blocked),
        "📝 Reviewing changes" | "✅ Ready" => Some(Phase::Idle),
        _ => None,
    }
}

fn without_context(label: &str) -> &str {
    let Some(body) = label.strip_suffix(')') else {
        return label;
    };

    // Match the outer suffix before looking for Cursor's chat separator.
    // Both the chat name and the worktree can contain " - " and parentheses.
    let mut depth = 0_usize;

    for (index, paren) in body.rmatch_indices(['(', ')']) {
        if paren == ")" {
            depth = depth.saturating_add(1);
            continue;
        }

        if depth > 0 {
            depth = depth.saturating_sub(1);
            continue;
        }

        let (prefix, context) = body.split_at(index);

        let Some(text) = prefix.strip_suffix(' ') else {
            break;
        };

        if context == "(" {
            return label;
        }

        return text;
    }

    // Keep accepting names with unmatched parentheses.
    body.rsplit_once(" (")
        .filter(|(_, context)| !context.is_empty())
        .map_or(label, |(text, _)| text)
}

fn gemini_phase(title: &str) -> Option<Phase> {
    let label = title.trim_end();

    if label.strip_prefix("✦  ").is_some_and(|text| !text.is_empty()) {
        return Some(Phase::Working);
    }

    // Gemini truncates the context before wrapping it, so inner parentheses can be unmatched.
    let status = label
        .strip_suffix(')')
        .and_then(|body| body.split_once(" ("))
        .filter(|(_, context)| !context.is_empty())
        .map_or(label, |(status, _)| status);

    match status {
        "⏲  Working…" => Some(Phase::Working),
        "✋  Action Required" => Some(Phase::Blocked),
        "◇  Ready" => Some(Phase::Idle),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[rstest::rstest]
    #[case::startup("chat - 📂 Loading conversation", Some(Phase::Working))]
    #[case::reconnect("chat - 🔄 Reconnecting", Some(Phase::Working))]
    #[case::shell("chat - ⌨️ Running shell command", Some(Phase::Working))]
    #[case::plan("chat - 🧭 Planning", Some(Phase::Working))]
    #[case::queue("chat - 📋 Queued", Some(Phase::Working))]
    #[case::transfer("chat - 📤 Moving to cloud", Some(Phase::Working))]
    #[case::worktree("a - b - ⏳ Working ··· (project - branch)", Some(Phase::Working))]
    #[case::animated("chat - ⏳ Working ..·", Some(Phase::Working))]
    #[case::dots("chat - ⏳ Working ...", Some(Phase::Working))]
    #[case::permission("chat - 🔐 Waiting for confirmation", Some(Phase::Blocked))]
    #[case::no_chat(" - ✅ Ready", None)]
    #[case::extra_text("chat - ✅ Ready soon", None)]
    #[case::unknown_status("chat - ✅ Ready (draft) - unknown (repo)", None)]
    #[case::empty_context("chat - ✅ Ready ()", None)]
    #[case::no_icon("chat - Working", None)]
    fn test_cursor_phase_when_suffix_varies_requires_known_status(
        #[case] title: &str,
        #[case] expected: Option<Phase>,
    ) {
        let phase = cursor_phase(title);

        assert_eq!(phase, expected);
    }

    #[rstest::rstest]
    #[case::clock("⏲  Working… (repo)  ", Some(Phase::Working))]
    #[case::unbalanced("◇  Ready (repo)copy)", Some(Phase::Idle))]
    #[case::truncated_work("⏲  Working… (project (long-name…)", Some(Phase::Working))]
    #[case::truncated_approval("✋  Action Required (project (long-name…)", Some(Phase::Blocked))]
    #[case::truncated_ready("◇  Ready (project (long-name…)", Some(Phase::Idle))]
    #[case::missing_close("◇  Ready (repo", None)]
    #[case::empty_context("◇  Ready ()", None)]
    #[case::extra_text("◇  Ready soon (repo)", None)]
    #[case::empty("✦  ", None)]
    #[case::plain("Action Required", None)]
    #[case::spacing("◇ Ready", None)]
    fn test_gemini_phase_when_title_varies_requires_glyph_and_spacing(
        #[case] title: &str,
        #[case] expected: Option<Phase>,
    ) {
        let phase = gemini_phase(title);

        assert_eq!(phase, expected);
    }
}
