//! Shared projects: two Google accounts, each with its own personal
//! spreadsheet, script and computer, working on one project spreadsheet.

mod common;

use common::Google;
use devnotes_core::project::{is_shared, new_local_project};
use devnotes_core::{CustomLabel, LabelColor, Note, Project, Role, Timestamp};
use devnotes_sheets::shared::{connect_project, share_project};
use devnotes_sheets::sync::{self, unavailable_projects};
use devnotes_store::{Store, sheet_db_file};
use tempfile::TempDir;

const FRIEND: &str = "friend@example.com";

struct Computer {
    _dir: TempDir,
    store: Store,
}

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

/// The owner's project with one note labelled "Звук", sent to the sheet.
async fn owners_project(owner: &Google, computer: &mut Computer) -> (Project, Note) {
    let project = new_local_project("Игра".into(), &[], ts("2026-12-03T09:00:00.000Z"));
    computer.store.save_project(&project).expect("project");
    computer
        .store
        .save_label(&CustomLabel {
            name: "Звук".into(),
            color: LabelColor::Teal,
            created_at: ts("2026-12-03T09:00:00.000Z"),
        })
        .expect("label");
    let mut note = Note::new_user(
        "Звук пропадает",
        Some(project.id.clone()),
        vec!["Звук".into()],
        ts("2026-12-03T10:00:00.000Z"),
    );
    note.body = "После паузы".into();
    computer.store.save_note(&note).expect("note");
    sync::push(owner, &mut computer.store).await.expect("push");
    let project = computer
        .store
        .load_projects()
        .expect("projects")
        .into_iter()
        .find(|p| p.id == project.id)
        .expect("project");
    assert!(
        !project.spreadsheet_id.is_empty(),
        "the project got its spreadsheet"
    );
    (project, note)
}

#[tokio::test]
async fn a_second_account_joins_a_project_and_sees_the_owners_edits() {
    let owner = Google::new();
    let friend = owner.other_account(FRIEND);
    let mut mine = connect(&owner).await;
    let mut theirs = connect(&friend).await;
    let (project, mut note) = owners_project(&owner, &mut mine).await;

    // Before sharing, the friend's script cannot open the spreadsheet.
    let link = devnotes_core::share::spreadsheet_link(&project.spreadsheet_id);
    let refused = connect_project(&friend, &theirs.store, &link)
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("Нет доступа"), "{refused}");

    let sent = share_project(&owner, &mine.store, &project.id, FRIEND)
        .await
        .expect("share");
    assert_eq!(sent, link);
    let marked = mine.store.load_projects().unwrap();
    assert!(
        marked.iter().all(|p| p.shared),
        "the owner sees it as shared"
    );

    let joined = connect_project(&friend, &theirs.store, &sent)
        .await
        .expect("join");
    assert_eq!(joined.role, Role::Member);
    assert_eq!(joined.name, "Игра");
    assert!(is_shared(&joined));
    sync::pull(&friend, &mut theirs.store, true).await.unwrap();
    let seen = theirs.store.load_note(&note.id).unwrap().expect("the note");
    assert_eq!(seen.title, "Звук пропадает");
    assert_eq!(seen.project_id.as_deref(), Some(joined.id.as_str()));
    let labels = theirs.store.load_labels().unwrap();
    assert_eq!(labels.len(), 1);
    assert_eq!(
        (labels[0].name.as_str(), labels[0].color),
        ("Звук", LabelColor::Teal)
    );

    // The friend edits; the owner sees it on the next ordinary pull.
    let mut edited = seen.clone();
    edited.title = "Звук пропадает после паузы".into();
    edited.updated_at = ts("2026-12-03T11:00:00.000Z");
    theirs.store.save_note(&edited).unwrap();
    sync::push(&friend, &mut theirs.store).await.unwrap();
    sync::pull(&owner, &mut mine.store, false).await.unwrap();
    let back = mine.store.load_note(&note.id).unwrap().unwrap();
    assert_eq!(back.title, "Звук пропадает после паузы");
    assert_eq!(back.project_id.as_deref(), Some(project.id.as_str()));

    // And the other way round.
    note = back;
    note.status = devnotes_core::Status::Done;
    note.updated_at = ts("2026-12-03T12:00:00.000Z");
    mine.store.save_note(&note).unwrap();
    sync::push(&owner, &mut mine.store).await.unwrap();
    sync::pull(&friend, &mut theirs.store, false).await.unwrap();
    let theirs_now = theirs.store.load_note(&note.id).unwrap().unwrap();
    assert_eq!(theirs_now.status, devnotes_core::Status::Done);
    assert_eq!(theirs.store.outbox_len().unwrap(), 0);
}

