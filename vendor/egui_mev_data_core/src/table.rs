//! A list of results, sorted by clicking a column's header. Like forms, it is
//! data: no app code runs while it is open.
//!
//! Each row carries a payload `P`, the app's own value. A [`Table`] holds the
//! rows, how they are sorted and filtered and what is happening to each, so an
//! app can draw it however it likes; `egui_mev_data`'s `TableView` draws it
//! with egui.

use std::borrow::Borrow;
use std::cmp::Ordering;
use std::collections::BTreeMap;

use egui_mev_core::format::format_bytes;
use serde::Deserialize;
use web_time::Instant;

/// How a column's numbers read and sort.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnKind {
    /// As they are.
    #[default]
    Text,
    /// Bytes.
    Size,
    /// Seconds since 1970, shown as a UTC date.
    Time,
}

/// One column of a [`TableSpec`].
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColumnDef {
    /// The key of this column's cells in [`RowDef::cells`].
    pub id: String,
    /// The header's text.
    pub label: String,
    /// How its numbers read and sort.
    #[serde(default)]
    pub kind: ColumnKind,
}

/// One value in a row.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Cell {
    /// Formatted by the column's kind.
    Number(f64),
    /// Shown as it is.
    Text(String),
}

/// One row of a [`TableSpec`].
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowDef<P> {
    /// What a click on the row returns. A row without one does nothing when
    /// clicked. Read from `payload`, or from `path` where the payload is a path.
    #[serde(alias = "path")]
    pub payload: Option<P>,
    /// Cells by column id; a missing one shows as blank and sorts last.
    pub cells: BTreeMap<String, Cell>,
    /// Shown when hovering the row.
    pub tooltip: Option<String>,
    /// More entries for the row's context menu.
    #[serde(default)]
    pub menu: Vec<RowAction>,
}

/// A context menu entry that asks the app to act on the row. Unavailable while
/// the table's own job runs, since it may be reading what the row stands for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowAction {
    /// The entry's text.
    pub label: String,
    /// What [`RowClick::Action`] says was asked for.
    pub action: String,
    /// Draw it as a warning: it removes something.
    #[serde(default)]
    pub danger: bool,
    /// Status while the action runs.
    pub busy: Option<String>,
    /// Title while the app prepares a confirmation.
    pub title: Option<String>,
}

/// What is happening to a row because of its menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowStatus {
    /// Queued behind another job.
    Waiting,
    /// The action is running, with what the entry said it does.
    Working(String),
    /// Done, and new values are on their way.
    Measuring,
    /// It failed, for this reason. The sizes are unchanged.
    Failed(String),
}

impl RowStatus {
    /// Whether something is still happening to the row.
    #[must_use]
    pub const fn is_busy(&self) -> bool {
        !matches!(self, Self::Failed(_))
    }

    /// What the row shows about it.
    #[must_use]
    pub fn text(&self) -> &str {
        match self {
            Self::Waiting => "Waiting…",
            Self::Working(text) => text,
            Self::Measuring => "Measuring…",
            Self::Failed(_) => "Failed",
        }
    }
}

/// App-specific text for the built-in row menu entries.
#[derive(Debug, Clone)]
pub struct TableLabels {
    pub open: String,
    pub refresh: String,
    pub copy: String,
    pub job_running: String,
    pub row_busy: String,
}

impl Default for TableLabels {
    fn default() -> Self {
        Self {
            open: "Open".into(),
            refresh: "Refresh".into(),
            copy: "Copy".into(),
            job_running: "Not available while running".into(),
            row_busy: "Wait for this item to finish".into(),
        }
    }
}

/// A change to one row, found by its payload.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowUpdate<P> {
    /// The row to change.
    #[serde(alias = "path")]
    pub payload: P,
    /// Cells to set; others keep their values.
    #[serde(default)]
    pub cells: BTreeMap<String, Cell>,
    /// Cells to blank.
    #[serde(default)]
    pub clear: Vec<String>,
    /// Replaces the tooltip. An empty string clears it.
    pub tooltip: Option<String>,
    /// What the row stood for is gone: drop the row.
    #[serde(default)]
    pub remove: bool,
}

