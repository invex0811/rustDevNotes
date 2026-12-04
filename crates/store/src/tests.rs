use super::*;
use devnotes_core::NoteEdit;
use time::macros::date;

fn ts(iso: &str) -> Timestamp {
    Timestamp::parse(iso).expect("valid")
}

fn open(dir: &tempfile::TempDir) -> Store {
    Store::open(&dir.path().join(LOCAL_DB_FILE)).expect("open")
}

fn sample_note(title: &str) -> Note {
    let mut note = Note::new_user(
        title,
        None,
        vec!["Баг".into()],
        ts("2026-12-01T10:00:00.000Z"),
    );
    note.body = "Что случилось: \"кавычки\" и =формула".into();
    note
}

#[test]
fn creates_schema_and_reports_version() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open(&dir);
    assert_eq!(
        store.schema_version().expect("version") as usize,
        MIGRATIONS.len()
    );
    assert_eq!(
        store.meta("schema_version").expect("meta").as_deref(),
        Some("1")
    );
    let mode: String = store
        .conn
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .expect("pragma");
    assert_eq!(mode, "wal");
}

#[test]
fn reopening_keeps_data_and_does_not_rerun_migrations() {
    let dir = tempfile::tempdir().expect("tempdir");
    let note = sample_note("Персонаж проваливается под пол");
    {
        let store = open(&dir);
        store.save_note(&note).expect("save");
    }
    let store = open(&dir);
    assert_eq!(store.load_notes().expect("load"), vec![note]);
}

#[test]
fn refuses_a_newer_schema() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(LOCAL_DB_FILE);
    {
        let conn = Connection::open(&path).expect("open");
        conn.pragma_update(None, "user_version", 99)
            .expect("pragma");
    }
    match Store::open(&path) {
        Err(StoreError::TooNew { found: 99, .. }) => {}
        other => panic!("expected TooNew, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn note_round_trip_with_every_field() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open(&dir);
    let mut note = sample_note("Утечка памяти");
    note.project_id = Some("p1".into());
    note.labels = vec!["Баг".into(), "Фикс".into()];
    note.status = Status::Done;
    note.color = NoteColor::Violet;
    note.pinned = true;
    note.archived = true;
    note.solution = "Отписка при уничтожении".into();
    note.source = Source::AiMcp;
    note.review_pending = true;
    note.updated_at = ts("2026-12-02T08:30:00.123Z");
    store.save_note(&note).expect("save");
    assert_eq!(store.load_note(&note.id).expect("load"), Some(note));
}

#[test]
fn saving_again_updates_in_place() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut store = open(&dir);
    let mut note = sample_note("A");
    store.save_note(&note).expect("save");
    note.apply(NoteEdit::CycleStatus, ts("2026-12-02T00:00:00Z"));
    store.save_notes(std::slice::from_ref(&note)).expect("save");
    let all = store.load_notes().expect("load");
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].status, Status::Wip);
}

#[test]
fn tolerates_unknown_values() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open(&dir);
    store
        .conn
        .execute(
            "INSERT INTO notes(id, project_id, status, labels, color, source, created_at, updated_at) \
             VALUES ('x', '', 'closed', 'not json', 'blue', 'robot', 'garbage', '2026-12-01T00:00:00Z')",
            [],
        )
        .expect("insert");
    let note = store.load_note("x").expect("load").expect("exists");
    assert_eq!(note.status, Status::New);
    assert!(note.labels.is_empty());
    assert_eq!(note.color, NoteColor::Default);
    assert_eq!(note.source, Source::User);
    assert_eq!(note.project_id, None);
    assert_eq!(note.created_at.unix_millis(), 0);
}

#[test]
fn labels_save_rename_delete_keep_note_dates() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut store = open(&dir);
    let sound = CustomLabel {
        name: "Звук".into(),
        color: LabelColor::Teal,
        created_at: ts("2026-12-01T00:00:00Z"),
    };
    store.save_label(&sound).expect("label");
    let mut note = sample_note("Шаги");
    note.labels = vec!["звук".into(), "Баг".into()];
    store.save_note(&note).expect("note");
    let untouched = sample_note("Без звука");
    store.save_note(&untouched).expect("note");

    // Recolor through save_label: same key, one row.
    store
        .save_label(&CustomLabel {
            color: LabelColor::Pink,
            ..sound.clone()
        })
        .expect("recolor");
    assert_eq!(store.load_labels().expect("labels").len(), 1);

    let renamed = CustomLabel {
        name: "Аудио".into(),
        ..sound.clone()
    };
    store.rename_label("ЗВУК", &renamed).expect("rename");
    let labels = store.load_labels().expect("labels");
    assert_eq!(labels, vec![renamed]);
    let loaded = store.load_note(&note.id).expect("load").expect("exists");
    assert_eq!(loaded.labels, ["Аудио", "Баг"]);
    assert_eq!(loaded.updated_at, note.updated_at);
    assert_eq!(
        store.load_note(&untouched.id).expect("load"),
        Some(untouched)
    );

    store.delete_label("аудио").expect("delete");
    assert!(store.load_labels().expect("labels").is_empty());
    let loaded = store.load_note(&note.id).expect("load").expect("exists");
    assert_eq!(loaded.labels, ["Баг"]);
    assert_eq!(loaded.updated_at, note.updated_at);
}

