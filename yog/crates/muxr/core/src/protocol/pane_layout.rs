use std::fmt;
use std::num::NonZeroU32;

use bbtree::unsync::BBTreeSet;
use fmt::Formatter;
use nutype::nutype;
use rkyv::Archived;
use rkyv::Place;
use rkyv::Resolver;
use rkyv::primitive::ArchivedNonZeroU32;
use rootcause::report;
use serde::Deserialize;
use serde::Serialize;

use crate::protocol::ClientMousePosition;
use crate::protocol::TrackedProcessState;
use crate::protocol::terminal::TerminalDimension;

#[nutype(
    const_fn,
    validate(greater = 0),
    derive(
        Clone,
        Copy,
        Debug,
        Eq,
        Hash,
        Ord,
        PartialEq,
        PartialOrd,
        Serialize,
        Deserialize,
        TryFrom
    )
)]
pub struct TabId(u32);

impl TabId {
    /// Build a tab id for layout snapshots and persisted session state.
    ///
    /// # Errors
    /// - The id is zero.
    pub fn new(id: u32) -> rootcause::Result<Self> {
        Self::try_new(id).map_err(|_| report!("Invalid muxr tab id").attach("id=0"))
    }

    /// Return the numeric tab id.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.into_inner()
    }
}

impl fmt::Display for TabId {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "tab-{}", self.get())
    }
}

impl rkyv::Archive for TabId {
    type Archived = Archived<NonZeroU32>;
    type Resolver = Resolver<NonZeroU32>;

    fn resolve(&self, resolver: Self::Resolver, out: Place<Self::Archived>) {
        rkyv::Archive::resolve(&NonZeroU32::from(*self), resolver, out);
    }
}

impl<S> rkyv::Serialize<S> for TabId
where
    S: rkyv::rancor::Fallible + ?Sized,
    NonZeroU32: rkyv::Serialize<S>,
{
    fn serialize(&self, serializer: &mut S) -> Result<Self::Resolver, S::Error> {
        rkyv::Serialize::serialize(&NonZeroU32::from(*self), serializer)
    }
}

impl From<TabId> for NonZeroU32 {
    fn from(value: TabId) -> Self {
        // Nutype validates every construction path; zero cannot reach this infallible conversion.
        Self::new(value.get()).unwrap_or(Self::MIN)
    }
}

impl<D> rkyv::Deserialize<TabId, D> for ArchivedNonZeroU32
where
    D: rkyv::rancor::Fallible + ?Sized,
    D::Error: rkyv::rancor::Source,
{
    fn deserialize(&self, _deserializer: &mut D) -> Result<TabId, D::Error> {
        TabId::try_new(self.to_native().get()).map_err(crate::protocol::rkyv_deserialize_error::<D::Error>)
    }
}

#[nutype(
    const_fn,
    validate(greater = 0),
    derive(
        Clone,
        Copy,
        Debug,
        Eq,
        Hash,
        Ord,
        PartialEq,
        PartialOrd,
        Serialize,
        Deserialize,
        TryFrom
    )
)]
pub struct PaneId(u32);

impl PaneId {
    /// Build a pane id for layout snapshots and persisted session state.
    ///
    /// # Errors
    /// - The id is zero.
    pub fn new(id: u32) -> rootcause::Result<Self> {
        Self::try_new(id).map_err(|_| report!("Invalid muxr pane id").attach("id=0"))
    }

    /// Return the numeric pane id.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.into_inner()
    }
}

impl fmt::Display for PaneId {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "pane-{}", self.get())
    }
}

impl rkyv::Archive for PaneId {
    type Archived = Archived<NonZeroU32>;
    type Resolver = Resolver<NonZeroU32>;

    fn resolve(&self, resolver: Self::Resolver, out: Place<Self::Archived>) {
        rkyv::Archive::resolve(&NonZeroU32::from(*self), resolver, out);
    }
}

