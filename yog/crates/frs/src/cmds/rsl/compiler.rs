//! Collect compiler suggestions without granting Cargo permission to apply them.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::env;
use std::env::consts::DLL_PREFIX;
use std::env::consts::DLL_SUFFIX;
use std::fs;
use std::ops::Range;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use rootcause::Report;
use rootcause::report;
use serde::Deserialize;

use crate::cmds::rsl::analysis::Finding;
use crate::cmds::rsl::analysis::FixBlockReason;
use crate::cmds::rsl::analysis::FixStatus;
use crate::cmds::rsl::crate_roots::CargoTarget;
use crate::cmds::rsl::output::RuleFinding;
use crate::cmds::rsl::rules::DylintRule;
use crate::cmds::rsl::rules::SelectedRules;
use crate::cmds::rsl::source::SourceEditor;
use crate::cmds::rsl::source::SourcePosition;

pub type Selection<'a> = BTreeMap<&'a Path, Vec<DylintRule>>;
pub type Batch<'a> = BTreeMap<&'a CargoTarget, Selection<'a>>;
pub type TargetChecks = BTreeMap<CargoTarget, Checks>;
pub type Checks = BTreeMap<PathBuf, CheckedFile>;

#[derive(Default)]
pub struct CheckedFile {
    pub placements: BTreeMap<(&'static str, CargoTarget), usize>,
    pub covered: BTreeSet<&'static str>,
    pub diagnostics: Vec<Diagnostic>,
}

impl CheckedFile {
    pub fn validate(&mut self, source: &str, uniform_2024: bool) {
        self.diagnostics.retain(|diag| self.covered.contains(diag.rule_id));
        for diagnostic in &mut self.diagnostics {
            diagnostic.require_edition(uniform_2024);
        }
        validate(source, &mut self.diagnostics);
    }

    pub fn intersect(&mut self, other: Self) {
        self.placements.extend(other.placements);
        self.covered.retain(|rule| other.covered.contains(rule));
        self.diagnostics.retain(|diag| other.diagnostics.contains(diag));
    }
}

pub struct Driver {
    dylint: PathBuf,
    library: PathBuf,
    nightly: &'static str,
    version: Vec<u8>,
    cache: PathBuf,
}

impl Driver {
    pub fn load() -> rootcause::Result<Self> {
        let nightly = include_str!("../../../../../rust-toolchain.toml")
            .lines()
            .find_map(|line| line.trim().strip_prefix("channel = \"")?.strip_suffix('"'))
            .ok_or_else(|| report!("Missing yog nightly pin"))?;

        let host = rustc_version(Command::new("rustc").arg(format!("+{nightly}")))?;

        let Some(triple) = std::str::from_utf8(&host)
            .ok()
            .and_then(|version| version.lines().find_map(|line| line.strip_prefix("host: ")))
        else {
            return Err(report!("Missing host in the pinned compiler version"));
        };

        let toolchain = format!("{nightly}-{triple}");
        let install = env::current_exe()?.with_file_name("frs-rsl");
        let dylint = install.join("bin/cargo-dylint");

        let (library, dylint) = if let Some(path) = env::var_os("FRS_RSL_DYLINT_LIB") {
            let path = PathBuf::from(path);

            if !path.is_absolute() {
                return Err(report!("FRS_RSL_DYLINT_LIB must be an absolute path"));
            }

            (path, PathBuf::from("cargo-dylint"))
        } else {
            let library = install.join(format!("{DLL_PREFIX}rsl_dylint@{toolchain}{DLL_SUFFIX}"));

            if !library.is_file() || !dylint.is_file() {
                return Err(report!(
                    "Run cargo run --bin evoke in yog or configure FRS_RSL_DYLINT_LIB"
                ));
            }

            (library, dylint)
        };

        let library =
            fs::canonicalize(library).map_err(|error| report!("Lint library is unavailable").attach(error))?;

        if library
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| stem.rsplit_once('@'))
            .is_none_or(|(_, built_for)| built_for != toolchain)
        {
            return Err(report!("Lint library must be built for the yog nightly").attach(toolchain));
        }

        let cache = env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::home_dir().map(|home| home.join(".cache")))
            .ok_or_else(|| report!("Cannot locate the Dylint cache without a home directory"))?
            .join("yog/rsl");

