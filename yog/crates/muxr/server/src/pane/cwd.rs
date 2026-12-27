use std::path::PathBuf;

use libproc::proc_pid;

pub(super) fn changed_shell_cwd(pid: u32, current: &str) -> Option<String> {
    let pid = pid.try_into().ok()?;

    #[cfg(target_os = "linux")]
    let path = proc_pid::pidcwd(pid).ok()?;

    #[cfg(target_os = "macos")]
    let path = vnode_cwd(pid)?;

    cwd_update(path, current)
}

fn cwd_update(path: PathBuf, current: &str) -> Option<String> {
    // The layout stores UTF-8 and the sidebar prints directory names directly to the terminal.
    let cwd = path.into_os_string().into_string().ok()?;
    let path = std::path::Path::new(&cwd);

    (cwd != current && !cwd.chars().any(char::is_control) && path.is_absolute() && path.is_dir()).then_some(cwd)
}

#[cfg(target_os = "macos")]
fn vnode_cwd(pid: i32) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    // Match the exact kernel buffer layout for PROC_PIDVNODEPATHINFO.
    #[repr(transparent)]
    struct VnodePaths(libc::proc_vnodepathinfo);

    impl proc_pid::PIDInfo for VnodePaths {
        fn flavor() -> proc_pid::PidInfoFlavor {
            proc_pid::PidInfoFlavor::VNodePathInfo
        }
    }

    let paths = proc_pid::pidinfo::<VnodePaths>(pid, 0).ok()?;
    let bytes = paths.0.pvi_cdir.vip_path.as_flattened();
    let end = bytes.iter().position(|&byte| byte == 0)?;
    let path = OsString::from_vec(bytes.get(..end)?.iter().map(|byte| byte.cast_unsigned()).collect());

    Some(PathBuf::from(path))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::BufRead;
    use std::io::BufReader;
    use std::io::Error;
    use std::io::Write;
    use std::process::Command;
    use std::process::Stdio;

    use test_that::prelude::*;

    use super::*;

    #[test]
    fn test_cwd_update_when_name_contains_terminal_controls_keeps_previous_path() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("unsafe\x1bname");
        fs::create_dir(&path)?;

        let update = cwd_update(path, "/");

        assert_that!(update, eq(None));

        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_cwd_update_when_name_is_not_utf8_keeps_previous_path() -> std::io::Result<()> {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir()?;
        let path = dir.path().join(OsStr::from_bytes(b"invalid\xff"));
        fs::create_dir(&path)?;

        let update = cwd_update(path, "/");

        assert_that!(update, eq(None));

        Ok(())
    }

    #[test]
    fn test_shell_cwd_when_shell_changes_directory_and_runs_child_tracks_shell() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let initial = dir.path().canonicalize()?;
        let target = initial.join("project #1 % 東京");
        fs::create_dir(&target)?;

        let script = r#"
            read -r go
            cd "$1" || exit 1
            cd missing 2>/dev/null || :
            /bin/sh -c 'cd / && echo ready && read -r done'
            exit 0
        "#;

        let mut shell = Command::new("/bin/sh")
            .current_dir(&initial)
            .args(["-c", script, "shell"])
            .arg(&target)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;

        let output = shell.stdout.take().ok_or_else(|| Error::other("missing stdout"))?;
        let pid = shell.id();
        let input = shell.stdin.as_mut().ok_or_else(|| Error::other("missing stdin"))?;

        let before = changed_shell_cwd(pid, "/");
        writeln!(input, "go")?;
        let ready = BufReader::new(output).lines().next().transpose()?;
        let during = changed_shell_cwd(pid, &initial.to_string_lossy());
        fs::remove_dir(&target)?;
        let deleted = changed_shell_cwd(pid, "/");
        let status = shell.wait()?;
        let after = changed_shell_cwd(pid, "/");

        assert_that!(before, eq(Some(initial.to_string_lossy().into_owned())));
        assert_that!(ready.as_deref(), eq(Some("ready")));
        assert_that!(during, eq(Some(target.to_string_lossy().into_owned())));
        assert_that!(deleted, eq(None));
        assert_that!(status.success(), eq(true));
        assert_that!(after, eq(None));

        Ok(())
    }
}
