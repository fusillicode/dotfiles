use std::env;
use std::path::Path;

/// Suppress idle prompt titles without using them as a source of pane metadata.
pub fn from_title(title: Option<&str>, cwd: &str) -> Option<String> {
    let title = title.map(str::trim).filter(|title| !title.is_empty())?;

    if ShellTitle::from_title(title) == ShellTitle::Shell
        || IgnoredTitle::from_title(title) == IgnoredTitle::Ignored
        || title == cwd
        || title == "~"
        || Path::new(cwd).file_name().is_some_and(|name| name == title)
        || title
            .strip_prefix("~/")
            .is_some_and(|rest| env::var_os("HOME").is_some_and(|home| Path::new(&home).join(rest) == Path::new(cwd)))
    {
        return None;
    }

    Some(cmd_title_label(title))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ShellTitle {
    Other,
    Shell,
}

impl ShellTitle {
    fn from_title(title: &str) -> Self {
        let Some(first_word) = title.split_whitespace().next() else {
            return Self::Shell;
        };

        let cmd = first_word.rsplit('/').next().unwrap_or(first_word);

        match cmd {
            "bash" | "fish" | "sh" | "zsh" => Self::Shell,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum IgnoredTitle {
    Ignored,
    Other,
}

impl IgnoredTitle {
    fn from_title(title: &str) -> Self {
        if title == "Pane" || title.starts_with("Pane ") {
            Self::Ignored
        } else {
            Self::Other
        }
    }
}

fn cmd_title_label(title: &str) -> String {
    let title = title.trim();
    let cmd_end = title.find(char::is_whitespace).unwrap_or(title.len());

    let Some(cmd) = title.get(..cmd_end) else {
        return title.to_owned();
    };

    if !(cmd.starts_with('/') || cmd.starts_with("~/")) {
        return title.to_owned();
    }

    let Some(cmd) = Path::new(cmd).file_name().and_then(|name| name.to_str()) else {
        return title.to_owned();
    };

    let args = title.get(cmd_end..).unwrap_or_default().trim();

    if args.is_empty() {
        cmd.to_owned()
    } else {
        format!("{cmd} {args}")
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use test_that::prelude::*;

    use super::*;

    #[rstest]
    #[case::alias("gst", "/muxr-test/project", Some("gst"))]
    #[case::cmd_with_args("cargo test", "/muxr-test/project", Some("cargo test"))]
    #[case::custom_cmd_with_args("demo process", "/muxr-test/project", Some("demo process"))]
    #[case::relative_cmd("./script.sh", "/muxr-test/project", Some("./script.sh"))]
    #[case::relative_cmd_with_args("../bin/demo process", "/muxr-test/project", Some("../bin/demo process"))]
    #[case::absolute_cmd_with_args("/no-such-bin/cargo test", "/muxr-test/project", Some("cargo test"))]
    #[case::home_cmd_with_args("~/bin/tool run", "/muxr-test/project", Some("tool run"))]
    #[case::absolute_shell("/no-such-bin/zsh", "/muxr-test/project", None)]
    #[case::shell_with_args("zsh -l", "/muxr-test/project", None)]
    #[case::matching_cwd("/muxr-test/project", "/muxr-test/project", None)]
    #[case::home_cwd("~", "/old/project", None)]
    #[case::other_directory("/tmp", "/muxr-test/project", Some("tmp"))]
    #[case::empty("", "/muxr-test/project", None)]
    #[case::default_pane_title("Pane 1", "/muxr-test/project", None)]
    #[case::cwd_basename("project", "/muxr-test/project", None)]
    fn test_classify_terminal_title_when_title_is_seen_returns_cmd_label(
        #[case] title: &str,
        #[case] cwd: &str,
        #[case] expected: Option<&str>,
    ) {
        let label = from_title(Some(title), cwd);

        assert_that!(label, eq(expected.map(ToOwned::to_owned)));
    }
}
