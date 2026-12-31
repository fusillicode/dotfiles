use std::env;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use owo_colors::OwoColorize;
use ytil_sys::dir;
use ytil_sys::file;

mod rsl;

/// List of binaries that should be copied after building.
/// NOTE: if a new binary is added this list must be updated!
const BINS: &[&str] = &[
    "agg",
    "catl",
    "fkr",
    "gbm",
    "gch",
    "gcu",
    "ghl",
    "idt",
    "muxr",
    "muxr-server",
    "oe",
    "rmr",
    "frs",
    "strgci",
    "tec",
    "try",
    "vpg",
    "yghfl",
    "yhfp",
];
/// List of library files that need to be renamed after building, mapping (`source_name`, `target_name`).
const LIBS: &[(&str, &str)] = &[("libnvrim.dylib", "nvrim.so")];
/// Path segments for the default binaries install dir.
const BINS_DEFAULT_PATH: &[&str] = &[".local", "bin"];
/// Path segments for the Nvim libs install dir.
const NVIM_LIBS_DEFAULT_PATH: &[&str] = &[".config", "nvim", "lua"];

pub fn run(args: &mut Vec<String>, stdout: &mut impl Write) -> rootcause::Result<()> {
    let is_debug = drop_element(args, "--debug");

    let bins_path = args.first().cloned().map_or_else(
        || dir::build_home_path(BINS_DEFAULT_PATH),
        |supplied_bins_path| Ok(PathBuf::from(supplied_bins_path)),
    )?;

    fs::create_dir_all(&bins_path)?;

    let cargo_target_path = args.get(1).cloned().map_or_else(
        || {
            env::var("CARGO_MANIFEST_DIR").map(|cargo_manifest_dir| {
                let mut x = PathBuf::from(cargo_manifest_dir);
                remove_last_n_dirs(&mut x, 2);

                x.join("target")
            })
        },
        |x| Ok(PathBuf::from(x)),
    )?;

    let nvim_libs_path = args.get(2).cloned().map_or_else(
        || dir::build_home_path(NVIM_LIBS_DEFAULT_PATH),
        |supplied_nvim_libs_path| Ok(PathBuf::from(supplied_nvim_libs_path)),
    )?;

    let (cargo_target_location, build_profile) = if is_debug {
        (cargo_target_path.join("debug"), None)
    } else {
        (cargo_target_path.join("release"), Some("--release"))
    };

    ytil_cmd::silent_cmd("cargo").args(["fmt"]).status()?.exit_ok()?;

    // Skip clippy if debugging
    if !is_debug {
        ytil_cmd::silent_cmd("cargo")
            .args(["clippy", "--all-targets", "--all-features", "--", "-D", "warnings"])
            .status()?
            .exit_ok()?;
    }

    ytil_cmd::silent_cmd("cargo")
        .args([Some("build"), build_profile].into_iter().flatten())
        .status()?
        .exit_ok()?;

    rsl::install(&bins_path, &cargo_target_path, stdout)?;

    for bin in BINS {
        cp(&cargo_target_location.join(bin), &bins_path.join(bin), stdout)?;
    }

    for (source_lib_name, target_lib_name) in LIBS {
        cp(
            &cargo_target_location.join(source_lib_name),
            &nvim_libs_path.join(target_lib_name),
            stdout,
        )?;
    }

    Command::new(bins_path.join("gbm")).arg("install").status()?.exit_ok()?;

    Ok(())
}

/// Removes the last `n` directories from a [`PathBuf`].
fn remove_last_n_dirs(path: &mut PathBuf, n: usize) {
    for _ in 0..n {
        if !path.pop() {
            return;
        }
    }
}

/// Removes the first occurrence of an element from a vector.
/// Returns `true` if found and removed, `false` otherwise.
fn drop_element<T, U: ?Sized>(vec: &mut Vec<T>, target: &U) -> bool
where
    T: PartialEq<U>,
{
    let Some(idx) = vec.iter().position(|x| x == target) else {
        return false;
    };

    vec.swap_remove(idx);

    true
}

/// Copies a built binary or library from `from` to `to` using
/// [`ytil_sys::file::atomic_cp`] and prints an "Copied" status line.
///
/// # Errors
/// - [`ytil_sys::file::atomic_cp`] fails to copy.
/// - The final rename or write cannot be performed.
fn cp(from: &Path, to: &Path, stdout: &mut impl Write) -> rootcause::Result<()> {
    file::atomic_cp(from, to)?;

    writeln!(
        stdout,
        "{} {} to {}",
        "Copied".green().bold(),
        from.display(),
        to.display()
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rstest::rstest;
    use test_that::prelude::*;

    use crate::cmds::local::drop_element;
    use crate::cmds::local::remove_last_n_dirs;

    #[test]
    fn test_drop_element_returns_true_and_removes_the_element_from_the_vec() {
        let mut input = vec![42, 7];

        assert_that!(drop_element(&mut input, &7), eq(true));
        assert_eq!(input, vec![42]);
    }

    #[test]
    fn test_drop_element_returns_false_and_does_nothing_to_a_non_empty_vec() {
        let mut input = vec![42, 7];

        assert_that!(drop_element(&mut input, &3), eq(false));
        assert_eq!(input, vec![42, 7]);
    }

    #[test]
    fn test_drop_element_returns_false_and_does_nothing_to_an_empty_vec() {
        let mut input: Vec<usize> = vec![];

        assert_that!(drop_element(&mut input, &3), eq(false));
        assert_that!(input, is_empty());
    }

    #[rstest]
    #[case::no_dirs_removed(PathBuf::from("/home/user/docs"), 0, PathBuf::from("/home/user/docs"))]
    #[case::remove_one_dir(PathBuf::from("/home/user/docs"), 1, PathBuf::from("/home/user"))]
    #[case::remove_more_than_exist(PathBuf::from("/home/user"), 5, PathBuf::from("/"))]
    #[case::root_path(PathBuf::from("/"), 1, PathBuf::from("/"))]
    #[case::empty_path(PathBuf::new(), 1, PathBuf::new())]
    fn test_remove_last_n_dirs_when_requested_count_varies_updates_path(
        #[case] mut initial: PathBuf,
        #[case] n: usize,
        #[case] expected: PathBuf,
    ) {
        remove_last_n_dirs(&mut initial, n);

        assert_that!(initial, eq(expected));
    }
}
