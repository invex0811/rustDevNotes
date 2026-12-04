/**
 * DevNotes — синхронизация программы DevNotes с Google Таблицей.
 *
 * Установка (один раз), подробно в docs/SETUP_SHEETS.md:
 *  1. Откройте свою Google Таблицу (или таблицу «DevNotes» от веб-версии)
 *     → Расширения → Apps Script.
 *  2. Вставьте этот файл целиком вместо содержимого Code.gs.
 *  3. Секретный ключ в SECRET ниже. Кнопка «Скопировать код скрипта»
 *     в DevNotes вписывает его сама; если код взят не из программы,
 *     придумайте ключ и впишите его.
 *  4. Начать развертывание → Новое развертывание → тип «Веб-приложение»:
 *       Запуск от имени: «От моего имени», Доступ: «Все».
 *  5. Скопируйте URL веб-приложения (заканчивается на /exec) и вставьте его
 *     в программе: «Подключить Google Таблицу».
 *
 * После правки этого кода нужна новая версия развертывания
 * (Развертывание → Управление развертываниями → Изменить → Новая версия),
 * иначе работает старый код.
 *
 * Листы meta, notes, labels и projects скрипт создаёт сам. Формат тот же,
 * что у веб-версии DevNotes (schema_version 1).
 */

const SECRET = 'ЗАМЕНИТЕ_НА_СВОЙ_КЛЮЧ';

/** Version of this script; the app asks to update it when it is older. */
const VERSION = 2;
const SCHEMA_VERSION = 1;
const SECRET_PLACEHOLDER = 'ЗАМЕНИТЕ_НА_СВОЙ_КЛЮЧ';
const FOLDER_NAME = 'DevNotes';
const LOCK_WAIT_MS = 20000;
const NO_PROJECT = 'none';
/** Past this many changed rows a sheet is written column by column, not row by row. */
const BULK_WRITE_ROWS = 10;

const COLUMNS = {
  meta: ['key', 'value'],
  notes: ['id', 'title', 'body', 'status', 'labels', 'color', 'pinned', 'archived', 'solution',
    'source', 'review', 'created_at', 'updated_at', 'deleted'],
  labels: ['name', 'color', 'created_at'],
  projects: ['id', 'name', 'spreadsheet_id', 'role', 'order', 'added_at', 'removed'],
};
/** The column that identifies a row of each sheet. */
const KEY_COLUMN = { meta: 'key', notes: 'id', labels: 'name', projects: 'id' };
/**
 * Columns only this script writes. `synced_at` is when the script last wrote
 * the row: `pull` with `since` looks at it as well as at `updated_at`, which
 * is the time of the edit and can be hours older for an edit made offline.
 */
const SYNCED_AT = 'synced_at';
const EXTRA_COLUMNS = { notes: [SYNCED_AT], projects: ['shared'] };
/** Columns that are not text; everything else gets the plain text format «@». */
const NOT_TEXT = ['pinned', 'archived', 'deleted', 'removed', 'order', 'shared'];
/** Labels every DevNotes has; they are never written to a labels sheet. */
const BUILTIN_LABELS = ['идея', 'баг', 'фикс'];
const PROJECT_NAME_MAX = 80;
const PROJECT_TITLE_PREFIX = 'DevNotes — ';

const PROP_FOLDER = 'folder_id';
const PROP_HOME_MOVED = 'home_moved';
const PROP_LABELS_CHANGED = 'labels_changed_at';
const PROP_LABELS_SIG = 'labels_signature';

// ---------------------------------------------------------------------------
// Entry points

function doPost(e) {
  const lock = LockService.getScriptLock();
  let locked = false;
  try {
    let request;
    try {
      request = JSON.parse(e && e.postData ? e.postData.contents : '');
    } catch (err) {
      throw failure('bad_request', 'Запрос не в формате JSON');
    }
    if (SECRET === SECRET_PLACEHOLDER) {
      throw failure('no_secret', 'В скрипте не задан секретный ключ (SECRET)');
    }
    if (!request || request.key !== SECRET) throw failure('bad_key', 'Неверный секретный ключ');

    try {
      lock.waitLock(LOCK_WAIT_MS);
    } catch (err) {
      throw failure('busy', 'Таблица занята другим запросом, попробуйте ещё раз');
    }
    locked = true;

    const data = handle(request);
    SpreadsheetApp.flush();
    return respond({ ok: true, data: data, version: VERSION });
  } catch (err) {
    return respond({
      ok: false,
      code: err && err.code ? err.code : 'script',
      error: String(err && err.message ? err.message : err),
      version: VERSION,
    });
  } finally {
    if (locked) lock.releaseLock();
  }
}

