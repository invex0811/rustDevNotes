//! "Подключить": check the script, read the spreadsheet into its own
//! database, remember the address and key.

use std::path::PathBuf;

use devnotes_store::Store;

use crate::client::Client;
use crate::credentials::{self, Credentials};
use crate::sync;

/// Meta key with the spreadsheet's name, shown in the settings.
pub const META_SHEET_NAME: &str = "sheet_name";

/// `ping`, then a full `pull` into the database at `db_path(spreadsheet id)`,
/// then the address and key go to the Credential Manager under
/// `account`. Blocks: run it
/// off the window's thread. Errors are texts for the person.
pub fn connect(
    account: &str,
    url: &str,
    key: &str,
    db_path: impl FnOnce(&str) -> PathBuf,
) -> Result<Credentials, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    let client = Client::new(url, key).map_err(|err| err.user_message())?;
    let info = runtime
        .block_on(sync::ping(&client))
        .map_err(|err| err.user_message())?;
    let credentials = Credentials {
        url: url.to_owned(),
        key: key.to_owned(),
        sheet_id: info.spreadsheet_id,
    };
    let mut store = Store::open(&db_path(&credentials.sheet_id))
        .map_err(|err| format!("Не открывается база: {err}"))?;
    if !store.is_tracked() {
        store
            .track_sheet(&credentials.sheet_id)
            .map_err(|err| format!("Ошибка базы: {err}"))?;
    }
    if let Err(err) = store.set_meta(META_SHEET_NAME, &info.name) {
        tracing::warn!("sheet name not saved: {err}");
    }
    runtime
        .block_on(sync::pull(&client, &mut store, true))
        .map_err(|err| match err {
            sync::Error::Sync(err) => err.user_message(),
            sync::Error::Store(err) => format!("Ошибка базы: {err}"),
        })?;
    credentials::save(account, &credentials).map_err(|err| err.to_string())?;
    tracing::info!(sheet = %credentials.sheet_id, "spreadsheet connected");
    Ok(credentials)
}
