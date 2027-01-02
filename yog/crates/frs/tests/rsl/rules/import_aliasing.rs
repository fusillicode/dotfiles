use std::fs;

use crate::support;
use crate::support::assert_complete;
use crate::support::project;
use crate::support::run_item_qualification;

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_import_aliasing_when_rewriting_resolved_imports_matches_fixed_source() {
    support::rewrite_compiler_fixture("import-aliasing", "import_aliasing/resolved_imports").unwrap();
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_import_aliasing_when_rewriting_matches_fixed_source() {
    support::rewrite_compiler_fixture("import-aliasing", "import_aliasing/rewrite").unwrap();
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_only_one_suggestion_agrees_applies_it_once() {
    let temp = project(
        r#"
        mod a {
            pub use std::path::PathBuf as First;
            #[path = "../shared.rs"] pub mod child;
        }
        mod b {
            pub use std::path::PathBuf as Second;
            #[path = "../shared.rs"] pub mod child;
        }
    "#,
    )
    .unwrap();

    let root = temp.path();

    for dir in ["src/a", "src/b"] {
        fs::create_dir(root.join(dir)).unwrap();
    }

    let path = root.join("src/shared.rs");
    let original = "use super::*;\nuse std::time::Duration as Delay;\n\npub fn f(_: std::path::PathBuf, _: Delay) {}\n";
    fs::write(&path, original).unwrap();

    let preview = run_item_qualification(
        root,
        &[
            "--rules",
            "import-aliasing",
            "--mode",
            "report",
            "--verbose",
            "src/shared.rs",
        ],
    )
    .unwrap();

    assert_complete(&preview);

    let report = String::from_utf8(preview.stdout).unwrap();

    assert_eq!(report.matches("available [import-aliasing]").count(), 1, "{report}");
    assert!(!report.contains("item-qualification"), "{report}");

    let output = run_item_qualification(root, &["--rules", "import-aliasing", "src/shared.rs"]).unwrap();

    assert_complete(&output);

    let rewritten = fs::read_to_string(path).unwrap();

    assert!(
        rewritten.contains("pub fn f(_: std::path::PathBuf, _: Duration)"),
        "{rewritten}"
    );
}