function doGet() {
  return respond({
    ok: true,
    data: { message: 'DevNotes: скрипт работает. Данные доступны только программе с секретным ключом.' },
    version: VERSION,
  });
}

function handle(request) {
  switch (request.action) {
    case 'ping': return ping();
    case 'pull': return pull(request);
    case 'push': return push(request);
    case 'create_project': return createProject(request);
    case 'share_project': return shareProject(request);
    case 'connect_project': return connectProject(request);
    default: throw failure('bad_request', 'Неизвестное действие: ' + request.action);
  }
}

function respond(payload) {
  return ContentService.createTextOutput(JSON.stringify(payload))
    .setMimeType(ContentService.MimeType.JSON);
}

function failure(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

// ---------------------------------------------------------------------------
// Actions

function ping() {
  const home = openHome();
  ['notes', 'labels', 'projects'].forEach(function (name) { home.table(name); });
  return {
    spreadsheet_id: home.book.getId(),
    name: home.book.getName(),
    schema_version: SCHEMA_VERSION,
  };
}

/**
 * Notes, labels and projects. With `since` only notes edited after it, unless
 * labels were renamed or deleted since then: that rewrites notes without
 * touching their `updated_at`, so every note is sent again (`full: true`).
 */
function pull(request) {
  const now = new Date();
  const home = openHome();
  const props = PropertiesService.getScriptProperties();
  const labelsTable = home.table('labels');
  noticeLabelChanges(labelsTable, props, now);

  let since = parseTime(request.since);
  const changedAt = Number(props.getProperty(PROP_LABELS_CHANGED) || 0);
  if (since !== null && since < changedAt) since = null;

  const labels = labelsTable.records();
  const seenLabels = {};
  labels.forEach(function (label) { seenLabels[lower(label.name)] = true; });

  const notes = [];
  const unavailable = [];
  readNotes(home.table('notes'), NO_PROJECT, since, notes);

  const projects = home.table('projects').records();
  projects.forEach(function (project) {
    const spreadsheetId = text(project.spreadsheet_id).trim();
    if (spreadsheetId === '' || flag(project.removed)) return;
    let book;
    try {
      book = SpreadsheetApp.openById(spreadsheetId);
    } catch (err) {
      unavailable.push(text(project.id));
      return;
    }
    const projectNotes = openTable(book, 'notes', false);
    if (projectNotes) readNotes(projectNotes, text(project.id), since, notes);
    // Labels of a project spreadsheet give colors to the labels its notes
    // carry (a shared project's notes can carry labels of other people).
    // A label no live note carries is left out: it was renamed or dropped.
    // The personal sheet wins when a label is in both.
    const projectLabels = openTable(book, 'labels', false);
    if (projectLabels && projectNotes) {
      const used = usedLabels(projectNotes);
      projectLabels.records().forEach(function (label) {
        const key = lower(label.name);
        if (key === '' || seenLabels[key] || !used[key]) return;
        seenLabels[key] = true;
        labels.push(label);
      });
    }
  });

  return {
    server_time: now.toISOString(),
    full: since === null,
    notes: notes,
    labels: labels,
    projects: projects,
    unavailable: unavailable,
  };
}

function readNotes(table, project, since, out) {
  table.records().forEach(function (row) {
    if (text(row.id).trim() === '') return;
    if (since !== null) {
      const times = [parseTime(row.updated_at), parseTime(row[SYNCED_AT])]
        .filter(function (time) { return time !== null; });
      if (times.length > 0 && Math.max.apply(null, times) <= since) return;
    }
    delete row[SYNCED_AT];
    out.push({ project: project, row: row });
  });
}

/** Lowercased names of the labels that live notes of a sheet carry. */
function usedLabels(notesTable) {
  const used = {};
  notesTable.records().forEach(function (row) {
    if (flag(row.deleted)) return;
    labelNames(row.labels).forEach(function (name) { used[lower(name)] = true; });
  });
  return used;
}

/** The names in a `labels` cell: a JSON array of names. */
function labelNames(cell) {
  if (Array.isArray(cell)) return cell.map(text);
  const raw = text(cell).trim();
  if (raw === '') return [];
  try {
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.map(text) : [];
  } catch (err) {
    return [];
  }
}

/**
 * Applies a batch of changes: projects first (a new one gets its spreadsheet),
 * then labels, then notes. A note is written whole, and only when it is at
 * least as new as the row in the sheet; otherwise the sheet's row comes back
 * in `newer`. Anything that could not be written comes back in `failed`.
 */
function push(request) {
  const home = openHome();
  const props = PropertiesService.getScriptProperties();
  const result = { notes: [], labels: [], projects: [], newer: [], failed: [] };

  const projectsTable = home.table('projects');
  (request.projects || []).forEach(function (item) {
    const id = text(item && item.row && item.row.id).trim();
    try {
      if (id === '') throw new Error('У проекта нет id');
      result.projects.push(pushProject(projectsTable, item.row));
    } catch (err) {
      result.failed.push({ kind: 'project', id: id, error: message(err) });
    }
  });
  projectsTable.flush();

  const labelsTable = home.table('labels');
  let labelsChanged = false;
  (request.labels || []).forEach(function (item) {
    const name = text(item && item.name);
    try {
      if (pushLabel(labelsTable, lower(name), item.row)) labelsChanged = true;
      result.labels.push(name);
    } catch (err) {
      result.failed.push({ kind: 'label', id: name, error: message(err) });
    }
  });
  labelsTable.flush();
  if (labelsChanged) props.setProperty(PROP_LABELS_CHANGED, String(Date.now()));
  if ((request.labels || []).length > 0) props.setProperty(PROP_LABELS_SIG, labelSignature(labelsTable));

  const books = new Books(home, projectsTable);
  (request.notes || []).forEach(function (item) {
    const id = text(item && item.row && item.row.id).trim();
    try {
      if (id === '') throw new Error('У заметки нет id');
      pushNote(books, item, result);
      result.notes.push(id);
    } catch (err) {
      result.failed.push({ kind: 'note', id: id, error: message(err) });
    }
  });
  books.flush();
  return result;
}

/** One project row, as in `push`: a new project gets its spreadsheet. */
function createProject(request) {
  const row = request && request.row;
  if (!row || text(row.id).trim() === '') throw failure('bad_request', 'У проекта нет id');
  const table = openHome().table('projects');
  const record = pushProject(table, row);
  table.flush();
  return { project: record };
}

/**
 * Gives a person edit access to a project spreadsheet. Only the spreadsheet:
 * neither the DevNotes folder nor the personal spreadsheet.
 */
function shareProject(request) {
  const email = text(request.email).trim();
  if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) {
    throw failure('bad_email', 'Это не похоже на адрес почты');
  }
  const table = openHome().table('projects');
  const found = table.find(text(request.project_id).trim());
  if (!found) throw failure('no_project', 'Проекта ещё нет в таблице: дождитесь синхронизации');
  const record = table.record(found);
  if (text(record.role) === 'member') {
    throw failure('not_owner', 'Делиться проектом может только его владелец');
  }
  const spreadsheetId = text(record.spreadsheet_id).trim();
  if (spreadsheetId === '') throw failure('no_project', 'У проекта ещё нет таблицы: дождитесь синхронизации');
  let book;
  try {
    book = SpreadsheetApp.openById(spreadsheetId);
  } catch (err) {
    throw failure('no_access', 'Нет доступа к таблице проекта');
  }
  try {
    book.addEditor(email);
  } catch (err) {
    throw failure('share_failed', 'Google не выдал доступ: ' + message(err));
  }
  table.update(found, { shared: true });
  table.flush();
  return { project_id: text(record.id), spreadsheet_id: spreadsheetId, url: book.getUrl(), email: email };
}

