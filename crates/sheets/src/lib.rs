//! DevNotes sync with Google Sheets through the user's Apps Script web app.

/// The Apps Script code the user pastes into their spreadsheet.
pub const SCRIPT: &str = include_str!("../../../apps-script/Code.gs");

/// The script version this program needs; older scripts must be updated.
pub const SCRIPT_VERSION: u32 = 2;

pub mod client;

pub use client::{Api, Client, SyncError, install_crypto, validate_url};
pub mod credentials;
pub mod engine;
pub mod sync;

pub use credentials::Credentials;
pub use engine::{Engine, Event, SyncState};
pub mod connect;

pub use connect::{META_SHEET_NAME, connect};
pub mod secret;
pub mod shared;

pub use secret::{generate_key, script_with_key};
