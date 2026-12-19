//! Write mode applies structural rules in memory, then runs `rustfmt` and `blank-lines` on disk.
//! Plan aliases and calls together because qualifying a call can free an alias.
//! Report mode inspects the input without writing. Write mode reports on the final output.
//!
//! One pass can miss edits even with upfront formatting. The final `rustfmt` can expose a
//! relative path. A child rewrite can free a parent alias. See `tests/rsl_rewrite.rs`.
//!
//! After changes, recheck structural rules across all selected files in memory.
//! Reformat only files with new edits. Assume `rustfmt` and `blank-lines` are stable together.
//!
//! Stop when output is unchanged. To bound cycles, fail if structural edits remain after
//! three formatting passes. Earlier writes stay on disk.

use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use rootcause::report;
use syn::File;

use crate::cmds::rsl::Mode;
use crate::cmds::rsl::crate_roots;
use crate::cmds::rsl::mod_resolution::ModuleGraph;
use crate::cmds::rsl::mod_resolution::SourceFile;
use crate::cmds::rsl::output::FileReport;
use crate::cmds::rsl::output::RuleFinding;
use crate::cmds::rsl::rules::Rule;
use crate::cmds::rsl::rules::BLANK_LINES_RULE;
use crate::cmds::rsl::rules::SelectedRules;
use crate::cmds::rsl::rustfmt;

pub(super) struct FileContext<'ast> {
    pub(super) path: &'ast Path,
    pub(super) source: &'ast str,
    pub(super) file: &'ast File,
    pub(super) modules: &'ast ModuleGraph,
}

pub(super) fn process_paths(
    paths: &[PathBuf],
    rules: &SelectedRules,
    mode: Mode,
) -> rootcause::Result<Vec<FileReport>> {
    let canonical_paths: Vec<_> = paths
        .iter()
        .map(std::fs::canonicalize)
        .collect::<Result<_, _>>()
        .map_err(|error| report!("could not read Rust source").attach(error))?;

    let mut project = ProjectContext::load(&canonical_paths, rules, mode)?;
    let mut visited = HashSet::new();
    let mut processed = Vec::new();

    for (path, canonical) in paths.iter().zip(&canonical_paths) {
        if !visited.insert(canonical) {
            continue;
        }

        let source = project
            .sources
            .get(canonical)
            .cloned()
            .ok_or_else(|| report!("missing Rust source snapshot"))?;

        processed.push(ProcessedFile {
            path: path.clone(),
            canonical: canonical.clone(),
            source,
        });
    }

    if matches!(mode, Mode::Write) {
        rewrite(&mut processed, rules, &mut project)?;
    }

    let mut reports = Vec::new();

    for file in &processed {
        reports.push(FileReport {
            path: file.path.clone(),
            findings: collect_findings(&file.canonical, &file.source, rules, &project.modules)?,
        });
    }

    Ok(reports)
}

fn rewrite(files: &mut [ProcessedFile], rules: &SelectedRules, project: &mut ProjectContext) -> rootcause::Result<()> {
    const MAX_PASSES: usize = 3;

    for pass in 0..=MAX_PASSES {
        let mut pending = Vec::new();

        for file in &mut *files {
            file.apply_rules(rules.structural(), project)?;

            if pass == 0 || project.disk_sources.get(&file.canonical) != Some(&file.source) {
                pending.push(file);
            }
        }

        if pending.is_empty() {
            return Ok(());
        }

        if pass == MAX_PASSES {
            return Err(
                report!("rsl did not stabilize after {MAX_PASSES} passes").attach(format!(
                    "paths={:?}",
                    pending.iter().map(|file| &file.path).collect::<Vec<_>>()
                )),
            );
        }

        project.ensure_unchanged()?;
        let mut changed = false;

        for file in pending {
            changed |= file.format(project)?;
        }

        if !changed || rules.structural().next().is_none() {
            break;
        }
    }

    Ok(())
}

struct ProcessedFile {
    path: PathBuf,
    canonical: PathBuf,
    source: String,
}

impl ProcessedFile {
    fn apply_rules(
        &mut self,
        rules: impl Iterator<Item = &'static dyn Rule>,
        project: &mut ProjectContext,
    ) -> rootcause::Result<()> {
        let mut parsed = parse_source(&self.canonical, &self.source)?;

        if project.sources.get(&self.canonical) != Some(&self.source) {
            project.update(&self.canonical, &self.source, &parsed)?;
        }

        for rule in rules {
            let ctx = FileContext {
                path: &self.canonical,
                source: &self.source,
                file: &parsed,
                modules: &project.modules,
            };

            let next = rule.analyze(&ctx)?.apply_edits()?;

            if next != self.source {
                parsed = parse_source(&self.canonical, &next)?;
                project.update(&self.canonical, &next, &parsed)?;
                self.source = next;
            }
        }

        Ok(())
    }