/**
 * Adds someone else's project spreadsheet to the projects sheet with
 * `role = member`. It stays where its owner keeps it. Connecting it again
 * brings back the same row.
 */
function connectProject(request) {
  const spreadsheetId = spreadsheetIdFrom(request.link);
  if (spreadsheetId === '') {
    throw failure('bad_link', 'Это не похоже на ссылку на Google Таблицу');
  }
  const home = openHome();
  if (spreadsheetId === home.book.getId()) {
    throw failure('not_project', 'Это ваша личная таблица DevNotes, а не таблица проекта');
  }
  let book;
  try {
    book = SpreadsheetApp.openById(spreadsheetId);
  } catch (err) {
    throw failure('no_access',
      'Нет доступа к таблице. Попросите владельца проекта нажать «Поделиться» и ввести почту вашего аккаунта Google');
  }
  const meta = openTable(book, 'meta', false);
  if (!meta || meta.value('kind') !== 'project') {
    throw failure('not_project', 'Это не таблица проекта DevNotes');
  }

  const table = home.table('projects');
  const records = table.records();
  let maxOrder = 0;
  let existing = null;
  records.forEach(function (record) {
    maxOrder = Math.max(maxOrder, Number(record.order) || 0);
    if (text(record.spreadsheet_id).trim() === spreadsheetId) existing = record;
  });
  if (existing) {
    const found = table.find(text(existing.id).trim());
    if (found && flag(existing.removed)) {
      table.update(found, { removed: false });
      existing.removed = false;
    }
    table.flush();
    return { project: existing };
  }

  let name = meta.value('name').trim();
  if (name === '') {
    name = book.getName();
    if (name.indexOf(PROJECT_TITLE_PREFIX) === 0) name = name.substring(PROJECT_TITLE_PREFIX.length);
  }
  const record = {
    id: Utilities.getUuid(),
    name: name.trim().substring(0, PROJECT_NAME_MAX) || 'Общий проект',
    spreadsheet_id: spreadsheetId,
    role: 'member',
    order: maxOrder + 1,
    added_at: new Date().toISOString(),
    removed: false,
    shared: true,
  };
  table.append(record);
  table.flush();
  return { project: record };
}

