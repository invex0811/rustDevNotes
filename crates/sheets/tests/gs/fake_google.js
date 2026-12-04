// A small in-memory stand-in for the Apps Script services Code.gs uses.
// It copies the behaviour that matters for DevNotes: values starting with
// "=" become formulas, a leading "'" is swallowed, ISO dates in cells without
// the plain text format turn into dates, ranges outside the sheet throw.

var __ids = 0;
function __nextId(prefix) { __ids += 1; return prefix + __ids; }

var __props = {};

// Accounts: each has its own script properties and personal spreadsheet;
// spreadsheets belong to the account that made them and open for it and for
// the editors it added.
var __account = 'owner@example.com';
var __accounts = {};
function __as(account) {
  if (account === __account) return 'ok';
  __accounts[__account] = { props: __props, active: __active };
  var next = __accounts[account] || { props: {}, active: null };
  __props = next.props;
  __active = next.active;
  __account = account;
  return 'ok';
}

var __uuids = 0;
var Utilities = {
  getUuid: function () { __uuids += 1; return 'uuid-' + __uuids; },
};
var PropertiesService = {
  getScriptProperties: function () {
    return {
      getProperty: function (key) { return Object.prototype.hasOwnProperty.call(__props, key) ? __props[key] : null; },
      setProperty: function (key, value) { __props[key] = String(value); return this; },
    };
  },
};

var __lockBusy = false;
var LockService = {
  getScriptLock: function () {
    return {
      waitLock: function () { if (__lockBusy) throw new Error('Lock timeout'); },
      releaseLock: function () {},
    };
  },
};

var ContentService = {
  MimeType: { JSON: 'application/json' },
  createTextOutput: function (content) {
    return {
      content: content,
      setMimeType: function () { return this; },
      getContent: function () { return this.content; },
    };
  },
};

var __ISO = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z$/;

function FakeRange(sheet, row, column, rows, columns) {
  if (row < 1 || column < 1 || rows < 1 || columns < 1) throw new Error('Bad range');
  if (row + rows - 1 > sheet.maxRows) throw new Error('The coordinates of the range are outside the dimensions of the sheet.');
  this.sheet = sheet; this.row = row; this.column = column; this.rows = rows; this.columns = columns;
}
FakeRange.prototype.getValues = function () {
  var out = [];
  for (var r = 0; r < this.rows; r++) {
    var line = [];
    for (var c = 0; c < this.columns; c++) {
      var cell = this.sheet.cell(this.row + r, this.column + c);
      line.push(cell && cell.formula ? '#ERROR!' : (cell === undefined ? '' : cell));
    }
    out.push(line);
  }
  return out;
};
FakeRange.prototype.setValues = function (values) {
  if (values.length !== this.rows) throw new Error('Rows do not match the range');
  for (var r = 0; r < this.rows; r++) {
    if (values[r].length !== this.columns) throw new Error('Columns do not match the range');
    for (var c = 0; c < this.columns; c++) {
      var row = this.row + r, column = this.column + c, value = values[r][c];
      if (typeof value === 'string' && value.charAt(0) === '=') value = { formula: value };
      else if (typeof value === 'string' && value.charAt(0) === "'") value = value.substring(1);
      else if (typeof value === 'string' && __ISO.test(value) && this.sheet.format(row, column) !== '@') value = new Date(value);
      this.sheet.setCell(row, column, value);
    }
  }
  this.sheet.writes += 1;
  return this;
};
FakeRange.prototype.setNumberFormat = function (format) {
  for (var r = 0; r < this.rows; r++) {
    for (var c = 0; c < this.columns; c++) this.sheet.formats[(this.row + r) + ':' + (this.column + c)] = format;
  }
  return this;
};
FakeRange.prototype.setFontWeight = function () { return this; };

