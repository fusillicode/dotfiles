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

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;

use rootcause::report;
use rootcause::report_collection::ReportCollection;
use syn::File;

use crate::cmds::rsl::Mode;
use crate::cmds::rsl::compiler;
use crate::cmds::rsl::compiler::Driver;
use crate::cmds::rsl::crate_roots;
use crate::cmds::rsl::crate_roots::CargoTarget;
use crate::cmds::rsl::input_files;
use crate::cmds::rsl::input_files::InputFile;
use crate::cmds::rsl::input_files::InputFiles;
use crate::cmds::rsl::mod_resolution::ModuleGraph;
use crate::cmds::rsl::mod_resolution::SourceFile;
use crate::cmds::rsl::output::FileReport;
use crate::cmds::rsl::output::RuleFinding;
use crate::cmds::rsl::rules::BLANK_LINES_RULE;
use crate::cmds::rsl::rules::DylintRule;
use crate::cmds::rsl::rules::SelectedRules;
use crate::cmds::rsl::rules::SourceRule;
use crate::cmds::rsl::rustfmt;

pub struct FileContext<'ast> {
    pub path: &'ast Path,
    pub source: &'ast str,
    pub file: &'ast File,
    project: &'ast mut ProjectContext,
}

impl FileContext<'_> {
    pub fn modules(&mut self) -> rootcause::Result<&ModuleGraph> {
        self.project.modules()
    }
}

const MAX_PASSES: usize = 3;

