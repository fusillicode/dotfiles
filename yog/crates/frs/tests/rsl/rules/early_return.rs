use std::env::consts::EXE_EXTENSION;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::process::Output;

use crate::support::rewrite_compiler_fixture;

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_rewriting_drop_order_matches_fixed_source() {
    rewrite_compiler_fixture("early-return", "early_return/drop_order").unwrap();
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_rewriting_branches_matches_fixed_source() {
    rewrite_compiler_fixture("early-return", "early_return/branches").unwrap();
}

fn rsl(path: &Path, args: &[&str]) -> rootcause::Result<String> {
    let result = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "early-return"])
        .args(args)
        .arg(path)
        .output()?;

    if !result.status.success() || !result.stderr.is_empty() {
        return Err(rootcause::report!("RSL failed").attach(format!("{result:?}")));
    }

    Ok(String::from_utf8(result.stdout)?)
}

fn run_fixture(path: &Path, edition: &str) -> std::io::Result<Output> {
    let binary = path.with_extension(EXE_EXTENSION);

    let build = Command::new("rustc")
        .arg("--edition")
        .arg(edition)
        .arg(path)
        .arg("-o")
        .arg(&binary)
        .output()?;

    if !build.status.success() {
        return Err(std::io::Error::other(format!("{build:?}")));
    }

    Command::new(binary).output()
}

fn package(root: &Path, edition: &str, targets: &str) -> std::io::Result<()> {
    fs::write(
        root.join("Cargo.lock"),
        "version = 4\n[[package]]\nname='fixture'\nversion='0.1.0'",
    )?;
    fs::write(
        root.join("Cargo.toml"),
        format!("[workspace]\n[package]\nname = 'fixture'\nversion = '0.1.0'\nedition = '{edition}'\n{targets}"),
    )
}

#[rstest::rstest]
#[case::edition_2021("2021", 10)]
#[case::edition_2024("2024", 13)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_rewriting_preserves_branch_and_drop_order(#[case] edition: &str, #[case] available: usize) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("early_return_trace.rs");

    package(
        dir.path(),
        edition,
        "[[bin]]\nname = 'trace'\npath = 'early_return_trace.rs'",
    )
    .unwrap();

    fs::write(&path, include_str!("../fixtures/early_return/drop_order/input.rs.in")).unwrap();
    let before = run_fixture(&path, edition).unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();
    rsl(&path, &[]).unwrap();
    let after = run_fixture(&path, edition).unwrap();

    assert_eq!(
        report.matches("available [early-return]").count(),
        available,
        "{report}"
    );
    assert!(before.status.success());
    assert_eq!(after, before);
}

#[rstest::rstest]
#[case::legacy("2021", false)]
#[case::modern("2024", true)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_calling_constant_preserves_drop_order(#[case] edition: &str, #[case] lift: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.rs");
    package(dir.path(), edition, "[[bin]]\nname = 'trace'\npath = 'main.rs'").unwrap();

    fs::write(
        &path,
        r#"
        struct Item(&'static str);
        impl Drop for Item { fn drop(&mut self) { println!("{}", self.0); } }
        fn value() -> i32 { 42 }
        impl std::ops::Deref for Item {
            type Target = fn() -> i32;
            fn deref(&self) -> &Self::Target { &(value as fn() -> i32) }
        }
        const THUNK: Item = Item("thunk");
        fn run(a: bool) -> i32 {
            let _guard = Item("guard");
            if a { 1 } else { THUNK() }
        }
        fn main() { println!("{}", run(false)); }
    "#,
    )
    .unwrap();

    let before = run_fixture(&path, edition).unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();
    rsl(&path, &[]).unwrap();
    let after = run_fixture(&path, edition).unwrap();

    assert!(before.status.success());
    assert_eq!(after, before);
    assert_eq!(report.contains("available [early-return]"), lift, "{report}");
    assert_eq!(fs::read_to_string(path).unwrap().contains("return 1;"), lift);
}

