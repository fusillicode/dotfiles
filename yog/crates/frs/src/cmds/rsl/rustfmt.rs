//! Run the file's toolchain and configuration without following child modules.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use rootcause::report;

pub struct Scopes {
    overrides: Option<Vec<PathBuf>>,
}

impl Scopes {
    pub fn new<'a>(mut paths: impl Iterator<Item = &'a Path>) -> Self {
        let first = paths.next().and_then(Path::parent);

        if paths.all(|path| path.parent() == first) {
            return Self { overrides: None };
        }

        let overrides = Command::new("rustup")
            .args(["override", "list"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .and_then(|list| parse_overrides(&list));

        Self { overrides }
    }

    pub fn root<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        const MARKERS: [&str; 4] = ["rustfmt.toml", ".rustfmt.toml", "rust-toolchain.toml", "rust-toolchain"];

        // Without override information only files in the same directory can safely share a process.
        let Some(overrides) = &self.overrides else {
            return path.parent();
        };

        // The nearest boundary also fixes every inherited setting above it.
        path.ancestors().skip(1).find(|directory| {
            overrides.iter().any(|root| root == directory) || MARKERS.iter().any(|name| directory.join(name).is_file())
        })
    }
}

// Git selection can exceed the OS argument limit before rustfmt even starts.
// Budget each argument at the longest path plus its separator, leaving room for flags and the environment.
pub fn batch_capacity<'a>(paths: impl Iterator<Item = &'a Path>) -> usize {
    const PATH_BUDGET: usize = if cfg!(windows) { 24 * 1024 } else { 128 * 1024 };

    let longest = paths.map(|path| path.as_os_str().len()).max().unwrap_or_default();

    PATH_BUDGET.checked_div(longest.saturating_add(1)).unwrap_or(1).max(1)
}

pub fn format<'a>(mut paths: impl Iterator<Item = &'a Path>, edition: Option<&str>) -> rootcause::Result<()> {
    let Some(path) = paths.next() else {
        return Ok(());
    };

    let directory = path.parent().ok_or_else(|| report!("Missing Rust source directory"))?;
    let mut command = Command::new("rustfmt");

    // ACK:A Rustfmt can silently rebind a macro by sorting modules that use inner `macro_use`.
    // WHY: Yog has no such inner attributes. A direct `#[macro_use]` protects the tested ordering,
    // and disabling rustfmt's module sorting would disrupt ordinary formatting.
    // IF: Yog needs an inner `macro_use` in a sorted group of module declarations.
    command.current_dir(directory).args(["--config", "skip_children=true"]);

    if let Some(edition) = edition {
        command.args(["--edition", edition]);
    }

    let status = command.arg(path).args(paths).status().map_err(|error| {
        report!("Could not start rustfmt")
            .attach(format!("batch starts at {}", path.display()))
            .attach(error)
    })?;

    if !status.success() {
        return Err(report!("Failed to format code with rustfmt")
            .attach(format!("batch starts at {}", path.display()))
            .attach(status));
    }

    Ok(())
}

fn parse_overrides(list: &str) -> Option<Vec<PathBuf>> {
    if list.trim() == "no overrides" {
        return Some(Vec::new());
    }

    list.lines()
        .map(|line| line.split_once('\t').map(|(directory, _)| PathBuf::from(directory)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[rstest::rstest]
    #[case("rustfmt.toml")]
    #[case(".rustfmt.toml")]
    #[case("rust-toolchain.toml")]
    #[case("rust-toolchain")]
    fn test_scope_when_siblings_share_a_boundary_groups_them_until_a_nested_override(#[case] marker: &str) {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let nested = root.join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(root.join(marker), "").unwrap();

        let scopes = Scopes {
            overrides: Some(Vec::new()),
        };

        let file = nested.join("lib.rs");

        let inherited = scopes.root(&file);
        std::fs::write(nested.join(marker), "").unwrap();
        let local = scopes.root(&file);

        assert_eq!(inherited, Some(root));
        assert_eq!(local, Some(nested.as_path()));
    }

    #[test]
    fn test_scope_when_rustup_overrides_a_directory_uses_it_as_the_boundary() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("my project");
        let file = root.join("src/lib.rs");

        let scopes = Scopes {
            overrides: parse_overrides(&format!("{}\tstable\n", root.display())),
        };

        let boundary = scopes.root(&file);

        assert_eq!(boundary, Some(root.as_path()));
    }
}