        Ok(Self {
            dylint,
            library,
            nightly,
            version: host,
            cache,
        })
    }

    // ACK:A Cold message-case-only workspace runs spend time building dependencies before reporting.
    // WHY: Warm runs reuse build artifacts, and the default selection already checks these targets.
    // Cache or batching redesign would add shared driver complexity for an occasional cold run.
    // IF: Repeat message-only runs rebuild dependencies with an unchanged warm cache.
    pub fn check(&self, batch: &Batch<'_>) -> rootcause::Result<TargetChecks> {
        let Some((&first, _)) = batch.first_key_value() else {
            return Ok(TargetChecks::new());
        };

        let workspace = &first.workspace;

        if rustc_version(Command::new("rustc").current_dir(workspace))? != self.version
            || has_compiler_override(workspace, self.nightly)?
        {
            return Err(report!("Cargo target does not use the yog nightly").attach(self.nightly));
        }

        let packages: BTreeSet<_> = batch.keys().map(|target| target.package.as_str()).collect();

        let selectors = batch
            .keys()
            .map(|target| target.selector())
            .collect::<Option<BTreeSet<_>>>()
            .ok_or_else(|| report!("Unsupported Cargo target kind"))?;

        let mut command = Command::new(&self.dylint);

        command
            .current_dir(workspace)
            .env("RUSTUP_TOOLCHAIN", self.nightly)
            .args(["dylint", "--no-metadata", "--fail-on-no-libraries", "--lib-path"])
            .arg(&self.library)
            .arg("--manifest-path")
            .arg(workspace.join("Cargo.toml"));

        for package in packages {
            command.args(["-p", package]);
        }

        command.arg("--");

        for feature in &first.required_features {
            command.args(["--features", feature]);
        }

        for (selector, name) in selectors {
            command.arg(selector).args(name);
        }

        let worktree_cache = self
            .cache
            .join("worktrees")
            .join(workspace.strip_prefix(Path::new("/")).unwrap_or(workspace));

        let lints: BTreeSet<_> = batch
            .values()
            .flat_map(|files| files.values())
            .flatten()
            .map(|rule| rule.lint)
            .collect();

        let rustflags = SelectedRules::All
            .dylint()
            .map(|rule| {
                let level = if lints.contains(rule.lint) {
                    "force-warn"
                } else {
                    "allow"
                };

                format!("--{level}={}", rule.lint)
            })
            .collect::<Vec<_>>()
            .join(" ");

        let output = command
            .args(["--locked", "--message-format=json"])
            .env("DYLINT_HOME", self.cache.join("dylint-6.8.0"))
            .env("CARGO_TARGET_DIR", worktree_cache.join("target"))
            .env("CARGO_BUILD_BUILD_DIR", worktree_cache.join("build"))
            .env("DYLINT_RUSTFLAGS", rustflags)
            // Let Dylint call its own driver without the personal Cargo cache wrapper.
            .env("RUSTC_WRAPPER", "")
            .env_remove("DYLINT_DRIVER_PATH")
            .env_remove("DYLINT_LIST")
            .env_remove("DYLINT_CLIPPY_REPO")
            .env_remove("DYLINT_CLIPPY_REPO_PINNED")
            .output()
            .map_err(|error| report!("Could not start cargo dylint").attach(error))?;

        let json = String::from_utf8_lossy(&output.stdout);

        if !output.status.success() {
            return Err(check_error(&json, &output.stderr));
        }

        Self::collect(&json, batch)
    }

    fn collect(json: &str, batch: &Batch<'_>) -> rootcause::Result<TargetChecks> {
        let mut artifacts = BTreeSet::new();
        let mut placements = BTreeMap::<_, BTreeMap<String, CheckedFile>>::new();
        let mut invalid = BTreeSet::new();

        for event in json.lines().filter_map(|line| serde_json::from_str::<Event>(line).ok()) {
            match event {
                Event::CompilerArtifact {
                    package_id,
                    target: output,
                } => {
                    if let Some(target) = batch.keys().find(|target| output.matches(target, &package_id)) {
                        artifacts.insert(*target);
                    }
                }
                Event::CompilerMessage {
                    package_id,
                    target: output,
                    message,
                } => {
                    let Some((target, files)) = batch.iter().find(|(target, _)| output.matches(target, &package_id))
                    else {
                        continue;
                    };

                    let Some((path, rule, primary)) = message.selected(&target.workspace, files) else {
                        continue;
                    };

                    // AST and HIR passes use different module IDs.
                    let key = (*target, path.clone(), rule.id);

                    let Some((module, safety)) = message.evidence(rule) else {
                        invalid.insert(key);
                        continue;
                    };

                    let file = placements.entry(key).or_default().entry(module.to_owned()).or_default();

                    if message.text == "rsl source coverage" {
                        file.covered.insert(rule.id);
                    } else {
                        let diagnostic =
                            Diagnostic::from_message(rule.id, &message, primary, &target.workspace, &path, safety);

                        file.diagnostics.push(diagnostic);
                    }
                }
                Event::Other => {}
            }
        }

        if artifacts.len() != batch.len() {
            return Err(report!("Cargo did not report checking the expected target"));
        }

        let mut checked = TargetChecks::new();

        for ((target, path, rule), modules) in placements {
            let count = modules.len();
            let mut visits = modules.into_values();
            let Some(mut file) = visits.next() else { continue };
            file.placements.insert((rule, target.clone()), count);

            // Intersect whole suggestions, including all import edits. A silent
            // module vetoes a rewrite just like a different replacement does.
            for visit in visits {
                file.intersect(visit);
            }

            if !invalid.contains(&(target, path.clone(), rule)) && file.covered.contains(rule) {
                let merged = checked.entry(target.clone()).or_default().entry(path).or_default();
                merged.placements.extend(file.placements);
                merged.covered.extend(file.covered);
                merged.diagnostics.extend(file.diagnostics);
            }
        }

        Ok(checked)
    }
}

