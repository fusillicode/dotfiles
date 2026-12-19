//! Discover Cargo target roots once per workspace, without building or loading dependencies.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use rootcause::report;
use serde::Deserialize;

#[derive(Default)]
pub(super) struct CrateRoots {
    pub(super) roots: Vec<PathBuf>,
    pub(super) manifests: Vec<PathBuf>,
    pub(super) editions: HashMap<PathBuf, String>,
    pub(super) has_target_overrides: bool,
}

impl CrateRoots {
    // Without ancestry, rustfmt must still get the same edition for every selected file.
    pub(super) fn needs_ancestry_for_editions(&self, paths: &[PathBuf]) -> bool {
        let first = self.editions.values().next();

        self.has_target_overrides
            || self.editions.values().any(|edition| Some(edition) != first)
            || paths
                .iter()
                .any(|path| !path.ancestors().any(|ancestor| self.editions.contains_key(ancestor)))
    }
}

pub(super) fn discover(paths: &[PathBuf]) -> rootcause::Result<CrateRoots> {
    let mut manifests = HashSet::new();
    let mut roots = Vec::new();
    let mut editions = HashMap::new();
    let mut has_target_overrides = false;

    for path in paths {
        let manifest = path
            .ancestors()
            .skip(1)
            .map(|directory| directory.join("Cargo.toml"))
            .find(|manifest| manifest.is_file());

        let Some(manifest) = manifest else {
            continue;
        };

        if !manifests.insert(manifest.clone()) {
            continue;
        }

        let metadata = metadata(&manifest)?;
        manifests.insert(metadata.workspace_root.join("Cargo.toml"));

        for package in metadata.packages {
            for target in package.targets {
                has_target_overrides |= target.edition != package.edition;
                editions.insert(target.src_path.clone(), target.edition);
                roots.push(target.src_path);
            }

            if let Some(directory) = package.manifest_path.parent() {
                editions.insert(directory.to_owned(), package.edition);
            }

            manifests.insert(package.manifest_path);
        }
    }

    roots.sort();
    roots.dedup();

    Ok(CrateRoots {
        roots,
        manifests: manifests.into_iter().collect(),
        editions,
        has_target_overrides,
    })
}

fn metadata(manifest: &Path) -> rootcause::Result<Metadata> {
    let output = Command::new("cargo")
        .args([
            "metadata",
            "--no-deps",
            "--offline",
            "--locked",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(manifest)
        .current_dir(manifest.parent().unwrap_or_else(|| Path::new(".")))
        .output()
        .map_err(|error| report!("Could not discover Cargo targets").attach(error))?;

    if !output.status.success() {
        return Err(report!("Could not discover Cargo targets")
            .attach(format!("manifest={}", manifest.display()))
            .attach(String::from_utf8_lossy(&output.stderr).into_owned()));
    }

    serde_json::from_slice(&output.stdout).map_err(|error| report!("Invalid Cargo target metadata").attach(error))
}

#[derive(Deserialize)]
struct Metadata {
    workspace_root: PathBuf,
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    manifest_path: PathBuf,
    edition: String,
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    src_path: PathBuf,
    edition: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[rstest::rstest]
    #[case::uniform("2024", "b/src/lib.rs", false)]
    #[case::mixed("2021", "b/src/lib.rs", true)]
    #[case::unowned("2024", "loose.rs", true)]
    fn test_edition_lookup_when_selecting_multiple_files_requires_ancestry_only_if_uncertain(
        #[case] edition: &str,
        #[case] second: &str,
        #[case] expected: bool,
    ) {
        let roots = CrateRoots {
            editions: HashMap::from([
                (PathBuf::from("a"), "2024".to_owned()),
                (PathBuf::from("b"), edition.to_owned()),
            ]),
            ..CrateRoots::default()
        };

        let paths = [PathBuf::from("a/src/lib.rs"), PathBuf::from(second)];

        let required = roots.needs_ancestry_for_editions(&paths);

        assert_eq!(required, expected);
    }
}