    fn format(&mut self, project: &mut ProjectContext) -> rootcause::Result<bool> {
        let original = project
            .disk_sources
            .get(&self.canonical)
            .ok_or_else(|| report!("missing Rust source snapshot"))?;

        self.save(original)?;
        rustfmt::format(&self.canonical, project.edition(&self.canonical))?;

        let formatted = fs::read_to_string(&self.canonical)?;
        self.source.clone_from(&formatted);
        self.apply_rules(std::iter::once(BLANK_LINES_RULE), project)?;
        self.save(&formatted)?;

        let previous = project.disk_sources.insert(self.canonical.clone(), self.source.clone());

        Ok(previous.as_ref() != Some(&self.source))
    }

    fn save(&self, expected: &str) -> rootcause::Result<()> {
        if fs::canonicalize(&self.path).ok().as_ref() != Some(&self.canonical)
            || fs::read_to_string(&self.canonical)?.as_str() != expected
        {
            return Err(report!("Rust source changed during fixing").attach(format!("path={}", self.path.display())));
        }

        if self.source != expected {
            fs::write(&self.canonical, &self.source).map_err(|error| {
                report!("could not write Rust source")
                    .attach(format!("path={}", self.path.display()))
                    .attach(error)
            })?;
        }

        Ok(())
    }
}

/// Keep the graph and its input snapshots together; topology edits rebuild ancestry before reuse.
struct ProjectContext {
    roots: Vec<PathBuf>,
    editions: HashMap<PathBuf, String>,
    sources: HashMap<PathBuf, String>,
    disk_sources: HashMap<PathBuf, String>,
    missing_sources: HashSet<PathBuf>,
    modules: ModuleGraph,
}

impl ProjectContext {
    fn load(paths: &[PathBuf], rules: &SelectedRules, mode: Mode) -> rootcause::Result<Self> {
        let mut sources = HashMap::new();

        for path in paths {
            sources.insert(
                path.clone(),
                fs::read_to_string(path).map_err(|error| {
                    report!("could not read Rust source")
                        .attach(format!("path={}", path.display()))
                        .attach(error)
                })?,
            );
        }

        let needs_modules = rules.iter().any(Rule::needs_module_context);

        let discovery = if needs_modules || matches!(mode, Mode::Write) {
            crate_roots::discover(paths)?
        } else {
            crate_roots::CrateRoots::default()
        };

        let mut missing_sources = HashSet::new();

        let roots = if needs_modules || discovery.has_target_overrides {
            discovery.roots
        } else {
            Vec::new()
        };

        let modules = discover_modules(&roots, &mut sources, &mut missing_sources)?;

        let mut disk_sources = sources.clone();

        for manifest in discovery.manifests {
            let text = fs::read_to_string(&manifest)
                .map_err(|error| report!("could not read Cargo manifest").attach(error))?;

            disk_sources.insert(manifest, text);
        }

        Ok(Self {
            roots,
            editions: discovery.editions,
            sources,
            disk_sources,
            missing_sources,
            modules,
        })
    }

    fn edition(&self, path: &Path) -> Option<&str> {
        if let Some(edition) = self.editions.get(path) {
            return Some(edition);
        }

        let mut editions = self.modules.crate_roots(path).map(|root| self.editions.get(root));

        if let Some(Some(edition)) = editions.next()
            && editions.all(|other| other == Some(edition))
        {
            return Some(edition);
        }

        path.ancestors()
            .skip(1)
            .find_map(|candidate| self.editions.get(candidate).map(String::as_str))
    }

    fn update(&mut self, path: &Path, source: &str, parsed: &File) -> rootcause::Result<()> {
        let topology_changed = !self.modules.matches_structure(path, parsed);
        self.sources.insert(path.to_owned(), source.to_owned());

        if topology_changed {
            self.modules = discover_modules(&self.roots, &mut self.sources, &mut self.missing_sources)?;

            for (path, source) in &self.sources {
                self.disk_sources.entry(path.clone()).or_insert_with(|| source.clone());
            }
        }

        Ok(())
    }