impl<S> rkyv::Serialize<S> for PaneId
where
    S: rkyv::rancor::Fallible + ?Sized,
    NonZeroU32: rkyv::Serialize<S>,
{
    fn serialize(&self, serializer: &mut S) -> Result<Self::Resolver, S::Error> {
        rkyv::Serialize::serialize(&NonZeroU32::from(*self), serializer)
    }
}

impl From<PaneId> for NonZeroU32 {
    fn from(value: PaneId) -> Self {
        // Nutype validates every construction path; zero cannot reach this infallible conversion.
        Self::new(value.get()).unwrap_or(Self::MIN)
    }
}

impl<D> rkyv::Deserialize<PaneId, D> for ArchivedNonZeroU32
where
    D: rkyv::rancor::Fallible + ?Sized,
    D::Error: rkyv::rancor::Source,
{
    fn deserialize(&self, _deserializer: &mut D) -> Result<PaneId, D::Error> {
        PaneId::try_new(self.to_native().get()).map_err(crate::protocol::rkyv_deserialize_error::<D::Error>)
    }
}

#[derive(rkyv::Archive, Clone, Debug, Eq, PartialEq, Serialize, rkyv::Serialize)]
pub struct LayoutSnapshot {
    active_tab: TabId,
    tabs: Vec<TabSnapshot>,
}

impl LayoutSnapshot {
    /// Build a layout snapshot with active tab and pane invariants checked.
    ///
    /// # Errors
    /// - Any tab or pane id is duplicated.
    /// - The layout has no tabs.
    /// - The active tab does not exist.
    /// - Any tab has no panes or an active pane that does not exist.
    pub fn new(active_tab: TabId, tabs: Vec<TabSnapshot>) -> rootcause::Result<Self> {
        let snapshot = Self { active_tab, tabs };
        snapshot.validate()?;

        Ok(snapshot)
    }

    #[must_use]
    pub const fn active_tab(&self) -> &TabId {
        &self.active_tab
    }

    #[must_use]
    pub fn tabs(&self) -> &[TabSnapshot] {
        &self.tabs
    }

    fn validate(&self) -> rootcause::Result<()> {
        if self.tabs.is_empty() {
            return Err(report!("Invalid muxr layout snapshot").attach("reason=tabs must not be empty"));
        }

        if !self.tabs.iter().any(|tab| tab.id == self.active_tab) {
            return Err(report!("Invalid muxr layout snapshot")
                .attach("reason=active tab is missing")
                .attach(format!("active_tab={}", self.active_tab)));
        }

        let mut seen_tab_ids = BBTreeSet::new();
        let mut seen_pane_ids = BBTreeSet::new();

        for tab in &self.tabs {
            tab.validate()?;

            if !seen_tab_ids.insert(tab.id) {
                return Err(report!("Invalid muxr layout snapshot")
                    .attach("reason=duplicate tab id")
                    .attach(format!("tab_id={}", tab.id)));
            }

            for pane in &tab.panes {
                if !seen_pane_ids.insert(pane.id) {
                    return Err(report!("Invalid muxr layout snapshot")
                        .attach("reason=duplicate pane id")
                        .attach(format!("tab_id={}", tab.id))
                        .attach(format!("pane_id={}", pane.id)));
                }
            }
        }

        Ok(())
    }
}

impl<D> rkyv::Deserialize<LayoutSnapshot, D> for ArchivedLayoutSnapshot
where
    D: rkyv::rancor::Fallible + ?Sized,
    D::Error: rkyv::rancor::Source,
{
    fn deserialize(&self, deserializer: &mut D) -> Result<LayoutSnapshot, D::Error> {
        let active_tab = rkyv::Deserialize::<TabId, D>::deserialize(&self.active_tab, deserializer)?;
        let tabs = rkyv::Deserialize::<Vec<TabSnapshot>, D>::deserialize(&self.tabs, deserializer)?;

        LayoutSnapshot::new(active_tab, tabs).map_err(crate::protocol::rkyv_deserialize_error::<D::Error>)
    }
}

#[derive(rkyv::Archive, Clone, Debug, Eq, PartialEq, Serialize, rkyv::Serialize)]
pub struct TabSnapshot {
    active_pane: PaneId,
    id: TabId,
    panes: Vec<PaneSnapshot>,
    title: String,
}

