// Scenarios for Code.gs over fake_google.js. Each runs in a fresh engine;
// `setup()` makes the personal spreadsheet. KEY is set by the Rust test.

function assert(condition, message) {
  if (!condition) throw new Error(message || 'assertion failed');
}

function eq(actual, expected, message) {
  var a = JSON.stringify(actual), b = JSON.stringify(expected);
  if (a !== b) throw new Error((message || 'not equal') + ': ' + a + ' !== ' + b);
}

function call(body) {
  body.key = body.key === undefined ? KEY : body.key;
  return JSON.parse(doPost({ postData: { contents: JSON.stringify(body) } }).getContent());
}

function ok(body) {
  var response = call(body);
  if (!response.ok) throw new Error(body.action + ' failed: ' + response.error);
  eq(response.version, VERSION, 'version');
  return response.data;
}

function setup() {
  __active = __book('Мои заметки');
  return __active;
}

function note(id, fields) {
  var row = {
    id: id, title: 'Заметка ' + id, body: '', status: 'new', labels: '[]', color: 'default',
    pinned: false, archived: false, solution: '', source: 'user', review: '',
    created_at: '2026-12-01T10:00:00.000Z', updated_at: '2026-12-01T10:00:00.000Z', deleted: false,
  };
  Object.keys(fields || {}).forEach(function (key) { row[key] = fields[key]; });
  return row;
}

function rowsOf(book, sheet) {
  return book.getSheetByName(sheet).table();
}

function pulledNote(data, id) {
  return data.notes.filter(function (item) { return item.row.id === id; });
}

