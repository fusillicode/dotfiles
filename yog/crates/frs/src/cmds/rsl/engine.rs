//! Write mode applies selected rewrites before rustfmt. By default, modified and renamed
//! Git files get only the visibility rule and rustfmt. All other selections finish with blank-lines.
//! Explicit `--rules` selections also finish with blank-lines, even on existing files.
//! Rustfmt exclusions do not suppress RSL rules.
//! Plan aliases and calls together because qualifying a call can free an alias.
//! Report mode inspects the input without writing. Write mode reports on the final output.
//!
//! One pass can miss edits even with upfront formatting. The final `rustfmt` can expose a
//! relative path. A child rewrite can free a parent alias. See `tests/rsl_rewrite.rs`.
//!
//! After changes, recheck the rules that run before `rustfmt` across all selected files in memory.
//! Reformat only files with new edits, including spacing changes made after rustfmt.
//!
//! Stop when output is unchanged. To bound cycles, fail if rules still produce edits after
//! three formatting passes. A discovery error leaves earlier writes on disk.
//! We save the entire batch before running rustfmt, so a rustfmt failure can leave
//! every file in that batch partially processed.

use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use rootcause::report;
use syn::File;

use crate::cmds::rsl::Mode;
use crate::cmds::rsl::crate_roots;
use crate::cmds::rsl::input_files::InputFile;
use crate::cmds::rsl::mod_resolution::ModuleGraph;
use crate::cmds::rsl::mod_resolution::SourceFile;
use crate::cmds::rsl::output::FileReport;
use crate::cmds::rsl::output::RuleFinding;
use crate::cmds::rsl::rules::BLANK_LINES_RULE;
use crate::cmds::rsl::rules::Rule;
use crate::cmds::rsl::rules::SelectedRules;
use crate::cmds::rsl::rustfmt;

pub struct FileContext<'ast> {
    pub path: &'ast Path,
    pub source: &'ast str,
    pub file: &'ast File,
    project: &'ast mut ProjectContext,
}

impl FileContext<'_> {
    // Require a known owner and a uniform edition across its entire workspace.
    pub fn all_workspace_targets_use_edition(&mut self, edition: &str) -> rootcause::Result<bool> {
        self.project.modules()?;
        let project = &self.project;

        Ok(project.modules.as_ref().is_some_and(|graph| {
            graph.all_owners_match(self.path, |root| {
                project.workspace_editions.get(root).and_then(Option::as_deref) == Some(edition)
            })
        }))
    }

    pub fn modules(&mut self) -> rootcause::Result<&ModuleGraph> {
        self.project.modules()
    }
}

pub fn process_files(inputs: Vec<InputFile<'_>>, mode: Mode) -> rootcause::Result<Vec<FileReport>> {
    let canonical_paths: Vec<_> = inputs
        .iter()
        .map(|input| fs::canonicalize(&input.path))
        .collect::<Result<_, _>>()
        .map_err(|error| report!("Could not read Rust source").attach(error))?;

    let needs_modules = inputs
        .iter()
        .any(|input| input.rules.iter().any(Rule::needs_module_context));

    let mut project = ProjectContext::load(&canonical_paths, needs_modules, mode)?;
    let mut visited = HashSet::new();
    let mut processed = Vec::new();

    for (input, canonical) in inputs.into_iter().zip(canonical_paths) {
        if !visited.insert(canonical.clone()) {
            continue;
        }

        let source = project
            .sources
            .get(&canonical)
            .cloned()
            .ok_or_else(|| report!("Missing Rust source snapshot"))?;

        processed.push(ProcessedFile {
            path: input.path,
            rules: input.rules,
            canonical,
            source,
            spacing_changed: false,
        });
    }

    if matches!(mode, Mode::Write) {
        rewrite(&mut processed, &mut project)?;
    }

    let mut reports = Vec::new();

    for file in processed {
        reports.push(FileReport {
            path: file.path,
            findings: collect_findings(&file.canonical, &file.source, file.rules, &mut project)?,
        });
    }

    Ok(reports)
}

