//! Interactive pull request listing and operations.

use std::fmt::Display;
use std::fmt::Formatter;
use std::io;
use std::io::Write;
use std::ops::Deref;
use std::str::FromStr;

use owo_colors::OwoColorize;
use rootcause::Report;
use rootcause::prelude::ResultExt;
use strum::EnumIter;
use ytil_gh::RepoViewField;
use ytil_gh::pr::IntoEnumIterator;
use ytil_gh::pr::PullRequest;
use ytil_gh::pr::PullRequestMergeState;
use ytil_sys::pico_args::Arguments;

/// List and optionally batch‑merge GitHub pull requests interactively.
///
/// # Errors
/// - Flag parsing fails (unknown flag, missing value, invalid [`PullRequestMergeState`]).
/// - GitHub CLI invocation fails (listing PRs via [`ytil_gh::pr::get`], approving via [`ytil_gh::pr::approve`], merging
///   via [`ytil_gh::pr::merge`], commenting via [`ytil_gh::pr::dependabot_rebase`]).
/// - TUI interaction fails (PR selection or operation selection).
pub fn run(mut pargs: Arguments, stdout: &mut impl Write, stderr: &mut impl Write) -> rootcause::Result<()> {
    let search_filter: Option<String> = match pargs.opt_value_from_str("--search") {
        Ok(search_filter) => search_filter,
        Err(error) => {
            writeln!(stderr, "{}", crate::cmds::Help::List.text())?;

            return Err(error.into());
        }
    };

    let merge_state = pargs
        .opt_value_from_fn("--merge-state", PullRequestMergeState::from_str)
        .attach_with(|| {
            format!(
                "accepted values are {:#?}",
                PullRequestMergeState::iter().collect::<Vec<_>>()
            )
        });

    let merge_state = match merge_state {
        Ok(merge_state) => merge_state,
        Err(error) => {
            writeln!(stderr, "{}", crate::cmds::Help::List.text())?;

            return Err(error.into());
        }
    };

    ytil_gh::log_into_github()?;
    let repo_name_with_owner = ytil_gh::get_repo_view_field(&RepoViewField::NameWithOwner)?;

    let params = format!(
        "search_filter={search_filter:?}{}",
        merge_state
            .map(|ms| format!("\nmerge_state={ms:?}"))
            .unwrap_or_default()
    );

    writeln!(
        stdout,
        "\n{}\n{}\n",
        "Search PRs by".cyan().bold(),
        params.white().bold()
    )?;

    let pull_requests = ytil_gh::pr::get(&repo_name_with_owner, search_filter.as_deref(), &|pr: &PullRequest| {
        if let Some(merge_state) = merge_state {
            return pr.merge_state == merge_state;
        }

        true
    })?;

    let renderable_prs: Vec<_> = pull_requests.into_iter().map(RenderablePullRequest).collect();

    if renderable_prs.is_empty() {
        writeln!(
            stdout,
            "{}\n{}",
            "No matching PRs found".yellow().bold(),
            params.white().bold()
        )?;

        return Ok(());
    }

    let Some(selected_prs) = ytil_tui::minimal_multi_select(renderable_prs, ToString::to_string, ToString::to_string)?
    else {
        writeln!(stdout, "No PRs selected")?;

        return Ok(());
    };

    let Some(selected_op) = ytil_tui::minimal_select::<SelectableOp>(SelectableOp::iter().collect())? else {
        writeln!(stdout, "No operation selected")?;

        return Ok(());
    };

    writeln!(stdout)?; // Cosmetic spacing.

    for pr in selected_prs.iter().map(Deref::deref) {
        selected_op.run(pr, stdout, stderr)?;
    }

    Ok(())
}

/// Newtype wrapper implementing colored [`Display`] for a [`PullRequest`].
///
/// Renders: `<number> <author.login> <colored-merge-state> <title>`.
/// Merge state receives a color to aid quick scanning.
pub struct RenderablePullRequest(pub PullRequest);

impl Deref for RenderablePullRequest {
    type Target = PullRequest;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Display for RenderablePullRequest {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        // Write directly to the formatter, avoiding intermediate String allocations from .to_string()
        write!(
            f,
            "{} {} ",
            self.author.login.blue().bold(),
            self.updated_at.strftime("%d-%m-%Y %H:%M UTC")
        )?;

        match self.merge_state {
            PullRequestMergeState::Behind => write!(f, "{} ", "Behind".yellow().bold())?,
            PullRequestMergeState::Blocked => write!(f, "{} ", "Blocked".red())?,
            PullRequestMergeState::Clean => write!(f, "{} ", "Clean".green())?,
            PullRequestMergeState::Dirty => write!(f, "{} ", "Dirty".red().bold())?,
            PullRequestMergeState::Draft => write!(f, "{} ", "Draft".blue().bold())?,
            PullRequestMergeState::HasHooks => write!(f, "{} ", "HasHooks".magenta())?,
            PullRequestMergeState::Unknown => write!(f, "Unknown ")?,
            PullRequestMergeState::Unmergeable => write!(f, "{} ", "Unmergeable".red().bold())?,
            PullRequestMergeState::Unstable => write!(f, "{} ", "Unstable".magenta().bold())?,
        }

        write!(f, "{}", self.title)
    }
}