/// Changed rows and progress for a table already shown by a job.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TablePatch<P> {
    /// Complete replacement rows, keyed by their payload.
    #[serde(default = "Vec::new")]
    pub rows: Vec<RowDef<P>>,
    /// When supplied, replaces the subtitle.
    pub subtitle: Option<String>,
    /// When supplied, replaces the current progress text.
    pub progress: Option<String>,
    /// Clears the progress text.
    #[serde(default)]
    pub complete: bool,
}

/// What was asked for on a row, from `egui_mev_data`'s `TableView::contents_with_menus_ui`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowClick<P> {
    /// A double click, Enter, or "Open" in its menu.
    Open(P),
    /// "Refresh" in its menu, offered when the spec has a `refresh_action`.
    Refresh(P),
    /// One of the row's [`RowAction`]s.
    Action {
        /// The entry's [`RowAction::action`].
        action: String,
        /// The complete menu entry, including confirmation and status text.
        item: RowAction,
        /// The row's payload.
        payload: P,
    },
}

/// How a table starts out sorted.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SortDef {
    /// The id of the column to sort by.
    pub column: String,
    /// Run from the largest down.
    #[serde(default)]
    pub descending: bool,
}

/// What an app passes to show a table.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableSpec<P> {
    /// The title of `egui_mev_data`'s `TableView::window_ui`'s window.
    pub title: String,
    /// The line above the table. `{count}` and `{total}` fill in from the rows
    /// now in the table: how many, and the sum of the first size column.
    pub subtitle: Option<String>,
    /// What is still happening, such as "Scanning 12 of 136". Leave it out of
    /// the last update.
    pub progress: Option<String>,
    /// An action of the app that works out one row again. Its presence adds
    /// "Refresh" to row menus.
    pub refresh_action: Option<String>,
    /// The columns, in order. The first takes the width the others leave.
    pub columns: Vec<ColumnDef>,
    // A plain `default` would have serde require `P: Default`, which no row needs.
    /// The rows, in the order they tie in.
    #[serde(default = "Vec::new")]
    pub rows: Vec<RowDef<P>>,
    /// How it starts out sorted.
    pub sort: Option<SortDef>,
}

impl<P> TableSpec<P> {
    /// Checks the columns and the sort.
    pub fn check(&self) -> Result<(), String> {
        if self.columns.is_empty() {
            return Err("a table needs at least one column".into());
        }
        if let Some(sort) = &self.sort
            && !self.columns.iter().any(|column| column.id == sort.column)
        {
            return Err(format!("the table has no column \"{}\"", sort.column));
        }
        Ok(())
    }
}

/// Units for the smallest size to show. They match how sizes are displayed,
/// where 1 GB is 1024 MB, so what is typed compares with what is read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SizeUnit {
    /// 1024² bytes.
    Mb,
    /// 1024³ bytes.
    #[default]
    Gb,
}

impl SizeUnit {
    /// Bytes in one unit.
    #[must_use]
    pub const fn bytes(self) -> f64 {
        match self {
            Self::Mb => 1024.0 * 1024.0,
            Self::Gb => 1024.0 * 1024.0 * 1024.0,
        }
    }

    /// "MB" or "GB".
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mb => "MB",
            Self::Gb => "GB",
        }
    }
}

/// Hides rows smaller than this. Zero shows everything.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SizeFilter {
    /// How many of `unit`.
    pub amount: f64,
    /// The unit of `amount`.
    pub unit: SizeUnit,
}

impl SizeFilter {
    /// Whether a row with this size cell shows. A row not measured yet
    /// stays: it isn't known to be small.
    #[must_use]
    pub fn keeps(self, cell: Option<&Cell>) -> bool {
        match cell {
            Some(Cell::Number(bytes)) => *bytes >= self.amount * self.unit.bytes(),
            _ => true,
        }
    }
}

/// A column, and whether it runs from the largest down.
pub type SortOrder = (usize, bool);

/// A table and how it is sorted now.
#[derive(Debug)]
pub struct Table<P> {
    spec: TableSpec<P>,
    statuses: Vec<(P, RowStatus)>,
    /// Built on the first batch. Whole-table replacement or row removal invalidates it.
    row_indices: Option<BTreeMap<P, usize>>,
    /// Row indices in display order.
    order: Vec<usize>,
    sorted_by: Option<SortOrder>,
    filter: SizeFilter,
    updated: Instant,
    /// Whether the app's job is still running. When it stops short of a last
    /// update, `progress` no longer describes anything.
    running: bool,
}

