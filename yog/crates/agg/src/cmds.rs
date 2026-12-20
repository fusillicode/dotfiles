use std::ffi::OsString;
use std::io::Write;

use rootcause::Report;
use rootcause::report;
use ytil_sys::pico_args::Arguments;

use crate::cmds::tok::Opts;

pub mod arty;
pub mod brancho;
pub mod checku;
pub mod codexomp;
pub mod sessiol;
pub mod sessiolj;
pub mod syncha;
pub mod tok;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Help {
    Root,
    Arty,
    Brancho,
    Checku,
    Codexomp,
    Sessiol,
    Sessiolj,
    Syncha,
    Tok,
}

impl Help {
    pub fn from_args(args: &[OsString]) -> Self {
        match args.first().map(|arg| arg.to_string_lossy()).as_deref() {
            Some("sessiol") => Self::Sessiol,
            Some("sessiolj") => Self::Sessiolj,
            Some("codexomp") => Self::Codexomp,
            Some("arty") => Self::Arty,
            Some("brancho") => Self::Brancho,
            Some("checku") => Self::Checku,
            Some("syncha") => Self::Syncha,
            Some("tok") => Self::Tok,
            _ => Self::Root,
        }
    }

    pub const fn text(self) -> &'static str {
        match self {
            Self::Root => include_str!("../help.txt"),
            Self::Sessiol => include_str!("../help/sessiol/help.txt"),
            Self::Sessiolj => include_str!("../help/sessiolj/help.txt"),
            Self::Codexomp => include_str!("../help/codexomp/help.txt"),
            Self::Arty => include_str!("../help/arty/help.txt"),
            Self::Brancho => include_str!("../help/brancho/help.txt"),
            Self::Checku => include_str!("../help/checku/help.txt"),
            Self::Syncha => include_str!("../help/syncha/help.txt"),
            Self::Tok => include_str!("../help/tok/help.txt"),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Cmd {
    Help(Help),
    Sessiol,
    Sessiolj(Vec<String>),
    Codexomp,
    Arty(arty::Opts),
    Brancho(brancho::Opts),
    Checku(Vec<OsString>),
    Syncha(syncha::Opts),
    Tok(Opts),
}

impl Cmd {
    pub fn from_env(stderr: &mut impl Write) -> rootcause::Result<Self> {
        let args = Arguments::from_env();
        let help = Help::from_args(&args.clone().finish());
        let command = Self::try_from(args);

        if command.is_err() {
            writeln!(stderr, "{}", help.text())?;
        }

        command
    }
}

impl TryFrom<Arguments> for Cmd {
    type Error = Report;

    fn try_from(mut args: Arguments) -> Result<Self, Self::Error> {
        let raw_args = args.clone().finish();
        let handles_own_help = raw_args.first().is_some_and(|arg| arg == "arty" || arg == "checku");

        if !handles_own_help && args.contains("--help") {
            return Ok(Self::Help(Help::from_args(&args.finish())));
        }

        let Some(command) = args.subcommand()? else {
            return if args.finish().is_empty() {
                Ok(Self::Sessiol)
            } else {
                Err(report!("Unsupported agg command"))
            };
        };

        match command.as_str() {
            "sessiol" if raw_args.len() == 1 => Ok(Self::Sessiol),
            "sessiolj" => Ok(Self::Sessiolj(strings(args.finish()))),
            "codexomp" if raw_args.len() == 1 => Ok(Self::Codexomp),
            "arty" => match raw_args.as_slice() {
                [_, flag] if flag == "--help" => Ok(Self::Help(Help::Arty)),
                _ => Ok(Self::Arty(arty::Opts::try_from(args)?)),
            },
            "brancho" => Ok(Self::Brancho(brancho::Opts::try_from(args.finish())?)),
            "checku" => match raw_args.as_slice() {
                [_, flag] if flag == "--help" => Ok(Self::Help(Help::Checku)),
                _ => Ok(Self::Checku(args.finish())),
            },
            "syncha" => Ok(Self::Syncha(syncha::Opts::try_from(args.finish())?)),
            "tok" => Ok(Self::Tok(Opts::try_from(args.finish())?)),
            _ => Err(report!("Unsupported agg command")),
        }
    }
}

fn strings(args: Vec<OsString>) -> Vec<String> {
    args.into_iter().map(|arg| arg.to_string_lossy().into_owned()).collect()
}

#[cfg(test)]
mod tests {
    use test_that::prelude::*;
    use ytil_agents::agent::Agent;

    use super::*;
    use crate::cmds::tok::Input;

    #[rstest::rstest]
    #[case::bare(&[], Cmd::Sessiol)]
    #[case::sessiol(&["sessiol"], Cmd::Sessiol)]
    #[case::codexomp(&["codexomp"], Cmd::Codexomp)]
    #[case::sessiolj_help(&["sessiolj", "--help"], Cmd::Help(Help::Sessiolj))]
    #[case::arty_help(&["arty", "--help"], Cmd::Help(Help::Arty))]
    #[case::brancho_help(&["brancho", "--help"], Cmd::Help(Help::Brancho))]
    #[case::checku_help(&["checku", "--help"], Cmd::Help(Help::Checku))]
    #[case::syncha_help(&["syncha", "--help"], Cmd::Help(Help::Syncha))]
    #[case::tok_file(&["tok", "prompt.txt"], Cmd::Tok(Opts {
        encoding: "o200k_base".to_owned(),
        input: Input::File(std::path::PathBuf::from("prompt.txt")),
    }))]
    #[case::tok_text(&["tok", "--text", "hello"], Cmd::Tok(Opts {
        encoding: "o200k_base".to_owned(),
        input: Input::Text("hello".to_owned()),
    }))]
    #[case::tok_encoding(&["tok", "--encoding", "cl100k_base", "-"], Cmd::Tok(Opts {
        encoding: "cl100k_base".to_owned(),
        input: Input::Stdin,
    }))]
    fn test_parse_known_commands(#[case] args: &[&str], #[case] expected: Cmd) {
        assert_that!(parse(args), ok(eq(expected)));
    }

    #[test]
    fn test_parse_sessiolj_keeps_session_args() {
        assert_that!(
            parse(&["sessiolj", "--session", "codex:session-id"]),
            ok(eq(Cmd::Sessiolj(vec![
                "--session".to_owned(),
                "codex:session-id".to_owned()
            ])))
        );
    }

    #[rstest::rstest]
    #[case::unknown(&["unknown"])]
    #[case::unexpected_sessiol_arg(&["sessiol", "unexpected"])]
    #[case::unexpected_codexomp_arg(&["codexomp", "unexpected"])]
    fn test_parse_rejects_invalid_commands(#[case] args: &[&str]) {
        assert_that!(parse(args), err(anything()));
    }

    #[rstest::rstest]
    #[case::single("codex", vec![Agent::Codex])]
    #[case::all("claude,codex,cursor,gemini,opencode", vec![
        Agent::Claude,
        Agent::Codex,
        Agent::Cursor,
        Agent::Gemini,
        Agent::Opencode,
    ])]
    fn test_syncha_when_agents_are_supported_parses_arguments(#[case] agents: &str, #[case] expected: Vec<Agent>) {
        let args = ["syncha", "ai config", agents];

        let actual = parse(&args);

        assert_that!(
            actual,
            ok(eq(Cmd::Syncha(syncha::Opts {
                src_dir: std::path::PathBuf::from("ai config"),
                agents: expected,
            })))
        );
    }

    #[rstest::rstest]
    #[case::missing_all(&["syncha"])]
    #[case::missing_agents(&["syncha", "config"])]
    #[case::extra_argument(&["syncha", "config", "codex", "claude"])]
    #[case::empty_source(&["syncha", "", "codex"])]
    #[case::empty_agents(&["syncha", "config", ""])]
    #[case::unknown_agent(&["syncha", "config", "codex,unknown"])]
    #[case::empty_agent(&["syncha", "config", "codex,,claude"])]
    #[case::trailing_comma(&["syncha", "config", "codex,"])]
    fn test_syncha_when_arguments_are_invalid_rejects_command(#[case] args: &[&str]) {
        let actual = parse(args);

        assert_that!(actual, err(anything()));
    }

    #[rstest::rstest]
    #[case::root(&["--help"], Help::Root)]
    #[case::sessiolj(&["sessiolj", "--help"], Help::Sessiolj)]
    #[case::sessiol(&["sessiol", "--help"], Help::Sessiol)]
    #[case::codexomp(&["codexomp", "--help"], Help::Codexomp)]
    #[case::arty(&["arty", "--help"], Help::Arty)]
    #[case::checku(&["checku", "--help"], Help::Checku)]
    #[case::syncha(&["syncha", "--help"], Help::Syncha)]
    #[case::tok(&["tok", "--help"], Help::Tok)]
    #[case::brancho(&["brancho", "--help"], Help::Brancho)]
    fn test_help_selects_the_requested_command(#[case] args: &[&str], #[case] expected: Help) {
        let raw = args.iter().map(OsString::from).collect::<Vec<_>>();

        assert_that!(Help::from_args(&raw), eq(expected));
    }

    fn parse(args: &[&str]) -> rootcause::Result<Cmd> {
        Cmd::try_from(Arguments::from_vec(args.iter().map(OsString::from).collect()))
    }
}