impl TabSnapshot {
    /// Build a tab snapshot with active pane invariants checked.
    ///
    /// # Errors
    /// - Any pane id is duplicated.
    /// - The tab has no panes.
    /// - The active pane does not exist.
    pub fn new(
        id: TabId,
        title: impl Into<String>,
        active_pane: PaneId,
        panes: Vec<PaneSnapshot>,
    ) -> rootcause::Result<Self> {
        let snapshot = Self {
            active_pane,
            id,
            panes,
            title: title.into(),
        };

        snapshot.validate()?;

        Ok(snapshot)
    }

    #[must_use]
    pub const fn active_pane(&self) -> &PaneId {
        &self.active_pane
    }

    #[must_use]
    pub const fn id(&self) -> &TabId {
        &self.id
    }

    #[must_use]
    pub fn panes(&self) -> &[PaneSnapshot] {
        &self.panes
    }

    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    fn validate(&self) -> rootcause::Result<()> {
        if self.panes.is_empty() {
            return Err(report!("Invalid muxr tab snapshot")
                .attach("reason=panes must not be empty")
                .attach(format!("tab_id={}", self.id)));
        }

        if !self.panes.iter().any(|pane| pane.id == self.active_pane) {
            return Err(report!("Invalid muxr tab snapshot")
                .attach("reason=active pane is missing")
                .attach(format!("tab_id={}", self.id))
                .attach(format!("active_pane={}", self.active_pane)));
        }

        let mut seen_pane_ids = BBTreeSet::new();

        for pane in &self.panes {
            if !seen_pane_ids.insert(pane.id) {
                return Err(report!("Invalid muxr tab snapshot")
                    .attach("reason=duplicate pane id")
                    .attach(format!("tab_id={}", self.id))
                    .attach(format!("pane_id={}", pane.id)));
            }
        }

        Ok(())
    }
}

impl<D> rkyv::Deserialize<TabSnapshot, D> for ArchivedTabSnapshot
where
    D: rkyv::rancor::Fallible + ?Sized,
    D::Error: rkyv::rancor::Source,
{
    fn deserialize(&self, deserializer: &mut D) -> Result<TabSnapshot, D::Error> {
        let active_pane = rkyv::Deserialize::<PaneId, D>::deserialize(&self.active_pane, deserializer)?;
        let id = rkyv::Deserialize::<TabId, D>::deserialize(&self.id, deserializer)?;
        let panes = rkyv::Deserialize::<Vec<PaneSnapshot>, D>::deserialize(&self.panes, deserializer)?;
        let title = rkyv::Deserialize::<String, D>::deserialize(&self.title, deserializer)?;

        TabSnapshot::new(id, title, active_pane, panes).map_err(crate::protocol::rkyv_deserialize_error::<D::Error>)
    }
}

/// Tracked-process status rendered by the client tab bar.

#[derive(rkyv::Archive, Clone, Debug, Eq, PartialEq, Serialize, rkyv::Serialize)]
pub struct PaneSnapshot {
    /// Tracked-process status used by the client tab bar.
    pub tracked_process_state: TrackedProcessState,
    /// Current pane working directory, used by the client tab bar.
    pub cwd: String,
    /// Foreground command label, used by the client tab bar.
    pub cmd_label: Option<String>,
    /// Last focus sequence assigned by the server, used to pick a representative pane.
    pub focus_seq: u64,
    /// Stable pane id.
    pub id: PaneId,
    /// Live foreground agent title for this attachment, empty when unavailable.
    pub title: String,
}

