//! Local dictionary and on-demand DeepL translation for selected English text.
pub mod deepl;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use windows::Win32::UI::WindowsAndMessaging::WM_APP;

pub const WM_TRANSLATE_SELECTION: u32 = WM_APP + 5;
const DICTIONARY_FILENAME: &str = "ejdict.sqlite3";
pub const VOCABULARY_FILENAME: &str = "vocabulary.sqlite3";
const DICTIONARY_ID: u32 = 0x57424431;

thread_local! {
    // The connection and SQLite page cache do not exist until the first lookup.
    static DICTIONARY: RefCell<Option<Connection>> = const { RefCell::new(None) };
}

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    word: String,
    gloss: String,
}

#[derive(Debug, PartialEq)]
pub enum Selection {
    Word(String),
    Passage,
}

pub fn selection(text: &str) -> Option<Selection> {
    let trimmed = text.trim();
    if trimmed.contains(char::is_whitespace) {
        return trimmed.bytes().any(|b| b.is_ascii_alphabetic())
            .then_some(Selection::Passage);
    }
    prepare_term(trimmed).map(Selection::Word)
}

fn prepare_term(selection: &str) -> Option<String> {
    // Avoid allocating for long/raw selections; never accept a pasted paragraph.
    if selection.len() > 240 {
        return None;
    }
    let inner = selection.trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\''
                    | '‘'
                    | '’'
                    | '“'
                    | '”'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '<'
                    | '>'
                    | '!'
                    | '?'
                    | ','
                    | ':'
                    | ';'
            )
    });
    let trimmed = inner.trim_end_matches('.');
    let inner = if trimmed.contains('.') {
        inner
    } else {
        trimmed
    };
    let mut result = String::with_capacity(inner.len());
    for word in inner.split_whitespace() {
        if !result.is_empty() {
            result.push(' ');
        }
        for ch in word.chars() {
            match ch {
                'A'..='Z' | 'a'..='z' | '.' | '-' | '\'' => result.push(ch),
                '’' => result.push('\''),
                _ => return None,
            }
        }
    }
    if !result.starts_with(|c: char| c.is_ascii_alphabetic()) || result.len() > 80 {
        return None;
    }
    Some(result)
}

fn open_dictionary(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA cache_size=-256;")?;
    let app_id: u32 = db.query_row("PRAGMA application_id", [], |row| row.get(0))?;
    let version: u32 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if app_id != DICTIONARY_ID || version != 1 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(db)
}

fn query(db: &Connection, term: &str) -> rusqlite::Result<Option<Entry>> {
    let read_row = |r: &rusqlite::Row<'_>| {
        Ok(Entry {
            word: r.get(0)?,
            gloss: r.get(1)?,
        })
    };
    // Preserve case-sensitive rows like US/us if the original spelling exists.
    let mut exact =
        db.prepare_cached("SELECT term, substr(gloss,1,1400) FROM entries WHERE term=?1")?;
    let result = exact.query_row([term], read_row).optional()?;
    if result.is_some() {
        return Ok(result);
    }
    let mut folded = db.prepare_cached(
        "SELECT term, substr(gloss,1,1400) FROM entries WHERE term=?1 COLLATE NOCASE LIMIT 1",
    )?;
    folded.query_row([term], read_row).optional()
}

fn inflections(term: &str) -> Vec<String> {
    if term.len() < 4 || !term.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Vec::new();
    }
    let mut options = Vec::with_capacity(4);
    let lower = term.to_ascii_lowercase();
    let mut push = |s: &str| {
        if s.len() >= 2 && s != lower && !options.iter().any(|opt| opt == s) {
            options.push(s.to_string());
        }
    };
    let mut singular = false;
    if let Some(root) = lower
        .strip_suffix("ies")
        .or_else(|| lower.strip_suffix("ied"))
    {
        if root.len() >= 2 {
            push(&format!("{root}y"));
            singular = true;
        }
    }
    if let Some(stem) = lower
        .strip_suffix("ing")
        .or_else(|| lower.strip_suffix("ed"))
    {
        if stem.len() >= 2 {
            if let [.., prev, last] = stem.as_bytes() {
                if prev == last
                    && matches!(
                        *last,
                        b'b' | b'd' | b'g' | b'l' | b'm' | b'n' | b'p' | b'r' | b't'
                    )
                {
                    push(&stem[..stem.len() - 1]);
                }
            }
            push(stem);
            push(&format!("{stem}e"));
        }
    } else if !singular {
        if let Some(root) = lower.strip_suffix("es") {
            if ["ch", "sh", "ss", "x", "z"]
                .iter()
                .any(|suffix| root.ends_with(suffix))
            {
                push(root);
            }
        }
        if !lower.ends_with("ss") {
            if let Some(root) = lower.strip_suffix('s') {
                push(root);
            }
        }
    }
    options
}

fn lookup(db: &Connection, term: &str) -> rusqlite::Result<Option<Entry>> {
    if let Some(exact) = query(db, term)? {
        return Ok(Some(exact));
    }
    for candidate in inflections(term) {
        if let Some(entry) = query(db, &candidate)? {
            return Ok(Some(entry));
        }
    }
    Ok(None)
}

