use super::*;
use devnotes_core::bugs::BUG_TEMPLATE;
use devnotes_core::project::new_local_project;
use devnotes_store::LOCAL_DB_FILE;

/// The MCP side and a second connection playing the window.
fn setup() -> (tempfile::TempDir, Tools, Store) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(LOCAL_DB_FILE);
    let window = Store::open(&path).expect("open window");
    let tools = Tools::new(Store::open(&path).expect("open mcp"));
    (dir, tools, window)
}

fn add_project(window: &Store, name: &str) -> Project {
    let existing = window.load_projects().expect("projects");
    let project = new_local_project(name.to_owned(), &existing, Timestamp::now());
    window.save_project(&project).expect("save project");
    project
}

fn add_note(window: &Store, title: &str, project: Option<&Project>) -> Note {
    let note = Note::new_user(
        title,
        project.map(|p| p.id.clone()),
        vec![],
        Timestamp::now(),
    );
    window.save_note(&note).expect("save note");
    note
}

fn card(title: &str) -> NewCard {
    NewCard {
        title: title.to_owned(),
        body: None,
        labels: None,
        status: None,
        solution: None,
    }
}

fn create(tools: &mut Tools, project_id: &str, notes: Vec<NewCard>) -> ToolResult {
    tools.create_notes(CreateNotesParams {
        project_id: project_id.to_owned(),
        notes,
    })
}

fn list(project_id: &str) -> ListNotesParams {
    ListNotesParams {
        project_id: project_id.to_owned(),
        status: None,
        label: None,
        query: None,
        limit: None,
    }
}

fn update(note_id: &str) -> UpdateNoteParams {
    UpdateNoteParams {
        note_id: note_id.to_owned(),
        project_id: None,
        status: None,
        labels: None,
        solution: None,
    }
}

fn user_message(result: ToolResult) -> String {
    match result {
        Err(ToolError::User(message)) => message,
        other => panic!("expected a user error, got {other:?}"),
    }
}

fn titles(answer: &Value) -> Vec<&str> {
    answer["notes"]
        .as_array()
        .expect("notes")
        .iter()
        .map(|n| n["title"].as_str().expect("title"))
        .collect()
}

#[test]
fn projects_start_with_no_project_and_skip_removed_ones() {
    let (_dir, tools, window) = setup();
    let game = add_project(&window, "Игра");
    let mut old = add_project(&window, "Старое");
    old.removed = true;
    window.save_project(&old).expect("save");
    let site = add_project(&window, "Сайт");

    let answer = tools.list_projects().expect("list");
    let projects = answer["projects"].as_array().expect("projects");
    let ids: Vec<&str> = projects
        .iter()
        .map(|p| p["id"].as_str().expect("id"))
        .collect();
    assert_eq!(ids, [NO_PROJECT_ID, game.id.as_str(), site.id.as_str()]);
    assert_eq!(projects[0]["name"], NO_PROJECT_NAME);
    assert_eq!(projects[1]["role"], "owner");
}

#[test]
fn created_cards_wait_for_review_and_follow_the_bug_rules() {
    let (_dir, mut tools, window) = setup();
    let game = add_project(&window, "Игра");
    let mut bug = card("  Звук пропадает  ");
    bug.labels = Some(vec!["bug".into(), "Звук".into(), "звук".into()]);
    let mut fixed = card("Утечка памяти");
    fixed.body = Some("Растёт до 2 ГБ".into());
    fixed.status = Some(StatusArg::Done);
    fixed.solution = Some("Отписка от событий".into());
    fixed.labels = Some(vec!["БАГ".into()]);

    let answer = create(&mut tools, &game.id, vec![bug, fixed, card("   ")]).expect("create");
    assert_eq!(answer["created"].as_array().expect("created").len(), 2);
    assert_eq!(answer["newLabels"], json!(["Звук"]));
    assert_eq!(answer["skippedWithoutTitle"], 1);
    assert!(
        answer["note"]
            .as_str()
            .expect("note")
            .contains("На проверку")
    );

    let notes = window.load_notes().expect("load");
    assert_eq!(notes.len(), 2);
    for note in &notes {
        assert!(note.review_pending);
        assert_eq!(note.source, Source::AiMcp);
        assert_eq!(note.project_id.as_deref(), Some(game.id.as_str()));
    }
    let bug = notes
        .iter()
        .find(|n| n.title == "Звук пропадает")
        .expect("bug");
    assert_eq!(bug.labels, ["Баг", "Звук"]);
    assert_eq!(bug.body, BUG_TEMPLATE);
    assert_eq!(bug.status, Status::New);
    let fixed = notes
        .iter()
        .find(|n| n.title == "Утечка памяти")
        .expect("fixed");
    assert_eq!(fixed.labels, ["Баг", "Фикс"]);
    assert_eq!(fixed.status, Status::Done);
    assert_eq!(fixed.body, "Растёт до 2 ГБ");

    let labels = window.load_labels().expect("labels");
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].name, "Звук");
    assert_eq!(labels[0].color, LabelColor::ALL[0]);
}

