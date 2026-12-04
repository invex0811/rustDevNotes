//! DevNotes domain core: note types, validation rules, smart input parsing
//! and view selection. Shared by the window and the MCP server, so both
//! follow the same rules and data format.

pub mod ai_import;
pub mod ai_text;
pub mod bugs;
pub mod checklist;
pub mod labels;
pub mod limits;
pub mod model;
pub mod note;
pub mod project;
pub mod quick_input;
pub mod selectors;
pub mod share;
pub mod sheet_rows;
pub mod timestamp;

pub use model::{CustomLabel, LabelColor, Note, NoteColor, Project, Role, Source, Status};
pub use note::NoteEdit;
pub use timestamp::Timestamp;

/// Version of the Google Sheets data format shared with the web version.
pub const SHEET_SCHEMA_VERSION: u32 = 1;