var SCENARIOS = {
  wrong_key_is_refused: function () {
    setup();
    var response = call({ action: 'ping', key: 'nope' });
    eq(response.ok, false);
    eq(response.code, 'bad_key');
    eq(response.version, VERSION);
  },

  busy_lock_is_reported: function () {
    setup();
    __lockBusy = true;
    var response = call({ action: 'ping' });
    eq(response.code, 'busy');
  },

  unknown_action_and_broken_json: function () {
    setup();
    eq(call({ action: 'drop' }).code, 'bad_request');
    var raw = JSON.parse(doPost({ postData: { contents: '{nope' } }).getContent());
    eq(raw.code, 'bad_request');
  },

  ping_lays_out_the_personal_spreadsheet: function () {
    var book = setup();
    var data = ok({ action: 'ping' });
    eq(data.spreadsheet_id, book.getId());
    eq(data.name, 'Мои заметки');
    ['meta', 'notes', 'labels', 'projects'].forEach(function (name) {
      assert(book.getSheetByName(name), 'sheet ' + name);
    });
    eq(book.getSheetByName('notes').cells[0], COLUMNS.notes.concat(['synced_at']));
    eq(rowsOf(book, 'meta'), [
      { key: 'schema_version', value: 1 }, { key: 'kind', value: 'home' }, { key: 'name', value: 'Мои заметки' },
    ]);
    var parent = __files[book.getId()].parent;
    eq(__folders[parent], 'DevNotes', 'moved into the folder');
    // A second ping changes nothing.
    ok({ action: 'ping' });
    eq(rowsOf(book, 'meta').length, 3);
  },

  a_project_spreadsheet_is_not_a_personal_one: function () {
    var book = setup();
    var meta = book.insertSheet('meta');
    meta.getRange(1, 1, 2, 2).setValues([['key', 'value'], ['kind', 'project']]);
    eq(call({ action: 'ping' }).code, 'not_home');
  },

  notes_round_trip_as_text: function () {
    var book = setup();
    var row = note('n1', {
      title: '=SUM(A1:A3)', body: "'цитата\nвторая строка", labels: '["Баг","UI"]', pinned: true,
      status: 'wip', review: 'pending', source: 'ai_mcp', updated_at: '2026-12-02T11:30:00.250Z',
    });
    var data = ok({ action: 'push', notes: [{ project: 'none', row: row }] });
    eq(data.notes, ['n1']);
    eq(data.failed, []);
    var stored = rowsOf(book, 'notes')[0];
    assert(typeof stored.created_at === 'string', 'dates stay text');
    eq(stored.pinned, true);
    var pulled = pulledNote(ok({ action: 'pull' }), 'n1');
    eq(pulled.length, 1);
    eq(pulled[0].project, 'none');
    eq(pulled[0].row, row);
  },

  older_edits_lose_and_come_back_newer: function () {
    var book = setup();
    ok({ action: 'push', notes: [{ project: 'none', row: note('n1', { title: 'новое', updated_at: '2026-12-03T00:00:00.000Z' }) }] });
    var data = ok({ action: 'push', notes: [{ project: 'none', row: note('n1', { title: 'старое' }) }] });
    eq(data.newer.length, 1);
    eq(data.newer[0].row.title, 'новое');
    eq(rowsOf(book, 'notes')[0].title, 'новое');
    // The same time wins: a label rename rewrites notes without a new updated_at.
    data = ok({ action: 'push', notes: [{ project: 'none', row: note('n1', { title: 'переименовано', updated_at: '2026-12-03T00:00:00.000Z' }) }] });
    eq(data.newer, []);
    eq(rowsOf(book, 'notes')[0].title, 'переименовано');
    eq(rowsOf(book, 'notes').length, 1);
  },

  pull_since_returns_only_newer_notes: function () {
    var book = setup();
    ok({ action: 'pull' });
    ok({ action: 'push', notes: [
      { project: 'none', row: note('old', { updated_at: '2026-01-01T00:00:00.000Z' }) },
      { project: 'none', row: note('web') },
    ] });
    // Long ago: 'old' was written by the script, 'web' by the web version
    // (no synced_at, a recent updated_at).
    var sheet = book.getSheetByName('notes');
    sheet.getRange(2, 15).setValues([['2026-01-01T00:00:00.000Z']]);
    sheet.getRange(3, 13, 1, 3).setValues([['2026-12-02T00:00:00.000Z', 'FALSE', '']]);
    // An edit made offline long ago and sent only now.
    ok({ action: 'push', notes: [{ project: 'none', row: note('offline', { updated_at: '2026-02-01T00:00:00.000Z' }) }] });
    var data = ok({ action: 'pull', since: '2026-06-01T00:00:00.000Z' });
    eq(data.full, false);
    eq(data.notes.map(function (item) { return item.row.id; }), ['web', 'offline']);
    assert(!('synced_at' in data.notes[1].row), 'synced_at stays in the sheet');
    assert(!isNaN(Date.parse(data.server_time)), 'server time');
    eq(ok({ action: 'pull' }).full, true);
  },

  new_projects_get_a_spreadsheet_once: function () {
    var home = setup();
    ok({ action: 'ping' });
    var project = { id: 'p1', name: 'Платформер', spreadsheet_id: '', role: 'owner', order: 0, added_at: '2026-12-01T10:00:00.000Z', removed: false };
    var data = ok({ action: 'push', projects: [{ row: project }], notes: [{ project: 'p1', row: note('n1') }] });
    eq(data.failed, []);
    var id = data.projects[0].spreadsheet_id;
    assert(id !== '', 'spreadsheet id');
    var book = __books[id];
    eq(book.getName(), 'DevNotes — Платформер');
    eq(__folders[__files[id].parent], 'DevNotes');
    eq(rowsOf(book, 'notes')[0].id, 'n1');
    eq(rowsOf(book, 'meta')[1], { key: 'kind', value: 'project' });
    eq(rowsOf(home, 'notes').length, 0);
    // Sent again (a retry after a lost answer): no second spreadsheet.
    var count = Object.keys(__books).length;
    data = ok({ action: 'push', projects: [{ row: project }] });
    eq(data.projects[0].spreadsheet_id, id);
    eq(Object.keys(__books).length, count);
    eq(rowsOf(home, 'projects').length, 1);
    // Renaming renames the spreadsheet.
    project.name = 'Игра';
    ok({ action: 'push', projects: [{ row: project }] });
    eq(book.getName(), 'DevNotes — Игра');
    var pulled = ok({ action: 'pull' });
    eq(pulled.projects[0].name, 'Игра');
    eq(pulledNote(pulled, 'n1')[0].project, 'p1');
  },

  moving_a_note_soft_deletes_the_old_copy: function () {
    var home = setup();
    var project = { id: 'p1', name: 'Сайт', spreadsheet_id: '', role: 'owner', order: 0, added_at: '2026-12-01T10:00:00.000Z', removed: false };
    ok({ action: 'push', projects: [{ row: project }], notes: [{ project: 'none', row: note('n1') }] });
    var moved = note('n1', { updated_at: '2026-12-02T00:00:00.000Z' });
    eq(ok({ action: 'push', notes: [{ project: 'p1', from: 'none', row: moved }] }).failed, []);
    var left = rowsOf(home, 'notes')[0];
    eq(left.deleted, true);
    eq(left.updated_at, '2026-12-02T00:00:00.000Z');
    var copies = pulledNote(ok({ action: 'pull' }), 'n1');
    eq(copies.length, 2);
    var live = copies.filter(function (item) { return !item.row.deleted; });
    eq(live.length, 1);
    eq(live[0].project, 'p1');
  },

  notes_of_unknown_or_unavailable_projects_fail: function () {
    var home = setup();
    ok({ action: 'ping' });
    home.getSheetByName('projects').getRange(2, 1, 1, 7).setValues([['gone', 'Старый', 'missing-book', 'owner', 0, '2026-12-01T10:00:00.000Z', false]]);
    var data = ok({ action: 'push', notes: [
      { project: 'nowhere', row: note('n1') },
      { project: 'gone', row: note('n2') },
      { project: 'none', row: note('n3') },
    ] });
    eq(data.notes, ['n3']);
    eq(data.failed.map(function (item) { return item.id; }), ['n1', 'n2']);
    eq(ok({ action: 'pull' }).unavailable, ['gone']);
  },

  labels_rename_and_delete_force_a_full_pull: function () {
    var home = setup();
    var label = { name: 'UI', color: 'teal', created_at: '2026-12-01T10:00:00.000Z' };
    ok({ action: 'push', labels: [{ name: 'ui', row: label }] });
    eq(rowsOf(home, 'labels'), [label]);
    var first = ok({ action: 'pull' });
    eq(first.labels, [label]);
    var since = first.server_time;
    eq(ok({ action: 'pull', since: since }).full, false);

    ok({ action: 'push', labels: [{ name: 'ui', row: { name: 'Интерфейс', color: 'teal', created_at: label.created_at } }] });
    eq(rowsOf(home, 'labels')[0].name, 'Интерфейс');
    eq(ok({ action: 'pull', since: since }).full, true, 'rename');

    var later = new Date(Date.now() + 1000).toISOString();
    ok({ action: 'push', labels: [{ name: 'интерфейс', row: null }] });
    eq(rowsOf(home, 'labels').length, 0);
    eq(ok({ action: 'pull', since: since }).full, true, 'delete');
    // A color change is not a rename.
    ok({ action: 'push', labels: [{ name: 'сеть', row: { name: 'Сеть', color: 'red', created_at: label.created_at } }] });
    var now = ok({ action: 'pull' }).server_time;
    ok({ action: 'push', labels: [{ name: 'сеть', row: { name: 'Сеть', color: 'blue', created_at: label.created_at } }] });
    eq(ok({ action: 'pull', since: now }).full, false, 'color');
    assert(later, 'unused');
  },

  label_renamed_by_hand_is_noticed: function () {
    var home = setup();
    ok({ action: 'push', labels: [{ name: 'ui', row: { name: 'UI', color: 'teal', created_at: '2026-12-01T10:00:00.000Z' } }] });
    var since = ok({ action: 'pull' }).server_time;
    home.getSheetByName('labels').getRange(2, 1).setValues([['Экран']]);
    eq(ok({ action: 'pull', since: since }).full, true);
  },

  web_version_sheet_is_read_and_kept: function () {
    var home = setup();
    var meta = home.insertSheet('meta');
    meta.getRange(1, 1, 4, 2).setValues([['key', 'value'], ['schema_version', 1], ['kind', 'home'], ['name', 'DevNotes']]);
    var notes = home.insertSheet('notes');
    // Columns in another order, one of the user's own, dates as Sheets dates.
    notes.getRange(1, 1, 1, 15).setValues([['мои пометки', 'title', 'id', 'body', 'status', 'labels', 'color', 'pinned', 'archived', 'solution', 'source', 'review', 'created_at', 'updated_at', 'deleted']]);
    notes.getRange(2, 1, 1, 15).setValues([['важно', 'С сайта', 'w1', 'текст', 'done', '["Идея"]', 'green', 'TRUE', 'FALSE', '', 'ai', '', '2026-11-01T09:00:00.000Z', '2026-11-02T09:00:00.000Z', 'FALSE']]);
    assert(notes.cell(2, 13) instanceof Date, 'fake turns ISO text into a date');
    var data = ok({ action: 'pull' });
    var row = pulledNote(data, 'w1')[0].row;
    eq(row.title, 'С сайта');
    eq(row.created_at, '2026-11-01T09:00:00.000Z');
    eq(row.pinned, 'TRUE');
    eq(row.source, 'ai');
    assert(!('мои пометки' in row), 'only known columns');

    row.title = 'Поправил в программе';
    row.updated_at = '2026-12-02T09:00:00.000Z';
    ok({ action: 'push', notes: [{ project: 'none', row: row }] });
    eq(notes.cell(2, 1), 'важно', 'own column kept');
    eq(notes.cell(2, 2), 'Поправил в программе');
    eq(notes.cells[0].length, 16, 'only synced_at added');
    assert(!isNaN(Date.parse(notes.cell(2, 16))), 'synced_at is set');
  },

  many_changes_are_written_in_bulk: function () {
    var home = setup();
    var rows = [];
    for (var i = 0; i < 30; i++) rows.push({ project: 'none', row: note('n' + i) });
    ok({ action: 'push', notes: rows });
    var sheet = home.getSheetByName('notes');
    eq(rowsOf(home, 'notes').length, 30);
    var before = sheet.writes;
    rows.forEach(function (item) { item.row.title = '=' + item.row.id; item.row.updated_at = '2026-12-05T00:00:00.000Z'; });
    ok({ action: 'push', notes: rows });
    assert(sheet.writes - before <= 3, 'bulk write, got ' + (sheet.writes - before));
    var pulled = ok({ action: 'pull' });
    eq(pulledNote(pulled, 'n7')[0].row.title, '=n7');
    // A second bulk rewrite does not quote twice.
    ok({ action: 'push', notes: rows });
    eq(pulledNote(ok({ action: 'pull' }), 'n7')[0].row.title, '=n7');
  },

  appending_past_the_last_row_grows_the_sheet: function () {
    var home = setup();
    ok({ action: 'ping' });
    home.getSheetByName('notes').maxRows = 3;
    var rows = [];
    for (var i = 0; i < 5; i++) rows.push({ project: 'none', row: note('n' + i) });
    eq(ok({ action: 'push', notes: rows }).failed, []);
    eq(rowsOf(home, 'notes').length, 5);
    eq(home.getSheetByName('notes').format(6, 1), '@');
  },

  create_project_makes_its_spreadsheet: function () {
    var home = setup();
    var project = { id: 'p1', name: 'Игра', spreadsheet_id: '', role: 'owner', order: 1, added_at: '2026-12-01T10:00:00.000Z', removed: false };
    var made = ok({ action: 'create_project', row: project }).project;
    assert(made.spreadsheet_id !== '', 'spreadsheet made');
    eq(__books[made.spreadsheet_id].getName(), 'DevNotes — Игра');
    eq(rowsOf(home, 'projects').length, 1);
    eq(call({ action: 'create_project' }).code, 'bad_request');
  },

  a_shared_project_is_connected_and_edited_by_another_account: function () {
    var home = setup();
    ok({ action: 'push', labels: [{ name: 'звук', row: { name: 'Звук', color: 'teal', created_at: '2026-12-01T10:00:00.000Z' } }] });
    var project = { id: 'p1', name: 'Игра', spreadsheet_id: '', role: 'owner', order: 1, added_at: '2026-12-01T10:00:00.000Z', removed: false };
    var spreadsheetId = ok({ action: 'push', projects: [{ row: project }] }).projects[0].spreadsheet_id;
    ok({ action: 'push', notes: [{ project: 'p1', row: note('n1', { labels: '["Звук","Баг"]' }) }] });
    var book = __books[spreadsheetId];
    eq(rowsOf(book, 'labels').map(function (l) { return [l.name, l.color]; }), [['Звук', 'teal']], 'project labels');

    eq(call({ action: 'share_project', project_id: 'p1', email: 'не почта' }).code, 'bad_email');
    eq(call({ action: 'share_project', project_id: 'p9', email: 'friend@example.com' }).code, 'no_project');
    var shared = ok({ action: 'share_project', project_id: 'p1', email: 'friend@example.com' });
    eq(shared.url, 'https://docs.google.com/spreadsheets/d/' + spreadsheetId + '/edit');
    eq(book.editors, ['friend@example.com']);
    eq(rowsOf(home, 'projects')[0].shared, true, 'marked shared');
    var ownersFolder = __files[spreadsheetId].parent;

    // The other account, with its own personal spreadsheet and script.
    __as('friend@example.com');
    var friendHome = __book('Заметки друга');
    __active = friendHome;
    var connected = ok({ action: 'connect_project', link: shared.url }).project;
    eq(connected.role, 'member');
    eq(connected.name, 'Игра');
    eq(connected.spreadsheet_id, spreadsheetId);
    eq(ok({ action: 'connect_project', link: spreadsheetId }).project.id, connected.id, 'connected once');
    eq(rowsOf(friendHome, 'projects').length, 1);
    eq(call({ action: 'share_project', project_id: connected.id, email: 'x@example.com' }).code, 'not_owner');

    var pulled = ok({ action: 'pull' });
    var seen = pulledNote(pulled, 'n1')[0];
    eq(seen.project, connected.id);
    eq(pulled.labels.map(function (l) { return [l.name, l.color]; }), [['Звук', 'teal']], 'labels of the project');

    seen.row.title = 'Поправил друг';
    seen.row.updated_at = '2026-12-02T10:00:00.000Z';
    seen.row.labels = '["Звук","Сеть"]';
    ok({ action: 'push', notes: [{ project: connected.id, row: seen.row }] });
    eq(__files[spreadsheetId].parent, ownersFolder, 'not moved by a member');

    __as('owner@example.com');
    var back = ok({ action: 'pull', since: '2026-12-01T12:00:00.000Z' });
    eq(pulledNote(back, 'n1')[0].row.title, 'Поправил друг');
    eq(back.labels.map(function (l) { return [l.name, l.color]; }), [['Звук', 'teal'], ['Сеть', 'gray']]);
  },

  connecting_a_spreadsheet_that_is_not_a_shared_project_fails: function () {
    var home = setup();
    var project = { id: 'p1', name: 'Игра', spreadsheet_id: '', role: 'owner', order: 1, added_at: '2026-12-01T10:00:00.000Z', removed: false };
    var spreadsheetId = ok({ action: 'push', projects: [{ row: project }] }).projects[0].spreadsheet_id;
    eq(call({ action: 'connect_project', link: 'привет' }).code, 'bad_link');
    eq(call({ action: 'connect_project', link: home.getUrl() }).code, 'not_project');

    __as('friend@example.com');
    __active = __book('Заметки друга');
    eq(call({ action: 'connect_project', link: 'https://docs.google.com/spreadsheets/d/' + spreadsheetId + '/edit#gid=0' }).code, 'no_access');
    var other = __book('Чужая таблица', 'someone-elses-spreadsheet-id-123');
    eq(call({ action: 'connect_project', link: other.getUrl() }).code, 'not_project');
  },

  removed_shared_project_comes_back_when_connected_again: function () {
    var home = setup();
    var project = __book('DevNotes — Сайт', 'shared-site-spreadsheet-id');
    var meta = project.insertSheet('meta');
    meta.getRange(1, 1, 3, 2).setValues([['key', 'value'], ['kind', 'project'], ['name', 'Сайт']]);
    var first = ok({ action: 'connect_project', link: project.getUrl() }).project;
    first.removed = true;
    ok({ action: 'push', projects: [{ row: first }] });
    var again = ok({ action: 'connect_project', link: project.getUrl() }).project;
    eq(again.id, first.id);
    eq(again.removed, false);
    eq(rowsOf(home, 'projects')[0].removed, false);
  },

  rows_added_by_another_script_meanwhile_are_kept: function () {
    var home = setup();
    ok({ action: 'ping' });
    var table = openTable(home, 'notes', true);
    // Another person's script writes a row after this one read the sheet.
    var sheet = home.getSheetByName('notes');
    sheet.getRange(2, 1).setValues([['чужая']]);
    table.append({ id: 'mine', title: 'Моя' });
    table.flush();
    eq(rowsOf(home, 'notes').map(function (row) { return row.id; }), ['чужая', 'mine']);
  },

  labels_no_live_note_carries_are_not_pulled_from_projects: function () {
    setup();
    var project = { id: 'p1', name: 'Игра', spreadsheet_id: '', role: 'owner', order: 1, added_at: '2026-12-01T10:00:00.000Z', removed: false };
    var spreadsheetId = ok({ action: 'push', projects: [{ row: project }] }).projects[0].spreadsheet_id;
    ok({ action: 'push', notes: [{ project: 'p1', row: note('n1', { labels: '["Старая"]' }) }] });
    eq(ok({ action: 'pull' }).labels.map(function (l) { return l.name; }), ['Старая']);
    ok({ action: 'push', notes: [{ project: 'p1', row: note('n1', { labels: '["Новая"]', updated_at: '2026-12-02T10:00:00.000Z' }) }] });
    eq(rowsOf(__books[spreadsheetId], 'labels').length, 2, 'the old row stays in the sheet');
    eq(ok({ action: 'pull' }).labels.map(function (l) { return l.name; }), ['Новая']);
  },
};
