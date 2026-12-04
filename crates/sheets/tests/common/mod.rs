//! `apps-script/Code.gs` running in a JavaScript engine over a fake of the
//! Google services, shared by the integration tests.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use boa_engine::{Context, Source};
use devnotes_sheets::client::parse_response;
use devnotes_sheets::{Api, SyncError};
use serde_json::Value;

pub const FAKE: &str = include_str!("../gs/fake_google.js");
pub const KEY: &str = "test-key";

pub fn script_with_key() -> String {
    devnotes_sheets::script_with_key(KEY)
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
/// Several accounts can share one fake Google: each has its own personal
/// spreadsheet and script, and they see each other's spreadsheets once
/// shared.
pub struct Google {
    context: Rc<RefCell<Context>>,
    account: String,
    /// While set, calls fail as if there were no network.
    pub offline: Cell<bool>,
    pub calls: Cell<usize>,
}

pub const OWNER: &str = "owner@example.com";

impl Google {
    pub fn new() -> Self {
        let context = Rc::new(RefCell::new(engine(&script_with_key(), &[])));
        let google = Self {
            context,
            account: OWNER.to_owned(),
            offline: Cell::new(false),
            calls: Cell::new(0),
        };
        google.js("__active = __book('DevNotes'); 'ok'");
        google
    }

    /// Another Google account in the same fake, with its own personal
    /// spreadsheet and its own copy of the script.
    pub fn other_account(&self, email: &str) -> Self {
        let google = Self {
            context: Rc::clone(&self.context),
            account: email.to_owned(),
            offline: Cell::new(false),
            calls: Cell::new(0),
        };
        google.js("__active = __book('DevNotes'); 'ok'");
        google
    }

    /// Runs JavaScript against the fake as this account (to look into sheets
    /// or prepare them).
    pub fn js(&self, code: &str) -> String {
        let mut context = self.context.borrow_mut();
        eval_text(&mut context, &format!("__as('{}')", self.account));
        eval_text(&mut context, code)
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
