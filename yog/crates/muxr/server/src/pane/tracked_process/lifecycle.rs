//! How one agent's signals become a pane indicator.
//!
//! Apply reports in arrival order, even when the UI combines several updates into one redraw.
//! The next redraw shows the current state. A question resolved before that redraw leaves
//! no delayed reminder.
//!
//! # Focus and completion
//!
//! Working shows `Busy`. A new block, completion or error shows `Unseen` when unfocused
//! and `Seen` when focused. Focus acknowledges all pending requests in this pane, including
//! any hidden by a child dialog. Leaving the pane, repeated reports and title animations
//! cannot rearm an acknowledged request.
//!
//! Keep unread results separate from the current phase. A native agent can send `done`
//! or `error` followed immediately by `idle`. The result stays unread until acknowledged,
//! work resumes or the state is cleared. For Cursor and Gemini, a transition from working
//! to ready supplies the completion signal. Further ready titles preserve its acknowledgement.
//!
//! # Native reports and recovery
//!
//! OSC 7501 reports without an `app` use the matched foreground identity. An explicit
//! `app` must match. For Claude Code, muxr accepts `claude` and `claude-code`.
//!
//! Codex and Claude Code can block on child dialogs while the root still reports work.
//! Blocked children take precedence until resolved. A nonblocking child report removes
//! that block without announcing completion. Clearing a child removes its whole subtree.
//! The last removal reveals the root with its original acknowledgement. To bound memory,
//! muxr ignores additional distinct blocks once 64 are pending until space opens up.
//! `OpenCode` already summarizes its sessions at the root, so child reports would duplicate alerts.
//!
//! A native OSC 133 prompt marker (`A` or `N`) clears work and blocks without inventing
//! a completion or acknowledging an unread result. A root clear or terminal reset clears
//! all records and returns a tracked pane to neutral.
use std::collections::HashMap;

use muxr_config::TrackedProcessId;
use muxr_core::TrackedProcessState;
use rio_vt::event::ProgramState;
use rio_vt::event::ProgramStatus;

use crate::terminal::AgentSignal;

const MAX_BLOCKED_CHILDREN: usize = 64;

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

#[derive(Debug, Default)]
pub(super) struct Lifecycle {
    phase: Phase,
    attention: Attention,
    blocked: HashMap<String, Attention>,
}

impl Lifecycle {
    pub(super) fn state(&self) -> TrackedProcessState {
        if !self.blocked.is_empty() {
            return if self.blocked.values().any(|a| *a == Attention::Unseen) {
                TrackedProcessState::Unseen
            } else {
                TrackedProcessState::Seen
            };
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
            AgentSignal::Title(title) => {
                let phase = match agent {
                    TrackedProcessId::Cursor => cursor_phase(&title),
                    TrackedProcessId::Gemini => gemini_phase(&title),
                    TrackedProcessId::Claude | TrackedProcessId::Codex | TrackedProcessId::Opencode => None,
                };
                if let Some(phase) = phase {
                    let next = if phase == Phase::Idle && matches!(self.phase, Phase::Working | Phase::Done) {
                        Phase::Done
                    } else {
                        phase
                    };
                    self.transition(next, focused);
                }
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

fn without_context(label: &str) -> &str {
    if let Some((text, context)) = label.strip_suffix(')').and_then(|s| s.rsplit_once(" ("))
        && !context.is_empty()
    {
        return text;
    }
    label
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

fn gemini_phase(title: &str) -> Option<Phase> {
    let label = title.trim_end();
    if label.strip_prefix("✦  ").is_some_and(|text| !text.is_empty()) {
        return Some(Phase::Working);
    }
    match without_context(label) {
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
    #[case::empty_context("chat - ✅ Ready ()", None)]
    #[case::no_icon("chat - Working", None)]
    fn test_cursor_phase_when_suffix_varies_requires_known_status(
        #[case] title: &str,
        #[case] expected: Option<Phase>,
    ) {
        assert_eq!(cursor_phase(title), expected);
    }

    #[rstest::rstest]
    #[case::clock("⏲  Working… (repo)  ", Some(Phase::Working))]
    #[case::empty("✦  ", None)]
    #[case::plain("Action Required", None)]
    #[case::spacing("◇ Ready", None)]
    fn test_gemini_phase_when_title_varies_requires_glyph_and_spacing(
        #[case] title: &str,
        #[case] expected: Option<Phase>,
    ) {
        assert_eq!(gemini_phase(title), expected);
    }
}