/** The id from a link to a spreadsheet, or the id itself; '' otherwise. */
function spreadsheetIdFrom(link) {
  const raw = text(link).trim();
  const inLink = /\/spreadsheets\/(?:u\/\d+\/)?d\/([A-Za-z0-9_-]{10,})/.exec(raw);
  if (inLink) return inLink[1];
  return /^[A-Za-z0-9_-]{20,}$/.test(raw) ? raw : '';
}

function pushProject(table, row) {
  const id = text(row.id).trim();
  const found = table.find(id);
  const before = found ? table.record(found) : null;
  const record = copyKnown(row, COLUMNS.projects);
  let spreadsheetId = text(record.spreadsheet_id).trim();
  if (spreadsheetId === '' && before) spreadsheetId = text(before.spreadsheet_id).trim();
  if (spreadsheetId === '') {
    if (text(record.role) === 'member') throw new Error('У общего проекта нет таблицы');
    spreadsheetId = createProjectBook(text(record.name));
  } else if (before && text(before.name) !== text(record.name) && text(record.role) !== 'member') {
    renameProjectBook(spreadsheetId, text(record.name));
  }
  record.spreadsheet_id = spreadsheetId;
  if (found) table.update(found, record);
  else table.append(record);
  return record;
}

/** Returns true when a label was renamed or deleted. */
function pushLabel(table, key, row) {
  const found = table.find(key);
  if (!row) {
    if (!found) return false;
    table.remove(found);
    return true;
  }
  const record = copyKnown(row, COLUMNS.labels);
  if (!found) {
    // Renamed to a name the sheet already has: keep one row.
    const existing = table.find(lower(record.name));
    if (existing) table.update(existing, record);
    else table.append(record);
    return lower(record.name) !== key;
  }
  const renamed = lower(table.record(found).name) !== lower(record.name);
  table.update(found, record);
  return renamed;
}

