//! Two computers and one spreadsheet: each has its own database, both talk
//! to the same `Code.gs` running over the fake Google services.

mod common;

use common::Google;
use devnotes_core::project::new_local_project;
use devnotes_core::{CustomLabel, LabelColor, Note, Status, Timestamp};
use devnotes_sheets::sync::{self, LocalData};
use devnotes_sheets::{Api, SyncError};
use devnotes_store::{LOCAL_DB_FILE, Store, sheet_db_file};
use serde_json::json;
use tempfile::TempDir;

struct Computer {
    _dir: TempDir,
    store: Store,
}

/// A computer connected to the spreadsheet, as after "Подключить".
async fn connect(google: &Google) -> Computer {
    let info = sync::ping(google).await.expect("ping");
    let dir = TempDir::new().expect("dir");
    let mut store = Store::open(&dir.path().join(sheet_db_file(&info.spreadsheet_id))).expect("db");
    store.track_sheet(&info.spreadsheet_id).expect("track");
    sync::pull(google, &mut store, true)
        .await
        .expect("first pull");
    Computer { _dir: dir, store }
}

fn ts(text: &str) -> Timestamp {
    Timestamp::parse(text).expect("timestamp")
}

fn note(title: &str, at: &str) -> Note {
    Note::new_user(title, None, vec![], ts(at))
}

fn find(store: &Store, id: &str) -> Note {
    store.load_note(id).expect("load").expect("note is there")
}

#[tokio::test]
async fn a_note_reaches_the_sheet_and_the_second_computer() {
    let google = Google::new();
    let mut first = connect(&google).await;
    let mut second = connect(&google).await;

    let mut written = note("Звук пропадает после паузы", "2026-12-03T10:00:00.000Z");
    written.labels = vec!["Баг".into()];
    written.body = "=не формула".into();
    first.store.save_note(&written).expect("save");
    assert_eq!(first.store.outbox_len().unwrap(), 1);

    let report = sync::push(&google, &mut first.store).await.expect("push");
    assert_eq!(report.sent, 1);
    assert_eq!(first.store.outbox_len().unwrap(), 0);
    let rows = google.rows("__active", "notes");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["title"], "Звук пропадает после паузы");
    assert_eq!(rows[0]["labels"], "[\"Баг\"]");

    let report = sync::pull(&google, &mut second.store, false)
        .await
        .expect("pull");
    assert!(report.changed);
    let seen = find(&second.store, &written.id);
    assert_eq!(seen, written);
    // Nothing comes back to the sender as an edit to send again.
    assert_eq!(second.store.outbox_len().unwrap(), 0);
}

#[tokio::test]
async fn an_offline_edit_goes_out_when_the_network_is_back() {
    let google = Google::new();
    let mut first = connect(&google).await;
    let mut second = connect(&google).await;

    let mut edited = note("Черновик", "2026-12-03T10:00:00.000Z");
    first.store.save_note(&edited).unwrap();
    sync::push(&google, &mut first.store).await.unwrap();
    sync::pull(&google, &mut second.store, false).await.unwrap();

    google.offline.set(true);
    edited.title = "Правка без сети".into();
    edited.status = Status::Wip;
    edited.updated_at = ts("2026-12-03T11:00:00.000Z");
    first.store.save_note(&edited).unwrap();
    let err = sync::push(&google, &mut first.store).await.unwrap_err();
    assert!(
        matches!(err, sync::Error::Sync(ref e) if e.is_offline()),
        "{err:?}"
    );
    let queued = first.store.outbox().unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].attempts, 1);
    assert!(first.store.outbox_next_attempt().unwrap().unwrap() > Timestamp::now());

    google.offline.set(false);
    let report = sync::push(&google, &mut first.store).await.unwrap();
    assert_eq!(report.sent, 1);
    assert_eq!(first.store.outbox_len().unwrap(), 0);
    sync::pull(&google, &mut second.store, false).await.unwrap();
    assert_eq!(find(&second.store, &edited.id).title, "Правка без сети");
}