#[derive(PartialEq)]
enum Safety {
    Ordinary,
    TailCall,
    Unsupported(String),
    OrderingConflict(String),
    Edition,
}

#[derive(PartialEq)]
pub struct Diagnostic {
    safety: Safety,
    rule_id: &'static str,
    position: SourcePosition,
    message: String,
    edits: Vec<Edit>,
}

impl Diagnostic {
    fn require_edition(&mut self, uniform_2024: bool) {
        if !uniform_2024 && self.safety == Safety::TailCall {
            self.edits.clear();
            self.safety = Safety::Edition;
        }
    }

    pub fn finding(self, exhausted: bool) -> RuleFinding {
        let status = match self.safety {
            Safety::Edition => FixStatus::Blocked(FixBlockReason {
                code: "edition",
                message: "Moving a call to the end of the body can change temporary drop order before Rust 2024."
                    .to_owned(),
                help: "Check workspace editions and unresolved include! paths across this run.",
            }),
            Safety::Unsupported(message) => FixStatus::Blocked(FixBlockReason {
                code: "unsupported",
                message,
                help: "Keep the original conditional or simplify the branches manually.",
            }),
            Safety::OrderingConflict(conflict) => FixStatus::Blocked(FixBlockReason {
                code: "ordering-conflict",
                message: format!("The declarations have incompatible ordering requirements: {conflict}."),
                help: "Review the conflicting declarations and their required order manually.",
            }),
            Safety::Ordinary | Safety::TailCall if exhausted || self.edits.is_empty() => FixStatus::Violation,
            Safety::Ordinary | Safety::TailCall => FixStatus::Fixable,
        };

        RuleFinding {
            rule_id: self.rule_id,
            finding: Finding {
                position: self.position,
                description: self.message,
                status,
            },
        }
    }

    fn from_message(
        rule_id: &'static str,
        message: &Message,
        primary: &Span,
        workspace: &Path,
        path: &Path,
        safety: Safety,
    ) -> Self {
        let mut groups = message
            .children
            .iter()
            .filter(|child| child.spans.iter().any(|span| span.suggested_replacement.is_some()));

        let edits = match (groups.next(), groups.next()) {
            (Some(group), None) => group
                .spans
                .iter()
                .map(|span| span.edit(workspace, path))
                .collect::<Option<_>>()
                .unwrap_or_default(),
            _ => Vec::new(),
        };

        let mut description = message.text.clone();

        for help in message.children.iter().filter(|child| child.level == "help") {
            description.push_str("\n  Help: ");
            description.push_str(&help.message);
        }

        Self {
            safety,
            rule_id,
            position: SourcePosition {
                line: primary.line_start,
                column: primary.column_start,
            },
            message: description,
            edits,
        }
    }
}

