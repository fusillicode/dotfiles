//! Discover module ancestry from explicit crate roots and a source reader, without compiling Rust.
//!
//! Keep separate occurrences when several modules use the same source file.
//!
//! Like the rewriting rules, discovery trusts explicit declarations: arbitrary macro
//! and attribute expansions are assumed not to relocate them or add hidden occurrences.
//! Literal includes are still followed; computed include paths remain unresolved.

use std::collections::HashMap;
use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use syn::File;

use crate::cmds::rsl::mod_resolution::declarations::ModuleStructure;
use crate::cmds::rsl::mod_resolution::discovery::ModuleResolution;

mod declarations;
mod discovery;

/// The reader supplies the canonical identity as well as the source snapshot.
pub struct SourceFile {
    pub path: PathBuf,
    pub text: String,
}

#[derive(Default)]
pub struct ModuleGraph {
    modules: Vec<Module>,
    unresolved_files: HashSet<PathBuf>,
    unresolved_include_roots: HashSet<usize>,
    unexpanded_roots: HashSet<usize>,
    structures: HashMap<PathBuf, Vec<ModuleStructure>>,
}

impl ModuleGraph {
    pub fn discover(roots: &[PathBuf], read: impl FnMut(&Path) -> io::Result<SourceFile>) -> io::Result<Self> {
        let discovery = discovery::resolve_roots(roots, read)?;

        let mut graph = Self {
            structures: discovery.structures,
            ..Self::default()
        };

        let mut pending: Vec<(Option<usize>, ModuleResolution)> =
            discovery.roots.into_iter().rev().map(|root| (None, root)).collect();

        while let Some((parent, resolution)) = pending.pop() {
            match resolution {
                ModuleResolution::Module { description, children } => {
                    let id = graph.modules.len();
                    let crate_root = parent.unwrap_or(id);
                    let addressable = description.placement.is_addressable();

                    graph.modules.push(Module {
                        file: description.file,
                        inline: description.inline,
                        addressable,
                        crate_root,
                    });

                    pending.extend(children.into_iter().rev().map(|child| (Some(crate_root), child)));
                }
                ModuleResolution::UnresolvedFiles(files) => graph.unresolved_files.extend(files),
                ModuleResolution::UnresolvedInclude => {
                    if let Some(parent) = parent {
                        graph.unresolved_include_roots.insert(parent);
                    }
                }
                ModuleResolution::UnexpandedModules => {
                    if let Some(parent) = parent {
                        graph.unexpanded_roots.insert(parent);
                    }
                }
                ModuleResolution::Missing => {}
            }
        }

        Ok(graph)
    }

    // ACK:A Computed includes can block path-anchoring, item-ordering and both message-case rules across packages.
    // WHY: Missed style fixes are tolerable. Tracking includes across Cargo configurations
    // costs more than the coverage it recovers, and weakening the guard risks editing shared files.
    // IF: Computed includes block any affected rule in a workspace we regularly rewrite.
    pub fn placements_known(&self, file: &Path) -> bool {
        !self.unresolved_files.contains(file)
            && self.unresolved_include_roots.is_empty()
            && self
                .modules
                .iter()
                .filter(|module| module.file == file && !module.inline)
                .all(|module| module.addressable && !self.unexpanded_roots.contains(&module.crate_root))
    }

    /// Only declared Rust modules and target roots, never arbitrary include! inputs.
    pub fn source_files(&self) -> impl Iterator<Item = (&Path, &Path)> {
        self.modules
            .iter()
            .filter(|module| module.addressable && !module.inline)
            .filter(|module| module.file.extension().is_some_and(|ext| ext == "rs"))
            .filter_map(|module| {
                Some((
                    module.file.as_path(),
                    self.modules.get(module.crate_root)?.file.as_path(),
                ))
            })
    }

    /// One root per file placement. Inline modules share their enclosing placement.
    pub fn crate_roots(&self, file: &Path) -> impl Iterator<Item = &Path> {
        self.modules
            .iter()
            .filter(move |module| module.file == file && !module.inline)
            .filter_map(|module| self.modules.get(module.crate_root))
            .map(|root| root.file.as_path())
    }

    pub fn all_owners_match(&self, file: &Path, matches: impl Fn(&Path) -> bool) -> bool {
        let mut owners = self.crate_roots(file).peekable();

        // An unresolved include! can reach any selected file, even across workspaces.
        // It cannot establish ownership on its own.
        !self.unresolved_files.contains(file)
            && owners.peek().is_some()
            && owners.all(&matches)
            && self
                .unresolved_include_roots
                .iter()
                .all(|id| self.modules.get(*id).is_some_and(|root| matches(&root.file)))
    }

