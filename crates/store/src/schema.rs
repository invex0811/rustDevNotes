//! Schema migrations. The applied version lives in `PRAGMA user_version`;
//! each entry of [`MIGRATIONS`] moves the database one version up.

use rusqlite::Connection;

use crate::StoreError;

/// Migration `i` takes the database from version `i` to `i + 1`.
/// Never edit a released entry; append a new one instead.
pub const MIGRATIONS: &[&str] = &[
    // 1: initial schema. Note and label columns mirror the Google Sheets format.
    r"
    CREATE TABLE notes (
        id          TEXT PRIMARY KEY NOT NULL,
        project_id  TEXT,
        title       TEXT NOT NULL DEFAULT '',
        body        TEXT NOT NULL DEFAULT '',
        status      TEXT NOT NULL DEFAULT 'new',
        labels      TEXT NOT NULL DEFAULT '[]',
        color       TEXT NOT NULL DEFAULT 'default',
        pinned      INTEGER NOT NULL DEFAULT 0,
        archived    INTEGER NOT NULL DEFAULT 0,
        deleted     INTEGER NOT NULL DEFAULT 0,
        solution    TEXT NOT NULL DEFAULT '',
        source      TEXT NOT NULL DEFAULT 'user',
        review      TEXT NOT NULL DEFAULT '',
        created_at  TEXT NOT NULL,
        updated_at  TEXT NOT NULL
    );
    CREATE INDEX notes_project ON notes(project_id);

    -- Only the user's own labels; `key` is the lowercased name.
    CREATE TABLE labels (
        key         TEXT PRIMARY KEY NOT NULL,
        name        TEXT NOT NULL,
        color       TEXT NOT NULL,
        created_at  TEXT NOT NULL
    );

    -- `spreadsheet_id` is empty for a project without a spreadsheet.
    CREATE TABLE projects (
        id              TEXT PRIMARY KEY NOT NULL,
        name            TEXT NOT NULL,
        spreadsheet_id  TEXT NOT NULL DEFAULT '',
        role            TEXT NOT NULL DEFAULT 'owner',
        sort_order      INTEGER NOT NULL DEFAULT 0,
        added_at        TEXT NOT NULL,
        removed         INTEGER NOT NULL DEFAULT 0
    );

    CREATE TABLE meta (
        key    TEXT PRIMARY KEY NOT NULL,
        value  TEXT NOT NULL
    );

    -- Changes waiting to be sent to Google Sheets.
    CREATE TABLE outbox (
        id               INTEGER PRIMARY KEY AUTOINCREMENT,
        entity           TEXT NOT NULL,
        entity_id        TEXT NOT NULL,
        payload          TEXT NOT NULL,
        attempts         INTEGER NOT NULL DEFAULT 0,
        next_attempt_at  TEXT NOT NULL,
        created_at       TEXT NOT NULL
    );
    CREATE INDEX outbox_entity ON outbox(entity, entity_id);

    INSERT INTO meta(key, value) VALUES ('schema_version', '1');
    ",
    // 2: the owner shared the project ("Поделиться"); the script keeps it in
    // the `shared` column of the projects sheet.
    r"
    ALTER TABLE projects ADD COLUMN shared INTEGER NOT NULL DEFAULT 0;
    ",
];

pub fn current_version(conn: &Connection) -> Result<u32, StoreError> {
    Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

/// Applies the migrations the database has not seen yet, each in its own
/// transaction together with the version bump.
pub fn migrate(conn: &mut Connection) -> Result<u32, StoreError> {
    let latest = u32::try_from(MIGRATIONS.len()).unwrap_or(u32::MAX);
    let found = current_version(conn)?;
    if found > latest {
        return Err(StoreError::TooNew {
            found,
            supported: latest,
        });
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(found as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        let version = u32::try_from(index + 1).unwrap_or(u32::MAX);
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
    }
    current_version(conn)
}