function pushNote(books, item, result) {
  const row = copyKnown(item.row, COLUMNS.notes);
  row[SYNCED_AT] = books.stamp;
  const project = text(item.project) || NO_PROJECT;
  const table = books.notes(project);
  const found = table.find(text(row.id).trim());
  if (found) {
    const current = table.record(found);
    const sheetTime = parseTime(current.updated_at);
    const incoming = parseTime(row.updated_at);
    if (sheetTime !== null && incoming !== null && sheetTime > incoming) {
      delete current[SYNCED_AT];
      result.newer.push({ project: project, row: current });
    } else {
      table.update(found, row);
    }
  } else {
    table.append(row);
  }
  if (project !== NO_PROJECT && !flag(row.deleted)) books.keepLabels(project, row.labels);

  // Moved from another project: soft delete the copy left there.
  const from = text(item.from);
  if (from === '' || from === project) return;
  let old;
  try {
    old = books.notes(from);
  } catch (err) {
    return; // That project's sheet is gone; nothing to clean up.
  }
  const left = old.find(text(row.id).trim());
  if (left && !flag(old.record(left).deleted)) {
    old.update(left, { deleted: true, updated_at: row.updated_at, synced_at: books.stamp });
  }
}

// ---------------------------------------------------------------------------
// Spreadsheets

/** The personal spreadsheet: the one this script is attached to. */
function openHome() {
  const book = SpreadsheetApp.getActiveSpreadsheet();
  if (!book) throw failure('script', 'Скрипт не привязан к таблице: откройте его через «Расширения → Apps Script»');
  const meta = openTable(book, 'meta', true);
  const kind = meta.value('kind');
  if (kind !== '' && kind !== 'home') {
    throw failure('not_home', 'Это таблица проекта, а не личная таблица DevNotes');
  }
  if (meta.value('schema_version') === '') meta.setValue('schema_version', SCHEMA_VERSION);
  if (kind === '') meta.setValue('kind', 'home');
  if (meta.value('name') === '') meta.setValue('name', book.getName());
  meta.flush();
  moveHomeOnce(book);

  const tables = { meta: meta };
  return {
    book: book,
    table: function (name) {
      if (!tables[name]) tables[name] = openTable(book, name, true);
      return tables[name];
    },
  };
}

function moveHomeOnce(book) {
  const props = PropertiesService.getScriptProperties();
  if (props.getProperty(PROP_HOME_MOVED)) return;
  try {
    DriveApp.getFileById(book.getId()).moveTo(folder());
  } catch (err) {
    // Not ours to move (for example, someone else's file): leave it where it is.
  }
  props.setProperty(PROP_HOME_MOVED, 'true');
}

/** The «DevNotes» folder in the root of My Drive, created on first use. */
function folder() {
  const props = PropertiesService.getScriptProperties();
  const id = props.getProperty(PROP_FOLDER);
  if (id) {
    try {
      const known = DriveApp.getFolderById(id);
      if (!known.isTrashed()) return known;
    } catch (err) {
      // Deleted: find or create it again.
    }
  }
  const found = DriveApp.getRootFolder().getFoldersByName(FOLDER_NAME);
  const result = found.hasNext() ? found.next() : DriveApp.createFolder(FOLDER_NAME);
  props.setProperty(PROP_FOLDER, result.getId());
  return result;
}

function projectBookTitle(name) {
  return PROJECT_TITLE_PREFIX + name;
}

function createProjectBook(name) {
  const book = SpreadsheetApp.create(projectBookTitle(name));
  const first = book.getSheets()[0];
  first.setName('meta');
  const meta = openTable(book, 'meta', true);
  meta.setValue('schema_version', SCHEMA_VERSION);
  meta.setValue('kind', 'project');
  meta.setValue('name', name);
  meta.flush();
  openTable(book, 'notes', true).flush();
  openTable(book, 'labels', true).flush();
  DriveApp.getFileById(book.getId()).moveTo(folder());
  return book.getId();
}

function renameProjectBook(spreadsheetId, name) {
  try {
    const book = SpreadsheetApp.openById(spreadsheetId);
    book.rename(projectBookTitle(name));
    const meta = openTable(book, 'meta', true);
    meta.setValue('name', name);
    meta.flush();
  } catch (err) {
    // The project row still gets the new name.
  }
}

/**
 * Opens the sheets of the personal spreadsheet and of projects, once each.
 * Project spreadsheets of a shared project are written by the scripts of
 * several people, and a script lock does not reach other scripts: rows are
 * never deleted there and new rows go below whatever the sheet has now.
 */