#[test]
fn projects_round_trip() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open(&dir);
    let mut project = devnotes_core::project::new_local_project(
        "Платформер".into(),
        &[],
        ts("2026-12-01T00:00:00Z"),
    );
    store.save_project(&project).expect("save");
    project.name = "Платформер 2".into();
    project.removed = true;
    store.save_project(&project).expect("save");
    assert_eq!(store.load_projects().expect("load"), vec![project]);
}

#[test]
fn purges_only_old_deleted_notes_without_pending_sync() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open(&dir);
    let mut old = sample_note("old");
    old.deleted = true;
    old.updated_at = ts("2026-10-01T00:00:00Z");
    let mut queued = sample_note("queued");
    queued.deleted = true;
    queued.updated_at = ts("2026-10-01T00:00:00Z");
    let mut recent = sample_note("recent");
    recent.deleted = true;
    recent.updated_at = ts("2026-11-30T00:00:00Z");
    let alive = sample_note("alive");
    for note in [&old, &queued, &recent, &alive] {
        store.save_note(note).expect("save");
    }
    store
        .conn
        .execute(
            "INSERT INTO outbox(entity, entity_id, payload, next_attempt_at, created_at) \
             VALUES ('note', ?1, '{}', '', '')",
            [&queued.id],
        )
        .expect("outbox");

    let cutoff = ts("2026-12-03T00:00:00Z").days_before(30);
    assert_eq!(store.purge_deleted(cutoff).expect("purge"), 1);
    let mut left: Vec<String> = store
        .load_notes()
        .expect("load")
        .into_iter()
        .map(|n| n.title)
        .collect();
    left.sort();
    assert_eq!(left, ["alive", "queued", "recent"]);
}

#[test]
fn meta_values() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open(&dir);
    assert_eq!(store.meta("last_sync").expect("meta"), None);
    store.set_meta("last_sync", "a").expect("set");
    store.set_meta("last_sync", "b").expect("set");
    assert_eq!(store.meta("last_sync").expect("meta").as_deref(), Some("b"));
}

#[test]
fn daily_backup_once_a_day_and_keeps_seven() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open(&dir);
    store.save_note(&sample_note("backup me")).expect("save");
    let backups = dir.path().join("backups");

    let first = daily_backup(&store, &backups, date!(2026 - 12 - 01)).expect("backup");
    assert!(first.is_some());
    assert!(
        daily_backup(&store, &backups, date!(2026 - 12 - 01))
            .expect("backup")
            .is_none(),
        "second run on the same day makes no copy"
    );

    let copy = Store::open(&first.expect("path")).expect("open backup");
    assert_eq!(copy.load_notes().expect("load").len(), 1);
    drop(copy);

    for day in 2..=10u8 {
        let today = time::Date::from_calendar_date(2026, time::Month::December, day).expect("date");
        daily_backup(&store, &backups, today).expect("backup");
    }
    let mut names: Vec<String> = std::fs::read_dir(&backups)
        .expect("dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".db"))
        .collect();
    names.sort();
    assert_eq!(names.len(), BACKUPS_KEPT);
    assert_eq!(
        names.first().map(String::as_str),
        Some("local-2026-12-04.db")
    );
    assert_eq!(
        names.last().map(String::as_str),
        Some("local-2026-12-10.db")
    );
}