function FakeSheet(name) {
  this.name = name; this.id = __nextId(''); this.cells = []; this.formats = {}; this.maxRows = 1000; this.writes = 0;
}
FakeSheet.prototype.getName = function () { return this.name; };
FakeSheet.prototype.setName = function (name) { this.name = name; return this; };
FakeSheet.prototype.getSheetId = function () { return Number(this.id); };
FakeSheet.prototype.cell = function (row, column) { var line = this.cells[row - 1]; return line ? line[column - 1] : undefined; };
FakeSheet.prototype.setCell = function (row, column, value) {
  while (this.cells.length < row) this.cells.push([]);
  this.cells[row - 1][column - 1] = value;
};
FakeSheet.prototype.format = function (row, column) { return this.formats[row + ':' + column]; };
FakeSheet.prototype.filled = function (value) { return value !== undefined && value !== ''; };
FakeSheet.prototype.getLastRow = function () {
  for (var r = this.cells.length; r > 0; r--) if (this.cells[r - 1].some(this.filled)) return r;
  return 0;
};
FakeSheet.prototype.getLastColumn = function () {
  var last = 0;
  this.cells.forEach(function (line) {
    for (var c = line.length; c > last; c--) if (this.filled(line[c - 1])) { last = c; break; }
  }, this);
  return last;
};
FakeSheet.prototype.getMaxRows = function () { return this.maxRows; };
FakeSheet.prototype.getRange = function (row, column, rows, columns) {
  return new FakeRange(this, row, column, rows === undefined ? 1 : rows, columns === undefined ? 1 : columns);
};
FakeSheet.prototype.insertRowsAfter = function (after, count) { this.maxRows += count; return this; };
FakeSheet.prototype.deleteRow = function (row) { this.cells.splice(row - 1, 1); this.maxRows -= 1; return this; };
FakeSheet.prototype.setFrozenRows = function () {};
/** Rows below the header as objects, for assertions. */
FakeSheet.prototype.table = function () {
  var header = (this.cells[0] || []).map(String);
  return this.cells.slice(1).map(function (line) {
    var record = {};
    header.forEach(function (column, i) { record[column] = line[i] === undefined ? '' : line[i]; });
    return record;
  });
};

function FakeBook(name, id) {
  this.id = id || __nextId('fake-spreadsheet-id-'); this.name = name; this.sheets = [new FakeSheet('Лист1')];
  this.owner = __account; this.editors = [];
}
FakeBook.prototype.getUrl = function () { return 'https://docs.google.com/spreadsheets/d/' + this.id + '/edit'; };
FakeBook.prototype.addEditor = function (email) {
  if (this.editors.indexOf(email) === -1) this.editors.push(email);
  return this;
};
FakeBook.prototype.opensFor = function (account) {
  return this.owner === account || this.editors.indexOf(account) !== -1;
};
FakeBook.prototype.getId = function () { return this.id; };
FakeBook.prototype.getName = function () { return this.name; };
FakeBook.prototype.rename = function (name) { this.name = name; };
FakeBook.prototype.getSheets = function () { return this.sheets.slice(); };
FakeBook.prototype.getSheetByName = function (name) {
  for (var i = 0; i < this.sheets.length; i++) if (this.sheets[i].name === name) return this.sheets[i];
  return null;
};
FakeBook.prototype.insertSheet = function (name) {
  if (this.getSheetByName(name)) throw new Error('Sheet exists: ' + name);
  var sheet = new FakeSheet(name);
  this.sheets.push(sheet);
  return sheet;
};

var __books = {};
var __denied = {};
var __active = null;
var SpreadsheetApp = {
  getActiveSpreadsheet: function () { return __active; },
  openById: function (id) {
    if (!__books[id] || __denied[id] || !__books[id].opensFor(__account)) throw new Error('Unexpected error while getting the method or property openById');
    return __books[id];
  },
  create: function (name) {
    var book = new FakeBook(name);
    __books[book.id] = book;
    __files[book.id] = { parent: 'root', owner: __account };
    return book;
  },
  flush: function () {},
};

function __book(name, id) {
  var book = new FakeBook(name, id);
  __books[book.id] = book;
  __files[book.id] = { parent: 'root', owner: __account };
  return book;
}

var __files = {};
var __folders = {};
var __folderOwners = {};
function __folder(id, name) {
  return {
    getId: function () { return id; },
    getName: function () { return name; },
    isTrashed: function () { return false; },
  };
}
var DriveApp = {
  getFileById: function (id) {
    var file = __files[id];
    if (!file) throw new Error('No file ' + id);
    return {
      moveTo: function (folder) {
        if (file.owner !== __account) throw new Error('Only the owner can move ' + id);
        file.parent = folder.getId();
        return this;
      },
    };
  },
  getFolderById: function (id) {
    if (!__folders[id]) throw new Error('No folder ' + id);
    return __folder(id, __folders[id]);
  },
  createFolder: function (name) {
    var id = __nextId('folder-');
    __folders[id] = name;
    __folderOwners[id] = __account;
    return __folder(id, name);
  },
  getRootFolder: function () {
    return {
      getFoldersByName: function (name) {
        var found = Object.keys(__folders).filter(function (id) { return __folders[id] === name && __folderOwners[id] === __account; });
        return {
          hasNext: function () { return found.length > 0; },
          next: function () { var id = found.shift(); return __folder(id, __folders[id]); },
        };
      },
    };
  },
};