#[tokio::test]
async fn a_web_version_sheet_connects_and_is_read() {
    let google = Google::new();
    // The layout the web version writes: its own column order, booleans as
    // TRUE/FALSE, the old source value `ai`, a label and a project.
    google.js(
        r#"
        var meta = __active.insertSheet('meta');
        meta.getRange(1, 1, 4, 2).setValues([['key', 'value'], ['schema_version', 1], ['kind', 'home'], ['name', 'DevNotes']]);
        var notes = __active.insertSheet('notes');
        notes.getRange(1, 1, 3, 14).setValues([
          ['id', 'title', 'body', 'status', 'labels', 'color', 'pinned', 'archived', 'solution', 'source', 'review', 'created_at', 'updated_at', 'deleted'],
          ['w1', 'С сайта', 'текст', 'done', '["Идея","Сеть"]', 'green', 'TRUE', 'FALSE', '', 'ai', '', '2026-11-01T09:00:00.000Z', '2026-11-02T09:00:00.000Z', 'FALSE'],
          ['w2', 'Удалённая', '', 'new', '[]', 'default', 'FALSE', 'FALSE', '', 'user', '', '2026-11-01T09:00:00.000Z', '2026-11-01T09:00:00.000Z', 'TRUE'],
        ]);
        var labels = __active.insertSheet('labels');
        labels.getRange(1, 1, 2, 3).setValues([['name', 'color', 'created_at'], ['Сеть', 'teal', '2026-11-01T09:00:00.000Z']]);
        var project = __book('DevNotes — Игра', 'game-book');
        var pmeta = project.insertSheet('meta');
        pmeta.getRange(1, 1, 3, 2).setValues([['key', 'value'], ['schema_version', 1], ['kind', 'project']]);
        var pnotes = project.insertSheet('notes');
        pnotes.getRange(1, 1, 2, 4).setValues([['id', 'title', 'status', 'updated_at'], ['g1', 'Уровень 2', 'wip', '2026-11-03T09:00:00.000Z']]);
        var projects = __active.insertSheet('projects');
        projects.getRange(1, 1, 2, 7).setValues([
          ['id', 'name', 'spreadsheet_id', 'role', 'order', 'added_at', 'removed'],
          ['p1', 'Игра', 'game-book', 'owner', 0, '2026-11-01T09:00:00.000Z', 'FALSE'],
        ]);
        'ok'
        "#,
    );
    let computer = connect(&google).await;
    let store = &computer.store;

    let web = find(store, "w1");
    assert_eq!(web.title, "С сайта");
    assert_eq!(web.status, Status::Done);
    assert_eq!(web.labels, vec!["Идея".to_owned(), "Сеть".to_owned()]);
    assert!(web.pinned);
    assert_eq!(web.source, devnotes_core::Source::AiPaste);
    assert_eq!(web.project_id, None);
    // A deleted row this computer never had is not brought in.
    assert_eq!(store.load_note("w2").unwrap(), None);

    let game = find(store, "g1");
    assert_eq!(game.project_id.as_deref(), Some("p1"));
    assert_eq!(game.status, Status::Wip);
    let projects = store.load_projects().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].spreadsheet_id, "game-book");
    let labels = store.load_labels().unwrap();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].color, LabelColor::Teal);
    assert_eq!(store.outbox_len().unwrap(), 0);
}