fn rewrite(files: &mut [ProcessedFile], project: &mut ProjectContext) -> rootcause::Result<()> {
    const MAX_PASSES: usize = 3;

    for pass in 0..=MAX_PASSES {
        let mut pending = Vec::new();

        for file in &mut *files {
            file.apply_rules(file.rules.before_rustfmt(), project)?;

            if pass == 0 || file.spacing_changed || !project.matches_snapshot(file) {
                pending.push(file);
            }
        }

        if pending.is_empty() {
            return Ok(());
        }

        if pass == MAX_PASSES {
            return Err(
                report!("Rewrites did not stabilize after {MAX_PASSES} rsl passes").attach(format!(
                    "paths={:?}",
                    pending.iter().map(|file| &file.path).collect::<Vec<_>>()
                )),
            );
        }

        project.ensure_unchanged()?;
        format_pending(&mut pending, project)?;

        if pending.iter().all(|file| project.matches_snapshot(file)) {
            break;
        }

        project.refresh_snapshots(&pending);
    }

    Ok(())
}

fn format_pending(pending: &mut [&mut ProcessedFile], project: &mut ProjectContext) -> rootcause::Result<()> {
    let scopes = rustfmt::Scopes::new(pending.iter().map(|file| file.canonical.as_path()));

    // Group adjacent files to save rustfmt startup time without changing write order.
    let groups = pending
        .chunk_by_mut(|a, b| {
            project.edition(&a.canonical) == project.edition(&b.canonical)
                && scopes.root(&a.canonical) == scopes.root(&b.canonical)
        })
        .collect::<Vec<_>>();

    for group in groups {
        let capacity = rustfmt::batch_capacity(group.iter().map(|file| file.canonical.as_path()));

        for batch in group.chunks_mut(capacity) {
            format_batch(batch, project)?;
        }
    }

    Ok(())
}

fn format_batch(batch: &mut [&mut ProcessedFile], project: &mut ProjectContext) -> rootcause::Result<()> {
    // On failure, stop without rollback. The whole batch may retain unfinished edits.
    for file in &*batch {
        file.save_before_rustfmt(project)?;
    }

    let edition = batch.first().and_then(|file| project.edition(&file.canonical));
    rustfmt::format(batch.iter().map(|file| file.canonical.as_path()), edition)?;

    for file in batch {
        file.finish_formatting(project)?;
    }

    Ok(())
}

struct ProcessedFile<'a> {
    path: PathBuf,
    rules: &'a SelectedRules,
    canonical: PathBuf,
    source: String,
    spacing_changed: bool,
}

