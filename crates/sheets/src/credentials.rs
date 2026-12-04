//! The web app address and the secret key, kept in the Windows Credential
//! Manager (one generic credential), never in plain files.

use serde_json::{Value, json};

const SERVICE: &str = "DevNotes";
/// The credential's user name for the program's usual data folder. A build
/// with another data folder (`DEVNOTES_DATA_DIR`) uses its own account, so
/// a development copy never picks up the real connection.
pub const DEFAULT_ACCOUNT: &str = "google-sheet";

/// What "Подключить Google Таблицу" saves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    /// `https://script.google.com/…/exec`
    pub url: String,
    pub key: String,
    /// The personal spreadsheet's id, as `ping` returned it. Names the
    /// database file.
    pub sheet_id: String,
}

#[derive(Debug, thiserror::Error)]
#[error("Диспетчер учётных данных Windows: {0}")]
pub struct CredentialsError(String);

impl Credentials {
    fn to_json(&self) -> String {
        json!({ "url": self.url, "key": self.key, "sheet_id": self.sheet_id }).to_string()
    }

    fn from_json(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        let field = |name: &str| value.get(name)?.as_str().map(str::to_owned);
        let credentials = Self {
            url: field("url")?,
            key: field("key")?,
            sheet_id: field("sheet_id")?,
        };
        (!credentials.url.is_empty() && !credentials.sheet_id.is_empty()).then_some(credentials)
    }
}

#[cfg(windows)]
fn entry(account: &str) -> Result<keyring_core::Entry, CredentialsError> {
    use std::sync::{Arc, OnceLock};

    static STORE: OnceLock<Result<Arc<keyring_core::CredentialStore>, String>> = OnceLock::new();
    let store = STORE.get_or_init(|| {
        windows_native_keyring_store::Store::new()
            .map(|store| store as Arc<keyring_core::CredentialStore>)
            .map_err(|err| err.to_string())
    });
    let store = store
        .as_ref()
        .map_err(|err| CredentialsError(err.clone()))?;
    keyring_core::Entry::new_in_store(store, SERVICE, account)
        .map_err(|err| CredentialsError(err.to_string()))
}

#[cfg(not(windows))]
fn entry(_account: &str) -> Result<keyring_core::Entry, CredentialsError> {
    Err(CredentialsError("only Windows is supported".to_owned()))
}

/// The saved connection, if there is one.
pub fn load(account: &str) -> Result<Option<Credentials>, CredentialsError> {
    match entry(account)?.get_password() {
        Ok(text) => Ok(Credentials::from_json(&text)),
        Err(keyring_core::Error::NoEntry) => Ok(None),
        Err(err) => Err(CredentialsError(err.to_string())),
    }
}

pub fn save(account: &str, credentials: &Credentials) -> Result<(), CredentialsError> {
    entry(account)?
        .set_password(&credentials.to_json())
        .map_err(|err| CredentialsError(err.to_string()))
}

pub fn delete(account: &str) -> Result<(), CredentialsError> {
    match entry(account)?.delete_credential() {
        Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
        Err(err) => Err(CredentialsError(err.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_form_round_trips() {
        let credentials = Credentials {
            url: "https://script.google.com/macros/s/x/exec".into(),
            key: "ключ \"с кавычками\"".into(),
            sheet_id: "sheet-1".into(),
        };
        assert_eq!(
            Credentials::from_json(&credentials.to_json()),
            Some(credentials)
        );
        assert_eq!(Credentials::from_json("not json"), None);
        assert_eq!(
            Credentials::from_json(r#"{"url":"","key":"k","sheet_id":"s"}"#),
            None
        );
    }
}