fn validate(source: &str, diagnostics: &mut [Diagnostic]) {
    let rejected: Vec<_> = diagnostics
        .iter()
        .enumerate()
        .map(|(index, diagnostic)| {
            diagnostic.edits.iter().enumerate().any(|(position, edit)| {
                source.get(edit.range.clone()).is_none()
                    || diagnostic
                        .edits
                        .iter()
                        .take(position)
                        .any(|other| overlaps(edit, other))
                    || diagnostics.iter().enumerate().any(|(other_index, other)| {
                        index != other_index
                            && diagnostic.rule_id == other.rule_id
                            && other.edits.iter().any(|other| overlaps(edit, other))
                    })
            })
        })
        .collect();

    for (diagnostic, rejected) in diagnostics.iter_mut().zip(rejected) {
        if rejected {
            diagnostic.edits.clear();

            diagnostic.message.push_str(
                "\n  Help: Review this edit manually because the compiler replacements conflict or are out of range",
            );
        }
    }
}

pub fn apply(source: &str, diagnostics: &[Diagnostic]) -> rootcause::Result<String> {
    let mut editor = SourceEditor::new(source);

    // A rewrite may introduce a reference to an alias another rule removes.
    // Re-resolve the file between rules, even when their edits do not overlap.
    let rule = SelectedRules::All.dylint().find(|rule| {
        diagnostics
            .iter()
            .any(|diag| diag.rule_id == rule.id && !diag.edits.is_empty())
    });

    if let Some(rule) = rule {
        for edit in diagnostics
            .iter()
            .filter(|diag| diag.rule_id == rule.id)
            .flat_map(|diag| &diag.edits)
        {
            if edit.replacement.is_empty() {
                editor.remove(edit.range.clone())?;
            } else {
                editor.replace(edit.range.clone(), edit.replacement.clone())?;
            }
        }
    }

    editor.finish()
}

fn rustc_version(command: &mut Command) -> rootcause::Result<Vec<u8>> {
    let output = command
        .arg("-vV")
        .output()
        .map_err(|error| report!("Could not inspect rustc").attach(error))?;

    if !output.status.success() {
        return Err(
            report!("Could not inspect rustc").attach(String::from_utf8_lossy(&output.stderr).trim().to_owned())
        );
    }

    Ok(output.stdout)
}

fn has_compiler_override(workspace: &Path, nightly: &str) -> rootcause::Result<bool> {
    if [
        "RUSTC",
        "RUSTC_WORKSPACE_WRAPPER",
        "CARGO_BUILD_RUSTC",
        "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
    ]
    .iter()
    .any(|key| env::var_os(key).is_some_and(|value| !value.is_empty()))
    {
        return Ok(true);
    }

    if ["RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER"]
        .iter()
        .any(|key| env::var_os(key).is_some_and(|value| !value.is_empty() && value != "kache"))
    {
        return Ok(true);
    }

    let output = Command::new("cargo")
        .current_dir(workspace)
        .arg(format!("+{nightly}"))
        .args(["-Zunstable-options", "config", "get", "build", "--format", "json-value"])
        .output()
        .map_err(|error| report!("Could not inspect Cargo compiler configuration").attach(error))?;

    if !output.status.success() && String::from_utf8_lossy(&output.stderr).contains("config value `build` is not set") {
        return Ok(false);
    }

    if !output.status.success() {
        return Err(report!("Could not inspect Cargo compiler configuration"));
    }

    let config: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| report!("Invalid Cargo compiler configuration").attach(error))?;

    let build = config.get("build").unwrap_or(&config);

    Ok(["rustc", "rustc-workspace-wrapper"]
        .iter()
        .any(|key| build.get(key).is_some_and(|value| value.as_str() != Some("")))
        || build
            .get("rustc-wrapper")
            .is_some_and(|value| !matches!(value.as_str(), Some("" | "kache"))))
}

fn check_error(json: &str, stderr: &[u8]) -> Report {
    let compiler_error = json
        .lines()
        .filter_map(|line| serde_json::from_str::<Event>(line).ok())
        .find_map(|event| match event {
            Event::CompilerMessage { message, .. } if message.level == "error" => {
                Some(message.rendered.unwrap_or(message.text))
            }
            Event::CompilerArtifact { .. } | Event::CompilerMessage { .. } | Event::Other => None,
        });

    let cause = compiler_error.unwrap_or_else(|| String::from_utf8_lossy(stderr).trim().to_owned());

    report!("Dylint could not check the Cargo target").attach(cause)
}