impl<D> rkyv::Deserialize<PaneSnapshot, D> for ArchivedPaneSnapshot
where
    D: rkyv::rancor::Fallible + ?Sized,
    D::Error: rkyv::rancor::Source,
{
    fn deserialize(&self, deserializer: &mut D) -> Result<PaneSnapshot, D::Error> {
        let tracked_process_state =
            rkyv::Deserialize::<TrackedProcessState, D>::deserialize(&self.tracked_process_state, deserializer)?;

        let cwd = rkyv::Deserialize::<String, D>::deserialize(&self.cwd, deserializer)?;
        let cmd_label = rkyv::Deserialize::<Option<String>, D>::deserialize(&self.cmd_label, deserializer)?;
        let focus_seq = rkyv::Deserialize::<u64, D>::deserialize(&self.focus_seq, deserializer)?;
        let id = rkyv::Deserialize::<PaneId, D>::deserialize(&self.id, deserializer)?;
        let title = rkyv::Deserialize::<String, D>::deserialize(&self.title, deserializer)?;

        Ok(PaneSnapshot {
            tracked_process_state,
            cwd,
            cmd_label,
            focus_seq,
            id,
            title,
        })
    }
}

/// Mouse tracking mode requested by the application running in a pane.
#[derive(rkyv::Archive, Clone, Copy, Debug, rkyv::Deserialize, Eq, PartialEq, Serialize, rkyv::Serialize)]
pub enum PaneMouseMode {
    AnyMotion,
    ButtonMotion,
    None,
    Press,
    PressRelease,
}

/// Whether a terminal row ends normally or continues via a soft wrap.
#[derive(
    rkyv::Archive, Clone, Copy, Debug, Deserialize, rkyv::Deserialize, Eq, PartialEq, Serialize, rkyv::Serialize,
)]
pub enum RowWrap {
    EndsBeforeSoftWrap,
    EndsWithSoftWrap,
}

#[derive(rkyv::Archive, Clone, Debug, Eq, PartialEq, Serialize, rkyv::Serialize)]
pub struct PaneRegionSnapshot {
    id: PaneId,
    col: u16,
    row: u16,
    cols: TerminalDimension,
    mouse_mode: PaneMouseMode,
    rows: TerminalDimension,
    visible_top_row: u64,
    wrapped_rows: Vec<RowWrap>,
}

impl PaneRegionSnapshot {
    /// Build a visible pane region for the current rendered frame.
    ///
    /// # Errors
    /// - The region has zero columns or rows.
    /// - The region row or column range overflows.
    pub fn new(
        id: PaneId,
        col: u16,
        row: u16,
        cols: u16,
        rows: u16,
        mouse_mode: PaneMouseMode,
        visible_top_row: u64,
    ) -> rootcause::Result<Self> {
        let cols = TerminalDimension::try_new(cols)
            .map_err(|_| report!("Invalid muxr pane region").attach("reason=cols must be nonzero"))?;

        let rows = TerminalDimension::try_new(rows)
            .map_err(|_| report!("Invalid muxr pane region").attach("reason=rows must be nonzero"))?;

        let region = Self {
            id,
            col,
            row,
            cols,
            mouse_mode,
            rows,
            visible_top_row,
            wrapped_rows: vec![RowWrap::EndsBeforeSoftWrap; usize::from(rows.into_inner())],
        };

        region.validate()?;

        Ok(region)
    }

    /// Attach per-visible-row soft-wrap metadata from the pane terminal.
    ///
    /// # Errors
    /// - The number of row flags does not match the region height.
    pub fn with_wrapped_rows(mut self, wrapped_rows: Vec<RowWrap>) -> rootcause::Result<Self> {
        self.wrapped_rows = wrapped_rows;
        self.validate()?;

        Ok(self)
    }

    #[must_use]
    pub const fn col(&self) -> u16 {
        self.col
    }

    #[must_use]
    pub const fn cols(&self) -> u16 {
        self.cols.into_inner()
    }

    #[must_use]
    pub const fn id(&self) -> &PaneId {
        &self.id
    }

    /// Return the pane application's current terminal mouse tracking mode.
    #[must_use]
    pub const fn mouse_mode(&self) -> PaneMouseMode {
        self.mouse_mode
    }

    #[must_use]
    pub const fn row(&self) -> u16 {
        self.row
    }

    #[must_use]
    pub const fn rows(&self) -> u16 {
        self.rows.into_inner()
    }

    /// Return the stable content row rendered at the top of this pane's visible viewport.
    #[must_use]
    pub const fn visible_top_row(&self) -> u64 {
        self.visible_top_row
    }

