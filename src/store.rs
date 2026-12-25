//! The clipboard history and settings, in one local SQLite file.

use crate::clip::{Content, Kind, NewClip};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, functions::FunctionFlags, params};
use std::path::Path;

pub const DEFAULT_MAX_ITEMS: usize = 500;

/// A row for the list. The full content is only loaded when it's pasted.
#[derive(Debug, Clone)]
pub struct Entry {
    pub id: i64,
    pub kind: Kind,
    /// The start of the text, or the file paths (one per line).
    pub text: String,
    pub width: u32,
    pub height: u32,
    pub pinned: bool,
    pub used_at: i64,
}

pub struct Store {
    db: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        Store::init(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Store> {
        Store::init(Connection::open_in_memory()?)
    }

    fn init(db: Connection) -> Result<Store> {
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        // Overwrite deleted clips, so a deleted password doesn't linger in the file.
        db.pragma_update(None, "secure_delete", "ON")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS clips (
                 id      INTEGER PRIMARY KEY,
                 kind    INTEGER NOT NULL,
                 hash    TEXT NOT NULL UNIQUE,
                 text    TEXT NOT NULL DEFAULT '',
                 width   INTEGER NOT NULL DEFAULT 0,
                 height  INTEGER NOT NULL DEFAULT 0,
                 pinned  INTEGER NOT NULL DEFAULT 0,
                 used_at INTEGER NOT NULL,
                 seq     INTEGER NOT NULL,
                 thumb   BLOB,
                 html    BLOB,
                 rtf     BLOB,
                 png     BLOB
             );
             CREATE INDEX IF NOT EXISTS clips_order ON clips (pinned DESC, seq DESC);
             CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             PRAGMA user_version = 1;",
        )?;
        // SQLite's own LIKE only ignores case for English letters.
        db.create_scalar_function(
            "contains",
            2,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| {
                let text = ctx.get_raw(0).as_str().unwrap_or_default();
                let needle = ctx.get_raw(1).as_str().unwrap_or_default();
                Ok(text.to_lowercase().contains(needle))
            },
        )?;
        Ok(Store { db })
    }

    /// Adds a clip, or moves it to the top if it's already there, then trims the history.
    pub fn add(&mut self, clip: &NewClip, now: i64) -> Result<()> {
        let max_items = self.max_items();
        let tx = self.db.transaction()?;
        let (kind, text, width, height, thumb, html, rtf, png) = match &clip.content {
            Content::Text { text, html, rtf } => {
                (Kind::Text, text.clone(), 0, 0, None, html.as_ref(), rtf.as_ref(), None)
            }
            Content::Files(files) => (Kind::Files, files.join("\n"), 0, 0, None, None, None, None),
            Content::Image { png, thumb, width, height } => {
                (Kind::Image, String::new(), *width, *height, Some(thumb), None, None, Some(png))
            }
        };
        tx.execute(
            "INSERT INTO clips (kind, hash, text, width, height, used_at, thumb, html, rtf, png, seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                     (SELECT COALESCE(MAX(seq), 0) + 1 FROM clips))
             ON CONFLICT (hash) DO UPDATE SET
                 used_at = excluded.used_at, seq = excluded.seq,
                 html = COALESCE(excluded.html, html), rtf = COALESCE(excluded.rtf, rtf)",
            params![kind as i64, clip.hash, text, width, height, now, thumb, html, rtf, png],
        )?;
        trim(&tx, max_items)?;
        tx.commit()?;
        Ok(())
    }