fn compare(a: Option<&Cell>, b: Option<&Cell>, descending: bool) -> Ordering {
    let direct = |ordering: Ordering| {
        if descending {
            ordering.reverse()
        } else {
            ordering
        }
    };
    match (a, b) {
        (None, None) => Ordering::Equal,
        // Blank cells stay at the end in both directions.
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(Cell::Number(a)), Some(Cell::Number(b))) => direct(a.total_cmp(b)),
        (Some(Cell::Text(a)), Some(Cell::Text(b))) => {
            direct(a.to_lowercase().cmp(&b.to_lowercase()))
        }
        (Some(Cell::Number(_)), Some(Cell::Text(_))) => direct(Ordering::Less),
        (Some(Cell::Text(_)), Some(Cell::Number(_))) => direct(Ordering::Greater),
    }
}

/// `YYYY-MM-DD` in UTC, or nothing for a date past what four digits can hold.
fn date_text(seconds: i64) -> Option<String> {
    // Howard Hinnant's `civil_from_days`, with March as the year's first month.
    let shifted = seconds.div_euclid(86_400) + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (0..=9999)
        .contains(&year)
        .then(|| format!("{year:04}-{month:02}-{day:02}"))
}

/// A cell as its column shows it: sizes in bytes, times as UTC dates.
#[must_use]
pub fn cell_text(kind: ColumnKind, cell: Option<&Cell>) -> String {
    match (kind, cell) {
        (_, None) => String::new(),
        (_, Some(Cell::Text(text))) => text.clone(),
        (ColumnKind::Size, Some(Cell::Number(bytes))) => format_bytes(bytes.max(0.0) as u64),
        (ColumnKind::Time, Some(Cell::Number(seconds))) => {
            date_text(*seconds as i64).unwrap_or_default()
        }
        (ColumnKind::Text, Some(Cell::Number(number))) => number.to_string(),
    }
}

impl<P> Table<P> {
    /// A view of `spec`, sorted the way it asks. It counts as running while the
    /// spec reports progress; [`Self::set_running`] says otherwise.
    #[must_use]
    pub fn new(spec: TableSpec<P>) -> Self {
        let mut view = Self {
            order: (0..spec.rows.len()).collect(),
            sorted_by: None,
            filter: SizeFilter::default(),
            updated: Instant::now(),
            running: spec.progress.is_some(),
            statuses: Vec::new(),
            row_indices: None,
            spec,
        };
        if let Some(sort) = &view.spec.sort
            && let Some(column) = view.spec.columns.iter().position(|c| c.id == sort.column)
        {
            let descending = sort.descending;
            view.sort(column, descending);
        }
        view
    }

    /// Sets or clears the status of an existing row, accepting borrowed payloads.
    pub fn set_status<Q>(&mut self, payload: &Q, status: Option<RowStatus>)
    where
        P: Borrow<Q> + Clone,
        Q: PartialEq + ?Sized,
    {
        self.statuses
            .retain(|(own, _)| Borrow::<Q>::borrow(own) != payload);
        if let Some(status) = status
            && let Some(own) = self
                .spec
                .rows
                .iter()
                .filter_map(|row| row.payload.as_ref())
                .find(|own| Borrow::<Q>::borrow(*own) == payload)
        {
            self.statuses.push((own.clone(), status));
        }
    }

    /// The current status of a row.
    pub fn status<Q>(&self, payload: &Q) -> Option<&RowStatus>
    where
        P: Borrow<Q>,
        Q: PartialEq + ?Sized,
    {
        self.statuses
            .iter()
            .find(|(own, _)| Borrow::<Q>::borrow(own) == payload)
            .map(|(_, status)| status)
    }