function Books(home, projectsTable) {
  this.home = home;
  this.projectsTable = projectsTable;
  this.books = {};
  this.tables = {};
  // One time for every row written by this call.
  this.stamp = new Date().toISOString();
}

Books.prototype.book = function (project) {
  if (this.books[project]) return this.books[project];
  const found = this.projectsTable.find(project);
  const spreadsheetId = found ? text(this.projectsTable.record(found).spreadsheet_id).trim() : '';
  if (spreadsheetId === '') throw new Error('Проекта нет в листе projects');
  let book;
  try {
    book = SpreadsheetApp.openById(spreadsheetId);
  } catch (err) {
    throw new Error('Нет доступа к таблице проекта');
  }
  this.books[project] = book;
  return book;
};

Books.prototype.table = function (project, name) {
  const key = project + '/' + name;
  if (this.tables[key]) return this.tables[key];
  const table = project === NO_PROJECT
    ? this.home.table(name)
    : openTable(this.book(project), name, true);
  this.tables[key] = table;
  return table;
};

Books.prototype.notes = function (project) {
  return this.table(project, 'notes');
};

/**
 * Copies the labels a note carries into the project's labels sheet, with the
 * colors of the personal sheet, so everyone in the project sees them.
 */
Books.prototype.keepLabels = function (project, cell) {
  const names = labelNames(cell).filter(function (name) {
    return lower(name) !== '' && BUILTIN_LABELS.indexOf(lower(name)) === -1;
  });
  if (names.length === 0) return;
  const projectLabels = this.table(project, 'labels');
  const homeLabels = this.home.table('labels');
  const stamp = this.stamp;
  names.forEach(function (name) {
    if (projectLabels.find(lower(name))) return;
    const own = homeLabels.find(lower(name));
    projectLabels.append(own
      ? homeLabels.record(own)
      : { name: name.trim(), color: 'gray', created_at: stamp });
  });
};

Books.prototype.flush = function () {
  const tables = this.tables;
  Object.keys(tables).forEach(function (key) { tables[key].flush(); });
};

// ---------------------------------------------------------------------------
// Sheets as tables

/**
 * A sheet read into memory once. Columns are found by their name in the first
 * row; missing known columns are added at the end (when `create` is set).
 * Changes are written by `flush`, touching only the known columns, so columns
 * added by hand stay intact.
 */
function openTable(book, name, create) {
  let sheet = book.getSheetByName(name);
  if (!sheet) {
    if (!create) return null;
    sheet = book.insertSheet(name);
  }
  return new Table(book, sheet, name, create);
}

function Table(book, sheet, name, create) {
  this.book = book;
  this.sheet = sheet;
  this.name = name;
  this.known = COLUMNS[name].concat(EXTRA_COLUMNS[name] || []);
  this.keyColumn = KEY_COLUMN[name];

  const lastColumn = sheet.getLastColumn();
  const headerCells = lastColumn > 0 ? sheet.getRange(1, 1, 1, lastColumn).getValues()[0] : [];
  this.header = {};
  const header = this.header;
  headerCells.forEach(function (cell, index) {
    const column = text(cell).trim();
    if (column !== '' && header[column] === undefined) header[column] = index;
  });
  this.width = headerCells.length;

  if (create) {
    const missing = this.known.filter(function (column) { return header[column] === undefined; });
    if (missing.length > 0) {
      const start = this.width;
      missing.forEach(function (column, i) { header[column] = start + i; });
      this.width += missing.length;
      sheet.getRange(1, start + 1, 1, missing.length).setValues([missing]).setFontWeight('bold');
      if (start === 0) sheet.setFrozenRows(1);
    }
  }

  const lastRow = sheet.getLastRow();
  this.rows = lastRow > 1 && this.width > 0
    ? sheet.getRange(2, 1, lastRow - 1, this.width).getValues()
    : [];
  // Kept as the app reads them, so a rewrite never quotes twice.
  this.rows = this.rows.map(function (row) {
    const cells = row.map(readCell);
    while (cells.length < this.width) cells.push('');
    return cells;
  }, this);
  this.dirty = {};
  this.appended = [];
  this.removed = false;
  this.buildIndex();
}