/// User-selectable high-level operations to apply to chosen PRs.
///
/// Encapsulates composite actions presented in the TUI. Separate from [`Op`]
/// which models the underlying atomic steps and reporting. Expanding this enum
/// only affects menu construction / selection logic.
#[derive(EnumIter)]
enum SelectableOp {
    Approve,
    ApproveAndMerge,
    DependabotRebase,
    EnableAutoMerge,
}

impl SelectableOp {
    fn run(&self, pr: &PullRequest, stdout: &mut impl Write, stderr: &mut impl Write) -> io::Result<()> {
        let (op, result) = match self {
            Self::Approve | Self::ApproveAndMerge => (Op::Approve, ytil_gh::pr::approve(pr.number)),
            Self::DependabotRebase => (Op::DependabotRebase, ytil_gh::pr::dependabot_rebase(pr.number)),
            Self::EnableAutoMerge => (Op::EnableAutoMerge, ytil_gh::pr::enable_auto_merge(pr.number)),
        };

        let succeeded = op.report(pr, result, stdout, stderr)?;

        if succeeded && matches!(self, Self::ApproveAndMerge) {
            Op::Merge.report(pr, ytil_gh::pr::merge(pr.number), stdout, stderr)?;
        }

        Ok(())
    }
}

impl Display for SelectableOp {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Approve => write!(f, "{}", "Approve".green().bold()),
            Self::ApproveAndMerge => write!(f, "{}", "Approve & Merge".green().bold()),
            Self::DependabotRebase => write!(f, "{}", "Dependabot Rebase".blue().bold()),
            Self::EnableAutoMerge => write!(f, "{}", "Enable auto-merge".magenta().bold()),
        }
    }
}

/// Atomic pull request operations executed by `ghl`.
///
/// Represents each discrete action the tool can perform against a selected
/// pull request. Higher‑level composite choices in the TUI (see [`SelectableOp`])
/// sequence these as needed. Centralizing variants here keeps reporting logic
/// (`report`, `report_ok`, `report_error`) uniform and extensible.
///
/// # Variants
/// - `Approve` Submit an approving review via [`ytil_gh::pr::approve`] (`gh pr review --approve`).
/// - `Merge` Perform the administrative squash merge via [`ytil_gh::pr::merge`] (`gh pr merge --admin --squash`).
/// - `DependabotRebase` Post the `@dependabot rebase` comment via [`ytil_gh::pr::dependabot_rebase`] to request an
///   updated rebase for a Dependabot PR.
/// - `EnableAutoMerge` Schedule automatic merge via [`ytil_gh::pr::enable_auto_merge`] (rebase) once requirements
///   satisfied.
enum Op {
    Approve,
    Merge,
    DependabotRebase,
    EnableAutoMerge,
}

impl Op {
    /// Report the operation and return whether it succeeded.
    fn report(
        &self,
        pr: &PullRequest,
        result: rootcause::Result<()>,
        stdout: &mut impl Write,
        stderr: &mut impl Write,
    ) -> io::Result<bool> {
        match result {
            Ok(()) => {
                self.report_ok(pr, stdout)?;

                Ok(true)
            }
            Err(error) => {
                self.report_error(pr, &error, stderr)?;

                Ok(false)
            }
        }
    }

    /// Emit a success line for the completed operation.
    fn report_ok(&self, pr: &PullRequest, stdout: &mut impl Write) -> io::Result<()> {
        let msg = match self {
            Self::Approve => "Approved",
            Self::Merge => "Merged",
            Self::DependabotRebase => "Dependabot rebased",
            Self::EnableAutoMerge => "Auto-merge enabled",
        };

        writeln!(stdout, "{} {}", format!("{msg} PR").green().bold(), format_pr(pr))
    }

    /// Emit a structured error report for a failed operation.
    fn report_error(&self, pr: &PullRequest, error: &Report, stderr: &mut impl Write) -> io::Result<()> {
        let msg = match self {
            Self::Approve => "approving",
            Self::Merge => "merging",
            Self::DependabotRebase => "triggering dependabot rebase",
            Self::EnableAutoMerge => "enabling auto-merge",
        };

        writeln!(
            stderr,
            "{} {} error=\n{}",
            format!("Error {msg} PR").red(),
            format_pr(pr),
            format!("{error:#?}").red()
        )
    }
}

/// Format concise identifying PR fields for log / status lines.
fn format_pr(pr: &PullRequest) -> String {
    format!(
        "{}{:?} {}{:?} {}{:?}",
        "number=".white().bold(),
        pr.number,
        "title=".white().bold(),
        pr.title,
        "author=",
        pr.author,
    )
}