#[rstest::rstest]
#[case::diverging_call("fn run(a:bool)->i32 { if a { std::process::exit(0); } else { return 7; } }")]
#[case::shadowed_bool(
    "fn run(a:bool) { consume(a); let r#a = Default::default(); if a { work(); } else { return; } work(); }"
)]
#[case::conditional_bool(
    r#"fn run(a: bool) {
        #[cfg(not(test))] let ready: bool = a;
        #[cfg(test)] let ready = "false".parse().unwrap();
        if ready { work(); } else { return; }
        work();
    }"#
)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_rewrite_would_break_compilation_keeps_conditional(#[case] function: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.rs");
    package(dir.path(), "2024", "[[bin]]\nname='sample'\npath='main.rs'").unwrap();

    let source = format!(
        "pub fn consume(_:bool) {{}} pub fn work() {{}} {function} fn main() {{ println!(\"{{:?}}\", run(false)); }}"
    );

    fs::write(&path, source).unwrap();
    let before = run_fixture(&path, "2024").unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();
    rsl(&path, &[]).unwrap();
    let after = run_fixture(&path, "2024").unwrap();

    assert!(before.status.success());
    assert_eq!(after, before);
    assert!(!report.contains("available"), "{report}");
    assert!(fs::read_to_string(path).unwrap().contains("else"));
}

#[rstest::rstest]
#[case::trailing_semicolon("if a { work(); } else { return; };", "if a")]
#[case::return_block("return { prepare(); if a { work(); } else { return; } };", "if a")]
#[case::parenthesized_return("return (({ prepare(); if a { work(); } else { return; } }));", "if a")]
#[case::raw_call("if a { r#work(); } else { return; }", "r#work();")]
#[case::nested("if ready() { if a { work(); } else { return; } }", "if a")]
#[case::nested_block("{ if ready() { if a { work(); } else { return; }; }; }", "if a")]
#[case::trailing_item("if a { work(); } else { return; } fn work() {}", "if a")]
#[case::match_arm(
    "match ready() { true => { if a { work(); } else { return; } }, false => {} }",
    "if a"
)]
#[case::inferred("if Default::default() { work(); } else { return; }", "if Default::default()")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_exit_is_redundant_keeps_condition(#[case] input: &str, #[case] condition: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();
    fs::write(&path, format!("fn ready()->bool {{true}} fn work() {{}} fn prepare() {{}} fn finish() {{}} fn consume(_:()) {{}} fn run(a: bool) {{ {input} }}")).unwrap();

    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert!(output.contains(condition), "{output}");
    assert!(output.contains("work();"));
    assert!(!output.contains("else"));
    assert!(!output.contains("return;"));
}

#[rstest::rstest]
#[case::after_parent("if ready() { if a { work(); } else { return; } } finish();")]
#[case::inside_parent("if ready() { if a { work(); } else { return; } finish(); }")]
#[case::loop_body("while ready() { if a { work(); } else { return; } }")]
#[case::argument("consume({ if a { work(); } else { return; } });")]
#[case::inside_return("return { if a { work(); } else { return; } finish(); };")]
#[case::returned_argument("return consume({ if a { work(); } else { return; } });")]
#[case::parenthesized_argument("return (consume({ if a { work(); } else { return; } }));")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_nested_exit_skips_work_keeps_return(#[case] input: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();
    fs::write(&path, format!("fn ready()->bool {{true}} fn work() {{}} fn prepare() {{}} fn finish() {{}} fn consume(_:()) {{}} fn run(a: bool) {{ {input} }}")).unwrap();

    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert!(output.contains("if !a"), "{output}");
    assert!(output.contains("return;"), "{output}");
    assert!(output.contains("work();"), "{output}");
}

