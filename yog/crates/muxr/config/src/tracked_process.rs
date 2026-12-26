//! Agent defaults, command matching, and pane labels.

/// Configured foreground processes and their labels.
#[derive(Clone, Debug)]
pub struct TrackedProcessConfig {
    pub processes: Vec<TrackedProcess>,
}

impl TrackedProcessConfig {
    /// Build the configured agents and their foreground matchers.
    ///
    /// # Errors
    /// The built-in matchers are infallible. The result preserves the existing constructor signature.
    pub fn new() -> rootcause::Result<Self> {
        Ok(Self {
            processes: vec![
                TrackedProcess {
                    id: TrackedProcessId::Claude,
                    label: "cl",
                    matchers: vec![
                        ProcessMatcher::ExactExecutable("claude"),
                        ProcessMatcher::ExactExecutable("claude-code"),
                        ProcessMatcher::PathContains("/claude/versions/"),
                    ],
                },
                TrackedProcess {
                    id: TrackedProcessId::Codex,
                    label: "cx",
                    matchers: vec![
                        ProcessMatcher::ExactExecutable("codex"),
                        ProcessMatcher::ExactExecutable("codex-aarch64-apple-darwin"),
                        ProcessMatcher::ExactExecutable("codex-x86_64-apple-darwin"),
                    ],
                },
                TrackedProcess {
                    id: TrackedProcessId::Cursor,
                    label: "cu",
                    matchers: vec![
                        ProcessMatcher::ExactExecutable("cursor"),
                        ProcessMatcher::ExactExecutable("cursor-agent"),
                        ProcessMatcher::ExecutableWithPathContains {
                            executable: "node",
                            path_contains: "/cursor-agent/versions/",
                        },
                    ],
                },
                TrackedProcess {
                    id: TrackedProcessId::Gemini,
                    label: "gm",
                    matchers: vec![ProcessMatcher::ExactExecutable("gemini")],
                },
                TrackedProcess {
                    id: TrackedProcessId::Opencode,
                    label: "oc",
                    matchers: vec![ProcessMatcher::ExactExecutable("opencode")],
                },
            ],
        })
    }
}

/// One foreground process class that can drive tab-bar dots and attention state.
#[derive(Clone, Debug)]
pub struct TrackedProcess {
    pub id: TrackedProcessId,
    pub label: &'static str,
    pub matchers: Vec<ProcessMatcher>,
}

impl TrackedProcess {
    /// Return true when any matcher identifies this tracked process.
    pub fn matches(&self, executable: &str, path: Option<&str>) -> bool {
        self.matchers.iter().any(|matcher| matcher.matches(executable, path))
    }
}

/// Stable ids for initially configured tracked processes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrackedProcessId {
    Claude,
    Codex,
    Cursor,
    Gemini,
    Opencode,
}

/// A foreground process matcher.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcessMatcher {
    ExactExecutable(&'static str),
    PathContains(&'static str),
    ExecutableWithPathContains {
        executable: &'static str,
        path_contains: &'static str,
    },
}

impl ProcessMatcher {
    /// Return true when this matcher identifies a foreground process.
    pub fn matches(self, executable: &str, path: Option<&str>) -> bool {
        match self {
            Self::ExactExecutable(expected) => executable == expected,
            Self::PathContains(needle) => path.is_some_and(|path| path.contains(needle)),
            Self::ExecutableWithPathContains {
                executable: expected,
                path_contains,
            } => executable == expected && path.is_some_and(|path| path.contains(path_contains)),
        }
    }
}

#[cfg(test)]
mod tests {
    use test_that::prelude::*;

    use super::*;
    use crate::MuxrConfig;

    #[rstest::rstest]
    #[case::claude("claude", None, TrackedProcessId::Claude, "cl")]
    #[case::claude_code("claude-code", None, TrackedProcessId::Claude, "cl")]
    #[case::claude_versioned_runtime(
        "node",
        Some("/Users/me/claude/versions/1.2.3/node"),
        TrackedProcessId::Claude,
        "cl"
    )]
    #[case::codex("codex", None, TrackedProcessId::Codex, "cx")]
    #[case::codex_aarch64("codex-aarch64-apple-darwin", None, TrackedProcessId::Codex, "cx")]
    #[case::cursor("cursor", None, TrackedProcessId::Cursor, "cu")]
    #[case::cursor_agent("cursor-agent", None, TrackedProcessId::Cursor, "cu")]
    #[case::cursor_versioned_runtime(
        "node",
        Some("/Users/me/cursor-agent/versions/1.2.3/node"),
        TrackedProcessId::Cursor,
        "cu"
    )]
    #[case::gemini("gemini", None, TrackedProcessId::Gemini, "gm")]
    #[case::opencode("opencode", None, TrackedProcessId::Opencode, "oc")]
    fn test_tracked_processes_when_command_matches_returns_process(
        #[case] executable: &str,
        #[case] path: Option<&str>,
        #[case] expected_id: TrackedProcessId,
        #[case] expected_label: &str,
    ) -> rootcause::Result<()> {
        let config = MuxrConfig::new()?;

        let process = config
            .tracked_process_for_cmd(executable, path)
            .ok_or_else(|| rootcause::report!("Expected tracked process"))?;

        test_that::assert_that!(process.id, eq(expected_id));
        test_that::assert_that!(process.label, eq(expected_label));

        Ok(())
    }

    #[rstest::rstest]
    #[case::rg_codex("rg-codex", None)]
    #[case::notcodex("notcodex", None)]
    #[case::plain_node("node", None)]
    #[case::node_without_cursor_runtime("node", Some("/usr/local/bin/node"))]
    fn test_tracked_processes_when_command_does_not_match_returns_none(
        #[case] executable: &str,
        #[case] path: Option<&str>,
    ) {
        let config = MuxrConfig::new().unwrap();

        test_that::assert_that!(config.tracked_process_for_cmd(executable, path).is_none(), eq(true));
    }
}