    /// The spec's title.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.spec.title
    }

    /// The column it is sorted by now.
    #[must_use]
    pub const fn sorted_by(&self) -> Option<SortOrder> {
        self.sorted_by
    }

    /// Sorts the way an earlier table was, if it has that column.
    pub fn apply_sort(&mut self, (column, descending): SortOrder) {
        if column < self.spec.columns.len() {
            self.sort(column, descending);
        }
    }

    /// The smallest size it shows.
    #[must_use]
    pub const fn filter(&self) -> SizeFilter {
        self.filter
    }

    /// Sets the smallest size to show.
    pub const fn set_filter(&mut self, filter: SizeFilter) {
        self.filter = filter;
    }

    /// The rows to show, as indices into the spec's rows in display order.
    /// The filter applies to the first size column.
    #[must_use]
    pub fn visible(&self) -> Vec<usize> {
        let column = self
            .spec
            .columns
            .iter()
            .find(|column| column.kind == ColumnKind::Size);
        self.order
            .iter()
            .copied()
            .filter(|&row| {
                column.is_none_or(|column| {
                    self.filter.keeps(self.spec.rows[row].cells.get(&column.id))
                })
            })
            .collect()
    }

    /// The spec's `refresh_action`.
    #[must_use]
    pub fn refresh_action(&self) -> Option<&str> {
        self.spec.refresh_action.as_deref()
    }

    /// Whether a row carries this payload. Takes a `&Path` where `P` is a
    /// `PathBuf`, as it does a `&str` for a `String`.
    pub fn has_row<Q>(&self, payload: &Q) -> bool
    where
        P: Borrow<Q>,
        Q: PartialEq + ?Sized,
    {
        self.spec.rows.iter().any(|row| {
            row.payload
                .as_ref()
                .is_some_and(|own| Borrow::<Q>::borrow(own) == payload)
        })
    }

    /// Changes one row, so its cells needn't wait for a whole new table.
    pub fn update_row(&mut self, update: RowUpdate<P>)
    where
        P: PartialEq,
    {
        let Some(index) = self
            .spec
            .rows
            .iter()
            .position(|row| row.payload.as_ref() == Some(&update.payload))
        else {
            return;
        };
        self.statuses.retain(|(own, _)| own != &update.payload);
        if update.remove {
            self.row_indices = None;
            self.spec.rows.remove(index);
            self.order.retain(|&row| row != index);
            for row in &mut self.order {
                if *row > index {
                    *row -= 1;
                }
            }
        } else {
            let row = &mut self.spec.rows[index];
            if let Some(tooltip) = update.tooltip {
                row.tooltip = (!tooltip.is_empty()).then_some(tooltip);
            }
            row.cells.extend(update.cells);
            for cell in &update.clear {
                row.cells.remove(cell);
            }
        }
        if let Some((column, descending)) = self.sorted_by {
            self.sort(column, descending);
        }
    }

    /// Applies a batch in place and sorts at most once.
    pub fn apply_patch(&mut self, patch: TablePatch<P>)
    where
        P: Clone + Ord,
    {
        if let Some(subtitle) = patch.subtitle {
            self.spec.subtitle = Some(subtitle);
        }
        if patch.complete {
            self.spec.progress = None;
        } else if let Some(progress) = patch.progress {
            self.spec.progress = Some(progress);
        }
        self.updated = Instant::now();
        if patch.rows.is_empty() {
            return;
        }
        let indices = self.row_indices.get_or_insert_with(|| {
            self.spec
                .rows
                .iter()
                .enumerate()
                .filter_map(|(index, row)| Some((row.payload.clone()?, index)))
                .collect()
        });
        for row in patch.rows {
            let Some(payload) = row.payload.as_ref() else {
                continue;
            };
            if let Some(&index) = indices.get(payload) {
                self.spec.rows[index] = row;
            } else {
                let index = self.spec.rows.len();
                indices.insert(payload.clone(), index);
                self.order.push(index);
                self.spec.rows.push(row);
            }
        }
        if let Some((column, descending)) = self.sorted_by {
            self.sort(column, descending);
        }
    }

    /// The subtitle with `{count}` and `{total}` filled in from the rows now
    /// in the table, so they stay right as rows change.
    #[must_use]
    pub fn subtitle(&self) -> Option<String> {
        let subtitle = self.spec.subtitle.as_ref()?;
        if !subtitle.contains('{') {
            return Some(subtitle.clone());
        }
        let size = self
            .spec
            .columns
            .iter()
            .find(|column| column.kind == ColumnKind::Size);
        let total: f64 = size.map_or(0.0, |column| {
            self.spec
                .rows
                .iter()
                .filter_map(|row| match row.cells.get(&column.id) {
                    Some(Cell::Number(bytes)) => Some(*bytes),
                    _ => None,
                })
                .sum()
        });
        Some(
            subtitle
                .replace("{count}", &self.spec.rows.len().to_string())
                .replace("{total}", &format_bytes(total.max(0.0) as u64)),
        )
    }

    /// What is still happening, while the job runs.
    #[must_use]
    pub fn progress(&self) -> Option<&str> {
        self.spec.progress.as_deref()
    }

    /// Says whether the job filling the table still runs. Row actions wait for
    /// it to end, and progress left over from a job that stopped says so.
    pub const fn set_running(&mut self, running: bool) {
        self.running = running;
    }

    /// New contents for the open table. The order is kept, so ties stay as
    /// the user's last sort left them.
    pub fn update(&mut self, spec: TableSpec<P>)
    where
        P: PartialEq,
    {
        self.statuses.retain(|(own, _)| {
            spec.rows
                .iter()
                .any(|row| row.payload.as_ref() == Some(own))
        });
        if spec.rows.len() != self.spec.rows.len() {
            self.order = (0..spec.rows.len()).collect();
        }
        self.running = spec.progress.is_some();
        self.spec = spec;
        self.row_indices = None;
        self.updated = Instant::now();
        match self.sorted_by {
            Some((column, descending)) if column < self.spec.columns.len() => {
                self.sort(column, descending);
            }
            // That column went away with the old spec.
            _ => self.sorted_by = None,
        }
    }

    /// Stable, so rows that tie stay in the order of the previous sort:
    /// clicking "Last change" and then "Size" means size, ties by date.
    fn sort(&mut self, column: usize, descending: bool) {
        let id = &self.spec.columns[column].id;
        let rows = &self.spec.rows;
        self.order
            .sort_by(|&a, &b| compare(rows[a].cells.get(id), rows[b].cells.get(id), descending));
        self.sorted_by = Some((column, descending));
    }

    /// A header was clicked: numbers start from the largest, and a second
    /// click reverses.
    pub fn click_header(&mut self, column: usize) {
        let descending = match self.sorted_by {
            Some((current, descending)) if current == column => !descending,
            _ => self.spec.columns[column].kind != ColumnKind::Text,
        };
        self.sort(column, descending);
    }

    fn updated_text(&self) -> String {
        let minutes = self.updated.elapsed().as_secs() / 60;
        match minutes {
            0 => "just now".to_owned(),
            1..60 => format!("{minutes} min ago"),
            _ => format!("{} h ago", minutes / 60),
        }
    }

    /// The spec as it is now, rows included, in the order they tie in.
    #[must_use]
    pub const fn spec(&self) -> &TableSpec<P> {
        &self.spec
    }

    /// Whether the app's job filling the table still runs.
    #[must_use]
    pub const fn running(&self) -> bool {
        self.running
    }

    /// Whether a size column exists for the filter to apply to.
    #[must_use]
    pub fn has_sizes(&self) -> bool {
        self.spec
            .columns
            .iter()
            .any(|column| column.kind == ColumnKind::Size)
    }

    /// "Showing 3 of 10" while the filter hides rows.
    #[must_use]
    pub fn filter_text(&self) -> Option<String> {
        let shown = self.visible().len();
        (shown < self.order.len()).then(|| format!("Showing {shown} of {}", self.order.len()))
    }

    /// The line beside the subtitle: nothing while the app's progress line
    /// says what is happening, "Stopped early" when the job ended before its
    /// last update, else when it was last updated.
    #[must_use]
    pub fn summary(&self) -> Option<String> {
        match &self.spec.progress {
            Some(_) if self.running => None,
            Some(_) => Some("Stopped early".to_owned()),
            None => Some(format!("Updated {}", self.updated_text())),
        }
    }

    /// What shows instead of rows when none do.
    #[must_use]
    pub fn empty_text(&self) -> Option<&'static str> {
        if !self.visible().is_empty() {
            None
        } else if self.order.is_empty() {
            Some("Nothing to show.")
        } else {
            Some("Nothing is this large.")
        }
    }

    /// Whether a row's own actions can run: not while the table's job runs,
    /// since it may be reading what the row stands for, nor while the row is
    /// busy.
    pub fn actions_enabled<Q>(&self, payload: &Q) -> bool
    where
        P: Borrow<Q>,
        Q: PartialEq + ?Sized,
    {
        !self.running && !self.status(payload).is_some_and(RowStatus::is_busy)
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    fn view(rows: &serde_json::Value) -> Table<PathBuf> {
        let spec: TableSpec<PathBuf> = serde_json::from_value(serde_json::json!({
            "title": "T",
            "columns": [
                { "id": "name", "label": "Name" },
                { "id": "size", "label": "Size", "kind": "size" },
                { "id": "time", "label": "Time", "kind": "time" },
            ],
            "rows": rows,
            "sort": { "column": "size", "descending": true },
        }))
        .expect("spec");
        spec.check().expect("valid");
        Table::new(spec)
    }

    fn names<P>(view: &Table<P>) -> Vec<String> {
        view.order
            .iter()
            .map(|&row| cell_text(ColumnKind::Text, view.spec.rows[row].cells.get("name")))
            .collect()
    }

    fn sample() -> Table<PathBuf> {
        view(&serde_json::json!([
            { "cells": { "name": "b", "size": 10, "time": 200 } },
            { "cells": { "name": "a", "size": 30, "time": 100 } },
            { "cells": { "name": "c", "size": 10, "time": 300 } },
            { "cells": { "name": "blank" } },
        ]))
    }

    #[test]
    fn sorts_and_keeps_blanks_last() {
        let mut view = sample();
        assert_eq!(names(&view), ["a", "b", "c", "blank"]);
        view.click_header(1);
        assert_eq!(
            names(&view),
            ["b", "c", "a", "blank"],
            "second click reverses"
        );
        view.click_header(0);
        assert_eq!(
            names(&view),
            ["a", "b", "blank", "c"],
            "text starts ascending"
        );
    }

    #[test]
    fn ties_keep_the_previous_order() {
        let mut view = sample();
        view.click_header(2);
        assert_eq!(names(&view), ["c", "b", "a", "blank"]);
        view.click_header(1);
        assert_eq!(names(&view), ["a", "c", "b", "blank"], "size, ties by date");
    }

    #[test]
    fn each_kind_sorts_both_ways_with_missing_values_last() {
        let mut table: Table<PathBuf> = Table::new(
            serde_json::from_value(serde_json::json!({
                "title": "T",
                "columns": [
                    { "id": "name", "label": "Name" },
                    { "id": "size", "label": "Size", "kind": "size" },
                    { "id": "time", "label": "Time", "kind": "time" },
                ],
                "rows": [
                    { "cells": { "name": "Beta", "size": 2, "time": 300 } },
                    { "cells": { "name": "alpha", "time": 100 } },
                    { "cells": { "size": 3 } },
                    { "cells": { "name": "gamma", "size": 1, "time": 200 } },
                ],
            }))
            .expect("spec"),
        );
        assert_eq!(table.sorted_by(), None, "the spec asked for no sort");
        assert_eq!(names(&table), ["Beta", "alpha", "", "gamma"]);

        // Text ignores case, and starts ascending.
        table.click_header(0);
        assert_eq!(table.sorted_by(), Some((0, false)));
        assert_eq!(names(&table), ["alpha", "Beta", "gamma", ""]);
        table.click_header(0);
        assert_eq!(table.sorted_by(), Some((0, true)));
        assert_eq!(names(&table), ["gamma", "Beta", "alpha", ""]);

        // Sizes start from the largest.
        table.click_header(1);
        assert_eq!(table.sorted_by(), Some((1, true)));
        assert_eq!(names(&table), ["", "Beta", "gamma", "alpha"]);
        table.click_header(1);
        assert_eq!(table.sorted_by(), Some((1, false)));
        assert_eq!(names(&table), ["gamma", "Beta", "", "alpha"]);

        // So do times.
        table.click_header(2);
        assert_eq!(table.sorted_by(), Some((2, true)));
        assert_eq!(names(&table), ["Beta", "gamma", "alpha", ""]);
        table.click_header(2);
        assert_eq!(table.sorted_by(), Some((2, false)));
        assert_eq!(names(&table), ["alpha", "gamma", "Beta", ""]);
    }

    #[test]
    fn numbers_and_text_in_one_column_stay_apart() {
        let cell = |text: &str| Some(Cell::Text(text.to_owned()));
        let number = Some(Cell::Number(1.0));
        assert_eq!(
            compare(number.as_ref(), cell("x").as_ref(), false),
            Ordering::Less
        );
        assert_eq!(
            compare(number.as_ref(), cell("x").as_ref(), true),
            Ordering::Greater
        );
        assert_eq!(compare(None, None, true), Ordering::Equal);
    }

    #[test]
    fn updates_keep_the_sort_and_rows_fill_in() {
        let mut table = view(&serde_json::json!([
            { "cells": { "name": "b" } },
            { "cells": { "name": "a" } },
        ]));
        table.click_header(1); // Ascending, from descending.
        let spec: TableSpec<PathBuf> = serde_json::from_value(serde_json::json!({
            "title": "T",
            "columns": table.spec.columns.iter().map(|column| serde_json::json!({
                "id": column.id, "label": column.label,
                "kind": if column.id == "size" { "size" } else { "text" },
            })).collect::<Vec<_>>(),
            "rows": [
                { "cells": { "name": "b", "size": 10 } },
                { "cells": { "name": "a", "size": 5 } },
            ],
            "progress": "Scanning",
        }))
        .expect("spec");
        table.update(spec);
        assert_eq!(names(&table), ["a", "b"], "sorted the user's way");
        assert_eq!(table.sorted_by, Some((1, false)));
        assert_eq!(table.spec.progress.as_deref(), Some("Scanning"));
    }

    #[test]
    fn an_update_that_drops_the_sorted_column_forgets_the_sort() {
        let mut table = view(&serde_json::json!([
            { "payload": "/a", "cells": { "name": "a", "size": 1 } },
        ]));
        assert_eq!(table.sorted_by(), Some((1, true)));
        let spec: TableSpec<PathBuf> = serde_json::from_value(serde_json::json!({
            "title": "T",
            "columns": [{ "id": "name", "label": "Name" }],
            "rows": [{ "payload": "/a", "cells": { "name": "a" } }],
        }))
        .expect("spec");
        table.update(spec);
        assert_eq!(table.sorted_by(), None);
        // This sorted by the old column's index, and panicked.
        table.update_row(RowUpdate {
            payload: PathBuf::from("/a"),
            cells: BTreeMap::new(),
            clear: Vec::new(),
            tooltip: None,
            remove: false,
        });
        assert_eq!(names(&table), ["a"]);
    }

    #[test]
    fn apply_sort_ignores_a_column_it_lacks() {
        let mut table = sample();
        table.apply_sort((9, false));
        assert_eq!(table.sorted_by(), Some((1, true)));
        table.apply_sort((0, false));
        assert_eq!(table.sorted_by(), Some((0, false)));
    }

    #[test]
    fn filter_hides_small_rows_but_not_unmeasured_ones() {
        const MB: i64 = 1024 * 1024;
        let mut table = view(&serde_json::json!([
            { "cells": { "name": "big", "size": 2048 * MB } },
            { "cells": { "name": "exact", "size": 1024 * MB } },
            { "cells": { "name": "small", "size": 1023 * MB } },
            { "cells": { "name": "unmeasured" } },
        ]));
        let shown = |table: &Table<PathBuf>| -> Vec<String> {
            table
                .visible()
                .iter()
                .map(|&row| cell_text(ColumnKind::Text, table.spec.rows[row].cells.get("name")))
                .collect()
        };
        assert_eq!(shown(&table).len(), 4, "off by default");
        table.set_filter(SizeFilter {
            amount: 1.0,
            unit: SizeUnit::Gb,
        });
        assert_eq!(shown(&table), ["big", "exact", "unmeasured"]);
        table.set_filter(SizeFilter {
            amount: 1023.0,
            unit: SizeUnit::Mb,
        });
        assert_eq!(shown(&table).len(), 4);
        // An update keeps it, and sorting still applies underneath.
        table.set_filter(SizeFilter {
            amount: 1.5,
            unit: SizeUnit::Gb,
        });
        table.click_header(1);
        assert_eq!(shown(&table), ["big", "unmeasured"]);
        table.update(table.spec.clone());
        assert_eq!(shown(&table), ["big", "unmeasured"]);
    }

    #[test]
    fn rows_update_and_go_and_the_subtitle_follows() {
        let mut table = view(&serde_json::json!([
            { "path": "/a", "cells": { "name": "a", "size": 100 }, "menu": [
                { "label": "Clear", "action": "p.clear", "danger": true }
            ] },
            { "path": "/b", "cells": { "name": "b", "size": 50 } },
            { "path": "/c", "cells": { "name": "c", "size": 10 } },
        ]));
        table.spec.subtitle = Some("Items: {count} · {total}".into());
        assert_eq!(table.subtitle().as_deref(), Some("Items: 3 · 160 B"));
        assert_eq!(names(&table), ["a", "b", "c"]);

        let update = |json: serde_json::Value| -> RowUpdate<PathBuf> {
            serde_json::from_value(json).expect("update")
        };
        table.update_row(update(serde_json::json!({
            "path": "/a", "cells": { "size": 1 }, "clear": ["time"],
        })));
        assert_eq!(names(&table), ["b", "c", "a"], "sorted again");
        assert_eq!(table.spec.rows[0].menu.len(), 1, "the menu stays");
        assert_eq!(table.subtitle().as_deref(), Some("Items: 3 · 61 B"));

        table.update_row(update(serde_json::json!({ "path": "/b", "remove": true })));
        assert_eq!(names(&table), ["c", "a"]);
        assert!(!table.has_row(Path::new("/b")));
        assert!(table.has_row(Path::new("/a")));
        assert_eq!(table.subtitle().as_deref(), Some("Items: 2 · 11 B"));
        table.update_row(update(
            serde_json::json!({ "path": "/gone", "remove": true }),
        ));
        assert_eq!(names(&table), ["c", "a"]);
    }

    #[test]
    fn cells_are_formatted_by_kind() {
        let bytes = Cell::Number(1_048_576.0);
        assert_eq!(
            cell_text(ColumnKind::Size, Some(&bytes)),
            format_bytes(1_048_576)
        );
        assert_eq!(
            cell_text(ColumnKind::Time, Some(&Cell::Number(1_700_000_000.0))),
            "2023-11-14"
        );
        assert_eq!(cell_text(ColumnKind::Size, None), "");
        assert_eq!(cell_text(ColumnKind::Text, Some(&Cell::Number(10.0))), "10");
        assert_eq!(
            cell_text(ColumnKind::Size, Some(&Cell::Text("n/a".into()))),
            "n/a"
        );
    }

    #[test]
    fn dates_read_in_utc_across_leap_days_and_the_epoch() {
        let date = |seconds| date_text(seconds).unwrap_or_default();
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(86_399), "1970-01-01", "the last second of the day");
        assert_eq!(date(-1), "1969-12-31");
        assert_eq!(date(951_782_400), "2000-02-29", "a 400-year leap day");
        assert_eq!(date(951_868_800), "2000-03-01");
        assert_eq!(date(1_709_164_800), "2024-02-29");
        assert_eq!(date(-2_203_977_600), "1900-02-28");
        assert_eq!(date(-2_203_891_200), "1900-03-01", "1900 was no leap year");
        assert_eq!(date(1_735_689_599), "2024-12-31");
        assert_eq!(date(1_735_689_600), "2025-01-01");
        assert_eq!(date_text(i64::MAX), None);
        assert_eq!(date_text(i64::MIN), None);
    }

    #[test]
    fn a_table_counts_as_running_only_while_it_reports_progress() {
        let spec = |progress: Option<&str>| -> TableSpec<PathBuf> {
            serde_json::from_value(serde_json::json!({
                "title": "T",
                "columns": [{ "id": "a", "label": "A" }],
                "progress": progress,
            }))
            .expect("spec")
        };
        let mut table = Table::new(spec(None));
        assert!(!table.running, "row actions stay available");
        table.update(spec(Some("Scanning")));
        assert!(table.running);
        assert_eq!(table.progress(), Some("Scanning"));
        table.set_running(false);
        assert!(!table.running);
        table.update(spec(None));
        assert!(!table.running);
        assert!(Table::new(spec(Some("Scanning"))).running);
    }

    #[test]
    fn bad_specs_are_refused() {
        let spec: TableSpec<PathBuf> = serde_json::from_value(serde_json::json!({
            "title": "T",
            "columns": [{ "id": "a", "label": "A" }],
            "sort": { "column": "missing" },
        }))
        .expect("spec");
        assert!(spec.check().is_err());
        let spec: TableSpec<PathBuf> = serde_json::from_value(serde_json::json!({
            "title": "T",
            "columns": [],
        }))
        .expect("spec");
        assert!(spec.check().is_err());
    }
}