fn lookup_local(term: &str) -> rusqlite::Result<Option<Entry>> {
    DICTIONARY.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let mut path = std::env::current_exe()
                .map_err(|_| rusqlite::Error::InvalidPath(PathBuf::from(DICTIONARY_FILENAME)))?;
            path.set_file_name(DICTIONARY_FILENAME);
            *slot = Some(open_dictionary(&path)?);
        }
        lookup(slot.as_ref().expect("first lookup opens dictionary"), term)
    })
}

fn save_word(path: &Path, term: &str, entry: &Entry) -> rusqlite::Result<bool> {
    // Open only after the user explicitly confirms; don't keep a write handle alive.
    let db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_millis(250))?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF;
         CREATE TABLE IF NOT EXISTS words(
             selected TEXT NOT NULL,
             headword TEXT NOT NULL,
             gloss TEXT NOT NULL,
             saved_unix INTEGER NOT NULL,
             PRIMARY KEY(selected, headword)
         ) WITHOUT ROWID;",
    )?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    Ok(db.execute(
        "INSERT INTO words(selected,headword,gloss,saved_unix) VALUES(?1,?2,?3,?4)
         ON CONFLICT(selected,headword) DO NOTHING",
        params![term, entry.word, entry.gloss, now],
    )? != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguish_dictionary_words_from_passages() {
        assert_eq!(selection("  “Can’t” "), Some(Selection::Word("Can't".into())));
        assert_eq!(selection("apple.\r\n"), Some(Selection::Word("apple".into())));
        for s in ["blue sky", "one, two", "line 1!\r\nline 2.", "one\ttwo", &"test ".repeat(400)] {
            assert_eq!(selection(s), Some(Selection::Passage));
        }
        for s in ["", "  ", "猫 です", "123 456"] {
            assert_eq!(selection(s), None);
        }
    }

    #[test]
    fn selectable_words_and_phrases_only() {
        assert_eq!(prepare_term(" \t“Can’t”\n").as_deref(), Some("Can't"));
        assert_eq!(
            prepare_term("   break\t even.").as_deref(),
            Some("break even")
        );
        assert_eq!(prepare_term("U.S.").as_deref(), Some("U.S."));
        assert_eq!(prepare_term("a").as_deref(), Some("a"));
        assert_eq!(prepare_term("猫"), None);
        assert_eq!(prepare_term("can't \u{0000}"), None);
        assert_eq!(prepare_term(""), None);
        assert_eq!(prepare_term(&"a".repeat(81)), None);
        assert_eq!(prepare_term("one, two"), None);
    }

    #[test]
    fn shipped_dictionary_exact_variants_and_misses() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join(DICTIONARY_FILENAME);
        let conn = open_dictionary(&p).unwrap();
        assert!(conn.is_readonly("main").unwrap());
        assert!(
            lookup(&conn, "apple")
                .unwrap()
                .unwrap()
                .gloss
                .contains("リンゴ")
        );
        assert_eq!(lookup(&conn, "US").unwrap().unwrap().word, "US");
        assert_eq!(lookup(&conn, "us").unwrap().unwrap().word, "us");
        assert_eq!(lookup(&conn, "taperringly").unwrap(), None);
        assert!(lookup(&conn, "zzqplzzq").unwrap().is_none());
        assert!(query(&conn, "taper").unwrap().is_some());
        let fixture = Connection::open_in_memory().unwrap();
        fixture.execute_batch("CREATE TABLE entries(term TEXT PRIMARY KEY, gloss TEXT);
             INSERT INTO entries VALUES ('skip','跳ぶ'), ('study','勉強する'), ('box','箱'), ('taper','先細になる');").unwrap();
        for (selected, headword) in [
            ("skipping", "skip"),
            ("studied", "study"),
            ("boxes", "box"),
            ("tapered", "taper"),
        ] {
            assert_eq!(lookup(&fixture, selected).unwrap().unwrap().word, headword);
        }
        assert!(open_dictionary(&p.with_extension("absent")).is_err());
    }

    #[test]
    fn save_is_opt_in_and_idempotent() {
        let p = std::env::temp_dir().join(format!(
            "wolfb-vocab-test-{}-native.sqlite3",
            std::process::id()
        ));
        assert!(!p.exists());
        let entry = Entry {
            word: "apple".into(),
            gloss: "リンゴ".into(),
        };
        assert!(save_word(&p, "apples", &entry).unwrap());
        assert!(!save_word(&p, "apples", &entry).unwrap());
        {
            let db = Connection::open(&p).unwrap();
            let row: (String, String, String) = db
                .query_row("SELECT selected, headword, gloss FROM words", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .unwrap();
            assert_eq!(row, ("apples".into(), "apple".into(), "リンゴ".into()));
            assert_eq!(
                db.query_row("SELECT COUNT(*) FROM words", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                1
            );
        }
        std::fs::remove_file(p).unwrap();
    }
}
