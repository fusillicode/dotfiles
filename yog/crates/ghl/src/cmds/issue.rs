//! Issue creation command.

use std::io::Write;

use owo_colors::OwoColorize;
use ytil_gh::issue;

/// Create a GitHub issue and develop it with an associated branch.
pub fn run(stdout: &mut impl Write) -> rootcause::Result<()> {
    let Some(issue_title) = ytil_tui::text_prompt("Issue title:")?.map(|x| x.trim().to_string()) else {
        return Ok(());
    };

    let Some(checkout_branch) = ytil_tui::yes_no_select("Checkout branch?")? else {
        return Ok(());
    };

    let created_issue = issue::create(&issue_title)?;

    writeln!(
        stdout,
        "\n{} number={} title={issue_title:?}",
        "Issue created".green().bold(),
        created_issue.issue_nr
    )?;

    let develop_output = issue::develop(&created_issue.issue_nr, checkout_branch)?;

    writeln!(
        stdout,
        "{} with name={:?}",
        "Branch created".green().bold(),
        develop_output.branch_name
    )?;

    Ok(())
}
