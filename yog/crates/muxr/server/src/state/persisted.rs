use std::fs;

use muxr_core::SessionName;
use muxr_core::SessionPaths;
use muxr_core::TabId;
use rootcause::prelude::ResultExt;
use rootcause::report;
use serde::Deserialize;
use serde::Serialize;

use crate::state::SessionLayout;
use crate::state::Tab;
use crate::state::VERSION;

impl SessionLayout {
    fn from_persisted(session: &SessionName, persisted: PersistedLayoutOwned) -> rootcause::Result<Self> {
        if persisted.version != VERSION {
            return Err(report!("Unsupported muxr layout metadata version")
                .attach(format!("expected={VERSION}"))
                .attach(format!("actual={}", persisted.version)));
        }

        if persisted.session != *session {
            return Err(report!("Layout metadata session mismatch")
                .attach(format!("expected={session}"))
                .attach(format!("actual={}", persisted.session)));
        }

        let layout = Self {
            active_tab: persisted.active_tab,
            cwd_save_pending: false,
            entries: persisted.tabs,
            session: persisted.session,
        };

        // Persisted layout bypasses constructors; rebuilding a snapshot validates tab and pane invariants.
        layout.snapshot()?;

        Ok(layout)
    }
}

/// A failed cwd refresh must not tear down the live PTYs. Retry on the next sync, including reattach.
pub fn save_cwd_changes(paths: &SessionPaths, layout: &mut SessionLayout, changed: bool) {
    if !changed && !layout.cwd_save_pending {
        return;
    }

    match write_metadata(paths, layout) {
        Ok(()) => layout.cwd_save_pending = false,
        Err(error) => {
            if !layout.cwd_save_pending {
                tracing::warn!(kind = "cwd_save_failed", %error, "Will retry saving pane directories on the next sync");
            }

            layout.cwd_save_pending = true;
        }
    }
}

pub fn write_metadata(paths: &SessionPaths, layout: &SessionLayout) -> rootcause::Result<()> {
    let layout = PersistedLayout {
        version: VERSION,
        session: &layout.session,
        active_tab: &layout.active_tab,
        tabs: &layout.entries,
    };

    let encoded = serde_json::to_vec_pretty(&layout).context("failed to encode muxr layout metadata")?;
    fs::write(&paths.layout, encoded).context("failed to write muxr layout metadata")?;

    Ok(())
}

pub fn load_metadata(paths: &SessionPaths, session: &SessionName) -> rootcause::Result<Option<SessionLayout>> {
    // Read is the source of truth: a separate exists check can race with cleanup,
    // while NotFound still means there is no persisted layout to restore.
    let bytes = match fs::read(&paths.layout) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("failed to read muxr layout metadata")?,
    };

    let persisted: PersistedLayoutOwned =
        serde_json::from_slice(&bytes).context("failed to parse muxr layout metadata")?;

    Ok(Some(SessionLayout::from_persisted(session, persisted)?))
}

#[derive(Serialize)]
struct PersistedLayout<'a> {
    version: u16,
    session: &'a SessionName,
    active_tab: &'a TabId,
    tabs: &'a [Tab],
}

#[derive(Deserialize)]
struct PersistedLayoutOwned {
    version: u16,
    session: SessionName,
    active_tab: TabId,
    tabs: Vec<Tab>,
}

#[cfg(test)]
mod tests {
    use std::fs;

    use muxr_config::MuxrConfig;
    use muxr_core::TerminalSize;
    use test_that::prelude::*;

    use super::*;
    use crate::pane::resize::PaneResizeDirection;
    use crate::pane::split::PaneSplitAxis;
    use crate::state::test_helpers as state_test_helpers;

    #[test]
    fn test_save_cwd_changes_when_storage_recovers_logs_once_and_clears_retry() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let (session, paths) = session_paths(tempdir.path(), "work")?;
        let mut layout = SessionLayout::initial(&session, state_test_helpers::metadata("sh", 1))?;