    /// Return the soft-wrap metadata for a stable content row in this rendered viewport.
    #[must_use]
    pub fn content_row_wrap(&self, content_row: u64) -> RowWrap {
        let Some(local_row) = content_row.checked_sub(self.visible_top_row) else {
            return RowWrap::EndsBeforeSoftWrap;
        };

        let Ok(local_row) = usize::try_from(local_row) else {
            return RowWrap::EndsBeforeSoftWrap;
        };

        self.wrapped_rows
            .get(local_row)
            .copied()
            .unwrap_or(RowWrap::EndsBeforeSoftWrap)
    }

    #[must_use]
    pub const fn containment(&self, row: u16, col: u16) -> PaneRegionContainment {
        let Some(end_row) = self.row.checked_add(self.rows()) else {
            return PaneRegionContainment::Outside;
        };

        let Some(end_col) = self.col.checked_add(self.cols()) else {
            return PaneRegionContainment::Outside;
        };

        if row >= self.row && row < end_row && col >= self.col && col < end_col {
            PaneRegionContainment::Inside
        } else {
            PaneRegionContainment::Outside
        }
    }

    fn validate(&self) -> rootcause::Result<()> {
        if self.col.checked_add(self.cols()).is_none() {
            return Err(report!("Invalid muxr pane region").attach("reason=column range overflowed"));
        }

        if self.row.checked_add(self.rows()).is_none() {
            return Err(report!("Invalid muxr pane region").attach("reason=row range overflowed"));
        }

        if self.wrapped_rows.len() != usize::from(self.rows()) {
            return Err(report!("Invalid muxr pane region")
                .attach("reason=wrapped row count must match region height")
                .attach(format!("expected={}", self.rows()))
                .attach(format!("actual={}", self.wrapped_rows.len())));
        }

        Ok(())
    }
}

impl<D> rkyv::Deserialize<PaneRegionSnapshot, D> for ArchivedPaneRegionSnapshot
where
    D: rkyv::rancor::Fallible + ?Sized,
    D::Error: rkyv::rancor::Source,
{
    fn deserialize(&self, deserializer: &mut D) -> Result<PaneRegionSnapshot, D::Error> {
        let id = rkyv::Deserialize::<PaneId, D>::deserialize(&self.id, deserializer)?;
        let col = rkyv::Deserialize::<u16, D>::deserialize(&self.col, deserializer)?;
        let row = rkyv::Deserialize::<u16, D>::deserialize(&self.row, deserializer)?;
        let cols = rkyv::Deserialize::<TerminalDimension, D>::deserialize(&self.cols, deserializer)?.into_inner();
        let rows = rkyv::Deserialize::<TerminalDimension, D>::deserialize(&self.rows, deserializer)?.into_inner();
        let mouse_mode = rkyv::Deserialize::<PaneMouseMode, D>::deserialize(&self.mouse_mode, deserializer)?;
        let visible_top_row = rkyv::Deserialize::<u64, D>::deserialize(&self.visible_top_row, deserializer)?;
        let wrapped_rows = rkyv::Deserialize::<Vec<RowWrap>, D>::deserialize(&self.wrapped_rows, deserializer)?;

        PaneRegionSnapshot::new(id, col, row, cols, rows, mouse_mode, visible_top_row)
            .and_then(|region| region.with_wrapped_rows(wrapped_rows))
            .map_err(crate::protocol::rkyv_deserialize_error::<D::Error>)
    }
}

#[derive(rkyv::Archive, Clone, Debug, Eq, PartialEq, Serialize, rkyv::Serialize)]
pub struct PaneRegionsSnapshot {
    regions: Vec<PaneRegionSnapshot>,
}

impl PaneRegionsSnapshot {
    /// Build the pane regions for the currently rendered tab.
    ///
    /// # Errors
    /// - The region list is empty.
    /// - Any region is invalid.
    /// - Any pane id appears more than once.
    pub fn new(regions: Vec<PaneRegionSnapshot>) -> rootcause::Result<Self> {
        let snapshot = Self { regions };
        snapshot.validate()?;

        Ok(snapshot)
    }

