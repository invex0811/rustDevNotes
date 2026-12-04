//! Calls to the user's Apps Script web app: a POST with JSON and the secret
//! key to `…/exec`. Google answers with a redirect to
//! `script.googleusercontent.com`, which is followed with a GET (reqwest
//! turns a POST into a GET on 302, as browsers do).

use std::future::Future;
use std::sync::Once;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::SCRIPT_VERSION;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A push of a large batch can take a while on Google's side.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// Error text from the script or a page is cut to this many characters.
const DETAIL_CHARS: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncError {
    /// No connection, DNS failure, timeout.
    #[error("нет сети: {0}")]
    Network(String),
    /// 429 or 5xx: Google is overloaded or failing for a moment.
    #[error("Google ответил {0}")]
    Unavailable(u16),
    /// A page instead of JSON, or 401/403/404: wrong address or access.
    #[error("{0}")]
    Access(String),
    /// The script ran and refused: wrong key, busy, an error inside it.
    #[error("{message}")]
    Script { code: String, message: String },
    /// The script answers, but it is older than this program needs.
    #[error("скрипт версии {found}, нужна {SCRIPT_VERSION}")]
    OldScript { found: u32 },
    /// JSON that does not look like the script's answer.
    #[error("непонятный ответ скрипта: {0}")]
    BadResponse(String),
}

impl SyncError {
    /// Worth trying again later without the user doing anything.
    pub fn is_temporary(&self) -> bool {
        match self {
            Self::Network(_) | Self::Unavailable(_) => true,
            Self::Script { code, .. } => code == "busy",
            _ => false,
        }
    }

    pub fn is_offline(&self) -> bool {
        matches!(self, Self::Network(_))
    }

    /// The text for the person, in Russian.
    pub fn user_message(&self) -> String {
        match self {
            Self::Network(_) => "Нет связи с Google. Проверьте интернет.".to_owned(),
            Self::Unavailable(status) => {
                format!("Google временно не отвечает (код {status}). Попробуем ещё раз позже.")
            }
            Self::Access(detail) => detail.clone(),
            Self::Script { code, .. } if code == "bad_key" => {
                "Неверный секретный ключ. Ключ записан в строке SECRET кода скрипта в Apps Script. \
                 Если меняли его там, разверните новую версию."
                    .to_owned()
            }
            Self::Script { message, .. } => format!("Ошибка скрипта: {message}"),
            Self::OldScript { .. } => {
                "Скрипт в таблице устарел. Скопируйте новый код скрипта, вставьте его в Apps Script \
                 и разверните новую версию."
                    .to_owned()
            }
            Self::BadResponse(_) => {
                "Это не похоже на скрипт DevNotes. Проверьте адрес веб-приложения.".to_owned()
            }
        }
    }
}

/// The calls the sync code needs; the HTTP client and the tests implement it.
pub trait Api {
    /// Sends `{ action, key, ...params }` and returns `data` of a successful
    /// answer.
    fn call(&self, action: &str, params: Value) -> impl Future<Output = Result<Value, SyncError>>;
}

/// Checks the address of the web app: `https://script.google.com/…/exec`.
/// Returns it trimmed.
pub fn validate_url(url: &str) -> Result<String, &'static str> {
    let url = url.trim();
    if url.is_empty() {
        return Err("Вставьте адрес веб-приложения");
    }
    let Some(path) = url.strip_prefix("https://script.google.com/") else {
        return Err("Адрес должен начинаться с https://script.google.com/");
    };
    if !path.ends_with("/exec") {
        return Err(
            "Адрес должен заканчиваться на /exec: это адрес веб-приложения из «Развертывания»",
        );
    }
    if path.contains(char::is_whitespace) || path.contains('?') || path.contains('#') {
        return Err("В адресе лишние символы: скопируйте его целиком из «Развертывания»");
    }
    Ok(url.to_owned())
}

