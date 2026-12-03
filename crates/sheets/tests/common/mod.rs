//! `apps-script/Code.gs` running in a JavaScript engine over a fake of the
//! Google services, shared by the integration tests.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};

use boa_engine::{Context, Source};
use devnotes_sheets::client::parse_response;
use devnotes_sheets::{Api, SyncError};
use serde_json::Value;

pub const FAKE: &str = include_str!("../gs/fake_google.js");
pub const KEY: &str = "test-key";

pub fn script_with_key() -> String {
    let placeholder = "const SECRET = 'ЗАМЕНИТЕ_НА_СВОЙ_КЛЮЧ';";
    assert!(devnotes_sheets::SCRIPT.contains(placeholder));
    devnotes_sheets::SCRIPT.replacen(placeholder, &format!("const SECRET = '{KEY}';"), 1)
}

/// Loads the fake, the script and any extra code into a fresh engine.
pub fn engine(script: &str, extra: &[&str]) -> Context {
    let mut context = Context::default();
    let mut parts = vec![FAKE.to_owned(), script.to_owned()];
    parts.extend(extra.iter().map(|code| (*code).to_owned()));
    for code in parts {
        if let Err(err) = context.eval(Source::from_bytes(code.as_bytes())) {
            panic!("script does not load: {err}");
        }
    }
    context
}

pub fn eval_text(context: &mut Context, code: &str) -> String {
    let value = context
        .eval(Source::from_bytes(code.as_bytes()))
        .unwrap_or_else(|err| panic!("{code}: {err}"));
    value
        .to_string(context)
        .expect("a string")
        .to_std_string_escaped()
}

/// One personal spreadsheet with its script, reachable like the web app.
pub struct Google {
    context: RefCell<Context>,
    /// While set, calls fail as if there were no network.
    pub offline: Cell<bool>,
    pub calls: Cell<usize>,
}

impl Google {
    pub fn new() -> Self {
        let mut context = engine(&script_with_key(), &[]);
        eval_text(&mut context, "__active = __book('DevNotes'); 'ok'");
        Self {
            context: RefCell::new(context),
            offline: Cell::new(false),
            calls: Cell::new(0),
        }
    }

    /// Runs JavaScript against the fake (to look into sheets or prepare them).
    pub fn js(&self, code: &str) -> String {
        eval_text(&mut self.context.borrow_mut(), code)
    }

    /// A sheet's rows as JSON objects.
    pub fn rows(&self, book: &str, sheet: &str) -> Vec<Value> {
        let json = self.js(&format!(
            "JSON.stringify(({book}).getSheetByName('{sheet}').table())"
        ));
        serde_json::from_str(&json).expect("rows")
    }
}

impl Api for Google {
    async fn call(&self, action: &str, params: Value) -> Result<Value, SyncError> {
        if self.offline.get() {
            return Err(SyncError::Network("offline".to_owned()));
        }
        self.calls.set(self.calls.get() + 1);
        let body = devnotes_sheets::client::request_body(action, KEY, params);
        let literal = serde_json::to_string(&body).expect("string literal");
        let answer = self.js(&format!(
            "doPost({{ postData: {{ contents: {literal} }} }}).getContent()"
        ));
        parse_response(&answer)
    }
}
