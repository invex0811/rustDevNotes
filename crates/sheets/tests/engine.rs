//! The background engine over the fake Google services.

mod common;

use std::sync::mpsc;
use std::time::Duration;

use common::Google;
use devnotes_core::{Note, Timestamp};
use devnotes_sheets::{Api, Engine, Event, SyncError, SyncState};
use devnotes_store::Store;
use serde_json::Value;
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(20);

fn tracked_store(dir: &TempDir) -> Store {
    let mut store = Store::open(&dir.path().join("sheet-test.db")).expect("db");
    store.track_sheet("test").expect("track");
    store
}

fn wait_for(events: &mpsc::Receiver<Event>, wanted: &Event) -> Vec<Event> {
    let mut seen = Vec::new();
    loop {
        match events.recv_timeout(WAIT) {
            Ok(event) => {
                let done = &event == wanted;
                seen.push(event);
                if done {
                    return seen;
                }
            }
            Err(_) => panic!("no {wanted:?}; saw {seen:?}"),
        }
    }
}

#[test]
fn changes_are_sent_and_the_state_reported() {
    let dir = TempDir::new().unwrap();
    let store = tracked_store(&dir);
    let (sender, events) = mpsc::channel();
    let engine = Engine::start_with(
        store.path().to_owned(),
        || Ok(Google::new()),
        move |event| {
            let _ = sender.send(event);
        },
    );
    // The first pull of an empty sheet.
    wait_for(&events, &Event::State(SyncState::Synced));

    let note = Note::new_user("Из окна", None, vec![], Timestamp::now());
    store.save_note(&note).unwrap();
    engine.changed();
    let seen = wait_for(&events, &Event::State(SyncState::Synced));
    assert!(seen.contains(&Event::State(SyncState::Saving)), "{seen:?}");
    assert_eq!(store.outbox_len().unwrap(), 0);

    // flush answers once the queue is empty.
    let mut again = note.clone();
    again.title = "Ещё раз".into();
    again.updated_at = Timestamp::now();
    store.save_note(&again).unwrap();
    assert_eq!(engine.flush(WAIT), Ok(()));
    assert_eq!(store.outbox_len().unwrap(), 0);
}

struct NoNetwork;

impl Api for NoNetwork {
    async fn call(&self, _action: &str, _params: Value) -> Result<Value, SyncError> {
        Err(SyncError::Network("offline".to_owned()))
    }
}

#[test]
fn without_network_changes_wait_in_the_database() {
    let dir = TempDir::new().unwrap();
    let store = tracked_store(&dir);
    let note = Note::new_user("Без сети", None, vec![], Timestamp::now());
    store.save_note(&note).unwrap();
    let (sender, events) = mpsc::channel();
    let engine = Engine::start_with(
        store.path().to_owned(),
        || Ok(NoNetwork),
        move |event| {
            let _ = sender.send(event);
        },
    );
    wait_for(&events, &Event::State(SyncState::Offline));
    let err = engine.flush(WAIT).unwrap_err();
    assert!(err.contains("Нет связи"), "{err}");
    let queued = store.outbox().unwrap();
    assert_eq!(queued.len(), 1);
    assert!(queued[0].attempts >= 1);
    drop(engine);
}
