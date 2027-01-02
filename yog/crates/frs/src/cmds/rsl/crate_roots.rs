//! Discover Cargo target roots once per workspace, without building or loading dependencies.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use rootcause::Report;
use rootcause::report;
use serde::Deserialize;

#[derive(Default)]
pub struct CrateRoots {
    pub packages: HashMap<String, PathBuf>,
    pub roots: Vec<PathBuf>,
    pub targets: Vec<CargoTarget>,
    pub metadata_errors: HashMap<PathBuf, Report>,
    pub manifests: Vec<PathBuf>,
    pub editions: HashMap<PathBuf, String>,
    // Each root carries the edition shared by every target in its workspace.
    pub workspace_editions: HashMap<PathBuf, Option<String>>,
    pub has_target_overrides: bool,
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct CargoTarget {
    pub workspace: PathBuf,
    pub package: String,
    pub required_features: BTreeSet<String>,
    pub name: String,
    pub kind: Vec<String>,
    pub root: PathBuf,
}

impl CargoTarget {
    // Cargo applies every named selector to every selected package.
    // A name shared by packages must stay separate from the other names.
    pub fn batch_selector(&self, targets: &[Self]) -> Option<(&str, Option<&str>)> {
        let (flag, name) = self.selector()?;

        let shared = name.filter(|_| {
            targets.iter().any(|other| {
                other.workspace == self.workspace
                    && other.package != self.package
                    && other.selector() == Some((flag, name))
            })
        });

        Some((flag, shared))
    }

    // ACK:A Build scripts lack a direct Cargo selector, leaving item-ordering and message-case coverage incomplete.
    // WHY: Missed style fixes are cosmetic and reported as incomplete. Routing and attributing
    // build-script diagnostics through other targets adds shared driver complexity for one yog file.
    // IF: Build scripts routinely need ordering or message-case fixes in yog.
    pub fn selector(&self) -> Option<(&str, Option<&str>)> {
        match self.kind.first()?.as_str() {
            "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro" => Some(("--lib", None)),
            "bin" => Some(("--bin", Some(&self.name))),
            "test" => Some(("--test", Some(&self.name))),
            "example" => Some(("--example", Some(&self.name))),
            "bench" => Some(("--bench", Some(&self.name))),
            _ => None,
        }
    }
}

impl CrateRoots {
    // Without ancestry, rustfmt must still get the same edition for every selected file.
    pub fn needs_ancestry_for_editions(&self, paths: &[PathBuf]) -> bool {
        let first = self.editions.values().next();

        self.has_target_overrides
            || self.editions.values().any(|edition| Some(edition) != first)
            || paths
                .iter()
                .any(|path| !path.ancestors().any(|ancestor| self.editions.contains_key(ancestor)))
    }
}

pub fn discover(paths: &[PathBuf], allow_incomplete: bool) -> rootcause::Result<CrateRoots> {
    let mut packages = HashMap::new();
    let mut manifests = HashSet::new();
    let mut roots = Vec::new();
    let mut targets = Vec::new();
    let mut metadata_errors = HashMap::new();
    let mut editions = HashMap::new();
    let mut workspace_editions = HashMap::new();
    let mut has_target_overrides = false;

    for path in paths {
        let Some(manifest) = manifest_for(path) else {
            continue;
        };

        if !manifests.insert(manifest.clone()) {
            continue;
        }

        let metadata = match metadata(&manifest) {
            Ok(metadata) => metadata,
            Err(error) if allow_incomplete => {
                metadata_errors.insert(manifest, error);
                continue;
            }
            Err(error) => return Err(error),
        };

        let edition = metadata.common_target_edition().map(str::to_owned);
        manifests.insert(metadata.workspace_root.join("Cargo.toml"));

        for package in metadata.packages {
            for target in package.targets {
                if let Ok(root) = target.src_path.canonicalize() {
                    targets.push(CargoTarget {
                        workspace: metadata.workspace_root.clone(),
                        package: package.id.clone(),
                        required_features: target
                            .required_features
                            .into_iter()
                            .map(|feature| format!("{}/{feature}", package.name))
                            .collect(),
                        name: target.name,
                        kind: target.kind,
                        root: root.clone(),
                    });

                    // A source root can also be shared by different workspaces.
                    let shared = workspace_editions.entry(root).or_insert_with(|| edition.clone());

                    if *shared != edition {
                        *shared = None;
                    }
                }

                has_target_overrides |= target.edition != package.edition;
                editions.insert(target.src_path.clone(), target.edition);
                roots.push(target.src_path);
            }

            if let Some(directory) = package.manifest_path.parent() {
                editions.insert(directory.to_owned(), package.edition);
            }

            packages.insert(package.name, package.manifest_path.clone());
            manifests.insert(package.manifest_path);
        }
    }

    roots.sort();
    roots.dedup();
    targets.sort();
    targets.dedup();

    Ok(CrateRoots {
        packages,
        roots,
        targets,
        metadata_errors,
        manifests: manifests.into_iter().collect(),
        editions,
        workspace_editions,
        has_target_overrides,
    })
}

pub fn manifest_for(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .map(|directory| directory.join("Cargo.toml"))
        .find(|manifest| manifest.is_file())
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

impl Metadata {
    // A macro can load a file without a visible module declaration. Check
    // every target before deduplicating roots or applying package defaults.
    fn common_target_edition(&self) -> Option<&str> {
        let mut targets = self.packages.iter().flat_map(|package| &package.targets);
        let edition = targets.next()?.edition.as_str();

        targets.all(|target| target.edition == edition).then_some(edition)
    }
}

#[derive(Deserialize)]
struct Package {
    name: String,
    id: String,
    manifest_path: PathBuf,
    edition: String,
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
    #[serde(default, rename = "required-features")]
    required_features: Vec<String>,
    src_path: PathBuf,
    edition: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_batch_selector_when_packages_share_a_binary_name_keeps_it_separate() {
        let binary = |package: &str, name: &str| CargoTarget {
            workspace: PathBuf::from("/workspace"),
            package: package.to_owned(),
            required_features: BTreeSet::new(),
            name: name.to_owned(),
            kind: vec!["bin".to_owned()],
            root: PathBuf::from(format!("/workspace/{package}/src/bin/{name}.rs")),
        };

        let targets = [binary("a", "foo"), binary("b", "foo"), binary("b", "bar")];

        let selectors = targets.each_ref().map(|target| target.batch_selector(&targets));

        assert_eq!(
            selectors,
            [
                Some(("--bin", Some("foo"))),
                Some(("--bin", Some("foo"))),
                Some(("--bin", None))
            ]
        );
    }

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