    #[must_use]
    pub fn regions(&self) -> &[PaneRegionSnapshot] {
        &self.regions
    }

    #[must_use]
    pub fn pane_at(&self, position: ClientMousePosition) -> Option<&PaneRegionSnapshot> {
        self.regions()
            .iter()
            .find(|region| region.containment(position.row, position.col) == PaneRegionContainment::Inside)
    }

    fn validate(&self) -> rootcause::Result<()> {
        if self.regions.is_empty() {
            return Err(report!("Invalid muxr pane regions snapshot").attach("reason=regions must not be empty"));
        }

        let mut seen_pane_ids = BBTreeSet::new();

        for region in &self.regions {
            region.validate()?;

            if !seen_pane_ids.insert(region.id) {
                return Err(report!("Invalid muxr pane regions snapshot")
                    .attach("reason=duplicate pane id")
                    .attach(format!("pane_id={}", region.id)));
            }
        }

        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaneRegionContainment {
    Inside,
    Outside,
}

impl<D> rkyv::Deserialize<PaneRegionsSnapshot, D> for ArchivedPaneRegionsSnapshot
where
    D: rkyv::rancor::Fallible + ?Sized,
    D::Error: rkyv::rancor::Source,
{
    fn deserialize(&self, deserializer: &mut D) -> Result<PaneRegionsSnapshot, D::Error> {
        let regions = rkyv::Deserialize::<Vec<PaneRegionSnapshot>, D>::deserialize(&self.regions, deserializer)?;

        PaneRegionsSnapshot::new(regions).map_err(crate::protocol::rkyv_deserialize_error::<D::Error>)
    }
}

#[cfg(test)]
pub mod test_helpers {
    use crate::protocol::pane_layout::*;

    pub const fn raw_layout_snapshot(active_tab: TabId, tabs: Vec<TabSnapshot>) -> LayoutSnapshot {
        LayoutSnapshot { active_tab, tabs }
    }

    pub fn raw_tab_snapshot(
        id: TabId,
        title: impl Into<String>,
        active_pane: PaneId,
        panes: Vec<PaneSnapshot>,
    ) -> TabSnapshot {
        TabSnapshot {
            active_pane,
            id,
            panes,
            title: title.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use rootcause::report;
    use rstest::rstest;
    use test_that::prelude::*;

    use super::*;

    #[test]
    fn test_layout_ids_archive_when_zero_returns_error() -> rootcause::Result<()> {
        let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&0_u32)?;

        assert_that!(
            rkyv::access::<rkyv::Archived<TabId>, rkyv::rancor::Error>(&bytes),
            err(anything())
        );
        assert_that!(
            rkyv::access::<rkyv::Archived<PaneId>, rkyv::rancor::Error>(&bytes),
            err(anything())
        );
        assert_that!(rkyv::from_bytes::<TabId, rkyv::rancor::Error>(&bytes), err(anything()));
        assert_that!(rkyv::from_bytes::<PaneId, rkyv::rancor::Error>(&bytes), err(anything()));

        Ok(())
    }

    #[test]
    fn test_layout_snapshot_single_pane_when_built_returns_stable_layout() -> rootcause::Result<()> {
        let layout = layout_snapshot()?;

        assert_that!(layout.active_tab().get(), eq(1));
        assert_that!(layout.tabs().len(), eq(1));

        let Some(tab) = layout.tabs().first() else {
            return Err(report!("Expected one tab"));
        };

        assert_that!(tab.active_pane().get(), eq(1));
        assert_that!(tab.panes().len(), eq(1));

        Ok(())
    }

    #[test]
    fn test_layout_id_new_when_id_is_zero_returns_error() {
        assert_that!(TabId::new(0), err(anything()));
        assert_that!(PaneId::new(0), err(anything()));
    }

    #[test]
    fn test_layout_id_deserialize_when_id_is_zero_returns_error() {
        let raw = "0";

        assert_that!(serde_json::from_str::<TabId>(raw), err(anything()));
        assert_that!(serde_json::from_str::<PaneId>(raw), err(anything()));
    }

    #[test]
    fn test_layout_id_display_when_formatted_returns_human_label() -> rootcause::Result<()> {
        assert_that!(TabId::new(1)?.to_string(), eq("tab-1"));
        assert_that!(PaneId::new(1)?.to_string(), eq("pane-1"));

        Ok(())
    }

    #[rstest]
    #[case::empty_tabs(test_helpers::raw_layout_snapshot(tab_id(1), Vec::new()))]
    #[case::missing_active_tab(test_helpers::raw_layout_snapshot(
            tab_id(99),
            vec![raw_tab_snapshot(1, "default", 1, vec![raw_pane_snapshot(1, "shell")])],
        ))]
    #[case::empty_panes(test_helpers::raw_layout_snapshot(
            tab_id(1),
            vec![test_helpers::raw_tab_snapshot(tab_id(1), "default", pane_id(1), Vec::new())],
        ))]
    #[case::missing_active_pane(test_helpers::raw_layout_snapshot(
            tab_id(1),
            vec![test_helpers::raw_tab_snapshot(
                tab_id(1),
                "default",
                pane_id(99),
                vec![raw_pane_snapshot(1, "shell")]
            )],
        ))]
    #[case::duplicate_tab(test_helpers::raw_layout_snapshot(
            tab_id(1),
            vec![
                raw_tab_snapshot(1, "default", 1, vec![raw_pane_snapshot(1, "shell")]),
                raw_tab_snapshot(1, "other", 2, vec![raw_pane_snapshot(2, "shell")]),
            ],
        ))]
    #[case::duplicate_pane(test_helpers::raw_layout_snapshot(
            tab_id(1),
            vec![test_helpers::raw_tab_snapshot(
                tab_id(1),
                "default",
                pane_id(1),
                vec![raw_pane_snapshot(1, "shell"), raw_pane_snapshot(1, "other")]
            )],
        ))]
    #[case::duplicate_pane_across_tabs(test_helpers::raw_layout_snapshot(
            tab_id(1),
            vec![
                raw_tab_snapshot(1, "default", 1, vec![raw_pane_snapshot(1, "shell")]),
                raw_tab_snapshot(2, "other", 2, vec![
                    raw_pane_snapshot(1, "other"),
                    raw_pane_snapshot(2, "shell"),
                ]),
            ],
        ))]
    fn test_layout_snapshot_validate_when_layout_is_invalid_returns_error(#[case] layout: LayoutSnapshot) {
        assert_that!(
            LayoutSnapshot::new(*layout.active_tab(), layout.tabs().to_vec()),
            err(anything())
        );
    }

    fn layout_snapshot() -> rootcause::Result<LayoutSnapshot> {
        let active_tab = TabId::new(1)?;
        let active_pane = PaneId::new(1)?;

        let pane = PaneSnapshot {
            tracked_process_state: TrackedProcessState::None,
            cwd: "/tmp".to_owned(),
            cmd_label: None,
            focus_seq: 1,
            id: active_pane,
            title: "shell".to_owned(),
        };

        let tab = TabSnapshot::new(active_tab, "default", active_pane, vec![pane])?;

        LayoutSnapshot::new(active_tab, vec![tab])
    }

    fn raw_tab_snapshot(id: u32, title: &str, active_pane: u32, panes: Vec<PaneSnapshot>) -> TabSnapshot {
        test_helpers::raw_tab_snapshot(tab_id(id), title, pane_id(active_pane), panes)
    }

    fn raw_pane_snapshot(id: u32, title: &str) -> PaneSnapshot {
        PaneSnapshot {
            tracked_process_state: TrackedProcessState::None,
            cwd: "/tmp".to_owned(),
            cmd_label: None,
            focus_seq: 1,
            id: pane_id(id),
            title: title.to_owned(),
        }
    }

    fn tab_id(id: u32) -> TabId {
        TabId::new(id).expect("test tab id should be valid")
    }

    fn pane_id(id: u32) -> PaneId {
        PaneId::new(id).expect("test pane id should be valid")
    }
}
