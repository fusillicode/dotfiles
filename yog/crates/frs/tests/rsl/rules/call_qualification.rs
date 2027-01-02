use std::fs;
use std::process::Command;

use crate::support;
use crate::support::assert_complete;
use crate::support::project;

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_call_qualification_when_rewriting_resolved_imports_matches_fixed_source() {
    support::rewrite_compiler_fixture("call-qualification", "call_qualification/resolved_imports").unwrap();
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_call_qualification_when_rewriting_matches_fixed_source() {
    support::rewrite_compiler_fixture("call-qualification", "call_qualification/rewrite").unwrap();
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_rustfmt_expands_try_qualifies_the_exposed_call_in_one_run() {
    let directory = project("").unwrap();
    let path = directory.path().join("src/lib.rs");

    fs::write(
        directory.path().join("rustfmt.toml"),
        "edition = '2024'\nuse_try_shorthand = true\n",
    )
    .unwrap();

    fs::write(
        &path,
        r#"fn load() -> std::io::Result<()> { let _ = r#try!(std::fs::read("a")); Ok(()) }"#,
    )
    .unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.args(["rsl", "--rules", "call-qualification"]).arg(&path);

    let first = command.output().unwrap();
    let rewritten = fs::read_to_string(&path).unwrap();
    let second = command.output().unwrap();

    assert_complete(&first);
    assert_complete(&second);
    assert_eq!(
        rewritten,
        "use std::fs;\nfn load() -> std::io::Result<()> {\n    let _ = fs::read(\"a\")?;\n\n    Ok(())\n}\n"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), rewritten);
}

#[rstest::rstest]
#[case::multiple_occurrences(
    r#"
        #[path = "shared.rs"]
        mod first;
        #[path = "shared.rs"]
        mod second;
    "#,
    "crate::first::helper"
)]
#[case::opaque_module_macro(
    r#"
        macro_rules! make_modules {
            () => {};
        }
        make_modules!();
        #[path = "shared.rs"]
        mod first;
    "#,
    "helper"
)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_macros_or_shared_files_are_present_uses_visible_module_identity(
    #[case] root_source: &str,
    #[case] expected_call: &str,
) {
    let directory = project(root_source).unwrap();
    fs::write(directory.path().join("src/child.rs"), "").unwrap();
    let path = directory.path().join("src/shared.rs");

    let original = r"
            mod child;

            pub(crate) fn helper() {}

            fn run() {
                crate::first::helper();
            }
        ";

    fs::write(&path, original).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "call-qualification"])
        .arg(&path)
        .output()
        .unwrap();

    assert_complete(&output);

    let expected = format!("mod child;\n\npub(crate) fn helper() {{}}\n\nfn run() {{\n    {expected_call}();\n}}\n");

    assert_eq!(fs::read_to_string(path).unwrap().trim_start(), expected);
}

#[rstest::rstest]
#[case::independent(
    "use std::fs::read;",
    "use std::fs;\n\nfn load() {\n    let _ = fs::read(\"a\");\n}\n",
    "    use std::fs;\n\n    fn load() {\n        let _ = fs::read(\"b\");\n    }\n"
)]
#[case::parent_import(
    "use super::read;",
    "use std::fs::read;\nfn load() {\n    let _ = read(\"a\");\n}\n",
    "\n    fn load() {\n        let _ = super::read(\"b\");\n    }\n"
)]
#[case::parent_glob(
    "use super::*;",
    "use std::fs::read;\nfn load() {\n    let _ = read(\"a\");\n}\n",
    "    use super::*;\n    fn load() {\n        let _ = read(\"b\");\n    }\n"
)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_rsl_when_parent_and_child_call_the_same_name_preserves_only_needed_imports(
    #[case] child_import: &str,
    #[case] parent: &str,
    #[case] child: &str,
    #[values(&[] as &[&str], &["--rules", "call-qualification"])] options: &[&str],
) {
    let directory = project("").unwrap();
    let path = directory.path().join("src/lib.rs");

    let source = format!(
        "use std::fs::read;\nfn load(){{let _=read(\"a\");}}\nmod child {{\n    {child_import}\n    fn load(){{let _=read(\"b\");}}\n}}"
    );

    fs::write(&path, source).unwrap();

    let child = if options.is_empty() {
        child.replace("super::", "crate::")
    } else {
        child.to_owned()
    };

    let expected = format!("{parent}mod child {{\n{child}}}\n");
    let mut command = Command::new(env!("CARGO_BIN_EXE_frs"));
    command.arg("rsl").args(options).arg(&path);

    for _ in 0..2 {
        let output = command.output().unwrap();

        assert_complete(&output);
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    }
}