#[derive(Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
enum Event {
    CompilerMessage {
        package_id: String,
        target: Target,
        message: Message,
    },
    CompilerArtifact {
        package_id: String,
        target: Target,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
}

impl Target {
    fn matches(&self, target: &CargoTarget, package: &str) -> bool {
        self.name == target.name && self.kind == target.kind && package == target.package
    }
}

#[derive(Deserialize)]
struct Message {
    #[serde(rename = "message")]
    text: String,
    level: String,
    rendered: Option<String>,
    code: Option<Code>,
    spans: Vec<Span>,
    children: Vec<Child>,
}

impl Message {
    fn notes<'a>(&'a self, prefix: &'static str) -> impl Iterator<Item = &'a str> {
        self.children
            .iter()
            .filter(|child| child.level == "note")
            .filter_map(move |child| child.message.strip_prefix(prefix))
    }

    fn evidence(&self, rule: DylintRule) -> Option<(&str, Safety)> {
        let mut modules = self.notes("rsl module ");
        if !rule.checks_all_owners() {
            return Some((modules.next().unwrap_or_default(), Safety::Ordinary));
        }
        let module = modules.next()?;
        if module.parse::<u32>().ok()?.to_string() != module || modules.next().is_some() {
            return None;
        }
        let mut safety = self.notes("rsl safety ");
        let requirement = match (self.text.as_str(), safety.next()) {
            ("rsl source coverage", None) => Safety::Ordinary,
            ("rsl source coverage", Some(_)) | (_, None) => return None,
            (_, Some("ordinary")) => Safety::Ordinary,
            (_, Some("tail-call")) => Safety::TailCall,
            (_, Some(reason)) => {
                if self
                    .children
                    .iter()
                    .any(|child| child.spans.iter().any(|span| span.suggested_replacement.is_some()))
                {
                    return None;
                }
                if rule.lint == "rsl_item_ordering" {
                    Safety::OrderingConflict(reason.strip_prefix("ordering-conflict ")?.to_owned())
                } else {
                    Safety::Unsupported(reason.strip_prefix("unsupported ")?.to_owned())
                }
            }
        };
        safety.next().is_none().then_some((module, requirement))
    }

    fn selected(&self, workspace: &Path, files: &Selection<'_>) -> Option<(PathBuf, DylintRule, &Span)> {
        let code = self.code.as_ref()?;
        let primary = self.spans.iter().find(|span| span.is_primary)?;
        let path = primary.path(workspace)?;
        let rule = files.get(path.as_path())?.iter().find(|rule| rule.lint == code.code)?;

        Some((path, *rule, primary))
    }
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

#[derive(Deserialize)]
struct Child {
    message: String,
    level: String,
    spans: Vec<Span>,
}

#[derive(Deserialize)]
struct Span {
    file_name: PathBuf,
    is_primary: bool,
    byte_start: usize,
    byte_end: usize,
    line_start: usize,
    column_start: usize,
    expansion: Option<serde_json::Value>,
    suggested_replacement: Option<String>,
    suggestion_applicability: Option<String>,
}

impl Span {
    fn path(&self, workspace: &Path) -> Option<PathBuf> {
        if self.expansion.is_some() {
            return None;
        }

        fs::canonicalize(workspace.join(&self.file_name)).ok()
    }