#[tokio::test]
async fn a_note_the_shared_sheet_lost_is_sent_again() {
    let owner = Google::new();
    let friend = owner.other_account(FRIEND);
    let mut mine = connect(&owner).await;
    let mut theirs = connect(&friend).await;
    let (project, note) = owners_project(&owner, &mut mine).await;
    let link = share_project(&owner, &mine.store, &project.id, FRIEND)
        .await
        .unwrap();
    connect_project(&friend, &theirs.store, &link)
        .await
        .unwrap();
    sync::pull(&friend, &mut theirs.store, true).await.unwrap();

    // Two scripts wrote the same line at the same moment: the row is gone.
    owner.js(&format!(
        "__books['{}'].getSheetByName('notes').deleteRow(2); 'ok'",
        project.spreadsheet_id
    ));
    sync::pull(&friend, &mut theirs.store, true).await.unwrap();
    assert!(theirs.store.load_note(&note.id).unwrap().is_some(), "kept");
    assert_eq!(theirs.store.outbox_len().unwrap(), 1, "sent again");
    sync::push(&friend, &mut theirs.store).await.unwrap();
    sync::pull(&owner, &mut mine.store, true).await.unwrap();
    assert!(mine.store.load_note(&note.id).unwrap().is_some());
}

#[tokio::test]
async fn a_project_whose_access_was_taken_away_keeps_its_notes() {
    let owner = Google::new();
    let friend = owner.other_account(FRIEND);
    let mut mine = connect(&owner).await;
    let mut theirs = connect(&friend).await;
    let (project, note) = owners_project(&owner, &mut mine).await;
    let link = share_project(&owner, &mine.store, &project.id, FRIEND)
        .await
        .unwrap();
    let joined = connect_project(&friend, &theirs.store, &link)
        .await
        .unwrap();
    sync::pull(&friend, &mut theirs.store, true).await.unwrap();
    assert!(unavailable_projects(&theirs.store).is_empty());

    owner.js(&format!(
        "__books['{}'].editors = []; 'ok'",
        project.spreadsheet_id
    ));
    let report = sync::pull(&friend, &mut theirs.store, true).await.unwrap();
    assert_eq!(report.unavailable, vec![joined.id.clone()]);
    assert_eq!(unavailable_projects(&theirs.store), vec![joined.id]);
    assert!(theirs.store.load_note(&note.id).unwrap().is_some());
}

#[tokio::test]
async fn only_the_owner_shares_and_a_bad_address_is_refused() {
    let owner = Google::new();
    let friend = owner.other_account(FRIEND);
    let mut mine = connect(&owner).await;
    let theirs = connect(&friend).await;
    let (project, _) = owners_project(&owner, &mut mine).await;

    let bad = share_project(&owner, &mine.store, &project.id, "не почта")
        .await
        .unwrap_err();
    assert!(bad.to_string().contains("почты"), "{bad}");

    let link = share_project(&owner, &mine.store, &project.id, FRIEND)
        .await
        .unwrap();
    let joined = connect_project(&friend, &theirs.store, &link)
        .await
        .unwrap();
    let refused = share_project(&friend, &theirs.store, &joined.id, "x@example.com")
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("владелец"), "{refused}");
}