#[rstest::rstest]
#[case::older_target("[lib]\npath='shared.rs'\nedition='2018'", false)]
#[case::same_root(
    "[lib]\npath='shared.rs'\nedition='2021'\n[[bin]]\nname='app'\npath='shared.rs'",
    false
)]
#[case::root_and_child("[lib]\npath='lib.rs'\nedition='2021'\n[[bin]]\nname='app'\npath='shared.rs'", false)]
#[case::mixed("[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='main.rs'\nedition='2015'", false)]
#[case::uniform("[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='main.rs'", true)]
#[case::unrelated_legacy_target("[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='empty.rs'\nedition='2021'", false)]
#[case::raw_module("[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='raw.rs'\nedition='2021'", false)]
#[case::generated_module(
    "[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='generated.rs'\nedition='2021'",
    false
)]
#[case::possible_legacy_owner(
    "[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='computed.rs'\nedition='2021'",
    false
)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_lifting_calls_requires_all_workspace_targets_on_2024(
    #[case] targets: &str,
    #[case] lift: bool,
) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("shared.rs");
    fs::write(root.join("rustfmt.toml"), "edition = '2024'").unwrap();
    fs::write(root.join("empty.rs"), "fn main() {}").unwrap();
    fs::write(root.join("raw.rs"), "mod r#shared; fn main() {}").unwrap();

    fs::write(
        root.join("generated.rs"),
        "macro_rules! bring { () => { mod shared; } } bring!(); fn main() {}",
    )
    .unwrap();

    fs::write(root.join("computed.rs"), r#"include!(concat!("shared", ".rs"));"#).unwrap();
    fs::write(root.join("lib.rs"), "mod shared;").unwrap();
    fs::write(root.join("main.rs"), "mod shared; fn main() {}").unwrap();

    package(root, "2024", targets).unwrap();

    fs::write(
        &path,
        "
        fn f() -> i32 { 42 }
        fn main() {}
        fn branch(a: bool) -> i32 { if a { return 1; } else { f() } }
        fn chain(a: bool, b: bool) -> i32 { if a { 1 } else if b { 2 } else { f() } }
        fn pattern(p: Option<i32>) -> i32 { if let Some(x) = p { f() } else { 0 } }
        fn early(a: bool) -> i32 { if a { f() } else { 1 } }
        fn work(a: bool) { if a { return; } else { f(); }; }
    ",
    )
    .unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();
    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    let (blocked, available) = if lift { (0, 5) } else { (3, 2) };

    assert_eq!(
        report.matches("skipped [early-return/edition]").count(),
        blocked,
        "{report}"
    );
    assert_eq!(
        report.matches("available [early-return]").count(),
        available,
        "{report}"
    );
    assert_eq!(output.matches("else {").count(), if lift { 1 } else { 3 }, "{output}");
    assert!(output.contains("return f();"), "{output}");
}

#[rstest::rstest]
#[case::external("pub mod r#type;", "type.rs")]
#[case::inline("pub mod r#type { pub mod r#match; }", "type/match.rs")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_module_name_is_raw_resolves_its_file(#[case] declaration: &str, #[case] filename: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    package(root, "2024", "[lib]\npath='lib.rs'").unwrap();
    fs::write(root.join("lib.rs"), declaration).unwrap();
    let path = root.join(filename);
    fs::create_dir_all(path.parent().unwrap()).unwrap();

    fs::write(
        &path,
        "pub fn run(a:bool)->i32 { if a { 1 } else { f() } } fn f()->i32 { 0 }",
    )
    .unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();
    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert!(report.contains("available [early-return]"), "{report}");
    assert!(output.contains("return 1;"), "{output}");
}

#[rstest::rstest]
#[case::empty("2021", "", true)]
#[case::literal("2021", r#"include!("child.rs");"#, true)]
#[case::computed_local("2021", r#"include!(concat!("child", ".rs"));"#, false)]
#[case::computed_shared("2021", r#"include!(concat!("../../modern/", "lib.rs"));"#, false)]
#[case::qualified("2021", r#"std::include!(concat!("child", ".rs"));"#, false)]
#[case::core("2021", r#"::core::include!(concat!("child", ".rs"));"#, false)]
#[case::other_macro("2021", r#"other::include!(concat!("child", ".rs"));"#, true)]
#[case::raw("2021", r#"r#include!(concat!("child", ".rs"));"#, false)]
#[case::missing("2021", r#"#[cfg(any())] include!("missing.rs");"#, false)]
#[case::modern("2024", r#"include!(concat!("child", ".rs"));"#, true)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_checking_multiple_workspaces_blocks_lifting_for_unresolved_older_includes(
    #[case] edition: &str,
    #[case] member_source: &str,
    #[case] lift: bool,
) {
    let dir = tempfile::tempdir().unwrap();
    let mixed = dir.path().join("mixed");
    let modern = dir.path().join("modern");
    let legacy = mixed.join("legacy");
    fs::create_dir_all(&legacy).unwrap();
    fs::create_dir(&modern).unwrap();
    package(&modern, "2024", "[lib]\npath='lib.rs'").unwrap();
    fs::write(mixed.join("Cargo.toml"), "[workspace]\nmembers=['legacy']\n[package]\nname='mixed'\nversion='0.1.0'\nedition='2024'\n[lib]\npath='lib.rs'").unwrap();

    fs::write(
        legacy.join("Cargo.toml"),
        format!("[package]\nname='legacy'\nversion='0.1.0'\nedition='{edition}'\n[lib]\npath='lib.rs'"),
    )
    .unwrap();

    fs::write(
        mixed.join("Cargo.lock"),
        "version = 4\n[[package]]\nname='mixed'\nversion='0.1.0'\n[[package]]\nname='legacy'\nversion='0.1.0'",
    )
    .unwrap();
    fs::write(legacy.join("lib.rs"), member_source).unwrap();
    fs::write(legacy.join("child.rs"), "").unwrap();

    let source = "fn run(a:bool)->i32 { if a { 1 } else { f() } } fn f()->i32 { 42 }
                  fn safe(a:bool)->i32 { if a { f() } else { 0 } }";

    let first = mixed.join("lib.rs");
    let second = modern.join("lib.rs");
    fs::write(&first, source).unwrap();
    fs::write(&second, source).unwrap();

    let report = rsl(&first, &["--mode", "report", "--verbose", second.to_str().unwrap()]).unwrap();
    rsl(&first, &[second.to_str().unwrap()]).unwrap();
    let mixed_output = fs::read_to_string(first).unwrap();
    let modern_output = fs::read_to_string(second).unwrap();

    let available = if edition == "2024" {
        4
    } else if lift {
        3
    } else {
        2
    };

    assert_eq!(
        report.matches("available [early-return]").count(),
        available,
        "{report}"
    );
    assert_eq!(mixed_output.contains("return 1;"), edition == "2024", "{mixed_output}");
    assert_eq!(modern_output.contains("return 1;"), lift, "{modern_output}");
    assert!(mixed_output.contains("return f();"), "{mixed_output}");
    assert!(modern_output.contains("return f();"), "{modern_output}");
}

