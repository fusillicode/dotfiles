use std::fs;

use crate::support;
use crate::support::assert_complete;
use crate::support::compiler_rule;
use crate::support::project;

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_path_anchoring_when_rewriting_matches_fixed_source() {
    support::rewrite_compiler_fixture("path-anchoring", "path_anchoring/rewrite").unwrap();
}

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_path_anchoring_when_tests_are_active_preserves_private_parent_globs() {
    let temp = project("").unwrap();
    let root = temp.path();
    fs::create_dir(root.join("tests")).unwrap();
    let path = root.join("tests/globs.rs");

    fs::write(
        &path,
        r"
pub struct Root;
#[cfg(test)]
mod tests {
    use super::*;
    mod nested {
        use super::*;
        fn run(_: super::Root) {}
    }
}
",
    )
    .unwrap();

    let output = compiler_rule(root, "path-anchoring", &["tests/globs.rs"]).unwrap();

    assert_complete(&output);
    insta::assert_snapshot!(fs::read_to_string(path).unwrap(), @r"
    pub struct Root;
    #[cfg(test)]
    mod tests {
        use super::*;

        mod nested {
            use super::*;
            fn run(_: crate::tests::Root) {}
        }
    }
    ");
}