    fn edit(&self, workspace: &Path, path: &Path) -> Option<Edit> {
        if self.suggestion_applicability.as_deref() != Some("MachineApplicable")
            || self.path(workspace)?.as_path() != path
        {
            return None;
        }

        Some(Edit {
            range: self.byte_start..self.byte_end,
            replacement: self.suggested_replacement.clone()?,
        })
    }
}

#[derive(PartialEq)]
struct Edit {
    range: Range<usize>,
    replacement: String,
}

fn overlaps(left: &Edit, right: &Edit) -> bool {
    left.range == right.range
        || (left.range.is_empty() && right.range.start <= left.range.start && left.range.start <= right.range.end)
        || (right.range.is_empty() && left.range.start <= right.range.start && right.range.start <= left.range.end)
        || (left.range.start < right.range.end && right.range.start < left.range.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[rstest::rstest]
    #[case::missing_module(&["rsl safety ordinary"])]
    #[case::malformed_module(&["rsl module abc","rsl safety ordinary"])]
    #[case::duplicate_module(&["rsl module 0","rsl module 0","rsl safety ordinary"])]
    #[case::missing_safety(&["rsl module 0"])]
    #[case::unknown_safety(&["rsl module 0","rsl safety unknown"])]
    #[case::duplicate_safety(&["rsl module 0","rsl safety ordinary","rsl safety ordinary"])]
    #[case::contradictory(&["rsl module 0","rsl safety ordinary","rsl safety tail-call"])]
    fn test_compiler_when_evidence_is_ambiguous_rejects_the_suggestion(#[case] notes: &[&str]) {
        let rule = SelectedRules::All
            .dylint()
            .find(|rule| rule.checks_all_owners())
            .unwrap();
        let message = Message {
            text: "Flatten conditional with early returns.".to_owned(),
            level: "warning".to_owned(),
            rendered: None,
            code: None,
            spans: Vec::new(),
            children: notes
                .iter()
                .map(|note| Child {
                    message: (*note).to_owned(),
                    level: "note".to_owned(),
                    spans: Vec::new(),
                })
                .collect(),
        };

        let evidence = message.evidence(rule);

        assert!(evidence.is_none());
    }

    #[test]
    fn test_compiler_when_one_package_is_missing_rejects_duplicate_artifacts() {
        let target = |package: &str| CargoTarget {
            workspace: PathBuf::from("/workspace"),
            required_features: BTreeSet::new(),
            package: package.to_owned(),
            name: "shared".to_owned(),
            kind: vec!["lib".to_owned()],
            root: PathBuf::from(format!("/workspace/{package}/src/lib.rs")),
        };

        let first = target("one");
        let second = target("two");
        let batch = Batch::from([(&first, Selection::new()), (&second, Selection::new())]);
        let artifact = r#"{"reason":"compiler-artifact","package_id":"one","target":{"name":"shared","kind":["lib"]}}"#;

        let checks = Driver::collect(&format!("{artifact}\n{artifact}"), &batch);

        assert!(checks.is_err());
    }

    #[test]
    fn test_compiler_when_files_select_different_rules_keeps_only_their_diagnostics() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().canonicalize().unwrap();
        let first = workspace.join("first.rs");
        let second = workspace.join("second.rs");
        fs::write(&first, "").unwrap();
        fs::write(&second, "").unwrap();

        let first_rule = DylintRule {
            id: "first",
            documentation: "",
            lint: "test_first",
        };

        let second_rule = DylintRule {
            id: "second",
            documentation: "",
            lint: "test_second",
        };

        let selection = Selection::from([
            (first.as_path(), vec![first_rule]),
            (second.as_path(), vec![second_rule]),
        ]);

        let target = CargoTarget {
            workspace,
            required_features: BTreeSet::new(),
            package: "fixture".to_owned(),
            name: "fixture".to_owned(),
            kind: vec!["lib".to_owned()],
            root: first.clone(),
        };

        let cargo_target = serde_json::json!({"name": "fixture", "kind": ["lib"]});

        let artifact =
            serde_json::json!({"reason": "compiler-artifact", "package_id": "fixture", "target": cargo_target});

        let message = |path: &Path, rule: DylintRule, text: &str| {
            serde_json::json!({
                "reason": "compiler-message",
                "package_id": "fixture",
                "target": cargo_target,
                "message": {
                    "message": text, "level": "warning", "children": [],
                    "code": {"code": rule.lint},
                    "spans": [{
                        "file_name": path, "is_primary": true,
                        "byte_start": 0, "byte_end": 0, "line_start": 1, "column_start": 1
                    }]
                }
            })
        };

        let output = [
            artifact,
            message(&first, first_rule, "rsl source coverage"),
            message(&first, second_rule, "from a rule selected for another file"),
            message(&first, first_rule, "selected and covered"),
            message(&second, first_rule, "rsl source coverage"),
            message(&second, second_rule, "selected without coverage"),
        ]
        .map(|event| event.to_string())
        .join("\n");

        let checks = Driver::collect(&output, &Batch::from([(&target, selection)])).unwrap();

        assert_eq!(checks.len(), 1);

        let check = &checks[&target][&first];

        assert_eq!(check.covered, BTreeSet::from(["first"]));
        assert_eq!(check.diagnostics.len(), 1);
        assert_eq!(check.diagnostics[0].rule_id, "first");
        assert_eq!(check.diagnostics[0].message, "selected and covered");
    }
}