#[rstest::rstest]
#[case::method("s.check::<ARG>()")]
#[case::path("s.accepts(Flag::<ARG>::VALUE)")]
#[case::qualified_path("s.accepts(<Flag<ARG>>::VALUE)")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_condition_has_const_argument_rewrites_only_inner_function(#[case] condition: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();

    let argument = "{
        const fn enabled(b: bool) -> Option<i32> {
            if b { Some(1) } else { None }
        }
        enabled(true).is_some()
    }";

    let source = "
        struct Flag<const B: bool>;
        impl<const B: bool> Flag<B> { const VALUE: bool = B; }
        struct S;
        impl S {
            fn check<const B: bool>(&self) -> bool { B }
            fn accepts(&self, value: bool) -> bool { value }
        }
        fn run(s: S) -> Option<i32> {
            if CONDITION { Some(2) } else { None }
        }"
    .replace("CONDITION", &condition.replace("ARG", argument));

    fs::write(&path, source).unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();
    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert_eq!(report.matches("available [early-return]").count(), 1, "{report}");
    assert!(output.contains("return Some(1);"), "{output}");
    assert_eq!(output.matches("else").count(), 1, "{output}");
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_inner_arm_is_unsupported_skips_tree_and_rewrites_sibling() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();

    let source = "fn first() {} fn second() {} fn lock() {} fn consume(_:()) {} fn work() {} fn run(a: bool,b: bool) {
        if a { return; } else { work(); }
        if b { if a { first(); } else { second(); } } else { let guard = lock(); consume(guard); }
    }";

    fs::write(&path, source).unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();
    let untouched = fs::read_to_string(&path).unwrap();
    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(&path).unwrap();

    assert_eq!(untouched, source);
    assert_eq!(report.matches("available [early-return]").count(), 1, "{report}");
    assert_eq!(
        report.matches("skipped [early-return/unsupported]").count(),
        1,
        "{report}"
    );
    assert_eq!(output.matches("else").count(), 2);
    assert!(output.contains("work();"));
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_closure_inherits_non_unit_output_preserves_divergence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.rs");
    package(dir.path(), "2024", "[[bin]]\nname='run'\npath='main.rs'").unwrap();

    fs::write(
        &path,
        "fn main() {
        let run: fn(bool) -> i32 = |a| {
            if a { std::process::exit(0); } else { std::process::exit(1); }
        };
        run(true);
    }",
    )
    .unwrap();

    let before = run_fixture(&path, "2024").unwrap();

    rsl(&path, &[]).unwrap();
    let after = run_fixture(&path, "2024").unwrap();

    assert!(before.status.success());
    assert_eq!(after, before);
    assert!(!fs::read_to_string(path).unwrap().contains("else"));
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_unit_is_explicit_keeps_bare_return_and_raw_spelling() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();
    fs::write(
        &path,
        "fn r#match() {} fn work() {} fn run(a:bool) -> () { if a { r#match(); } else { work(); } }",
    )
    .unwrap();

    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert!(output.contains("r#match();"), "{output}");
    assert!(output.contains("return;"), "{output}");
    assert!(!output.contains("else"), "{output}");
}

