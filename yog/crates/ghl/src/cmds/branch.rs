//! Issue branch creation command.

use std::fmt::Display;
use std::fmt::Formatter;
use std::io::Write;
use std::ops::Deref;

use owo_colors::OwoColorize;
use ytil_gh::issue;
use ytil_gh::issue::ListedIssue;

/// Interactively create a GitHub branch from a selected issue.
pub fn run(stdout: &mut impl Write) -> rootcause::Result<()> {
    let issues = issue::list()?;

    let Some(issue) = ytil_tui::minimal_select(issues.into_iter().map(RenderableListedIssue).collect())? else {
        return Ok(());
    };

    let Some(checkout_branch) = ytil_tui::yes_no_select("Checkout branch?")? else {
        return Ok(());
    };

    let develop_output = issue::develop(&issue.number.to_string(), checkout_branch)?;

    writeln!(
        stdout,
        "{} with name={:?}",
        "Branch created".green().bold(),
        develop_output.branch_name
    )?;

    Ok(())
}

struct RenderableListedIssue(pub ListedIssue);

impl Deref for RenderableListedIssue {
    type Target = ListedIssue;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Display for RenderableListedIssue {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            // The spacing before the title is required to align it with the first line.
            "{} {} {}",
            self.author.login.blue().bold(),
            self.updated_at.strftime("%d-%m-%Y %H:%M UTC"),
            self.title
        )
    }
}