Table.prototype.buildIndex = function () {
  this.index = {};
  const column = this.header[this.keyColumn];
  if (column === undefined) return;
  const lowercase = this.name === 'labels';
  for (let i = 0; i < this.rows.length; i++) {
    const cell = this.rows[i][column];
    const key = lowercase ? lower(cell) : text(cell).trim();
    if (key !== '' && this.index[key] === undefined) this.index[key] = i;
  }
};

/** The row position (0-based, below the header) for a key, or null. */
Table.prototype.find = function (key) {
  const position = this.index[key];
  return position === undefined ? null : { position: position };
};

Table.prototype.record = function (found) {
  return this.recordOf(this.rows[found.position]);
};

Table.prototype.recordOf = function (row) {
  const record = {};
  const header = this.header;
  this.known.forEach(function (column) {
    const index = header[column];
    if (index !== undefined) record[column] = row[index];
  });
  return record;
};

Table.prototype.records = function () {
  return this.rows.map(this.recordOf, this);
};

Table.prototype.update = function (found, record) {
  const row = this.rows[found.position];
  const header = this.header;
  Object.keys(record).forEach(function (column) {
    const index = header[column];
    if (index !== undefined) row[index] = record[column];
  });
  this.dirty[found.position] = true;
};

Table.prototype.append = function (record) {
  const row = [];
  for (let i = 0; i < this.width; i++) row.push('');
  const header = this.header;
  Object.keys(record).forEach(function (column) {
    const index = header[column];
    if (index !== undefined) row[index] = record[column];
  });
  const key = this.name === 'labels' ? lower(record[this.keyColumn]) : text(record[this.keyColumn]).trim();
  this.rows.push(row);
  this.appended.push(this.rows.length - 1);
  if (key !== '' && this.index[key] === undefined) this.index[key] = this.rows.length - 1;
};

/** Deletes a row now (labels only; notes are soft deleted). */
Table.prototype.remove = function (found) {
  this.flush();
  this.sheet.deleteRow(found.position + 2);
  this.rows.splice(found.position, 1);
  this.buildIndex();
};

Table.prototype.value = function (key) {
  const found = this.find(key);
  return found ? text(this.record(found).value) : '';
};

Table.prototype.setValue = function (key, value) {
  const found = this.find(key);
  if (found) this.update(found, { value: value });
  else this.append({ key: key, value: value });
};

Table.prototype.flush = function () {
  const sheet = this.sheet;
  const appendedSet = {};
  this.appended.forEach(function (position) { appendedSet[position] = true; });
  const changed = Object.keys(this.dirty)
    .map(Number)
    .filter(function (position) { return !appendedSet[position]; });
  const existing = this.rows.length - this.appended.length;
  const runs = this.knownRuns();

  if (changed.length > 0 || this.appended.length > 0) this.ensureTextFormat(existing);

  if (changed.length > BULK_WRITE_ROWS) {
    const rows = this.rows.slice(0, existing);
    runs.forEach(function (run) {
      sheet.getRange(2, run.start + 1, existing, run.length).setValues(rows.map(function (row) {
        return row.slice(run.start, run.start + run.length).map(writeCell);
      }));
    });
  } else {
    changed.forEach(function (position) {
      const row = this.rows[position];
      runs.forEach(function (run) {
        sheet.getRange(position + 2, run.start + 1, 1, run.length)
          .setValues([row.slice(run.start, run.start + run.length).map(writeCell)]);
      });
    }, this);
  }

  if (this.appended.length > 0) {
    // Below whatever the sheet has now: in a shared project another
    // person's script may have added rows since this one read the sheet.
    const first = Math.max(existing + 1, sheet.getLastRow()) + 1;
    const last = first + this.appended.length - 1;
    const maxRows = sheet.getMaxRows();
    if (last > maxRows) sheet.insertRowsAfter(maxRows, last - maxRows);
    this.textRuns().forEach(function (run) {
      sheet.getRange(first, run.start + 1, last - first + 1, run.length).setNumberFormat('@');
    });
    const rows = this.rows.slice(existing).map(function (row) { return row.map(writeCell); });
    sheet.getRange(first, 1, rows.length, this.width).setValues(rows);
  }

  this.dirty = {};
  this.appended = [];
};

