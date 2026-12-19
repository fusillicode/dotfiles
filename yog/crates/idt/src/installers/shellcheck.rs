use std::fs;
use std::path::Path;

use rootcause::prelude::ResultExt;
use ytil_sys::Arch;
use ytil_sys::Os;
use ytil_sys::SysInfo;
use ytil_sys::file;

use crate::downloaders::http;
use crate::downloaders::http::deflate::HttpDeflateOption;
use crate::downloaders::http::github;
use crate::installer::InstallOutcome;
use crate::installer::Installer;
use crate::installer::SystemDependent;

pub struct Shellcheck<'a> {
    pub bin_dir: &'a Path,
    pub sys_info: &'a SysInfo,
}

impl SystemDependent for Shellcheck<'_> {
    fn target_arch_and_os(&self) -> (&str, &str) {
        let SysInfo { os, arch } = self.sys_info;

        let os = match os {
            Os::MacOs => "darwin",
            Os::Linux => "linux",
        };

        let arch = match arch {
            Arch::Arm => "aarch64",
            Arch::X86 => "x86_64",
        };

        (arch, os)
    }
}

impl Installer for Shellcheck<'_> {
    fn bin_name(&self) -> &'static str {
        "shellcheck"
    }

    fn install(&self) -> rootcause::Result<InstallOutcome> {
        let (arch, os) = self.target_arch_and_os();

        let repo = format!("koalaman/{}", self.bin_name());
        let latest_release = github::get_latest_release_tag(&repo)?;
        let dest_dir = Path::new("/tmp");

        let download = http::run(
            &format!(
                "https://github.com/{repo}/releases/download/{latest_release}/{}-{latest_release}.{os}.{arch}.tar.xz",
                self.bin_name()
            ),
            &HttpDeflateOption::ExtractTarXz {
                dest_dir,
                dest_name: None,
            },
            None,
        )?;

        let target = self.bin_dir.join(self.bin_name());

        let extracted = dest_dir
            .join(format!("{0}-{latest_release}", self.bin_name()))
            .join(self.bin_name());

        fs::rename(&extracted, &target)
            .context("error moving extracted shellcheck binary")
            .attach_with(|| format!("from={}", extracted.display()))
            .attach_with(|| format!("to={}", target.display()))?;

        file::chmod_x(target)?;

        Ok(InstallOutcome::Downloaded(download))
    }
}
