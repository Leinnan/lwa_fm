//! Forms and tables described as data, so an app can read them from JSON or a
//! plugin instead of writing a screen for each, with no egui.
//!
//! A [`Form`] is checked and validated here, and a [`Table`] sorts and filters
//! its rows and keeps what is happening to each. `egui_mev_data` draws both;
//! an app with another UI, such as a native one over a shared core, draws them
//! from these types.

pub mod form;
pub mod table;

pub use form::{
    ChoiceOption, Condition, FieldDef, FieldType, Form, Outcome, PathMode, PathRow, SubmitVariant,
    Values, format_time, parse_time,
};
pub use table::{
    Cell, ColumnDef, ColumnKind, RowAction, RowClick, RowDef, RowStatus, RowUpdate, SizeFilter,
    SizeUnit, SortDef, SortOrder, Table, TableLabels, TableSpec, cell_text,
};