    /// Pinned clips first, then the newest. An empty search lists everything.
    pub fn list(&self, search: &str, limit: usize) -> Result<Vec<Entry>> {
        let mut statement = self.db.prepare_cached(
            "SELECT id, kind, CASE kind WHEN 0 THEN substr(text, 1, 2000) ELSE text END,
                    width, height, pinned, used_at
             FROM clips
             WHERE ?1 = '' OR contains(CASE kind WHEN 1 THEN 'image' ELSE text END, ?1)
             ORDER BY pinned DESC, seq DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![search.trim().to_lowercase(), limit as i64], |row| {
            Ok(Entry {
                id: row.get(0)?,
                kind: Kind::from_i64(row.get(1)?),
                text: row.get(2)?,
                width: row.get(3)?,
                height: row.get(4)?,
                pinned: row.get(5)?,
                used_at: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn thumb(&self, id: i64) -> Result<Option<Vec<u8>>> {
        Ok(self
            .db
            .query_row("SELECT thumb FROM clips WHERE id = ?1", [id], |row| row.get(0))
            .optional()?
            .flatten())
    }

    pub fn content(&self, id: i64) -> Result<Option<Content>> {
        Ok(self
            .db
            .query_row(
                "SELECT kind, text, html, rtf, png, thumb, width, height FROM clips WHERE id = ?1",
                [id],
                |row| {
                    let text: String = row.get(1)?;
                    Ok(match Kind::from_i64(row.get(0)?) {
                        Kind::Text => Content::Text { text, html: row.get(2)?, rtf: row.get(3)? },
                        Kind::Files => Content::Files(text.lines().map(String::from).collect()),
                        Kind::Image => Content::Image {
                            png: row.get(4)?,
                            thumb: row.get(5)?,
                            width: row.get(6)?,
                            height: row.get(7)?,
                        },
                    })
                },
            )
            .optional()?)
    }

    pub fn toggle_pin(&self, id: i64) -> Result<()> {
        self.db.execute("UPDATE clips SET pinned = NOT pinned WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn delete(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM clips WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Removes everything except pinned clips.
    pub fn clear(&self) -> Result<()> {
        self.db.execute("DELETE FROM clips WHERE pinned = 0", [])?;
        self.db.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    pub fn max_items(&self) -> usize {
        self.setting("max_items").and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_MAX_ITEMS)
    }

    pub fn set_max_items(&self, max_items: usize) -> Result<()> {
        self.set_setting("max_items", &max_items.to_string())?;
        trim(&self.db, max_items)
    }

    pub fn setting(&self, key: &str) -> Option<String> {
        self.db
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| row.get(0))
            .ok()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }
}

/// Pinned clips don't count towards the limit and are never trimmed.
fn trim(db: &Connection, max_items: usize) -> Result<()> {
    db.execute(
        "DELETE FROM clips WHERE pinned = 0 AND id NOT IN
             (SELECT id FROM clips WHERE pinned = 0 ORDER BY seq DESC LIMIT ?1)",
        [max_items as i64],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::RawClip;

    fn clip(text: &str) -> NewClip {
        NewClip::from_raw(RawClip::Text { text: text.into(), html: None, rtf: None }).unwrap().unwrap()
    }

    fn with(texts: &[&str]) -> Store {
        let mut store = Store::in_memory().unwrap();
        for text in texts {
            store.add(&clip(text), 100).unwrap();
        }
        store
    }

    fn texts(store: &Store, search: &str) -> Vec<String> {
        store.list(search, 100).unwrap().into_iter().map(|e| e.text).collect()
    }

    #[test]
    fn newest_first_and_repeats_move_to_the_top() {
        let store = with(&["one", "two", "three", "one"]);
        assert_eq!(texts(&store, ""), ["one", "three", "two"]);
    }

    #[test]
    fn search_ignores_case_in_any_language_and_treats_symbols_literally() {
        let store = with(&["Hello World", "ÉCOLE", "100% sure", "مرحبا بالعالم"]);
        assert_eq!(texts(&store, "hello"), ["Hello World"]);
        assert_eq!(texts(&store, "école"), ["ÉCOLE"]);
        assert_eq!(texts(&store, "%"), ["100% sure"]);
        assert_eq!(texts(&store, "بالعالم"), ["مرحبا بالعالم"]);
        assert!(texts(&store, "missing").is_empty());
    }

    #[test]
    fn pinned_clips_stay_on_top_and_survive_trimming_and_clearing() {
        let mut store = with(&["keep", "a", "b", "c"]);
        let keep = store.list("keep", 1).unwrap()[0].id;
        store.toggle_pin(keep).unwrap();
        store.set_max_items(2).unwrap();
        assert_eq!(texts(&store, ""), ["keep", "c", "b"]);
        store.add(&clip("d"), 100).unwrap();
        assert_eq!(texts(&store, ""), ["keep", "d", "c"]);
        store.clear().unwrap();
        assert_eq!(texts(&store, ""), ["keep"]);
        store.delete(keep).unwrap();
        assert!(texts(&store, "").is_empty());
    }

    #[test]
    fn content_comes_back_unchanged() {
        let mut store = Store::in_memory().unwrap();
        let rich = RawClip::Text {
            text: "bold\r\nline".into(),
            html: Some(b"<b>bold</b>".to_vec()),
            rtf: Some(b"{\\rtf1}".to_vec()),
        };
        let files = RawClip::Files(vec!["C:\\a.txt".into(), "C:\\b.txt".into()]);
        for raw in [rich, files] {
            let clip = NewClip::from_raw(raw).unwrap().unwrap();
            store.add(&clip, 1).unwrap();
            let id = store.list("", 1).unwrap()[0].id;
            assert_eq!(store.content(id).unwrap().unwrap(), clip.content);
        }
    }

    #[test]
    fn history_and_settings_survive_a_restart() {
        let path = std::env::temp_dir().join(format!("rustclip-test-{}.db", std::process::id()));
        {
            let mut store = Store::open(&path).unwrap();
            store.add(&clip("saved"), 1).unwrap();
            store.set_setting("hotkey", "2").unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(texts(&store, ""), ["saved"]);
        assert_eq!(store.setting("hotkey").as_deref(), Some("2"));
        drop(store);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }
}