#[tokio::test]
async fn local_notes_move_into_the_sheet_with_their_projects() {
    let google = Google::new();
    let local_dir = TempDir::new().unwrap();
    let mut local = Store::open(&local_dir.path().join(LOCAL_DB_FILE)).unwrap();
    let now = ts("2026-12-01T10:00:00.000Z");
    let project = new_local_project("Платформер".into(), &[], now);
    local.save_project(&project).unwrap();
    local
        .save_label(&CustomLabel {
            name: "UI".into(),
            color: LabelColor::Pink,
            created_at: now,
        })
        .unwrap();
    let mut in_project = note("Прыжок дважды", "2026-12-01T10:00:00.000Z");
    in_project.project_id = Some(project.id.clone());
    in_project.labels = vec!["UI".into()];
    let loose = note("Без проекта", "2026-12-01T10:00:00.000Z");
    let mut gone = note("Удалённая", "2026-12-01T10:00:00.000Z");
    gone.deleted = true;
    local
        .save_notes(&[in_project.clone(), loose.clone(), gone])
        .unwrap();
    assert_eq!(local.outbox_len().unwrap(), 0, "local.db queues nothing");
    assert_eq!(
        sync::local_data(&local).unwrap(),
        LocalData {
            notes: 2,
            projects: 1
        }
    );

    let mut first = connect(&google).await;
    let moved = sync::migrate(&mut local, &mut first.store).unwrap();
    assert_eq!(
        moved,
        LocalData {
            notes: 2,
            projects: 1
        }
    );
    assert!(sync::local_data(&local).unwrap().is_empty());
    assert!(local.load_labels().unwrap().is_empty());

    let report = sync::push(&google, &mut first.store).await.unwrap();
    assert_eq!(report.sent, 4, "{report:?}");
    assert!(report.failed.is_empty(), "{report:?}");
    assert!(report.changed, "the project got its spreadsheet");
    let sheet_id = first.store.load_projects().unwrap()[0]
        .spreadsheet_id
        .clone();
    assert!(!sheet_id.is_empty());
    let book = format!("__books['{sheet_id}']");
    assert_eq!(
        google.js(&format!("{book}.getName()")),
        "DevNotes — Платформер"
    );
    assert_eq!(google.rows(&book, "notes")[0]["id"], json!(in_project.id));
    assert_eq!(google.rows("__active", "notes")[0]["id"], json!(loose.id));

    let second = connect(&google).await;
    let seen = find(&second.store, &in_project.id);
    assert_eq!(seen.project_id.as_deref(), Some(project.id.as_str()));
    assert_eq!(
        second.store.load_projects().unwrap()[0].spreadsheet_id,
        sheet_id
    );
    assert_eq!(
        second.store.load_labels().unwrap()[0].color,
        LabelColor::Pink
    );
}

#[tokio::test]
async fn the_newer_edit_wins_on_both_computers() {
    let google = Google::new();
    let mut first = connect(&google).await;
    let mut second = connect(&google).await;
    let original = note("Общая", "2026-12-03T10:00:00.000Z");
    first.store.save_note(&original).unwrap();
    sync::push(&google, &mut first.store).await.unwrap();
    sync::pull(&google, &mut second.store, false).await.unwrap();

    // The second computer edits later but sends first; the first computer's
    // older edit then loses and takes the newer one.
    let mut newer = original.clone();
    newer.title = "Правка со второго".into();
    newer.updated_at = ts("2026-12-03T12:00:00.000Z");
    second.store.save_note(&newer).unwrap();
    sync::push(&google, &mut second.store).await.unwrap();

    let mut older = original.clone();
    older.title = "Правка с первого".into();
    older.updated_at = ts("2026-12-03T11:00:00.000Z");
    first.store.save_note(&older).unwrap();
    let report = sync::push(&google, &mut first.store).await.unwrap();
    assert!(report.changed);
    assert_eq!(find(&first.store, &original.id).title, "Правка со второго");
    assert_eq!(
        google.rows("__active", "notes")[0]["title"],
        "Правка со второго"
    );
}

#[tokio::test]
async fn label_renames_reach_notes_on_the_other_computer() {
    let google = Google::new();
    let mut first = connect(&google).await;
    let mut second = connect(&google).await;
    let at = ts("2026-12-03T10:00:00.000Z");
    let label = CustomLabel {
        name: "UI".into(),
        color: LabelColor::Teal,
        created_at: at,
    };
    first.store.save_label(&label).unwrap();
    let mut tagged = note("С меткой", "2026-12-03T10:00:00.000Z");
    tagged.labels = vec!["UI".into()];
    first.store.save_note(&tagged).unwrap();
    sync::push(&google, &mut first.store).await.unwrap();
    sync::pull(&google, &mut second.store, false).await.unwrap();

    let renamed = CustomLabel {
        name: "Интерфейс".into(),
        ..label
    };
    first.store.rename_label("UI", &renamed).unwrap();
    sync::push(&google, &mut first.store).await.unwrap();
    // An incremental pull: the note's updated_at did not change, yet the
    // renamed label arrives because the script answers in full.
    let report = sync::pull(&google, &mut second.store, false).await.unwrap();
    assert!(report.full);
    let seen = find(&second.store, &tagged.id);
    assert_eq!(seen.labels, vec!["Интерфейс".to_owned()]);
    assert_eq!(seen.updated_at, tagged.updated_at);
    let labels = second.store.load_labels().unwrap();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].name, "Интерфейс");
}