#[test]
fn two_connections_write_the_same_database() {
    let dir = tempfile::tempdir().expect("tempdir");
    let window = open(&dir);
    let other = open(&dir);
    let before = window.data_version().expect("version");

    let threads: Vec<_> = (0..2)
        .map(|t| {
            let path = dir.path().join(LOCAL_DB_FILE);
            std::thread::spawn(move || {
                let store = Store::open(&path).expect("open");
                for i in 0..50 {
                    store
                        .save_note(&sample_note(&format!("{t}-{i}")))
                        .expect("save");
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("thread");
    }
    other.save_note(&sample_note("other")).expect("save");

    assert_eq!(window.load_notes().expect("load").len(), 101);
    assert_ne!(window.data_version().expect("version"), before);
}

#[test]
fn immediate_rolls_back_on_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut store = open(&dir);
    let result: std::result::Result<(), StoreError> = store.immediate(|s| {
        s.save_note(&sample_note("kept?"))?;
        Err(StoreError::Io(std::io::Error::other("stop")))
    });
    assert!(result.is_err());
    assert!(store.load_notes().expect("load").is_empty());
    store
        .immediate(|s| s.save_note(&sample_note("kept")))
        .expect("commit");
    assert_eq!(store.load_notes().expect("load").len(), 1);
}

#[test]
fn immediate_read_modify_write_does_not_lose_updates() {
    let dir = tempfile::tempdir().expect("tempdir");
    let note = sample_note("counter");
    let id = note.id.clone();
    open(&dir).save_note(&note).expect("save");

    // Two connections append to the same note's labels at once; every
    // read-then-write must see the other's committed change.
    let threads: Vec<_> = (0..2)
        .map(|t| {
            let path = dir.path().join(LOCAL_DB_FILE);
            let id = id.clone();
            std::thread::spawn(move || {
                let mut store = Store::open(&path).expect("open");
                for i in 0..25 {
                    store
                        .immediate(|s| {
                            let mut note = s.load_note(&id)?.expect("note");
                            note.labels.push(format!("{t}-{i}"));
                            s.save_note(&note)
                        })
                        .expect("write");
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("thread");
    }
    let note = open(&dir).load_note(&id).expect("load").expect("note");
    assert_eq!(note.labels.len(), 1 + 50);
}

fn tracked(dir: &tempfile::TempDir) -> Store {
    let mut store = Store::open(&dir.path().join(sheet_db_file("abc"))).expect("open");
    store.track_sheet("abc").expect("track");
    store
}

fn label(name: &str) -> CustomLabel {
    CustomLabel {
        name: name.into(),
        color: LabelColor::Blue,
        created_at: ts("2026-12-01T10:00:00.000Z"),
    }
}

#[test]
fn local_database_queues_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = open(&dir);
    store.save_note(&sample_note("a")).expect("save");
    store.save_label(&label("Звук")).expect("label");
    assert!(!store.is_tracked());
    assert_eq!(store.outbox_len().expect("len"), 0);
}

#[test]
fn tracking_survives_reopening_and_sheet_writes_are_not_queued() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = tracked(&dir);
    store
        .apply_note(&sample_note("from the sheet"))
        .expect("apply");
    store.apply_label(&label("Звук")).expect("apply");
    assert_eq!(store.outbox_len().expect("len"), 0);
    drop(store);
    let store = Store::open(&dir.path().join(sheet_db_file("abc"))).expect("reopen");
    assert!(store.is_tracked());
    assert_eq!(
        store.meta(META_SHEET_ID).expect("meta").as_deref(),
        Some("abc")
    );
}

#[test]
fn repeated_edits_make_one_entry_with_a_new_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = tracked(&dir);
    let mut note = sample_note("a");
    store.save_note(&note).expect("save");
    let first = store.outbox().expect("outbox");
    note.title = "b".into();
    store.save_note(&note).expect("save");
    let second = store.outbox().expect("outbox");
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].kind, OutboxKind::Note);
    assert_eq!(second[0].entity_id, note.id);
    assert_eq!(second[0].change, Change::Note { moved_from: None });
    assert_ne!(first[0].id, second[0].id);

    // A send that read the first version must not remove the second.
    store.outbox_done(&[first[0].id]).expect("done");
    assert_eq!(store.outbox_len().expect("len"), 1);
    store.outbox_done(&[second[0].id]).expect("done");
    assert_eq!(store.outbox_len().expect("len"), 0);
}

#[test]
fn moves_remember_where_the_sheet_has_the_note() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = tracked(&dir);
    let mut note = sample_note("a");
    store
        .apply_note(&note)
        .expect("in the sheet without a project");

    note.project_id = Some("p1".into());
    store.save_note(&note).expect("move");
    let moved = |store: &Store| match &store.outbox().expect("outbox")[0].change {
        Change::Note { moved_from } => moved_from.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(moved(&store).as_deref(), Some(NO_PROJECT));

    note.project_id = Some("p2".into());
    store.save_note(&note).expect("move again");
    assert_eq!(moved(&store).as_deref(), Some(NO_PROJECT));

    note.project_id = None;
    store.save_note(&note).expect("back home");
    assert_eq!(moved(&store), None);
}

#[test]
fn label_changes_follow_renames_and_rewritten_notes_are_queued() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut store = tracked(&dir);
    store.apply_label(&label("Звук")).expect("in the sheet");
    let mut note = sample_note("a");
    note.labels = vec!["Звук".into()];
    store.apply_note(&note).expect("in the sheet");

    store.rename_label("Звук", &label("Аудио")).expect("rename");
    store
        .rename_label("аудио", &label("Музыка"))
        .expect("rename again");
    let outbox = store.outbox().expect("outbox");
    let labels: Vec<_> = outbox
        .iter()
        .filter(|e| e.kind == OutboxKind::Label)
        .collect();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].entity_id, "звук");
    assert_eq!(
        labels[0].change,
        Change::Label {
            name: Some("Музыка".into())
        }
    );
    assert!(
        outbox
            .iter()
            .any(|e| e.kind == OutboxKind::Note && e.entity_id == note.id)
    );
    let saved = store.load_note(&note.id).expect("load").expect("note");
    assert_eq!(saved.labels, ["Музыка"]);
    assert_eq!(saved.updated_at, note.updated_at);

    store.delete_label("Музыка").expect("delete");
    let labels: Vec<_> = store
        .outbox()
        .expect("outbox")
        .into_iter()
        .filter(|e| e.kind == OutboxKind::Label)
        .collect();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].entity_id, "звук");
    assert_eq!(labels[0].change, Change::Label { name: None });

    // Creating it again undoes the queued deletion of that row.
    store.save_label(&label("ЗВУК")).expect("again");
    let labels: Vec<_> = store
        .outbox()
        .expect("outbox")
        .into_iter()
        .filter(|e| e.kind == OutboxKind::Label)
        .collect();
    assert_eq!(labels.len(), 1);
    assert_eq!(
        labels[0].change,
        Change::Label {
            name: Some("ЗВУК".into())
        }
    );
}