pub type Incomplete = BTreeMap<(PathBuf, &'static str), IncompleteReason>;

type TargetFailure = Rc<(CargoTarget, String)>;

pub enum IncompleteReason {
    File(String),
    Target(TargetFailure),
}

fn record_incomplete(incomplete: &mut Incomplete, path: &Path, rules: impl Iterator<Item = DylintRule>, reason: &str) {
    incomplete.extend(rules.map(|rule| ((path.to_owned(), rule.id), IncompleteReason::File(reason.to_owned()))));
}

#[cfg(unix)]
fn has_multiple_links(path: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    Ok(fs::metadata(path)?.nlink() > 1)
}

pub fn process_files(
    files: InputFiles,
    rules: &SelectedRules,
    mode: Mode,
) -> rootcause::Result<(Vec<FileReport>, Incomplete)> {
    let select = |paths: Vec<PathBuf>| paths.into_iter().map(|path| InputFile { path, rules }).collect();

    let (inputs, project) = match files {
        InputFiles::Git(scope) => (input_files::git_files(scope, rules)?, None),
        InputFiles::Explicit(paths) => (select(paths), None),
        InputFiles::Cargo(package) => {
            let (project, paths) = ProjectContext::cargo_files(package.as_deref())?;

            (select(paths), Some(project))
        }
    };

    let canonical_paths: Vec<_> = inputs
        .iter()
        .map(|input| fs::canonicalize(&input.path))
        .collect::<Result<_, _>>()
        .map_err(|error| report!("Could not read Rust source").attach(error))?;

    let driver = inputs.iter().any(|input| input.rules.has_dylint()).then(Driver::load);

    let needs_modules = driver.as_ref().is_some_and(Result::is_ok)
        || inputs
            .iter()
            .any(|input| input.rules.source().any(SourceRule::needs_module_context));

    let mut project = match project {
        Some(project) => project,
        None => ProjectContext::load(&canonical_paths, needs_modules, mode, driver.is_some())?,
    };

    let mut visited = HashSet::new();
    let mut processed = Vec::new();
    let mut incomplete = Incomplete::new();

    for (input, canonical) in inputs.into_iter().zip(canonical_paths) {
        if !visited.insert(canonical.clone()) {
            continue;
        }

        #[cfg(unix)]
        if matches!(mode, Mode::Write) && input.rules.has_dylint() && has_multiple_links(&canonical)? {
            record_incomplete(
                &mut incomplete,
                &input.path,
                input.rules.dylint(),
                "Selected file has multiple hard links",
            );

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
        rewrite(&mut processed.iter_mut().collect::<Vec<_>>(), &mut project)?;
    }

    let mut compiler = match driver {
        Some(Ok(driver)) => compiler_pass(&mut processed, &mut project, &driver, mode)?,
        Some(Err(error)) => {
            let reason = error.to_string();

            for file in &processed {
                record_incomplete(&mut incomplete, &file.path, file.rules.dylint(), &reason);
            }

            CompilerPass::default()
        }
        None => CompilerPass::default(),
    };

    incomplete.extend(compiler.incomplete);

    let mut reports = Vec::new();

    for file in processed {
        let mut findings = collect_findings(&file.canonical, &file.source, file.rules, &mut project)?;

        if let Some(checked) = compiler.checked.remove(&file.canonical) {
            findings.extend(
                checked
                    .diagnostics
                    .into_iter()
                    .map(|diagnostic| diagnostic.finding(matches!(mode, Mode::Write))),
            );
        }

        findings.sort_by_key(|finding| (finding.finding.position.line, finding.finding.position.column));

        reports.push(FileReport {
            path: file.path,
            findings,
        });
    }

    Ok((reports, incomplete))
}

fn rewrite(files: &mut [&mut ProcessedFile], project: &mut ProjectContext) -> rootcause::Result<()> {
    for pass in 0..=MAX_PASSES {
        let mut pending = Vec::new();

        for file in &mut *files {
            file.apply_rules(file.rules.before_rustfmt(), project)?;

            if pass == 0 || file.spacing_changed || !project.matches_snapshot(file) {
                pending.push(&mut **file);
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

#[derive(Default)]
struct CompilerPass {
    checked: compiler::Checks,
    incomplete: Incomplete,
}

fn compiler_pass(
    files: &mut [ProcessedFile<'_>],
    project: &mut ProjectContext,
    driver: &Driver,
    mode: Mode,
) -> rootcause::Result<CompilerPass> {
    let mut pass = check_targets(files, project, driver);

    if matches!(mode, Mode::Report) {
        return Ok(pass);
    }

    // Compiler rules re-resolve imports between edits. Allow each selected
    // rule its first pass in addition to the usual stabilization retries.
    let rules = files
        .iter()
        .map(|file| file.rules.dylint().count())
        .max()
        .unwrap_or_default();

    for _ in 0..MAX_PASSES.saturating_add(rules.saturating_sub(1)) {
        project.ensure_unchanged()?;
        let changes = apply_compiler_edits(files, project, &pass)?;

        if changes.is_empty() {
            break;
        }

        let mut pending: Vec<_> = files
            .iter_mut()
            .enumerate()
            .filter_map(|(index, file)| changes.contains_key(&index).then_some(file))
            .collect();

        // Removing a grouped import can expose a relative path to a source rule.
        if let Err(error) = rewrite(&mut pending, project) {
            // None of the compiler edits have been validated yet.
            restore_unchecked(files, project, &pass, &mut CompilerPass::default(), changes)
                .map_err(|failure| failure.attach(error.to_string()))?;

            return Err(error);
        }

        project.refresh_snapshots(&pending);
        let mut next = check_targets(files, project, driver);
        restore_unchecked(files, project, &pass, &mut next, changes)?;

        // An unrelated target that was already incomplete must not prevent
        // the next rule from running on a successfully rechecked file.
        let lost_coverage = next.incomplete.keys().any(|key| !pass.incomplete.contains_key(key));
        pass = next;

        if lost_coverage {
            break;
        }
    }

    Ok(pass)
}

fn restore_unchecked(
    files: &mut [ProcessedFile<'_>],
    project: &mut ProjectContext,
    previous: &CompilerPass,
    current: &mut CompilerPass,
    mut originals: BTreeMap<usize, String>,
) -> rootcause::Result<()> {
    let mut failures = ReportCollection::new();

    for (index, file) in files.iter_mut().enumerate() {
        let Some(original) = originals.remove(&index) else {
            continue;
        };

        let coverage = previous
            .checked
            .get(&file.canonical)
            .zip(current.checked.get(&file.canonical));

        if coverage.is_some_and(|(before, after)| {
            before.placements == after.placements && before.covered.is_subset(&after.covered)
        }) {
            continue;
        }

        let expected = std::mem::replace(&mut file.source, original);

        if let Err(error) = file.save(&expected) {
            file.source = expected;
            failures.push(error.into_cloneable());
            continue;
        }

        current.checked.remove(&file.canonical);
        project.refresh_snapshots(&[file]);
    }

    if !failures.is_empty() {
        return Err(failures.context("Could not restore all compiler edits").into());
    }

    Ok(())
}

fn check_targets(files: &[ProcessedFile<'_>], project: &mut ProjectContext, driver: &Driver) -> CompilerPass {
    let mut result = CompilerPass::default();
    let mut expected = Vec::new();
    let mut targets = BTreeMap::<CargoTarget, BTreeMap<_, _>>::new();
    for file in files.iter().filter(|file| file.rules.has_dylint()) {
        let owners = match project.owners(&file.canonical) {
            Ok(owners) => owners,
            Err(error) => {
                record_incomplete(
                    &mut result.incomplete,
                    &file.path,
                    file.rules.dylint(),
                    &error.to_string(),
                );
                continue;
            }
        };
        let (rules, unsupported): (Vec<_>, Vec<_>) = file
            .rules
            .dylint()
            .partition(|rule| owners.len() == 1 || rule.checks_all_owners());
        record_incomplete(
            &mut result.incomplete,
            &file.path,
            unsupported.into_iter(),
            "More than one Cargo target owns the file",
        );
        if rules.is_empty() {
            continue;
        }
        for owner in owners.keys() {
            targets
                .entry(owner.clone())
                .or_default()
                .insert(file.canonical.as_path(), rules.clone());
        }
        expected.push((file, owners, rules));
    }

    let (mut checked, errors) = check_batches(driver, &targets, &project.targets);
    for (file, owners, rules) in expected {
        if let Some(failure) = owners.keys().find_map(|owner| errors.get(owner)) {
            result.incomplete.extend(rules.into_iter().map(|rule| {
                (
                    (file.path.clone(), rule.id),
                    IncompleteReason::Target(Rc::clone(failure)),
                )
            }));
            continue;
        }
        let visits = owners.keys().map(|owner| {
            checked
                .get_mut(owner)
                .and_then(|files| files.remove(&file.canonical))
                .unwrap_or_default()
        });
        let Some(mut check) = visits.reduce(|mut agreement, visit| {
            agreement.intersect(visit);
            agreement
        }) else {
            continue;
        };

        let shared = owners.len() > 1 || owners.values().any(|count| *count > 1);
        if check.placements != owners {
            let rejected = rules.iter().copied().filter(|rule| shared || rule.checks_all_owners());
            for rule in rejected {
                check.covered.remove(rule.id);
            }
        }

        let missing = rules.into_iter().filter(|rule| !check.covered.contains(rule.id));
        let reason = if shared {
            "The compiler did not confirm every module placement of the shared file"
        } else {
            "The compiler did not visit the file under the selected target"
        };
        record_incomplete(&mut result.incomplete, &file.path, missing, reason);
        if check.covered.is_empty() {
            continue;
        }

        check.validate(&file.source, project.uniform_2024(&file.canonical));
        result.checked.insert(file.canonical.clone(), check);
    }
    result
}

fn check_batches(
    driver: &Driver,
    targets: &BTreeMap<CargoTarget, compiler::Selection<'_>>,
    all_targets: &[CargoTarget],
) -> (compiler::TargetChecks, BTreeMap<CargoTarget, TargetFailure>) {
    let mut batches = BTreeMap::<_, compiler::Batch>::new();
    for (target, selection) in targets {
        let key = (
            &target.workspace,
            &target.required_features,
            target.batch_selector(all_targets),
        );
        batches.entry(key).or_default().insert(target, selection.clone());
    }

    let mut checked = BTreeMap::new();
    let mut errors = BTreeMap::new();
    let mut pending: Vec<_> = batches.into_values().collect();
    while let Some(batch) = pending.pop() {
        match driver.check(&batch) {
            Ok(results) => checked.extend(results),
            Err(_) if batch.len() > 1 => {
                pending.extend(batch.into_iter().map(|entry| compiler::Batch::from([entry])));
            }
            Err(error) => {
                if let Some(target) = batch.into_keys().next() {
                    errors.insert(target.clone(), Rc::new((target.clone(), error.to_string())));
                }
            }
        }
    }

    (checked, errors)
}

fn apply_compiler_edits(
    files: &mut [ProcessedFile<'_>],
    project: &mut ProjectContext,
    pass: &CompilerPass,
) -> rootcause::Result<BTreeMap<usize, String>> {
    let mut changes = BTreeMap::new();

    for (index, file) in files.iter_mut().enumerate() {
        let Some(checked) = pass.checked.get(&file.canonical) else {
            continue;
        };

        let next = compiler::apply(&file.source, &checked.diagnostics)?;

        if next == file.source {
            continue;
        }

        let previous = std::mem::replace(&mut file.source, next);
        file.save(&previous)?;
        project.refresh_snapshots(&[file]);
        changes.insert(index, previous);
    }

    Ok(changes)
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
        rules: impl Iterator<Item = &'static dyn SourceRule>,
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

        // Cargo can create another link after selection, even before a rollback.
        #[cfg(unix)]
        if self.rules.has_dylint() && has_multiple_links(&self.canonical)? {
            return Err(
                report!("Selected file has multiple hard links").attach(format!("path={}", self.path.display()))
            );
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
    targets: Vec<CargoTarget>,
    metadata_errors: HashMap<PathBuf, rootcause::Report>,
    editions: HashMap<PathBuf, String>,
    workspace_editions: HashMap<PathBuf, Option<String>>,
    sources: HashMap<PathBuf, String>,
    disk_sources: HashMap<PathBuf, String>,
    missing_sources: HashSet<PathBuf>,
    modules: Option<ModuleGraph>,
}

impl ProjectContext {
    fn cargo_files(package: Option<&str>) -> rootcause::Result<(Self, Vec<PathBuf>)> {
        let manifest = std::env::current_dir()?.join("Cargo.toml");
        let mut discovery = crate_roots::discover(&[manifest], false)?;

        if discovery.packages.is_empty() {
            return Err(report!("No Cargo workspace found"));
        }

        if let Some(name) = package {
            discovery.packages.retain(|member, _| member == name);

            if discovery.packages.is_empty() {
                return Err(report!("Unknown workspace package").attach(format!("package={name}")));
            }
        }

        let manifests: HashSet<_> = std::mem::take(&mut discovery.packages).into_values().collect();
        let mut project = Self::from_roots(&[], discovery, true)?;

        // A #[path] module can live in another package. Require explicit selection for those files.
        let mut paths: Vec<_> = project
            .modules()?
            .source_files()
            .filter_map(|(file, root)| {
                let manifest = crate_roots::manifest_for(root)?;

                (manifests.contains(&manifest) && crate_roots::manifest_for(file)? == manifest).then(|| file.to_owned())
            })
            .collect();

        // A syntax error keeps a target root out of the module graph. Select it
        // from Cargo metadata so it gets the same parse error as an explicit path.
        for target in &project.targets {
            if target.root.extension().is_some_and(|ext| ext == "rs")
                && crate_roots::manifest_for(&target.root).is_some_and(|manifest| manifests.contains(&manifest))
            {
                paths.push(target.root.clone());
            }
        }

        paths.sort();
        paths.dedup();

        Ok((project, paths))
    }

    fn load(paths: &[PathBuf], needs_modules: bool, mode: Mode, allow_incomplete: bool) -> rootcause::Result<Self> {
        let discovery = if needs_modules || matches!(mode, Mode::Write) {
            crate_roots::discover(paths, allow_incomplete)?
        } else {
            crate_roots::CrateRoots::default()
        };

        Self::from_roots(paths, discovery, needs_modules)
    }

    fn from_roots(
        paths: &[PathBuf],
        discovery: crate_roots::CrateRoots,
        needs_modules: bool,
    ) -> rootcause::Result<Self> {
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

        let mut missing_sources = HashSet::new();
        let mut roots = Vec::new();
        let mut modules = Some(ModuleGraph::default());

        // Only path resolution and target-specific editions need workspace modules.
        // Defer traversal until a rule needs it unless editions require module ancestry.
        if !discovery.roots.is_empty() && (needs_modules || discovery.has_target_overrides) {
            modules = if paths.is_empty() || discovery.needs_ancestry_for_editions(paths) {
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
            targets: discovery.targets,
            metadata_errors: discovery.metadata_errors,
            editions: discovery.editions,
            workspace_editions: discovery.workspace_editions,
            sources,
            disk_sources,
            missing_sources,
            modules,
        })
    }

    fn owners(&mut self, path: &Path) -> rootcause::Result<BTreeMap<CargoTarget, usize>> {
        if let Some(error) = crate_roots::manifest_for(path).and_then(|manifest| self.metadata_errors.get(&manifest)) {
            return Err(report!("Could not determine the owning Cargo target").attach(error.to_string()));
        }

        let mut roots = BTreeMap::<_, usize>::new();
        for root in self.modules()?.crate_roots(path) {
            let count = roots.entry(root.to_owned()).or_default();
            *count = count.saturating_add(1);
        }

        if roots.is_empty() {
            return Err(report!("No owning Cargo target"));
        }

        let mut owners = BTreeMap::new();
        for (root, count) in roots {
            let mut matching = self.targets.iter().filter(|target| target.root == root).peekable();
            if matching.peek().is_none() {
                return Err(report!("No owning Cargo target"));
            }
            owners.extend(matching.map(|target| (target.clone(), count)));
        }
        Ok(owners)
    }

    // ACK: Undiscovered workspaces, aliases of include! or its module, and
    // indirect macro invocations can hide older consumers. Lifting a call
    // can silently change temporary drop order for those consumers.
    fn uniform_2024(&self, path: &Path) -> bool {
        self.modules.as_ref().is_some_and(|graph| {
            graph.all_owners_match(path, |root| {
                self.workspace_editions.get(root).and_then(Option::as_deref) == Some("2024")
            })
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

    for rule in rules.source() {
        let plan = rule.analyze(&mut ctx)?;

        findings.extend(plan.into_findings().into_iter().map(|finding| RuleFinding {
            rule_id: rule.id(),
            finding,
        }));
    }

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
        let rule = rules.source().next().unwrap();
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
        let project = ProjectContext::load(std::slice::from_ref(&root), true, Mode::Write, false).unwrap();

        (directory, root, project)
    }
}