impl ProcessedFile<'_> {
    fn apply_rules(
        &mut self,
        rules: impl Iterator<Item = &'static dyn Rule>,
        project: &mut ProjectContext,
    ) -> rootcause::Result<()> {
        let mut rules = rules.peekable();

        if rules.peek().is_none() {
            return Ok(());
        }

        let mut parsed = parse_source(&self.canonical, &self.source)?;

        if project.sources.get(&self.canonical) != Some(&self.source) {
            project.update(&self.canonical, &self.source, &parsed)?;
        }

        for rule in rules {
            let mut ctx = FileContext {
                path: &self.canonical,
                source: &self.source,
                file: &parsed,
                project,
            };

            let next = rule.analyze(&mut ctx)?.apply_edits()?;

            if next != self.source {
                parsed = parse_source(&self.canonical, &next)?;
                project.update(&self.canonical, &next, &parsed)?;
                self.source = next;
            }
        }

        Ok(())
    }

    fn save_before_rustfmt(&self, project: &ProjectContext) -> rootcause::Result<()> {
        let original = project
            .disk_sources
            .get(&self.canonical)
            .ok_or_else(|| report!("Missing Rust source snapshot"))?;

        self.save(original)
    }

    fn finish_formatting(&mut self, project: &mut ProjectContext) -> rootcause::Result<()> {
        let formatted = fs::read_to_string(&self.canonical)?;

        if matches!(self.rules, SelectedRules::Modified) {
            self.source = formatted;
            project.sources.insert(self.canonical.clone(), self.source.clone());

            return Ok(());
        }

        self.source.clone_from(&formatted);
        self.apply_rules(std::iter::once(BLANK_LINES_RULE), project)?;

        // A new blank line can break a comment group that rustfmt aligned as a unit.
        self.spacing_changed = self.source != formatted && !project.matches_snapshot(self);

        self.save(&formatted)
    }

    fn save(&self, expected: &str) -> rootcause::Result<()> {
        if fs::canonicalize(&self.path).ok().as_ref() != Some(&self.canonical)
            || fs::read_to_string(&self.canonical)?.as_str() != expected
        {
            return Err(report!("Rust source changed during fixing").attach(format!("path={}", self.path.display())));
        }

        if self.source != expected {
            fs::write(&self.canonical, &self.source).map_err(|error| {
                report!("Could not write Rust source")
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
    workspace_editions: HashMap<PathBuf, Option<String>>,
    sources: HashMap<PathBuf, String>,
    disk_sources: HashMap<PathBuf, String>,
    missing_sources: HashSet<PathBuf>,
    modules: Option<ModuleGraph>,
}

impl ProjectContext {
    fn load(paths: &[PathBuf], needs_modules: bool, mode: Mode) -> rootcause::Result<Self> {
        let mut sources = HashMap::new();

        for path in paths {
            sources.insert(
                path.clone(),
                fs::read_to_string(path).map_err(|error| {
                    report!("Could not read Rust source")
                        .attach(format!("path={}", path.display()))
                        .attach(error)
                })?,
            );
        }

        let discovery = if needs_modules || matches!(mode, Mode::Write) {
            crate_roots::discover(paths)?
        } else {
            crate_roots::CrateRoots::default()
        };

        let mut missing_sources = HashSet::new();
        let mut roots = Vec::new();
        let mut modules = Some(ModuleGraph::default());

        // Only path resolution and target-specific editions need workspace modules.
        // Defer traversal until a rule needs it unless editions require module ancestry.
        if !discovery.roots.is_empty() && (needs_modules || discovery.has_target_overrides) {
            modules = if discovery.needs_ancestry_for_editions(paths) {
                Some(discover_modules(&discovery.roots, &mut sources, &mut missing_sources)?)
            } else {
                None
            };

            roots = discovery.roots;
        }

        let mut disk_sources = sources.clone();

        for manifest in discovery.manifests {
            let text = fs::read_to_string(&manifest)
                .map_err(|error| report!("Could not read Cargo manifest").attach(error))?;

            disk_sources.insert(manifest, text);
        }

        Ok(Self {
            roots,
            editions: discovery.editions,
            workspace_editions: discovery.workspace_editions,
            sources,
            disk_sources,
            missing_sources,
            modules,
        })
    }

    fn modules(&mut self) -> rootcause::Result<&ModuleGraph> {
        match self.modules {
            Some(ref graph) => Ok(graph),
            None => self.discover_modules(),
        }
    }

    // Prefer a target edition shared by all owning targets, then the package
    // edition. Without either, let rustfmt choose its default.
    fn edition(&self, path: &Path) -> Option<&str> {
        if let Some(edition) = self.editions.get(path) {
            return Some(edition);
        }

        let mut editions = self
            .modules
            .iter()
            .flat_map(|graph| graph.crate_roots(path))
            .map(|root| self.editions.get(root));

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
        let topology_changed = self
            .modules
            .as_ref()
            .is_some_and(|graph| !graph.matches_structure(path, parsed));

        self.sources.insert(path.to_owned(), source.to_owned());

        if topology_changed {
            self.discover_modules()?;
        }

        Ok(())
    }

    fn discover_modules(&mut self) -> rootcause::Result<&ModuleGraph> {
        let graph = discover_modules(&self.roots, &mut self.sources, &mut self.missing_sources)?;

        for (path, source) in &self.sources {
            self.disk_sources.entry(path.clone()).or_insert_with(|| source.clone());
        }

        Ok(self.modules.insert(graph))
    }

    fn matches_snapshot(&self, file: &ProcessedFile) -> bool {
        self.disk_sources.get(&file.canonical) == Some(&file.source)
    }

    fn refresh_snapshots(&mut self, files: &[&mut ProcessedFile]) {
        for file in files {
            self.disk_sources.insert(file.canonical.clone(), file.source.clone());
        }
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
                .map_err(|error| report!("Could not check module candidate").attach(error))?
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
    .map_err(|error| report!("Could not discover Rust modules").attach(error))
}

fn collect_findings(
    path: &Path,
    source: &str,
    rules: &SelectedRules,
    project: &mut ProjectContext,
) -> rootcause::Result<Vec<RuleFinding>> {
    let file = parse_source(path, source)?;

    let mut ctx = FileContext {
        path,
        source,
        file: &file,
        project,
    };

    let mut findings = Vec::new();

    for rule in rules.iter() {
        let plan = rule.analyze(&mut ctx)?;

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
        report!("Could not parse Rust source")
            .attach(format!("path={}", path.display()))
            .attach(format!("error={error}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmds::rsl::mod_resolution::ResolutionError;

    #[test]
    fn test_path_anchoring_when_graph_is_deferred_resolves_on_the_first_analysis() {
        let (_directory, root, mut project) = project();
        let rules = SelectedRules::try_from(vec!["path-anchoring".to_owned()]).unwrap();
        let rule = rules.iter().next().unwrap();
        let source = "mod child; use self::child::Item;";
        let file = syn::parse_file(source).unwrap();
        project.update(&root, source, &file).unwrap();

        assert!(project.modules.is_none());

        let mut ctx = FileContext {
            path: &root,
            source,
            file: &file,
            project: &mut project,
        };

        let rewritten = rule.analyze(&mut ctx).unwrap().apply_edits().unwrap();

        assert_eq!(rewritten, "mod child; use crate::child::Item;");
    }

    #[test]
    fn test_project_context_when_lookup_is_unknown_reuses_the_loaded_graph() {
        let (_directory, root, mut project) = project();
        let missing = root.with_file_name("unknown.rs");

        let first = project.modules().unwrap().anchor(&missing, &[], 0);
        // A fresh discovery would now see conflicting child candidates.
        let child = root.with_file_name("child.rs");
        let alternative = root.with_file_name("child").join("mod.rs");
        fs::create_dir(alternative.parent().unwrap()).unwrap();
        fs::write(alternative, "").unwrap();
        let second = project.modules().unwrap().anchor(&child, &[], 0);

        assert_eq!(first, Err(ResolutionError::UnknownModule));
        assert_eq!(second, Ok("crate::child".to_owned()));
    }

    #[rstest::rstest]
    #[case::before_lookup(false)]
    #[case::after_lookup(true)]
    fn test_project_context_when_module_declarations_change_uses_current_ancestry(#[case] load_first: bool) {
        let (_directory, root, mut project) = project();
        let child = root.with_file_name("child.rs");

        if load_first {
            let original = project.modules().unwrap().anchor(&child, &[], 0);

            assert_eq!(original, Ok("crate::child".to_owned()));
        }

        let source = r#"
            #[path = "child.rs"]
            mod renamed;
        "#;

        let parsed = syn::parse_file(source).unwrap();
        project.update(&root, source, &parsed).unwrap();
        let renamed = project.modules().unwrap().anchor(&child, &[], 0);

        assert_eq!(renamed, Ok("crate::renamed".to_owned()));

        project.ensure_unchanged().unwrap();
    }

    #[rstest::rstest]
    #[case::changed_source("lib.rs", "Rust project changed during fixing")]
    #[case::discovered_source("child.rs", "Rust project changed during fixing")]
    #[case::appearing_candidate("child/mod.rs", "Rust module candidate appeared during fixing")]
    fn test_project_context_when_consulted_inputs_change_rejects_writes(#[case] filename: &str, #[case] message: &str) {
        let (_directory, root, mut project) = project();

        project.modules().unwrap();

        let changed = root.parent().unwrap().join(filename);
        std::fs::create_dir_all(changed.parent().unwrap()).unwrap();
        std::fs::write(&changed, "// changed").unwrap();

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
        let project = ProjectContext::load(std::slice::from_ref(&root), true, Mode::Write).unwrap();

        (directory, root, project)
    }
}