#[rstest::rstest]
#[case::inherent("struct E; impl E")]
#[case::static_lifetime("struct E<'a>(&'a str); impl E<'static>")]
#[case::generic_trait(
    "struct E; trait T<A> { fn run(a:bool,e:Self)->Result<i32,Self> where Self:Sized; } impl<A> T<A> for E"
)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_self_is_concrete_rewrites_result_pair(#[case] declaration: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();

    fs::write(
        &path,
        format!("{declaration} {{ fn run(a:bool,e:Self)->Result<i32,Self>{{ if a {{ Ok(1) }} else {{ Err(e) }} }} }}"),
    )
    .unwrap();

    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert!(output.contains("return Ok(1);"), "{output}");
    assert!(!output.contains("else"), "{output}");
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_raw_names_refer_to_same_binding_preserves_spelling() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();

    fs::write(
        &path,
        "
        fn work() {} fn finish() {}
        enum Error { Bad }
        fn run(r#a:bool, e:r#Error) -> Result<i32, Error> {
            if a { r#Ok(1) } else { r#Err(e) }
        }
        fn load(r#p:Option<i32>) -> Option<i32> {
            if let r#Some(r#x) = p { Some(x) } else { r#None }
        }
        fn guard(a:bool) { if r#a { work(); } else { return; } finish(); }
    ",
    )
    .unwrap();

    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert!(output.contains("return r#Ok(1);"), "{output}");
    assert!(output.contains("let r#Some(r#x) = p else"), "{output}");
    assert!(output.contains("return r#None;"), "{output}");
    assert!(output.contains("if !r#a"), "{output}");
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_inside_separate_bodies_keeps_exits_local() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();

    fs::write(
        &path,
        "struct S; fn f() {} fn g() {} fn first()->i32 {1} fn second()->i32 {2} fn save() {} fn finish() {} impl S {
        fn run(&self, a:bool) {
            let _task = async { if a { f(); } else { g(); } };
            let _choose = |a:bool| -> i32 { if a { first() } else { second() } };
            if a { save(); } else { return; };
            finish();
        }
    }",
    )
    .unwrap();

    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert_eq!(output.matches("return;").count(), 1, "{output}");
    assert!(output.contains("return {"), "{output}");
    assert!(output.contains("return first();"));
    assert!(output.contains("if !a"));
    assert!(!output.contains("else"));
}

#[rstest::rstest]
#[case::function("fn outer<E>() { BODY }")]
#[case::raw_generic("fn outer<r#E>() { BODY }")]
#[case::method("impl S { fn outer<E>() { BODY } }")]
#[case::trait_default("trait T { fn outer<E>() { BODY } }")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_closure_uses_enclosing_generic_skips_only_generic_error(#[case] outer: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();
    let body = "let _ = |a: bool, e: E| -> Result<i32, E> { if a { Ok(1) } else { Err(e) } };";
    let enclosing = outer.replace("BODY", &format!("{body} fn local() {{ struct E; {body} }}"));
    let source = format!("struct S; struct E; {enclosing} fn sibling() {{ {body} }}");
    fs::write(&path, source).unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();
    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert_eq!(report.matches("available [early-return]").count(), 2, "{report}");

    let (generic, concrete) = output.split_once("fn local").unwrap();

    assert!(generic.contains("else"), "{output}");
    assert_eq!(concrete.matches("return Ok(1);").count(), 2, "{output}");
}

#[rstest::rstest]
#[case::url(r#""https://example.com""#)]
#[case::raw(r##"r#"/* text */"#"##)]
#[case::hash("'#'")]
#[case::escaped(r#""café \"/*\"""#)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_literal_contains_markers_preserves_literal(#[case] literal: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();

    fs::write(
        &path,
        format!("fn log<T>(_:T) {{}} fn run(a: bool) {{ if a {{ log({literal}); }} else {{ return; }} }}"),
    )
    .unwrap();

    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert!(output.contains(literal), "{output}");
    assert!(!output.contains("else"), "{output}");
}