        let log = crate::session::tracing::collect_test_log(&session, || {
            save_cwd_changes(&paths, &mut layout, true);
            save_cwd_changes(&paths, &mut layout, false);
            fs::create_dir_all(&paths.root)?;
            save_cwd_changes(&paths, &mut layout, false);

            Ok(())
        })?;

        let saved = load_metadata(&paths, &session)?;

        assert_that!(log.matches("cwd_save_failed").count(), eq(1));
        assert_that!(layout.cwd_save_pending, eq(false));
        assert_that!(saved, eq(Some(layout)));

        Ok(())
    }

    #[test]
    fn test_layout_metadata_when_nested_panes_exist_round_trips_tree() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let (session, paths) = session_paths(tempdir.path(), "work")?;
        fs::create_dir_all(&paths.root)?;
        let mut layout = SessionLayout::initial(&session, state_test_helpers::metadata("sh", 1))?;

        layout.split_active_pane(
            MuxrConfig::new()?.layout,
            state_test_helpers::metadata("sh", 2),
            PaneSplitAxis::Vertical,
        )?;

        layout.split_active_pane(
            MuxrConfig::new()?.layout,
            state_test_helpers::metadata("sh", 3),
            PaneSplitAxis::Horizontal,
        )?;

        state_test_helpers::force_balanced_test_split_ratio(&mut layout)?;
        crate::state::persisted::tests::write_metadata(&paths, &layout)?;

        let loaded = crate::state::persisted::tests::load_metadata(&paths, &session)?
            .ok_or_else(|| report!("Expected muxr layout metadata to load"))?;

        assert_that!(loaded.active_pane_id()?.to_string(), eq("pane-3"));
        assert_that!(
            state_test_helpers::layout_active_tab_pane_regions(&loaded, &TerminalSize::new(80, 24)?)?,
            eq(vec![
                ("pane-1".to_owned(), 0, 0, 40, 24),
                ("pane-2".to_owned(), 41, 0, 39, 12),
                ("pane-3".to_owned(), 41, 13, 39, 11),
            ])
        );

        Ok(())
    }

    #[test]
    fn test_layout_metadata_when_resized_panes_exist_round_trips_split_ratio() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let (session, paths) = session_paths(tempdir.path(), "work")?;
        fs::create_dir_all(&paths.root)?;
        let mut layout = SessionLayout::initial(&session, state_test_helpers::metadata("sh", 1))?;

        layout.split_active_pane(
            MuxrConfig::new()?.layout,
            state_test_helpers::metadata("sh", 2),
            PaneSplitAxis::Vertical,
        )?;

        state_test_helpers::force_balanced_test_split_ratio(&mut layout)?;

        assert_that!(
            layout.resize_active_pane(MuxrConfig::new()?.layout, PaneResizeDirection::Left)?,
            eq(crate::pane::resize::PaneResizeChange::Changed)
        );

        crate::state::persisted::tests::write_metadata(&paths, &layout)?;

        let loaded = crate::state::persisted::tests::load_metadata(&paths, &session)?
            .ok_or_else(|| report!("Expected muxr layout metadata to load"))?;

        assert_that!(
            state_test_helpers::layout_active_tab_pane_regions(&loaded, &TerminalSize::new(80, 24)?)?,
            eq(vec![
                ("pane-1".to_owned(), 0, 0, 36, 24),
                ("pane-2".to_owned(), 37, 0, 43, 24),
            ])
        );

        Ok(())
    }

    fn session_paths(base: &std::path::Path, raw: &str) -> rootcause::Result<(SessionName, SessionPaths)> {
        let session = raw.parse()?;
        let state_root = base.join("muxr");
        let root = state_root.join("sessions").join(raw);

        Ok((
            session,
            SessionPaths {
                socket: state_root.join("s").join(format!("{raw}.sock")),
                pid: root.join("server.pid"),
                layout: root.join("layout.json"),
                panes: root.join("panes"),
                root,
            },
        ))
    }
}
