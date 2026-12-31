//! Resolve the formatting policy once, before any writes can change Git's rename detection.
//! Explicit paths and explicit rules override the default for existing files.
//!
//! Git selection covers the whole working tree, even from a subdirectory. It includes
//! untracked directories and skips unchanged, deleted, ignored and conflicted files,
//! symlinks and other non-regular files. Writes leave the index untouched.
//!
//! Each run detects renames independently. Formatting an unstaged move can reduce
//! similarity enough for the next run to treat it as new and apply all rules.
//! Staging the rename first preserves the original move in the index.
//!
//! Git selection includes `.rs` fixtures. To preserve deliberate formatting, store
//! fixtures as `.rs.in` and copy them to temporary `.rs` files in tests.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::path::PathBuf;

use git2::Repository;
use git2::Status;
use git2::StatusOptions;
use rootcause::prelude::ResultExt;
use rootcause::report;

use crate::cmds::rsl::rules::SelectedRules;

pub struct InputFile<'a> {
    pub path: PathBuf,
    pub rules: &'a SelectedRules,
}

pub enum InputFiles {
    Explicit(Vec<PathBuf>),
    Git(GitScope),
}

impl InputFiles {
    pub fn resolve(self, rules: &SelectedRules) -> rootcause::Result<Vec<InputFile<'_>>> {
        match self {
            Self::Explicit(paths) => Ok(paths.into_iter().map(|path| InputFile { path, rules }).collect()),
            Self::Git(scope) => git_files(scope, rules),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum GitScope {
    All,
    New,
}

fn git_files(scope: GitScope, rules: &SelectedRules) -> rootcause::Result<Vec<InputFile<'_>>> {
    let repository = Repository::discover(".").context("could not discover Git repository")?;

    let root = repository
        .workdir()
        .ok_or_else(|| report!("Git selection requires a working tree"))?;

    let mut options = StatusOptions::new();

    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false)
        .renames_head_to_index(true)
        .renames_index_to_workdir(true)
        .update_index(false);

    let statuses = repository
        .statuses(Some(&mut options))
        .context("could not read Git status")?;

    let mut files = Vec::new();

    for entry in &statuses {
        let status = entry.status();

        if status.contains(Status::CONFLICTED) {
            continue;
        }

        let is_new = status.intersects(Status::INDEX_NEW | Status::WT_NEW)
            && !status.intersects(Status::INDEX_DELETED | Status::INDEX_RENAMED | Status::WT_RENAMED);

        if scope == GitScope::New && !is_new {
            continue;
        }

        // Prefer the working-tree destination after renames; staged-only changes have no working-tree delta.
        let Some(delta) = entry.index_to_workdir().or_else(|| entry.head_to_index()) else {
            continue;
        };

        let file = delta.new_file();

        let Some(relative) = file.path() else {
            continue;
        };

        if relative.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }

        let path = root.join(relative);

        if !is_regular_file(&path)? {
            continue;
        }

        let rules = if !is_new && matches!(rules, SelectedRules::All) {
            &SelectedRules::Modified
        } else {
            rules
        };

        files.push(InputFile { path, rules });
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.dedup_by(|a, b| a.path == b.path);

    Ok(files)
}

fn is_regular_file(path: &Path) -> rootcause::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.file_type().is_file()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(report!("Could not inspect Git-selected Rust file")
            .attach(format!("path={}", path.display()))
            .attach(error)),
    }
}