/// Reads the script's answer: `{ ok, data | error, code, version }`.
pub fn parse_response(body: &str) -> Result<Value, SyncError> {
    let Ok(Value::Object(answer)) = serde_json::from_str::<Value>(body) else {
        return Err(not_json(body));
    };
    if !answer.contains_key("ok") {
        return Err(SyncError::BadResponse(cut(body)));
    }
    let version = answer
        .get("version")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    if answer.get("ok") == Some(&Value::Bool(true)) {
        if version < SCRIPT_VERSION {
            return Err(SyncError::OldScript { found: version });
        }
        return Ok(answer.get("data").cloned().unwrap_or(Value::Null));
    }
    let message = answer
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("без текста")
        .to_owned();
    let code = answer
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("script")
        .to_owned();
    // An old script fails on actions it does not know; say what to do.
    if version < SCRIPT_VERSION && code != "bad_key" && code != "no_secret" {
        return Err(SyncError::OldScript { found: version });
    }
    Err(SyncError::Script {
        code,
        message: cut(&message),
    })
}

fn not_json(body: &str) -> SyncError {
    let lower = body.to_lowercase();
    if lower.contains("accounts.google.com") || lower.contains("signin") {
        SyncError::Access(
            "Google просит войти в аккаунт: в развертывании выберите «Доступ: все».".to_owned(),
        )
    } else if lower.contains("<html") || lower.contains("<!doctype") {
        SyncError::Access(
            "Вместо ответа скрипта пришла страница. Проверьте адрес /exec и что в развертывании \
             выбрано «Доступ: все»."
                .to_owned(),
        )
    } else {
        SyncError::BadResponse(cut(body))
    }
}

fn cut(text: &str) -> String {
    devnotes_core::limits::clamp_chars(text.trim(), DETAIL_CHARS)
}

/// The HTTP client of one web app.
pub struct Client {
    http: reqwest::Client,
    url: String,
    key: String,
}

/// Picks rustls's crypto provider once per process; every HTTPS client of
/// the program calls it first.
pub fn install_crypto() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // ring is marked deprecated in rustls 0.23.48 only because it has no
        // post-quantum key exchange; it keeps the exe small and needs no
        // C build tools. Fails only when a provider is already installed.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

impl Client {
    pub fn new(url: &str, key: &str) -> Result<Self, SyncError> {
        install_crypto();
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .user_agent(concat!("DevNotes/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|err| SyncError::Network(err.to_string()))?;
        Ok(Self {
            http,
            url: url.to_owned(),
            key: key.to_owned(),
        })
    }

    async fn send(&self, body: String) -> Result<String, SyncError> {
        let response = self
            .http
            .post(&self.url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|err| SyncError::Network(error_chain(&err)))?;
        let status = response.status();
        if status.as_u16() == 429 || status.is_server_error() {
            return Err(SyncError::Unavailable(status.as_u16()));
        }
        let text = response
            .text()
            .await
            .map_err(|err| SyncError::Network(error_chain(&err)))?;
        match status.as_u16() {
            401 | 403 => Err(SyncError::Access(
                "Нет доступа к скрипту: в развертывании выберите «Запуск от имени: от моего имени» и \
                 «Доступ: все»."
                    .to_owned(),
            )),
            404 => Err(SyncError::Access(
                "Скрипт по этому адресу не найден: проверьте адрес /exec.".to_owned(),
            )),
            _ => Ok(text),
        }
    }
}

fn error_chain(err: &dyn std::error::Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(inner) = source {
        text.push_str(": ");
        text.push_str(&inner.to_string());
        source = inner.source();
    }
    text
}

/// The request body: the parameters plus `action` and `key`.
pub fn request_body(action: &str, key: &str, params: Value) -> String {
    let mut body = match params {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    body.insert("action".to_owned(), json!(action));
    body.insert("key".to_owned(), json!(key));
    Value::Object(body).to_string()
}

impl Api for Client {
    async fn call(&self, action: &str, params: Value) -> Result<Value, SyncError> {
        let body = request_body(action, &self.key, params);
        let text = self.send(body).await?;
        parse_response(&text)
    }
}

#[cfg(test)]
mod tests;