    pub fn matches_structure(&self, file: &Path, parsed: &File) -> bool {
        self.structures
            .get(file)
            .is_none_or(|previous| *previous == ModuleStructure::collect(&parsed.items))
    }
}

struct Module {
    file: PathBuf,
    inline: bool,
    addressable: bool,
    crate_root: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_module_graph_when_sources_have_aliases_reuses_canonical_snapshots_and_preserves_occurrences() {
        let root = PathBuf::from("/src/lib.rs");
        let shared = PathBuf::from("/src/shared.rs");
        let mut reads = Vec::new();

        let graph = ModuleGraph::discover(std::slice::from_ref(&root), |path| {
            reads.push(path.to_owned());

            let source = if path == root {
                SourceFile {
                    path: root.clone(),
                    text: r#"
                        #[path = "alias.rs"]
                        mod first;
                        #[path = "shared.rs"]
                        mod second;
                        #[path = "alias.rs"]
                        mod third;
                    "#
                    .to_owned(),
                }
            } else {
                SourceFile {
                    path: shared.clone(),
                    text: String::new(),
                }
            };

            Ok(source)
        })
        .unwrap();

        assert_eq!(reads, vec![root.clone(), PathBuf::from("/src/alias.rs")]);
        assert_eq!(graph.crate_roots(&shared).collect::<Vec<_>>(), vec![root.as_path(); 3]);
    }

    #[test]
    fn test_module_graph_when_a_cycle_uses_a_file_alias_rejects_its_canonical_context() {
        let root = PathBuf::from("/src/lib.rs");

        let graph = ModuleGraph::discover(std::slice::from_ref(&root), |_| {
            Ok(SourceFile {
                path: root.clone(),
                text: r#"
                #[path = "alias.rs"]
                mod recursive;
            "#
                .to_owned(),
            })
        })
        .unwrap();

        assert!(!graph.placements_known(&root));
    }

    #[rstest::rstest]
    #[case::permission(io::ErrorKind::PermissionDenied)]
    #[case::interrupted(io::ErrorKind::Interrupted)]
    fn test_module_graph_when_reading_fails_propagates_the_io_error(#[case] kind: io::ErrorKind) {
        let outcome = ModuleGraph::discover(&[PathBuf::from("/src/lib.rs")], |_| Err(io::Error::from(kind)));

        assert_eq!(outcome.map(|_| ()).map_err(|error| error.kind()), Err(kind));
    }