#[rstest::rstest]
#[case::raw_generic("fn f<r#E>(a:bool,e:E)->Result<i32,E>{ if a { Ok(1) } else { Err(e) } }")]
#[case::trait_self("trait T: Sized { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }")]
#[case::blanket_self(
    "trait T: Sized { fn f(a:bool,e:Self)->Result<i32,Self>; } impl<E> T for E { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::blanket_self_closure(
    "trait T: Sized { fn f(); } impl<E> T for E { fn f(){ let _ = |a:bool,e:Self| -> Result<i32,Self> { if a { Ok(1) } else { Err(e) } }; } }"
)]
#[case::wrapped_self(
    "struct Wrapper<T>(T); impl<E> Wrapper<Option<E>> { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::lifetime_self(
    "struct Wrapper<'a>(&'a str); impl<'a> Wrapper<'a> { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::anonymous_lifetime_self(
    "struct Wrapper<'a>(&'a str); impl Wrapper<'_> { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::raw_lifetime_self(
    "struct Wrapper<'a>(&'a str); impl<'r#a> Wrapper<'a> { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::raw_lifetime_use(
    "struct Wrapper<'a>(&'a str); impl<'a> Wrapper<'r#a> { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::const_self(
    "struct Wrapper<const N:usize>; impl<const N:usize> Wrapper<N> { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::trait_self_closure(
    "trait T: Sized { fn f(){ let _ = |a:bool,e:Self| -> Result<i32,Self> { if a { Ok(1) } else { Err(e) } }; } }"
)]
#[case::generic_scalar_error("fn f<i32>(a:bool,e:i32)->Result<u8,i32>{ if a { Ok(1) } else { Err(e) } }")]
#[case::generic_scalar_output("fn f<i32>(a:bool,x:i32,y:i32)->i32{ if a { return x; } else { y } }")]
#[case::generic_scalar_value("fn f<u8>(a:bool,x:u8)->Option<u8>{ if a { Some(x) } else { None } }")]
#[case::raw_type("fn f<E>(a:bool,e:r#E)->Result<i32,r#E>{ if a { Ok(1) } else { Err(e) } }")]
#[case::raw_attribute("fn r#match() {} fn f(a:bool) { if a { #[cfg(unix)] r#match(); } else { return; } }")]
#[case::diverging_closure("fn f() { let _ = |a:bool| -> i32 { if a { std::process::exit(0); } else { 7 } }; }")]
#[case::diverging_never("fn f(a:bool)->! { if a { std::process::exit(0); } else { std::process::exit(1); } }")]
#[case::literal_between(
    "fn log(_: &str,_:&str) {} fn f(a:bool) { if a { log(\"//\", /* keep */ \"#\"); } else { return; } }"
)]
#[case::literal_comment("fn log(_:&str) {} fn f(a:bool) { if a { log(\"//\"); /* keep */ } else { return; } }")]
#[case::literal_line_comment("fn log(_:&str) {} fn f(a:bool) { if a { log(\"#\"); } // keep\n else { return; } }")]
#[case::literal_attribute("fn log(_:&str) {} fn f(a:bool) { if a { #[cfg(unix)] log(\"/*\"); } else { return; } }")]
#[case::generic_impl(
    "struct S<T>(T); impl<E> S<E> { fn f(a:bool,e:E)->Result<i32,E>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::inferred_output(
    "fn read()->i32 {0} fn other()->i32 {1} fn f(){ let _ = |a:bool| { if a { read() } else { other() } }; }"
)]
#[case::let_chain(
    "fn work(_:i32) {} fn f(p:Option<i32>,b:bool){ if let Some(x) = p && b { work(x); } else { return; } }"
)]
#[case::attribute("fn work() {} fn f(a:bool){ #[cfg(unix)] if a { work(); } else { return; } }")]
#[case::macro_call("macro_rules! work { () => {} } fn f(a:bool){ if a { work!(); } else { return; } }")]
#[case::method_inversion(
    "fn work() {} fn next() {} fn f(s:&str){ if s.is_empty() { work(); } else { return; } next(); }"
)]
#[case::generic_option_self(
    "enum S<T>{ A, B(T) } impl<T> S<T> { fn f(s:&str)->Option<Self>{ if s.is_empty() { Some(Self::A) } else { None } } }"
)]
#[case::method_call(
    "struct S; impl S {fn run(&self){}} const obj:S=S; fn f(a:bool){ if a { obj.run(); } else { return; } }"
)]
#[case::field_choice("struct S {x:i32,y:i32} fn f(a:bool,s:S)->i32 { if a { s.x } else { s.y } }")]
#[case::compact("fn f(a:bool)->i32 { if a { 1 } else { 0 } }")]
#[case::shared("fn f1() {} fn f2() {} fn next() {} fn f(a:bool) { if a { f1(); } else { f2(); } next(); }")]
#[case::inferred_alias(
    "type Identity<T> = T; fn work() {} fn f() { let flag: Identity<_> = Default::default(); if flag { work(); } else { return; } work(); }"
)]
#[case::inferred("fn work() {} fn finish() {} fn f() { if Default::default() { work(); } else { return; } finish(); }")]
#[case::comment("fn f1() {} fn f2() {} fn f(a:bool) { if a { f1(); } /* keep */ else { f2(); } }")]
#[case::temporaries("fn consume(_:()) {} fn lock() {} fn f(a:bool) { if a { consume(lock()); } else { return; } }")]
#[case::scrutinee(
    "fn work(_:i32) {} fn get()->Option<i32> {None} fn f() { if let Some(x) = get() { work(x); } else { return; } }"
)]
#[case::shadow("fn work(_:i32) {} fn f(p:Option<i32>, x:i32) { if let Some(x) = p { work(x); } else { return; } }")]
#[case::later_use(
    "fn work(_:i32) {} fn next(_:i32) {} fn f(p:Option<i32>,x:i32) { if let Some(x) = p { work(x); } else { return; } next(x); }"
)]
#[case::borrow(
    "fn read()->&'static str {todo!()} fn other()->&'static str {todo!()} fn f(a:bool)->&'static str { if a { read() } else { other() } }"
)]
#[case::nested_block("fn work() {} fn f(a:bool) { if a { { work(); } } else { return; } }")]
#[case::generic("fn f<E>(a:bool,e:E)->Result<i32,E>{ if a { Ok(1) } else { Err(e) } }")]
#[case::wrong_prefix(
    "enum E {Bad} type Other=E; fn f(a:bool)->Result<i32,E>{ if a { Ok(1) } else { Err(Other::Bad) } }"
)]
#[case::inferred_error(
    "struct E; fn err()->E {E} fn f(a:bool)->Result<i32,E>{ let e = err(); if a { Ok(1) } else { Err(e) } }"
)]
#[case::error_call("struct E; fn err()->E {E} fn f(a:bool)->Result<i32,E>{ if a { Ok(1) } else { Err(err()) } }")]
#[case::match_error("enum E {Bad} fn f(a:bool)->Result<i32,E>{ match a { true => Ok(1), false => Err(E::Bad) } }")]
#[case::error_pattern("struct E; fn f(p:Result<i32,E>)->Result<i32,E>{ if let Err(e) = p { Err(e) } else { Ok(1) } }")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_outside_supported_grammar_offers_no_fix(#[case] source: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();
    fs::write(&path, source).unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();

    assert!(!report.contains("available"), "{report}");
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}

