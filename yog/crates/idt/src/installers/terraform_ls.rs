use std::path::Path;

use rootcause::prelude::ResultExt;
use ytil_sys::Arch;
use ytil_sys::Os;
use ytil_sys::SysInfo;
use ytil_sys::file;

use crate::downloaders::http;
use crate::downloaders::http::deflate::ChecksumSource;
use crate::downloaders::http::deflate::HttpDeflateOption;
use crate::downloaders::http::github;
use crate::installer::InstallOutcome;
use crate::installer::Installer;
use crate::installer::SystemDependent;

pub struct TerraformLs<'a> {
    pub bin_dir: &'a Path,
    pub sys_info: &'a SysInfo,
}

impl SystemDependent for TerraformLs<'_> {
    fn target_arch_and_os(&self) -> (&str, &str) {
        let SysInfo { os, arch } = self.sys_info;

        let os = match os {
            Os::MacOs => "darwin",
            Os::Linux => "linux",
        };

        let arch = match arch {
            Arch::Arm => "arm64",
            Arch::X86 => "amd64",
        };

        (arch, os)
    }
}

impl Installer for TerraformLs<'_> {
    fn bin_name(&self) -> &'static str {
        "terraform-ls"
    }

    fn install(&self) -> rootcause::Result<InstallOutcome> {
        let (arch, os) = self.target_arch_and_os();

        let repo = format!("hashicorp/{}", self.bin_name());
        let latest_release_tag = github::get_latest_release_tag(&repo)?;

        let latest_release = latest_release_tag
            .get(1..)
            .ok_or_else(|| rootcause::report!("Error trimming 'v' prefix from release tag"))
            .attach_with(|| format!("tag={latest_release_tag:?}"))?;

        let filename = format!("{0}_{latest_release}_{os}_{arch}.zip", self.bin_name());

        let checksums_url = format!(
            "https://releases.hashicorp.com/{0}/{latest_release}/{0}_{latest_release}_SHA256SUMS",
            self.bin_name()
        );

        let download = http::run(
            &format!(
                "https://releases.hashicorp.com/{0}/{latest_release}/{filename}",
                self.bin_name()
            ),
            &HttpDeflateOption::ExtractZip {
                dest_dir: self.bin_dir,
                dest_name: Some(self.bin_name()),
            },
            Some(&ChecksumSource {
                checksums_url: &checksums_url,
                filename: &filename,
            }),
        )?;

        file::chmod_x(&download.path)?;

        Ok(InstallOutcome::Downloaded(download))
    }
}
