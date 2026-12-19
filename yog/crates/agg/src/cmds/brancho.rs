use std::ffi::OsString;
use std::io::Write;

use git2::Branch;
use git2::ErrorCode;
use rootcause::Report;
use rootcause::prelude::ResultExt;
use rootcause::report;
use strum::VariantNames;
use ytil_git::Repository;
use ytil_sys::pico_args::Arguments;

#[derive(Debug, Eq, PartialEq)]
pub struct Opts {
    branch_type: BranchType,
    description: String,
    ticket: Option<Ticket>,
}

impl Opts {
    fn branch_name(&self) -> String {
        let branch_type = &self.branch_type;

        let slug = self
            .description
            .split(|character: char| !character.is_ascii_alphanumeric())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("-")
            .to_ascii_lowercase();

        self.ticket.as_ref().map_or_else(
            || format!("{branch_type}/{slug}"),
            |Ticket(ticket)| format!("{branch_type}/{ticket}-{slug}"),
        )
    }
}

impl TryFrom<Vec<OsString>> for Opts {
    type Error = Report;

    fn try_from(raw: Vec<OsString>) -> Result<Self, Self::Error> {
        let mut args = Arguments::from_vec(raw);
        let ticket = args.opt_value_from_str::<_, String>("--ticket")?;

        let [branch_type, description]: [OsString; 2] = args
            .finish()
            .try_into()
            .map_err(|_| report!("agg brancho requires a type and one description"))?;

        let branch_type = branch_type
            .into_string()
            .map_err(|_| report!("branch type must be UTF-8"))?;

        let description = description
            .into_string()
            .map_err(|_| report!("branch description must be UTF-8"))?;

        if description.starts_with("--") {
            return Err(report!("unknown agg brancho option").attach(format!("option={description:?}")));
        }

        let branch_type = branch_type.parse::<BranchType>().map_err(|_| {
            report!("invalid branch type")
                .attach(format!("type={branch_type:?}"))
                .attach(format!("allowed types: {}", BranchType::VARIANTS.join(", ")))
        })?;

        let ticket = ticket.map(Ticket::try_from).transpose()?;

        if !description.as_bytes().iter().any(u8::is_ascii_alphanumeric) {
            return Err(report!(
                "empty branch slug: include ASCII letters or digits in the description"
            ));
        }

        Ok(Self {
            branch_type,
            description,
            ticket,
        })
    }
}

pub fn run(opts: &Opts, stdout: &mut impl Write) -> rootcause::Result<()> {
    let name = opts.branch_name();

    if !Branch::name_is_valid(&name).context("cannot validate Git branch name")? {
        return Err(report!("invalid Git branch name").attach(format!("branch={name:?}")));
    }

    // Use git2 to check the refs already on disk and keep this preflight independent
    // of the Git executable. Refs can change between commands, so branch creation
    // makes the final availability check.
    let repository = Repository::open_from_env().context("cannot open Git repository with libgit2")?;
    check_collisions(&repository, &name)?;
    writeln!(stdout, "{name}")?;

    Ok(())
}

#[derive(Debug, strum::Display, strum::EnumString, Eq, PartialEq, strum::VariantNames)]
#[strum(serialize_all = "lowercase")]
enum BranchType {
    Build,
    Chore,
    Ci,
    Docs,
    Feat,
    Feature,
    Fix,
    Perf,
    Refactor,
    Revert,
    Style,
    Test,
}

#[derive(Debug, Eq, PartialEq)]
struct Ticket(String);

impl TryFrom<String> for Ticket {
    type Error = Report;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let valid = value.rsplit_once('-').is_some_and(|(prefix, number)| {
            !prefix.is_empty() && !number.is_empty() && number.as_bytes().iter().all(u8::is_ascii_digit)
        });

        if !valid {
            return Err(report!("invalid branch ticket: expected <non-empty prefix>-<digits>")
                .attach(format!("ticket={value:?}")));
        }

        Ok(Self(value))
    }
}

fn check_collisions(repository: &Repository, name: &str) -> rootcause::Result<()> {
    let remotes = repository.remotes().context("cannot read configured Git remotes")?;

    for reference in repository.references().context("cannot enumerate Git refs")? {
        let reference = reference.context("cannot read Git ref")?;
        // A non-UTF-8 ref can still block a valid name through a shared path prefix.
        let reference_name = reference.name_bytes();

        let branch = reference_name.strip_prefix(b"refs/heads/").or_else(|| {
            let tracking = reference_name.strip_prefix(b"refs/remotes/")?;

            // A configured remote name can itself contain slashes.
            remotes
                .iter_bytes()
                .filter_map(|remote| tracking.strip_prefix(remote)?.strip_prefix(b"/"))
                .min_by_key(|branch| branch.len())
                .or_else(|| tracking.splitn(2, |&byte| byte == b'/').nth(1))
        });

        if branch.is_some_and(|branch| names_conflict(branch, name.as_bytes())) {
            return Err(collision(name, &String::from_utf8_lossy(reference_name)));
        }
    }

    // Looking up the proposed spelling also finds loose refs that the filesystem aliases.
    let local_ref = format!("refs/heads/{name}");

    match repository.find_reference(&local_ref) {
        Ok(_) => Err(collision(name, &local_ref)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(error).context("cannot check local Git ref")?,
    }
}

fn collision(name: &str, reference: &str) -> Report {
    report!("branch name collision: try a more descriptive name without a numeric suffix")
        .attach(format!("branch={name:?}"))
        .attach(format!("conflicting ref={reference:?}"))
}

fn names_conflict(existing: &[u8], proposed: &[u8]) -> bool {
    existing == proposed
        || existing
            .strip_prefix(proposed)
            .is_some_and(|suffix| suffix.starts_with(b"/"))
        || proposed
            .strip_prefix(existing)
            .is_some_and(|suffix| suffix.starts_with(b"/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_opts_when_args_include_a_ticket_preserves_the_cli_values() {
        let args = Vec::from(["feat", "Add This to That", "--ticket", "PRJ-42"].map(OsString::from));

        let opts = Opts::try_from(args).expect("parse brancho options");

        assert_eq!(
            opts,
            Opts {
                branch_type: BranchType::Feat,
                description: "Add This to That".to_owned(),
                ticket: Some(Ticket("PRJ-42".to_owned())),
            },
        );
    }
}
