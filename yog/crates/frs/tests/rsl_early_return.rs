use std::env::consts::EXE_EXTENSION;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::process::Output;

fn rsl(path: &Path, args: &[&str]) -> rootcause::Result<String> {
    let result = Command::new(env!("CARGO_BIN_EXE_frs"))
        .args(["rsl", "--rules", "early-return"])
        .args(args)
        .arg(path)
        .output()?;

    if !result.status.success() {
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
        root.join("Cargo.toml"),
        format!("[workspace]\n[package]\nname = 'fixture'\nversion = '0.1.0'\nedition = '{edition}'\n{targets}"),
    )
}

#[rstest::rstest]
#[case::edition_2021("2021", 10)]
#[case::edition_2024("2024", 13)]
fn test_early_return_when_rewriting_preserves_branch_and_drop_order(#[case] edition: &str, #[case] available: usize) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("early_return_trace.rs");

    package(
        dir.path(),
        edition,
        "[[bin]]\nname = 'trace'\npath = 'early_return_trace.rs'",
    )
    .unwrap();

    fs::write(&path, include_str!("snapshots/early_return_trace.rs.in")).unwrap();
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
fn test_early_return_when_exit_is_redundant_keeps_condition(#[case] input: &str, #[case] condition: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    fs::write(&path, format!("fn run(a: bool) {{ {input} }}")).unwrap();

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
fn test_early_return_when_nested_exit_skips_work_keeps_return(#[case] input: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    fs::write(&path, format!("fn run(a: bool) {{ {input} }}")).unwrap();

    rsl(&path, &[]).unwrap();
    let output = fs::read_to_string(path).unwrap();

    assert!(output.contains("if !a"), "{output}");
    assert!(output.contains("return;"), "{output}");
    assert!(output.contains("work();"), "{output}");
}

#[rstest::rstest]
#[case::standalone(None, false)]
#[case::unowned(Some("[lib]\npath='empty.rs'"), false)]
#[case::older_target(Some("[lib]\npath='shared.rs'\nedition='2018'"), false)]
#[case::same_root(
    Some("[lib]\npath='shared.rs'\nedition='2021'\n[[bin]]\nname='app'\npath='shared.rs'"),
    false
)]
#[case::root_and_child(
    Some("[lib]\npath='lib.rs'\nedition='2021'\n[[bin]]\nname='app'\npath='shared.rs'"),
    false
)]
#[case::mixed(
    Some("[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='main.rs'\nedition='2015'"),
    false
)]
#[case::uniform(Some("[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='main.rs'"), true)]
#[case::unrelated_legacy_target(
    Some("[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='empty.rs'\nedition='2021'"),
    false
)]
#[case::raw_module(
    Some("[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='raw.rs'\nedition='2021'"),
    false
)]
#[case::generated_module(
    Some("[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='generated.rs'\nedition='2021'"),
    false
)]
#[case::possible_legacy_owner(
    Some("[lib]\npath='lib.rs'\n[[bin]]\nname='app'\npath='computed.rs'\nedition='2021'"),
    false
)]
fn test_early_return_when_lifting_calls_requires_all_workspace_targets_on_2024(
    #[case] targets: Option<&str>,
    #[case] lift: bool,
) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("shared.rs");
    fs::write(root.join("rustfmt.toml"), "edition = '2024'").unwrap();
    fs::write(root.join("empty.rs"), "").unwrap();
    fs::write(root.join("raw.rs"), "mod r#shared;").unwrap();

    fs::write(
        root.join("generated.rs"),
        "macro_rules! bring { () => { mod shared; } } bring!();",
    )
    .unwrap();

    fs::write(root.join("computed.rs"), r#"include!(concat!("shared", ".rs"));"#).unwrap();
    fs::write(root.join("lib.rs"), "mod shared;").unwrap();
    fs::write(root.join("main.rs"), "mod shared;").unwrap();

    if let Some(targets) = targets {
        package(root, "2024", targets).unwrap();
    }

    fs::write(
        &path,
        "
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
fn test_early_return_when_condition_has_const_argument_rewrites_only_inner_function(#[case] condition: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");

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
fn test_early_return_when_inner_arm_is_unsupported_skips_tree_and_rewrites_sibling() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");

    let source = "fn run(a: bool,b: bool) {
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
fn test_early_return_when_closure_inherits_non_unit_output_preserves_divergence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.rs");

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
fn test_early_return_when_unit_is_explicit_keeps_bare_return_and_raw_spelling() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    fs::write(&path, "fn run(a:bool) -> () { if a { r#match(); } else { work(); } }").unwrap();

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
fn test_early_return_when_raw_names_refer_to_same_binding_preserves_spelling() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath='lib.rs'").unwrap();

    fs::write(
        &path,
        "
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
fn test_early_return_when_inside_separate_bodies_keeps_exits_local() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath = 'lib.rs'").unwrap();

    fs::write(
        &path,
        "impl S {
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
fn test_early_return_when_closure_uses_enclosing_generic_skips_only_generic_error(#[case] outer: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath = 'lib.rs'").unwrap();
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
fn test_early_return_when_literal_contains_markers_preserves_literal(#[case] literal: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");

    fs::write(
        &path,
        format!("fn run(a: bool) {{ if a {{ log({literal}); }} else {{ return; }} }}"),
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
#[case::blanket_self("impl<E> T for E { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }")]
#[case::blanket_self_closure(
    "impl<E> T for E { fn f(){ let _ = |a:bool,e:Self| -> Result<i32,Self> { if a { Ok(1) } else { Err(e) } }; } }"
)]
#[case::wrapped_self(
    "impl<E> Wrapper<Option<E>> { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::lifetime_self(
    "impl<'a> Wrapper<'a> { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::anonymous_lifetime_self(
    "impl Wrapper<'_> { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::raw_lifetime_self(
    "impl<'r#a> Wrapper<'a> { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::raw_lifetime_use(
    "impl<'a> Wrapper<'r#a> { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::const_self(
    "impl<const N:usize> Wrapper<N> { fn f(a:bool,e:Self)->Result<i32,Self>{ if a { Ok(1) } else { Err(e) } } }"
)]
#[case::trait_self_closure(
    "trait T: Sized { fn f(){ let _ = |a:bool,e:Self| -> Result<i32,Self> { if a { Ok(1) } else { Err(e) } }; } }"
)]
#[case::generic_scalar_error("fn f<i32>(a:bool,e:i32)->Result<u8,i32>{ if a { Ok(1) } else { Err(e) } }")]
#[case::generic_scalar_output("fn f<i32>(a:bool,x:i32,y:i32)->i32{ if a { return x; } else { y } }")]
#[case::generic_scalar_value("fn f<u8>(a:bool,x:u8)->Option<u8>{ if a { Some(x) } else { None } }")]
#[case::raw_type("fn f<E>(a:bool,e:r#E)->Result<i32,r#E>{ if a { Ok(1) } else { Err(e) } }")]
#[case::raw_attribute("fn f(a:bool) { if a { #[cfg(unix)] r#match(); } else { return; } }")]
#[case::diverging_closure("fn f() { let _ = |a:bool| -> i32 { if a { std::process::exit(0); } else { 7 } }; }")]
#[case::diverging_never("fn f(a:bool)->! { if a { std::process::exit(0); } else { std::process::exit(1); } }")]
#[case::literal_between("fn f(a:bool) { if a { log(\"//\", /* keep */ \"#\"); } else { return; } }")]
#[case::literal_comment("fn f(a:bool) { if a { log(\"//\"); /* keep */ } else { return; } }")]
#[case::literal_line_comment("fn f(a:bool) { if a { log(\"#\"); } // keep\n else { return; } }")]
#[case::literal_attribute("fn f(a:bool) { if a { #[cfg(unix)] log(\"/*\"); } else { return; } }")]
#[case::generic_impl("impl<E> S<E> { fn f(a:bool,e:E)->Result<i32,E>{ if a { Ok(1) } else { Err(e) } } }")]
#[case::inferred_output("fn f(){ let _ = |a:bool| { if a { read() } else { other() } }; }")]
#[case::let_chain("fn f(p:Option<i32>,b:bool){ if let Some(x) = p && b { work(x); } else { return; } }")]
#[case::attribute("fn f(a:bool){ #[cfg(unix)] if a { work(); } else { return; } }")]
#[case::macro_call("fn f(a:bool){ if a { work!(); } else { return; } }")]
#[case::method_inversion("fn f(s:&str){ if s.is_empty() { work(); } else { return; } next(); }")]
#[case::generic_option_self(
    "impl<T> S<T> { fn f(s:&str)->Option<Self>{ if s.is_empty() { Some(Self::A) } else { None } } }"
)]
#[case::method_call("fn f(a:bool){ if a { obj.run(); } else { return; } }")]
#[case::field_choice("fn f(a:bool,s:S)->i32 { if a { s.x } else { s.y } }")]
#[case::compact("fn f(a:bool)->i32 { if a { 1 } else { 0 } }")]
#[case::shared("fn f(a:bool) { if a { f1(); } else { f2(); } next(); }")]
#[case::inferred("fn f() { if Default::default() { work(); } else { return; } finish(); }")]
#[case::comment("fn f(a:bool) { if a { f1(); } /* keep */ else { f2(); } }")]
#[case::temporaries("fn f(a:bool) { if a { consume(lock()); } else { return; } }")]
#[case::scrutinee("fn f() { if let Some(x) = get() { work(x); } else { return; } }")]
#[case::shadow("fn f(p:Option<i32>, x:i32) { if let Some(x) = p { work(x); } else { return; } }")]
#[case::later_use("fn f(p:Option<i32>) { if let Some(x) = p { work(x); } else { return; } next(x); }")]
#[case::borrow("fn f(a:bool)->&'static str { if a { read() } else { other() } }")]
#[case::nested_block("fn f(a:bool) { if a { { work(); } } else { return; } }")]
#[case::generic("fn f<E>(a:bool,e:E)->Result<i32,E>{ if a { Ok(1) } else { Err(e) } }")]
#[case::wrong_prefix("fn f(a:bool)->Result<i32,E>{ if a { Ok(1) } else { Err(Other::Bad) } }")]
#[case::inferred_error("fn f(a:bool)->Result<i32,E>{ let e = err(); if a { Ok(1) } else { Err(e) } }")]
#[case::error_call("fn f(a:bool)->Result<i32,E>{ if a { Ok(1) } else { Err(err()) } }")]
#[case::match_error("fn f(a:bool)->Result<i32,E>{ match a { true => Ok(1), false => Err(E::Bad) } }")]
#[case::error_pattern("fn f(p:Result<i32,E>)->Result<i32,E>{ if let Err(e) = p { Err(e) } else { Ok(1) } }")]
fn test_early_return_when_outside_supported_grammar_offers_no_fix(#[case] source: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    package(dir.path(), "2024", "[lib]\npath = 'lib.rs'").unwrap();
    fs::write(&path, source).unwrap();

    let report = rsl(&path, &["--mode", "report", "--verbose"]).unwrap();

    assert!(!report.contains("available"), "{report}");
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}