    #[rstest::rstest]
    #[case::named_file("/src/outer.rs", "/src/outer/inner.rs", "mod outer;", "mod inner;")]
    #[case::mod_rs("/src/outer/mod.rs", "/src/outer/inner.rs", "mod outer;", "mod inner;")]
    #[case::attributed_file(
        "/src/custom.rs",
        "/src/inner.rs",
        "#[path = \"custom.rs\"] mod outer;",
        "mod inner;"
    )]
    #[case::attributed_child("/src/outer.rs", "/src/inner.rs", "mod outer;", "#[path = \"inner.rs\"] mod inner;")]
    fn test_module_graph_when_discovering_external_modules_follows_rust_file_layout(
        #[case] outer: &str,
        #[case] inner: &str,
        #[case] root_source: &str,
        #[case] outer_source: &str,
    ) {
        let graph = discover(
            &[("/src/lib.rs", root_source), (outer, outer_source), (inner, "")],
            &["/src/lib.rs"],
        );

        assert_eq!(
            graph.crate_roots(Path::new(inner)).collect::<Vec<_>>(),
            vec![Path::new("/src/lib.rs")]
        );
    }

    #[test]
    fn test_module_graph_when_inline_modules_override_directories_follows_nested_paths() {
        let graph = discover(
            &[
                (
                    "/src/lib.rs",
                    r"
                    mod outer;
                ",
                ),
                (
                    "/src/outer.rs",
                    r#"
                    mod inline {
                        #[path = "custom.rs"]
                        mod child;
                    }
                    #[path = "alternate"]
                    mod other {
                        mod child;
                    }
                "#,
                ),
                ("/src/outer/inline/custom.rs", ""),
                ("/src/alternate/child.rs", ""),
            ],
            &["/src/lib.rs"],
        );

        assert_eq!(
            graph
                .crate_roots(Path::new("/src/outer/inline/custom.rs"))
                .collect::<Vec<_>>(),
            vec![Path::new("/src/lib.rs")]
        );

        assert_eq!(
            graph
                .crate_roots(Path::new("/src/alternate/child.rs"))
                .collect::<Vec<_>>(),
            vec![Path::new("/src/lib.rs")]
        );
    }

    #[test]
    fn test_module_graph_when_attributes_are_conditional_discovers_all_possible_files() {
        let graph = discover(
            &[
                (
                    "/src/lib.rs",
                    r#"
                    #[cfg_attr(feature = "alternate", path = "alternate.rs")]
                    mod child;
                "#,
                ),
                ("/src/child.rs", ""),
                ("/src/alternate.rs", ""),
            ],
            &["/src/lib.rs"],
        );

        for file in ["/src/child.rs", "/src/alternate.rs"] {
            assert_eq!(
                graph.crate_roots(Path::new(file)).collect::<Vec<_>>(),
                vec![Path::new("/src/lib.rs")]
            );
        }
    }

    #[test]
    fn test_module_graph_when_modules_form_a_cycle_stops_and_rejects_affected_files() {
        let graph = discover(
            &[(
                "/src/lib.rs",
                r#"
            #[path = "lib.rs"]
            mod recursive;
        "#,
            )],
            &["/src/lib.rs"],
        );

        assert!(!graph.placements_known(Path::new("/src/lib.rs")));
    }

    #[test]
    fn test_module_graph_when_both_default_files_exist_rejects_ambiguous_sources() {
        let graph = discover(
            &[
                ("/src/lib.rs", "mod child;"),
                ("/src/child.rs", ""),
                ("/src/child/mod.rs", ""),
            ],
            &["/src/lib.rs"],
        );

        assert!(!graph.placements_known(Path::new("/src/child.rs")));

        assert!(!graph.placements_known(Path::new("/src/child/mod.rs")));
    }

    #[test]
    fn test_module_graph_when_source_is_also_included_rejects_anchoring() {
        let graph = discover(
            &[
                (
                    "/src/lib.rs",
                    r#"
                mod shared;
                mod other {
                    include!("shared.rs");
                }
            "#,
                ),
                (
                    "/src/shared.rs",
                    r"
                mod nested {}
            ",
                ),
            ],
            &["/src/lib.rs"],
        );

        assert!(!graph.placements_known(Path::new("/src/shared.rs")));
    }

    #[test]
    fn test_module_graph_when_included_tokens_are_an_expression_rejects_hidden_contexts() {
        let graph = discover(
            &[
                (
                    "/src/lib.rs",
                    r#"
                fn run() -> usize {
                    include!("expression.rs")
                }
                mod ordinary {}
            "#,
                ),
                (
                    "/src/expression.rs",
                    r#"
                {
                    include!("hidden.rs");
                    0
                }
            "#,
                ),
            ],
            &["/src/lib.rs"],
        );

        assert!(!graph.placements_known(Path::new("/src/lib.rs")));
    }

    #[test]
    fn test_module_graph_when_an_include_path_is_computed_blocks_unknown_placements() {
        let source = r#"
            include!(concat!(env!("OUT_DIR"), "/generated.rs"));
            mod ordinary {}
        "#;

        let graph = discover(
            &[
                ("/src/lib.rs", source),
                (
                    "/other/lib.rs",
                    r"
            mod ordinary {}
        ",
                ),
            ],
            &["/src/lib.rs", "/other/lib.rs"],
        );

        assert!(!graph.placements_known(Path::new("/src/lib.rs")));

        assert!(!graph.placements_known(Path::new("/other/lib.rs")));
    }

    #[test]
    fn test_module_graph_when_source_changes_only_invalidates_module_structure_changes() {
        let graph = discover(
            &[(
                "/src/lib.rs",
                r"
            mod first {}
            mod second {}
            fn run() {}
        ",
            )],
            &["/src/lib.rs"],
        );

        let reordered = syn::parse_file(
            r"
            fn run() { let _ = 1; }
            mod second {}
            mod first {}
        ",
        )
        .unwrap();

        assert!(graph.matches_structure(Path::new("/src/lib.rs"), &reordered));

        let renamed = syn::parse_file(
            r"
            mod renamed {}
            mod second {}
        ",
        )
        .unwrap();

        assert!(!graph.matches_structure(Path::new("/src/lib.rs"), &renamed));
    }

    fn discover(files: &[(&str, &str)], roots: &[&str]) -> ModuleGraph {
        let roots: Vec<_> = roots.iter().map(PathBuf::from).collect();

        ModuleGraph::discover(&roots, |path| {
            let text = files
                .iter()
                .find(|(name, _)| Path::new(name) == path)
                .map(|(_, text)| (*text).to_owned())
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;

            Ok(SourceFile {
                path: path.to_owned(),
                text,
            })
        })
        .unwrap()
    }
}
