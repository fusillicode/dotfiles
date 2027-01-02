use std::env::consts::DLL_PREFIX;
use std::env::consts::DLL_SUFFIX;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use rootcause::report;

use crate::cmds::local;

const DYLINT_VERSION: &str = "6.8.0";

pub fn install(bins: &Path, target: &Path, stdout: &mut impl Write) -> rootcause::Result<()> {
    let nightly = include_str!("../../../../../rust-toolchain.toml")
        .lines()
        .find_map(|line| line.trim().strip_prefix("channel = \"")?.strip_suffix('"'))
        .ok_or_else(|| report!("Missing yog nightly pin"))?;

    let host = Command::new("rustc")
        .arg(format!("+{nightly}"))
        .args(["--print", "host-tuple"])
        .output()?;

    host.status.exit_ok()?;
    let host = str::from_utf8(&host.stdout)?.trim();

    let build = target.join("rsl-dylint");

    Command::new("cargo")
        .arg(format!("+{nightly}"))
        .args(["build", "--locked", "-p", "frs", "--example", "rsl_dylint"])
        .args(["--features", "rsl-dylint", "--release", "--target-dir"])
        .arg(&build)
        .status()?
        .exit_ok()?;

    let install = bins.join("frs-rsl");
    fs::create_dir_all(&install)?;
    install_dylint(&install, nightly, stdout)?;

    let library = format!("{DLL_PREFIX}rsl_dylint");

    local::cp(
        &build.join(format!("release/examples/{library}{DLL_SUFFIX}")),
        &install.join(format!("{library}@{nightly}-{host}{DLL_SUFFIX}")),
        stdout,
    )
}

fn install_dylint(install: &Path, nightly: &str, stdout: &mut impl Write) -> rootcause::Result<()> {
    let version = Command::new(install.join("bin/cargo-dylint"))
        .args(["dylint", "--version"])
        .output();

    if version.is_ok_and(|output| {
        output.status.success() && output.stdout == format!("cargo-dylint {DYLINT_VERSION}\n").as_bytes()
    }) {
        return Ok(());
    }

    writeln!(stdout, "Installing cargo-dylint {DYLINT_VERSION} for frs rsl")?;

    Command::new("cargo")
        .arg(format!("+{nightly}"))
        .args(["install", "--locked", "--quiet"])
        .arg(format!("cargo-dylint@={DYLINT_VERSION}"))
        .arg("--root")
        .arg(install)
        .status()?
        .exit_ok()?;

    Ok(())
}
