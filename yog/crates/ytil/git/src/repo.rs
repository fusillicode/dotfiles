use std::path::Path;
use std::path::PathBuf;

use git2::Repository;
use rootcause::option_ext::OptionExt;
use rootcause::prelude::ResultExt;

/// Discover the Git repository containing `path` by walking
/// parent directories upward until a repo root is found.
///
/// # Errors
/// - If the path is not inside a Git repository.
pub fn discover(path: &Path) -> rootcause::Result<Repository> {
    Ok(Repository::discover(path)
        .context("error discovering repo")
        .attach_with(|| format!("path={}", path.display()))?)
}

/// Absolute working tree root path for the repository (or worktree).
///
/// Uses [`Repository::workdir`] which returns the correct root for both regular
/// repositories and linked worktrees. Falls back to [`Repository::commondir`]
/// (with `.git` stripped) for bare repositories.
pub fn get_root(repo: &Repository) -> PathBuf {
    if let Some(workdir) = repo.workdir() {
        return workdir.to_path_buf();
    }

    // Bare repository: derive root from commondir.
    repo.commondir()
        .components()
        .filter(|c| c.as_os_str() != ".git")
        .collect()
}

/// Computes the relative path from the repository root to the given absolute path.
///
/// # Errors
/// - If the repository does not have a working directory (bare repository).
/// - If the provided path is not within the repository's working directory.
pub fn get_relative_path_to_repo(path: &Path, repo: &Repository) -> rootcause::Result<PathBuf> {
    let repo_workdir = repo
        .workdir()
        .context("error getting repository working directory")
        .attach_with(|| format!("repo={:?}", repo.path().display()))?;

    Ok(Path::new("/").join(path.strip_prefix(repo_workdir)?))
}

#[cfg(test)]
mod tests {
    use test_that::prelude::*;

    use super::*;

    #[test]
    fn test_discover_when_path_is_inside_repo_returns_repo() {
        let (_temp_dir, repo) = crate::tests::init_test_repo(None);
        let workdir = repo.workdir().unwrap();

        assert_that!(discover(workdir).map(|_| ()), ok(eq(())));
    }

    #[test]
    fn test_discover_when_path_is_not_a_repo_returns_error() {
        let temp_dir = tempfile::TempDir::new().unwrap();

        assert_that!(
            discover(temp_dir.path()).map_err(|err| err.to_string()).map(|_| ()),
            err(contains_substring("error discovering repo"))
        );
    }

    #[test]
    fn test_get_root_returns_workdir() {
        let (_temp_dir, repo) = crate::tests::init_test_repo(None);
        let root = get_root(&repo);

        assert_that!(root, eq(repo.workdir().unwrap()));
    }

    #[test]
    fn test_get_root_in_worktree_returns_worktree_path() {
        let (temp_dir, repo) = crate::tests::init_test_repo(None);

        let wt_dir = temp_dir.path().join("my_worktree");
        repo.worktree("my_worktree", &wt_dir, None).unwrap();

        let wt_repo = Repository::open(&wt_dir).unwrap();
        let root = get_root(&wt_repo);

        assert_that!(root, eq(wt_dir.canonicalize().unwrap()));
    }

    #[test]
    fn test_get_relative_path_to_repo_when_path_inside_repo_returns_rooted_relative() {
        let (_temp_dir, repo) = crate::tests::init_test_repo(None);
        let workdir = repo.workdir().unwrap();
        let file_path = workdir.join("src").join("main.rs");

        assert_that!(
            get_relative_path_to_repo(&file_path, &repo),
            ok(eq(PathBuf::from("/src/main.rs")))
        );
    }

    #[test]
    fn test_get_relative_path_to_repo_when_path_outside_repo_returns_error() {
        let (_temp_dir, repo) = crate::tests::init_test_repo(None);
        let outside_path = Path::new("/completely/different/path");

        assert_that!(get_relative_path_to_repo(outside_path, &repo), err(anything()));
    }
}