#[rstest::rstest]
#[case::standalone(false)]
#[case::unowned(true)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_no_target_owns_the_file_reports_incomplete(#[case] project: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared.rs");
    if project {
        package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();
        fs::write(dir.path().join("lib.rs"), "").unwrap();
    }
    let input = "fn run(a: bool) { if a { return; } else { run(true); } }";
    fs::write(&path, input).unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--mode", "report", "--rules", "early-return", "--verbose"])
        .arg(&path)
        .output()
        .unwrap();

    assert!(result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("incomplete [early-return]"),
        "{result:?}"
    );
    assert!(result.stdout.is_empty(), "{result:?}");
    assert_eq!(fs::read_to_string(path).unwrap(), input);
}

#[rstest::rstest]
#[case::function("async fn run(ready: bool) { BODY }")]
#[case::closure("fn run() { let _ = async |ready: bool| { BODY }; }")]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_async_parameter_is_bool_inverts_guard(#[case] wrapper: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();
    let function = wrapper.replace("BODY", "if ready { work(); } else { return; } work();");
    fs::write(&path, format!("fn work() {{}} {function}")).unwrap();

    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert!(output.contains("if !ready"), "{output}");
    assert!(!output.contains("else"), "{output}");
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_local_has_explicit_bool_type_inverts_only_resolved_binding() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();
    fs::write(
        &path,
        r"
        macro_rules! shadow { ($name:ident) => { let $name = Default::default(); } }
        fn work() {}
        fn run(flag: bool) {
            let ready: bool = flag;
            if ready { work(); } else { return; }
            shadow!(flag);
            if flag { work(); } else { return; }
            work();
        }
    ",
    )
    .unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();
    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert_eq!(report.matches("available [early-return]").count(), 1, "{report}");
    assert!(output.contains("if !ready"), "{output}");
    assert!(output.contains("if flag"), "{output}");
}