#[test]
fn at_most_ten_new_labels_per_call() {
    let (_dir, mut tools, window) = setup();
    let mut many = card("Много меток");
    many.labels = Some((1..=12).map(|i| format!("Метка {i}")).collect());
    let answer = create(&mut tools, NO_PROJECT_ID, vec![many]).expect("create");
    assert_eq!(answer["newLabels"].as_array().expect("new").len(), 10);
    assert_eq!(answer["droppedLabels"], json!(["Метка 11", "Метка 12"]));
    assert_eq!(answer["droppedReason"], DROPPED_REASON);
    assert_eq!(window.load_labels().expect("labels").len(), 10);
    let note = &window.load_notes().expect("notes")[0];
    assert_eq!(note.labels.len(), 10);
    assert_eq!(note.project_id, None);
}

#[test]
fn create_refuses_bad_requests_without_writing() {
    let (_dir, mut tools, window) = setup();
    assert!(user_message(create(&mut tools, "nope", vec![card("A")])).contains("list_projects"));
    assert!(user_message(create(&mut tools, NO_PROJECT_ID, vec![])).contains("at least one"));
    let too_many = (0..=MAX_CREATE).map(|i| card(&format!("{i}"))).collect();
    assert!(user_message(create(&mut tools, NO_PROJECT_ID, too_many)).contains("At most 50"));
    assert!(user_message(create(&mut tools, NO_PROJECT_ID, vec![card(" ")])).contains("title"));

    // A failed call leaves no labels behind either.
    let mut labelled = card(" ");
    labelled.labels = Some(vec!["Новая".into()]);
    assert!(create(&mut tools, NO_PROJECT_ID, vec![labelled]).is_err());
    assert!(window.load_notes().expect("notes").is_empty());
    assert!(window.load_labels().expect("labels").is_empty());
}

#[test]
fn list_filters_sorts_and_limits() {
    let (_dir, tools, window) = setup();
    let game = add_project(&window, "Игра");
    let other = add_project(&window, "Другой");
    let mut first = add_note(&window, "Первая", Some(&game));
    first.body = "a".repeat(300);
    first.labels = vec!["Баг".into()];
    first.created_at = Timestamp::parse("2026-12-01T10:00:00.000Z").expect("ts");
    window.save_note(&first).expect("save");
    let mut second = add_note(&window, "Вторая про звук", Some(&game));
    second.status = Status::Wip;
    second.created_at = Timestamp::parse("2026-12-02T10:00:00.000Z").expect("ts");
    window.save_note(&second).expect("save");
    let mut archived = add_note(&window, "Архивная", Some(&game));
    archived.archived = true;
    window.save_note(&archived).expect("save");
    let mut deleted = add_note(&window, "Удалённая", Some(&game));
    deleted.deleted = true;
    window.save_note(&deleted).expect("save");
    add_note(&window, "Чужая", Some(&other));
    add_note(&window, "Без проекта", None);

    let all = tools.list_notes(list(&game.id)).expect("list");
    assert_eq!(titles(&all), ["Вторая про звук", "Первая"]);
    assert_eq!(all["count"], 2);
    let excerpt = all["notes"][1]["excerpt"].as_str().expect("excerpt");
    assert_eq!(excerpt.chars().count(), EXCERPT_CHARS + 1);
    assert!(excerpt.ends_with('…'));

    let mut by_status = list(&game.id);
    by_status.status = Some(StatusArg::Wip);
    assert_eq!(
        titles(&tools.list_notes(by_status).expect("list")),
        ["Вторая про звук"]
    );
    let mut by_label = list(&game.id);
    by_label.label = Some("баг".into());
    assert_eq!(
        titles(&tools.list_notes(by_label).expect("list")),
        ["Первая"]
    );
    let mut by_query = list(&game.id);
    by_query.query = Some("ЗВУК".into());
    assert_eq!(
        titles(&tools.list_notes(by_query).expect("list")),
        ["Вторая про звук"]
    );
    let mut limited = list(&game.id);
    limited.limit = Some(1);
    let limited = tools.list_notes(limited).expect("list");
    assert_eq!(limited["count"], 1);
    assert_eq!(limited["total"], 2);

    assert_eq!(
        titles(&tools.list_notes(list(NO_PROJECT_ID)).expect("list")),
        ["Без проекта"]
    );
}