#[tokio::test]
async fn moving_between_projects_leaves_one_live_copy() {
    let google = Google::new();
    let mut first = connect(&google).await;
    let mut second = connect(&google).await;
    let project = new_local_project("Сайт".into(), &[], ts("2026-12-03T10:00:00.000Z"));
    first.store.save_project(&project).unwrap();
    let mut moving = note("Переезжает", "2026-12-03T10:00:00.000Z");
    first.store.save_note(&moving).unwrap();
    sync::push(&google, &mut first.store).await.unwrap();

    moving.project_id = Some(project.id.clone());
    moving.updated_at = ts("2026-12-03T11:00:00.000Z");
    first.store.save_note(&moving).unwrap();
    // Moved again before the move was sent: one entry, still from "none".
    sync::push(&google, &mut first.store).await.unwrap();
    assert_eq!(google.rows("__active", "notes")[0]["deleted"], json!(true));

    sync::pull(&google, &mut second.store, true).await.unwrap();
    let seen = find(&second.store, &moving.id);
    assert_eq!(seen.project_id.as_deref(), Some(project.id.as_str()));
    assert!(!seen.deleted);
}

#[tokio::test]
async fn a_change_made_during_a_push_is_sent_next_time() {
    // The queue row is replaced (new id) by an edit made after the push read
    // it, so finishing the push does not drop the newer edit.
    let google = Google::new();
    let mut first = connect(&google).await;
    let mut edited = note("Первая версия", "2026-12-03T10:00:00.000Z");
    first.store.save_note(&edited).unwrap();
    let sent_id = first.store.outbox().unwrap()[0].id;
    edited.title = "Вторая версия".into();
    edited.updated_at = ts("2026-12-03T10:00:01.000Z");
    first.store.save_note(&edited).unwrap();
    first.store.outbox_done(&[sent_id]).unwrap();
    assert_eq!(first.store.outbox_len().unwrap(), 1);
    sync::push(&google, &mut first.store).await.unwrap();
    assert_eq!(
        google.rows("__active", "notes")[0]["title"],
        "Вторая версия"
    );
}

#[tokio::test]
async fn deleted_rows_and_removed_notes_are_handled_by_a_full_pull() {
    let google = Google::new();
    let mut first = connect(&google).await;
    let mut second = connect(&google).await;
    let kept = note("Остаётся", "2026-12-03T10:00:00.000Z");
    let erased = note("Стёрта руками", "2026-12-03T10:00:00.000Z");
    first
        .store
        .save_notes(&[kept.clone(), erased.clone()])
        .unwrap();
    sync::push(&google, &mut first.store).await.unwrap();
    sync::pull(&google, &mut second.store, false).await.unwrap();
    assert!(second.store.load_note(&erased.id).unwrap().is_some());

    // Someone deletes the row in the sheet by hand.
    google.js("__active.getSheetByName('notes').deleteRow(3); 'ok'");
    sync::pull(&google, &mut second.store, true).await.unwrap();
    assert!(second.store.load_note(&erased.id).unwrap().is_none());
    assert!(second.store.load_note(&kept.id).unwrap().is_some());
}

#[tokio::test]
async fn ping_reports_the_spreadsheet() {
    let google = Google::new();
    let info = sync::ping(&google).await.unwrap();
    assert_eq!(info.name, "DevNotes");
    assert!(info.spreadsheet_id.starts_with("fake-spreadsheet-id-"));
    let err = google.call("nope", json!({})).await.unwrap_err();
    assert!(matches!(err, SyncError::Script { ref code, .. } if code == "bad_request"));
}
