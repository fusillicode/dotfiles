use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::TempDir;

use crate::support;
use crate::support::NIGHTLY;
use crate::support::REPO_RUSTFMT;

fn copy_fixture(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::create_dir_all(destination)?;

    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = destination.join(entry.file_name());

        if entry.file_type()?.is_dir() {
            copy_fixture(&entry.path(), &path)?;
            continue;
        }

        // .in protects fixture inputs from RSL's Git file selection.
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("fixed") => {}
            Some("in") => {
                fs::copy(entry.path(), path.with_extension(""))?;
            }
            _ => {
                fs::copy(entry.path(), path)?;
            }
        }
    }

    Ok(())
}

#[rstest::rstest]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_item_ordering_when_rewriting_matches_fixed_source(
    #[values(
        "alphabetical_macro_conflict",
        "case_attribute_method_call",
        "conflicting_outer_scope",
        "crate_root_test_module",
        "helper_chain",
        "imported_macros",
        "imported_then_local_macro",
        "local_references",
        "macro_reexports",
        "macro_sections",
        "macro_shadowing",
        "production_items",
        "production_sections",
        "recursive_block",
        "test_module_placement",
        "test_modules_deliberate_test_separator",
        "test_modules_inherited_separator",
        "test_modules_inline",
        "test_modules_interleaved",
        "test_modules_missing_separator",
        "test_only_impl_methods",
        "test_only_scopes",
        "type_crosses_macro_source",
        "type_crosses_opaque_source",
        "unused_macro_between_type_and_impl"
    )]
    case: &str,
) {
    check_case(case, "\n", &["check", "--locked", "--tests"]).unwrap();
}

#[rstest::rstest]
#[case::lf("\n")]
#[case::crlf("\r\n")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_item_ordering_when_moving_items_preserves_scope_comments_and_line_endings(#[case] newline: &str) {
    check_case("scope_comments", newline, &["check", "--locked", "--tests"]).unwrap();
}

#[rstest::rstest]
#[case::conditional_imports("conditional_macro_imports", "first")]
#[case::source_boundaries("source_boundaries", "first")]
#[case::inactive_macro_binding("inactive_macro_binding", "alternate")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_item_ordering_when_features_are_enabled_preserves_compilation(#[case] case: &str, #[case] feature: &str) {
    check_case(case, "\n", &["check", "--locked", "--tests", "--features", feature]).unwrap();
}

#[rstest::rstest]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_item_ordering_when_grouping_test_modules_preserves_conditional_macro_scope(
    #[values("conditional_scope_keeps_separator", "conditional_scope_moves_separator")] case: &str,
) {
    check_case(case, "\n", &["test", "--locked", "--lib"]).unwrap();
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_item_ordering_when_reordering_inline_modules_preserves_other_sources() {
    let (temp, report) = check_case("inline_module_placement", "\n", &["check", "--locked", "--tests"]).unwrap();

    assert!(report.contains("available [item-ordering]"), "{report}");
    assert_eq!(
        fs::read_to_string(temp.path().join("src/child.rs")).unwrap(),
        "pub fn unrelated() {}\n"
    );
}

fn check_case(case: &str, newline: &str, cargo_args: &[&str]) -> rootcause::Result<(TempDir, String)> {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/rsl/fixtures/item_ordering")
        .join(case);

    let temp = if fixture.join("Cargo.toml.in").is_file() {
        tempfile::tempdir()
    } else {
        support::empty_project()
    }?;

    let root = temp.path();
    copy_fixture(&fixture, root)?;
    fs::write(root.join("rustfmt.toml"), REPO_RUSTFMT)?;

    let path = root.join("src/lib.rs");
    let original = fs::read_to_string(&path)?.replace('\n', newline);

    let expected = fs::read_to_string(fixture.join("src/lib.fixed"))?.replace('\n', newline);

    if newline != "\n" {
        fs::write(&path, &original)?;
    }

    fixture_cargo(root, cargo_args)?;

    let preview = support::compiler_rule(root, "item-ordering", &["--mode", "report", "--verbose", "src/lib.rs"])?;

    support::assert_complete(&preview);

    check_source(&path, &original, case, "report")?;

    let first = support::compiler_rule(root, "item-ordering", &["src/lib.rs"])?;

    support::assert_complete(&first);

    check_source(&path, &expected, case, "first rewrite")?;

    fixture_cargo(root, cargo_args)?;

    let second = support::compiler_rule(root, "item-ordering", &["src/lib.rs"])?;

    support::assert_complete(&second);

    check_source(&path, &expected, case, "second rewrite")?;

    Ok((temp, String::from_utf8(preview.stdout)?))
}

fn check_source(path: &Path, expected: &str, case: &str, phase: &str) -> rootcause::Result<()> {
    let actual = fs::read_to_string(path)?;

    if actual != expected {
        return Err(rootcause::report!("{case} differs after {phase}")
            .attach(format!("Expected:\n{expected}\nActual:\n{actual}")));
    }

    Ok(())
}

fn fixture_cargo(root: &Path, args: &[&str]) -> std::io::Result<()> {
    let output = Command::new("cargo")
        .current_dir(root)
        .env("RUSTUP_TOOLCHAIN", NIGHTLY)
        .env("RUSTC_WRAPPER", "")
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_BUILD_BUILD_DIR", root.join("build"))
        .args(args)
        .output()?;

    if output.status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "{args:?} in {}: {output:?}",
            root.display()
        )))
    }
}
