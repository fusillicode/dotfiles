//! Run the file's toolchain and configuration without following child modules.

use std::path::Path;
use std::process::Command;

use rootcause::report;

pub(super) fn format(path: &Path, edition: Option<&str>) -> rootcause::Result<()> {
    let directory = path.parent().ok_or_else(|| report!("missing Rust source directory"))?;
    let mut command = Command::new("rustfmt");
    command.current_dir(directory).args(["--config", "skip_children=true"]);

    if let Some(edition) = edition {
        command.args(["--edition", edition]);
    }

    let status = command.arg(path).status().map_err(|error| {
        report!("could not start rustfmt")
            .attach(path.display().to_string())
            .attach(error)
    })?;

    if !status.success() {
        return Err(report!("rustfmt failed")
            .attach(path.display().to_string())
            .attach(status));
    }

    Ok(())
}