#[test]
fn list_includes_cards_waiting_for_review() {
    let (_dir, mut tools, _window) = setup();
    create(&mut tools, NO_PROJECT_ID, vec![card("От Claude")]).expect("create");
    let answer = tools.list_notes(list(NO_PROJECT_ID)).expect("list");
    assert_eq!(answer["notes"][0]["pendingReview"], true);
}

#[test]
fn get_note_reads_everything_and_respects_the_project() {
    let (_dir, tools, window) = setup();
    let game = add_project(&window, "Игра");
    let mut note = add_note(&window, "Баг со звуком", Some(&game));
    note.solution = "Починил".into();
    window.save_note(&note).expect("save");

    let get = |note_id: &str, project_id: Option<&str>| {
        tools.get_note(GetNoteParams {
            note_id: note_id.to_owned(),
            project_id: project_id.map(str::to_owned),
        })
    };
    let answer = get(&note.id, None).expect("get");
    assert_eq!(answer["note"]["solution"], "Починил");
    assert_eq!(answer["note"]["projectId"], game.id.as_str());
    assert_eq!(answer["note"]["source"], "user");
    assert!(get(&note.id, Some(&game.id)).is_ok());
    assert!(user_message(get(&note.id, Some(NO_PROJECT_ID))).contains("No note"));
    assert!(user_message(get("missing", None)).contains("list_notes"));

    note.deleted = true;
    window.save_note(&note).expect("save");
    assert!(get(&note.id, None).is_err());
}

#[test]
fn update_changes_status_labels_and_solution_only() {
    let (_dir, mut tools, window) = setup();
    let mut note = add_note(&window, "Утечка", None);
    note.body = "Текст".into();
    note.labels = vec!["Баг".into()];
    window.save_note(&note).expect("save");

    let mut change = update(&note.id);
    change.status = Some(StatusArg::Done);
    change.solution = Some("Отписка от событий".into());
    let answer = tools.update_note(change).expect("update");
    assert_eq!(answer["note"]["labels"], json!(["Баг", "Фикс"]));

    let saved = window.load_note(&note.id).expect("load").expect("note");
    assert_eq!(saved.status, Status::Done);
    assert_eq!(saved.solution, "Отписка от событий");
    assert_eq!(saved.labels, ["Баг", "Фикс"]);
    assert_eq!(saved.title, "Утечка");
    assert_eq!(saved.body, "Текст");
    assert!(!saved.review_pending);

    let mut relabel = update(&note.id);
    relabel.labels = Some(vec!["идея".into(), "UI".into()]);
    let answer = tools.update_note(relabel).expect("update");
    assert_eq!(answer["note"]["labels"], json!(["Идея", "UI"]));
    assert_eq!(window.load_labels().expect("labels")[0].name, "UI");

    // The same values again change nothing, not even the date.
    let before = window.load_note(&note.id).expect("load").expect("note");
    let mut same = update(&note.id);
    same.status = Some(StatusArg::Done);
    tools.update_note(same).expect("update");
    assert_eq!(window.load_note(&note.id).expect("load"), Some(before));
}

#[test]
fn update_refuses_empty_changes_and_unknown_notes() {
    let (_dir, mut tools, window) = setup();
    let note = add_note(&window, "A", None);
    assert!(user_message(tools.update_note(update(&note.id))).contains("at least one"));
    let mut missing = update("missing");
    missing.status = Some(StatusArg::Wip);
    assert!(user_message(tools.update_note(missing)).contains("No note"));
}

#[test]
fn the_window_sees_writes_while_both_write() {
    let (_dir, mut tools, window) = setup();
    let version = window.data_version().expect("version");
    let writer = {
        let path = window.path().to_owned();
        std::thread::spawn(move || {
            let window = Store::open(&path).expect("open");
            for i in 0..40 {
                add_note(&window, &format!("Окно {i}"), None);
            }
        })
    };
    for i in 0..20 {
        create(&mut tools, NO_PROJECT_ID, vec![card(&format!("MCP {i}"))]).expect("create");
    }
    writer.join().expect("writer");

    let notes = window.load_notes().expect("load");
    assert_eq!(notes.len(), 60);
    assert_eq!(notes.iter().filter(|n| n.review_pending).count(), 20);
    assert_ne!(window.data_version().expect("version"), version);
}