    fn ensure_unchanged(&self) -> rootcause::Result<()> {
        for (path, original) in &self.disk_sources {
            if fs::read_to_string(path).ok().as_deref() != Some(original.as_str()) {
                return Err(report!("Rust project changed during fixing").attach(format!("path={}", path.display())));
            }
        }

        for path in &self.missing_sources {
            if path
                .try_exists()
                .map_err(|error| report!("could not check module candidate").attach(error))?
            {
                return Err(
                    report!("Rust module candidate appeared during fixing").attach(format!("path={}", path.display()))
                );
            }
        }

        Ok(())
    }
}

fn discover_modules(
    roots: &[PathBuf],
    sources: &mut HashMap<PathBuf, String>,
    missing: &mut HashSet<PathBuf>,
) -> rootcause::Result<ModuleGraph> {
    ModuleGraph::discover(roots, |path| {
        let canonical = fs::canonicalize(path).inspect_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                missing.insert(path.to_owned());
            }
        })?;

        let text = if let Some(source) = sources.get(&canonical) {
            source.clone()
        } else {
            let source = fs::read_to_string(&canonical)?;
            sources.insert(canonical.clone(), source.clone());

            source
        };

        Ok(SourceFile { path: canonical, text })
    })
    .map_err(|error| report!("could not discover Rust modules").attach(error))
}

fn collect_findings(
    path: &Path,
    source: &str,
    rules: &SelectedRules,
    modules: &ModuleGraph,
) -> rootcause::Result<Vec<RuleFinding>> {
    let file = parse_source(path, source)?;

    let ctx = FileContext {
        path,
        source,
        file: &file,
        modules,
    };

    let mut findings = Vec::new();

    for rule in rules.iter() {
        let plan = rule.analyze(&ctx)?;

        findings.extend(plan.into_findings().into_iter().map(|finding| RuleFinding {
            rule_id: rule.id(),
            finding,
        }));
    }

    findings.sort_by_key(|finding| (finding.finding.position.line, finding.finding.position.column));

    Ok(findings)
}

fn parse_source(path: &Path, source: &str) -> rootcause::Result<File> {
    syn::parse_file(source).map_err(|error| {
        report!("could not parse Rust source")
            .attach(format!("path={}", path.display()))
            .attach(format!("error={error}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_project_context_when_module_declarations_change_rebuilds_ancestry() {
        let (_directory, root, mut project) = project();
        let child = root.with_file_name("child.rs");

        assert_eq!(project.modules.anchor(&child, &[], 0), Ok("crate::child".to_owned()));

        let source = r#"
            #[path = "child.rs"]
            mod renamed;
        "#;

        let parsed = syn::parse_file(source).unwrap();
        project.update(&root, source, &parsed).unwrap();

        assert_eq!(project.modules.anchor(&child, &[], 0), Ok("crate::renamed".to_owned()));
        project.ensure_unchanged().unwrap();
    }

    #[rstest::rstest]
    #[case::changed_source("lib.rs", "Rust project changed during fixing")]
    #[case::appearing_candidate("child/mod.rs", "Rust module candidate appeared during fixing")]
    fn test_project_context_when_consulted_inputs_change_rejects_writes(#[case] filename: &str, #[case] message: &str) {
        let (_directory, root, project) = project();
        let changed = root.parent().unwrap().join(filename);
        std::fs::create_dir_all(changed.parent().unwrap()).unwrap();
        std::fs::write(&changed, "").unwrap();

        let error = project.ensure_unchanged().unwrap_err();

        // Reports include source frames; assert the cause and affected input independently of rendering.
        let diagnostic = error.to_string();

        assert!(diagnostic.contains(message), "{diagnostic}");
        assert!(
            diagnostic.contains(&format!("path={}", changed.display())),
            "{diagnostic}"
        );
    }

    fn project() -> (tempfile::TempDir, PathBuf, ProjectContext) {
        let directory = tempfile::tempdir().unwrap();

        std::fs::write(
            directory.path().join("Cargo.toml"),
            r#"
            [package]
            name = "module-project-fixture"
            version = "0.1.0"
            edition = "2024"
            [lib]
            path = "lib.rs"
            [workspace]
        "#,
        )
        .unwrap();

        let root = directory.path().join("lib.rs");

        std::fs::write(
            &root,
            r"
            mod child;
        ",
        )
        .unwrap();

        std::fs::write(directory.path().join("child.rs"), "").unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        let rules = SelectedRules::try_from(vec!["path-anchoring".to_owned()]).unwrap();
        let project = ProjectContext::load(std::slice::from_ref(&root), &rules, Mode::Write).unwrap();

        (directory, root, project)
    }
}