#[rstest::rstest]
#[case::agree("mod shared;", true, false)]
#[case::inactive("#[cfg(any())] mod shared;", false, true)]
#[case::broken("mod shared; compile_error!(\"broken\");", false, true)]
#[case::shadow(
    "macro_rules! bind { ($a:ident) => { let $a = Default::default(); } } mod shared;",
    false,
    false
)]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_targets_share_a_file_requires_agreement(
    #[case] binary: &str,
    #[case] agreed: bool,
    #[case] incomplete: bool,
) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    package(
        root,
        "2024",
        "[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='main.rs'",
    )
    .unwrap();
    let lib = "macro_rules! bind { ($a:ident) => {} } mod shared;";
    let main = format!("macro_rules! bind {{ ($a:ident) => {{}} }} {binary} fn main() {{}}");
    let path = root.join("shared.rs");
    fs::write(root.join("lib.rs"), lib).unwrap();
    fs::write(root.join("main.rs"), &main).unwrap();
    fs::write(&path,"fn work() {} fn run(a:bool, _:std::collections::VecDeque<i32>) { bind!(a); if a { work(); } else { return; } work(); }").unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "early-return,item-qualification"])
        .arg(&path)
        .output()
        .unwrap();
    let output = fs::read_to_string(path).unwrap();
    let errors = String::from_utf8(result.stderr).unwrap();

    assert!(result.status.success(), "{errors}");
    assert!(errors.contains("incomplete [item-qualification]"), "{errors}");
    assert_eq!(errors.contains("incomplete [early-return]"), incomplete, "{errors}");
    assert_eq!(output.contains("if !a"), agreed, "{output}");
    assert!(output.contains("std::collections::VecDeque"), "{output}");
    assert_eq!(fs::read_to_string(root.join("lib.rs")).unwrap(), lib);
    assert_eq!(fs::read_to_string(root.join("main.rs")).unwrap(), main);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_two_targets_load_two_modules_applies_edit_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    package(
        root,
        "2024",
        "[lib]\npath='root.rs'\n[[bin]]\nname='app'\npath='root.rs'",
    )
    .unwrap();
    fs::write(
        root.join("root.rs"),
        r#"#[path="shared.rs"] mod one; #[path="shared.rs"] mod two; fn main() {}"#,
    )
    .unwrap();
    let path = root.join("shared.rs");
    fs::write(&path, "fn run(a:bool)->Option<u8> { if a { Some(1) } else { None } }").unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();
    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(&path).unwrap();
    rsl(&path, &[]).unwrap();

    assert_eq!(report.matches("available [early-return]").count(), 1, "{report}");
    assert_eq!(output.matches("return Some(1);").count(), 1, "{output}");
    assert_eq!(fs::read_to_string(path).unwrap(), output);
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_early_return_when_one_owner_disappears_on_recheck_restores_shared_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    package(
        root,
        "2024",
        "[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='main.rs'",
    )
    .unwrap();
    fs::write(root.join("rustfmt.toml"), "single_line_if_else_max_width = 0").unwrap();
    fs::write(root.join("lib.rs"), "mod shared;").unwrap();
    fs::write(root.join("main.rs"), "#[cfg(not(changed))] mod shared; fn main() {}").unwrap();
    fs::write(
        root.join("build.rs"),
        r#"
        fn main() {
            println!("cargo:rerun-if-changed=shared.rs");
            if std::fs::read_to_string("shared.rs").unwrap().contains("return Some") {
                println!("cargo:rustc-cfg=changed");
            }
        }
    "#,
    )
    .unwrap();
    let path = root.join("shared.rs");
    let original =
        "fn run(a: bool) -> Option<u8> {\n    if a {\n        Some(1)\n    } else {\n        None\n    }\n}\n";
    fs::write(&path, original).unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "early-return"])
        .arg(&path)
        .output()
        .unwrap();

    assert!(report.contains("available [early-return]"), "{report}");
    assert!(result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("incomplete [early-return]"),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), original);
}