/** Runs of adjacent known columns, so one call writes several cells. */
Table.prototype.knownRuns = function () {
  return runsOf(this.known.map(function (column) { return this.header[column]; }, this));
};

Table.prototype.textRuns = function () {
  const header = this.header;
  return runsOf(this.known
    .filter(function (column) { return NOT_TEXT.indexOf(column) === -1; })
    .map(function (column) { return header[column]; }));
};

/**
 * Plain text format for the text columns, once per sheet: otherwise Sheets
 * turns ISO dates into its own dates and numbers into numbers.
 */
Table.prototype.ensureTextFormat = function (existing) {
  const props = PropertiesService.getScriptProperties();
  const marker = 'text_format:' + this.book.getId() + ':' + this.sheet.getSheetId();
  if (props.getProperty(marker)) return;
  const sheet = this.sheet;
  const rows = sheet.getMaxRows() - 1;
  if (rows > 0) this.textRuns().forEach(function (run) {
    sheet.getRange(2, run.start + 1, rows, run.length).setNumberFormat('@');
  });
  props.setProperty(marker, 'true');
};

function runsOf(indexes) {
  const sorted = indexes
    .filter(function (index) { return index !== undefined; })
    .sort(function (a, b) { return a - b; });
  const runs = [];
  sorted.forEach(function (index) {
    const last = runs[runs.length - 1];
    if (last && last.start + last.length === index) last.length++;
    else runs.push({ start: index, length: 1 });
  });
  return runs;
}

// ---------------------------------------------------------------------------
// Labels

function labelSignature(table) {
  return table.records()
    .map(function (label) { return lower(label.name); })
    .filter(function (name) { return name !== ''; })
    .sort()
    .join('\n');
}

/**
 * A label renamed or deleted elsewhere (by hand or by the web version)
 * rewrites notes without changing their `updated_at`. Spot it by the set of
 * label names: a name that is gone makes the next pulls return every note.
 * A new label rewrites nothing.
 */
function noticeLabelChanges(table, props, now) {
  const signature = labelSignature(table);
  const previous = props.getProperty(PROP_LABELS_SIG);
  if (previous === signature) return;
  if (previous !== null && previous !== '') {
    const names = signature.split('\n');
    const gone = previous.split('\n').some(function (name) { return names.indexOf(name) === -1; });
    if (gone) props.setProperty(PROP_LABELS_CHANGED, String(now.getTime()));
  }
  props.setProperty(PROP_LABELS_SIG, signature);
}

// ---------------------------------------------------------------------------
// Cells

function text(value) {
  if (value === undefined || value === null) return '';
  if (value instanceof Date) return value.toISOString();
  return String(value);
}

function lower(value) {
  return text(value).trim().toLowerCase();
}

function flag(value) {
  if (typeof value === 'boolean') return value;
  return text(value).trim().toUpperCase() === 'TRUE';
}

function message(err) {
  return String(err && err.message ? err.message : err);
}

/** Milliseconds since the epoch, or null. */
function parseTime(value) {
  if (value instanceof Date) return value.getTime();
  const raw = text(value).trim();
  if (raw === '') return null;
  const millis = Date.parse(raw);
  return isNaN(millis) ? null : millis;
}

/** A cell as the app reads it: dates as ISO text, an escaping quote dropped. */
function readCell(value) {
  if (value instanceof Date) return value.toISOString();
  if (typeof value === 'string' && value.length > 1 && value.charAt(0) === "'" &&
      (value.charAt(1) === '=' || value.charAt(1) === "'")) {
    return value.substring(1);
  }
  return value;
}

/** A value to write: text starting with «=» or «'» is quoted so it stays text. */
function writeCell(value) {
  if (value === undefined || value === null) return '';
  if (typeof value === 'string' && (value.charAt(0) === '=' || value.charAt(0) === "'")) {
    return "'" + value;
  }
  return value;
}

function copyKnown(row, columns) {
  const record = {};
  columns.forEach(function (column) {
    if (row && row[column] !== undefined && row[column] !== null) record[column] = row[column];
  });
  return record;
}
