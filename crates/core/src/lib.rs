//! DevNotes domain core: note types, validation rules, the sheet row format,
//! smart input parsing, the "copy for AI" text and AI response parsing.
//!
//! Stage 0 only fixes the crate boundary; the domain model arrives in stage 1.

/// Version of the Google Sheets data format shared with the web version.
pub const SHEET_SCHEMA_VERSION: u32 = 1;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_schema_matches_web_version() {
        assert_eq!(SHEET_SCHEMA_VERSION, 1);
    }
}