#[test]
fn retries_wait_and_count() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = tracked(&dir);
    let project = Project {
        id: "p1".into(),
        name: "Игра".into(),
        spreadsheet_id: String::new(),
        role: Role::Owner,
        order: 0,
        added_at: ts("2026-12-01T10:00:00.000Z"),
        removed: false,
        shared: false,
    };
    store.save_project(&project).expect("project");
    let entry = store.outbox().expect("outbox").remove(0);
    assert_eq!(entry.change, Change::Project);
    let later = ts("2030-01-01T00:00:00.000Z");
    store.outbox_retry(&[entry.id], later).expect("retry");
    assert_eq!(store.outbox().expect("outbox")[0].attempts, 1);
    assert_eq!(store.outbox_next_attempt().expect("next"), Some(later));
}

#[test]
fn a_shared_project_stays_shared_and_is_not_queued_when_applied() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = tracked(&dir);
    let project = Project {
        id: "p1".into(),
        name: "Игра".into(),
        spreadsheet_id: "s1".into(),
        role: Role::Member,
        order: 3,
        added_at: ts("2026-12-01T10:00:00.000Z"),
        removed: false,
        shared: true,
    };
    store.apply_project(&project).expect("apply");
    assert_eq!(store.load_projects().expect("projects"), vec![project]);
    assert_eq!(store.outbox_len().expect("outbox"), 0);
}

#[test]
fn clearing_removes_all_data() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut store = open(&dir);
    store.save_note(&sample_note("a")).expect("save");
    store.save_label(&label("Звук")).expect("label");
    store.clear_data().expect("clear");
    assert!(store.load_notes().expect("notes").is_empty());
    assert!(store.load_labels().expect("labels").is_empty());
}

#[test]
fn changes_queued_during_a_send_start_from_what_was_sent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = tracked(&dir);
    let mut note = sample_note("a");
    store
        .apply_note(&note)
        .expect("in the sheet without a project");
    note.project_id = Some("p1".into());
    store.save_note(&note).expect("move to p1");
    let sent = store.outbox().expect("outbox")[0].id;

    // While p1 is being sent, the note moves on to p2.
    note.project_id = Some("p2".into());
    store.save_note(&note).expect("move to p2");
    store.outbox_done(&[sent]).expect("done");
    store.outbox_rebase_note(&note.id, "p1").expect("rebase");
    match &store.outbox().expect("outbox")[0].change {
        Change::Note { moved_from } => assert_eq!(moved_from.as_deref(), Some("p1")),
        other => panic!("{other:?}"),
    }
    // Sent where it is now: nothing to move.
    store.outbox_rebase_note(&note.id, "p2").expect("rebase");
    match &store.outbox().expect("outbox")[0].change {
        Change::Note { moved_from } => assert_eq!(moved_from, &None),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_label_renamed_during_a_send_is_found_under_its_new_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut store = tracked(&dir);
    store.apply_label(&label("Звук")).expect("in the sheet");
    store.rename_label("Звук", &label("Аудио")).expect("rename");
    let sent = store.outbox().expect("outbox")[0].id;
    store
        .rename_label("Аудио", &label("Музыка"))
        .expect("rename again");
    store.outbox_done(&[sent]).expect("done");
    store.outbox_rebase_label("Звук", "Аудио").expect("rebase");
    let outbox = store.outbox().expect("outbox");
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].entity_id, "аудио");
    assert_eq!(
        outbox[0].change,
        Change::Label {
            name: Some("Музыка".into())
        }
    );
}
