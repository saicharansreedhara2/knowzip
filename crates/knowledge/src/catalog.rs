use std::path::Path;

use std::collections::BTreeMap;

use rusqlite::{config::DbConfig, params, Connection, OpenFlags};
use tempfile::NamedTempFile;

use crate::{Chunk, Location, INDEX_VERSION};

#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    #[error("catalog database error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("catalog I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("archive error: {0}")]
    Archive(#[from] knowzip_archive::Error),
    #[error("catalog index version {found} is not supported (expected {expected})")]
    IndexVersion { found: u32, expected: u32 },
    #[error("catalog is malformed: {0}")]
    Malformed(String),
}

#[derive(Debug, Clone)]
pub struct FileRecord<'a> {
    pub path: &'a str,
    pub sha256: &'a str,
    pub size: u64,
    pub kind: &'a str,
    /// "indexed", "empty" (readable but has no text), "unsupported", or "failed"
    pub status: &'a str,
    pub detail: Option<&'a str>,
}

/// SQLite catalog: files, chunks, and an FTS5 index over chunk text.
pub struct Catalog {
    conn: Connection,
    _tmp: Option<NamedTempFile>,
}

const SCHEMA: &str = "
CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE files(
  id INTEGER PRIMARY KEY, path TEXT UNIQUE NOT NULL, sha256 TEXT NOT NULL,
  size INTEGER NOT NULL, kind TEXT NOT NULL, status TEXT NOT NULL, detail TEXT);
CREATE TABLE chunks(
  id INTEGER PRIMARY KEY, file_id INTEGER NOT NULL REFERENCES files(id),
  ordinal INTEGER NOT NULL, location TEXT NOT NULL, heading TEXT,
  text TEXT NOT NULL, hash TEXT NOT NULL,
  byte_start INTEGER NOT NULL, byte_end INTEGER NOT NULL);
CREATE INDEX chunks_file ON chunks(file_id, ordinal);
CREATE TABLE summaries(
  file_id INTEGER PRIMARY KEY REFERENCES files(id), title TEXT, summary TEXT NOT NULL,
  outline TEXT NOT NULL, words INTEGER NOT NULL);
CREATE TABLE entities(
  id INTEGER PRIMARY KEY, kind TEXT NOT NULL, value TEXT NOT NULL, norm TEXT NOT NULL,
  UNIQUE(kind, norm));
CREATE INDEX entities_norm ON entities(norm);
CREATE TABLE mentions(
  entity_id INTEGER NOT NULL REFERENCES entities(id), chunk_id INTEGER NOT NULL REFERENCES chunks(id),
  byte_start INTEGER NOT NULL, byte_end INTEGER NOT NULL);
CREATE INDEX mentions_entity ON mentions(entity_id);
CREATE INDEX mentions_chunk ON mentions(chunk_id);
CREATE TABLE relations(
  id INTEGER PRIMARY KEY, subject_id INTEGER NOT NULL REFERENCES entities(id), predicate TEXT NOT NULL,
  object_id INTEGER REFERENCES entities(id), object_text TEXT NOT NULL,
  chunk_id INTEGER NOT NULL REFERENCES chunks(id), evidence TEXT NOT NULL, basis TEXT NOT NULL);
CREATE INDEX relations_subject ON relations(subject_id);
CREATE INDEX relations_object ON relations(object_id);
CREATE VIRTUAL TABLE chunks_fts USING fts5(
  text, heading, content='chunks', content_rowid='id',
  tokenize='unicode61 remove_diacritics 2');
";

impl Catalog {
    /// Create a new catalog file (must not already hold a database).
    pub fn create(path: &Path) -> Result<Self, CatalogError> {
        let conn = Connection::open(path)?;
        conn.execute_batch(SCHEMA)?;
        conn.execute(
            "INSERT INTO meta VALUES('index_version', ?1)",
            [INDEX_VERSION.to_string()],
        )?;
        Ok(Self { conn, _tmp: None })
    }

    /// Open an existing catalog read-only. The file is treated as hostile: its
    /// structure must be exactly the schema KnowZIP writes, and the connection
    /// runs in SQLite's defensive modes.
    pub fn open(path: &Path) -> Result<Self, CatalogError> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Self::harden(&conn)?;
        Self::check_version(&conn)?;
        Ok(Self { conn, _tmp: None })
    }

    /// Largest catalog accepted from an archive.
    pub const MAX_CATALOG_BYTES: u64 = 2 << 30;

    /// Extract the catalog from a KnowZIP archive into a temp file and open it.
    pub fn open_from_archive(
        archive: &Path,
        limits: &knowzip_archive::Limits,
    ) -> Result<Self, CatalogError> {
        let _ = limits;
        let tmp = NamedTempFile::new()?;
        knowzip_archive::extract_entry_to(archive, crate::CATALOG_PATH, tmp.path(), Self::MAX_CATALOG_BYTES)?;
        let conn = Connection::open_with_flags(tmp.path(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Self::harden(&conn)?;
        Self::check_version(&conn)?;
        Ok(Self { conn, _tmp: Some(tmp) })
    }

    /// Make the connection safe for a file an attacker may have crafted, then
    /// require the schema to be exactly ours. This runs before any query, so a
    /// hostile view, trigger or generated column is never executed (a view
    /// named `chunks` with an infinite recursive query would otherwise hang
    /// the first search).
    fn harden(conn: &Connection) -> Result<(), CatalogError> {
        conn.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA query_only = ON; PRAGMA cell_size_check = ON;")?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        let found = schema_objects(conn).map_err(|e| CatalogError::Malformed(format!("unreadable schema: {e}")))?;
        let reference = Connection::open_in_memory()?;
        reference.execute_batch(SCHEMA)?;
        let want = schema_objects(&reference)?;
        if found != want {
            let extra: Vec<&str> = found.keys().filter(|k| !want.contains_key(*k)).map(|k| k.1.as_str()).collect();
            let missing: Vec<&str> = want.keys().filter(|k| !found.contains_key(*k)).map(|k| k.1.as_str()).collect();
            let changed: Vec<&str> = want.iter().filter(|(k, v)| found.get(*k).is_some_and(|f| f != *v)).map(|(k, _)| k.1.as_str()).collect();
            return Err(CatalogError::Malformed(format!("catalog schema is not the KnowZIP schema (unexpected: {extra:?}, missing: {missing:?}, altered: {changed:?})")));
        }
        Ok(())
    }

    fn check_version(conn: &Connection) -> Result<(), CatalogError> {
        let v: String = conn
            .query_row("SELECT value FROM meta WHERE key='index_version'", [], |r| r.get(0))
            .map_err(|e| CatalogError::Malformed(e.to_string()))?;
        let found: u32 = v.parse().map_err(|_| CatalogError::Malformed("index_version".into()))?;
        if found != INDEX_VERSION {
            return Err(CatalogError::IndexVersion { found, expected: INDEX_VERSION });
        }
        Ok(())
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn begin(&self) -> Result<(), CatalogError> {
        self.conn.execute_batch("BEGIN")?;
        Ok(())
    }

    pub fn insert_file(&self, f: &FileRecord) -> Result<i64, CatalogError> {
        self.conn.execute(
            "INSERT INTO files(path, sha256, size, kind, status, detail) VALUES(?1,?2,?3,?4,?5,?6)",
            params![f.path, f.sha256, f.size as i64, f.kind, f.status, f.detail],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_chunk(
        &self,
        file_id: i64,
        ordinal: u32,
        location: &Location,
        heading: Option<&str>,
        text: &str,
        hash: &str,
        byte_start: u64,
        byte_end: u64,
    ) -> Result<i64, CatalogError> {
        let loc = serde_json::to_string(location).expect("location serializes");
        self.conn.execute(
            "INSERT INTO chunks(file_id, ordinal, location, heading, text, hash, byte_start, byte_end)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![file_id, ordinal, loc, heading, text, hash, byte_start as i64, byte_end as i64],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Commit, rebuild the FTS index, and compact so the file can be shipped.
    pub fn finish(&self) -> Result<(), CatalogError> {
        self.conn.execute_batch("COMMIT")?;
        self.conn.execute_batch(
            "INSERT INTO chunks_fts(chunks_fts) VALUES('rebuild');
             INSERT INTO chunks_fts(chunks_fts) VALUES('optimize');
             VACUUM;",
        )?;
        Ok(())
    }

    // ----------------------------------------------- summaries and knowledge

    pub fn set_summary(&self, file_id: i64, title: Option<&str>, summary: &str, outline: &[String], words: usize) -> Result<(), CatalogError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO summaries(file_id, title, summary, outline, words) VALUES(?1,?2,?3,?4,?5)",
            params![file_id, title, summary, serde_json::to_string(outline).expect("outline serializes"), words as i64],
        )?;
        Ok(())
    }

    /// Insert the entity if new and return its id. `norm` is the matching key.
    pub fn entity(&self, kind: &str, value: &str, norm: &str) -> Result<i64, CatalogError> {
        self.conn.execute("INSERT OR IGNORE INTO entities(kind, value, norm) VALUES(?1,?2,?3)", params![kind, value, norm])?;
        Ok(self.conn.query_row("SELECT id FROM entities WHERE kind=?1 AND norm=?2", params![kind, norm], |r| r.get(0))?)
    }

    pub fn add_mention(&self, entity_id: i64, chunk_id: i64, byte_start: usize, byte_end: usize) -> Result<(), CatalogError> {
        self.conn.execute("INSERT INTO mentions(entity_id, chunk_id, byte_start, byte_end) VALUES(?1,?2,?3,?4)", params![entity_id, chunk_id, byte_start as i64, byte_end as i64])?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_relation(&self, subject: i64, predicate: &str, object: Option<i64>, object_text: &str, chunk_id: i64, evidence: &str, basis: &str) -> Result<(), CatalogError> {
        self.conn.execute(
            "INSERT INTO relations(subject_id, predicate, object_id, object_text, chunk_id, evidence, basis) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![subject, predicate, object, object_text, chunk_id, evidence, basis],
        )?;
        Ok(())
    }

    pub fn entity_count(&self) -> Result<usize, CatalogError> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM entities", [], |r| r.get::<_, i64>(0))? as usize)
    }

    pub fn relation_count(&self) -> Result<usize, CatalogError> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM relations", [], |r| r.get::<_, i64>(0))? as usize)
    }

    pub fn summary_for_path(&self, path: &str) -> Result<Option<FileSummary>, CatalogError> {
        let mut st = self.conn.prepare(
            "SELECT f.path, s.title, s.summary, s.outline, s.words FROM summaries s JOIN files f ON f.id = s.file_id WHERE f.path = ?1",
        )?;
        let mut rows = st.query([path])?;
        match rows.next()? {
            Some(r) => Ok(Some(summary_row(r)?)),
            None => Ok(None),
        }
    }

    pub fn summaries(&self) -> Result<Vec<FileSummary>, CatalogError> {
        let mut st = self.conn.prepare("SELECT f.path, s.title, s.summary, s.outline, s.words FROM summaries s JOIN files f ON f.id = s.file_id ORDER BY f.path")?;
        let mut rows = st.query([])?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            out.push(summary_row(r)?);
        }
        Ok(out)
    }

    pub fn chunk_count(&self) -> Result<usize, CatalogError> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get::<_, i64>(0))? as usize)
    }

    /// Chunks of the same file within `radius` positions of `id` (inclusive,
    /// in document order). Used to expand a hit with its surrounding text.
    pub fn neighbors(&self, id: i64, radius: u32) -> Result<Vec<Chunk>, CatalogError> {
        let mut st = self.conn.prepare(
            "SELECT c.id, f.path, c.location, c.heading, c.text, c.hash, c.byte_start, c.byte_end
             FROM chunks c JOIN files f ON f.id = c.file_id
             WHERE c.file_id = (SELECT file_id FROM chunks WHERE id = ?1)
               AND c.ordinal BETWEEN (SELECT ordinal FROM chunks WHERE id = ?1) - ?2
                                 AND (SELECT ordinal FROM chunks WHERE id = ?1) + ?2
             ORDER BY c.ordinal",
        )?;
        let mut rows = st.query(params![id, radius])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            out.push(row_to_chunk(r)?);
        }
        Ok(out)
    }

    pub fn get_chunk(&self, id: i64) -> Result<Option<Chunk>, CatalogError> {
        let mut st = self.conn.prepare(
            "SELECT c.id, f.path, c.location, c.heading, c.text, c.hash, c.byte_start, c.byte_end
             FROM chunks c JOIN files f ON f.id = c.file_id WHERE c.id = ?1",
        )?;
        let mut rows = st.query([id])?;
        match rows.next()? {
            Some(r) => Ok(Some(row_to_chunk(r)?)),
            None => Ok(None),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSummary {
    pub path: String,
    pub title: Option<String>,
    pub summary: String,
    pub outline: Vec<String>,
    pub words: usize,
}

fn summary_row(r: &rusqlite::Row<'_>) -> Result<FileSummary, CatalogError> {
    let outline: String = r.get(3)?;
    Ok(FileSummary {
        path: r.get(0)?,
        title: r.get(1)?,
        summary: r.get(2)?,
        outline: serde_json::from_str(&outline).map_err(|e| CatalogError::Malformed(e.to_string()))?,
        words: r.get::<_, i64>(4)? as usize,
    })
}

/// (type, name) -> definition, for every schema object. FTS5's shadow tables
/// are compared by name only: their definitions belong to the SQLite version.
fn schema_objects(conn: &Connection) -> rusqlite::Result<BTreeMap<(String, String), Option<String>>> {
    let mut st = conn.prepare("SELECT type, name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\'")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))?;
    let mut out = BTreeMap::new();
    for row in rows {
        let (ty, name, sql) = row?;
        let shadow = name.starts_with("chunks_fts_");
        out.insert((ty, name), if shadow { None } else { sql.map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")) });
    }
    Ok(out)
}

pub fn row_to_chunk(r: &rusqlite::Row<'_>) -> Result<Chunk, CatalogError> {
    let loc: String = r.get(2)?;
    Ok(Chunk {
        id: r.get(0)?,
        path: r.get(1)?,
        location: serde_json::from_str(&loc).map_err(|e| CatalogError::Malformed(e.to_string()))?,
        heading: r.get(3)?,
        text: r.get(4)?,
        hash: r.get(5)?,
        byte_start: r.get::<_, i64>(6)? as u64,
        byte_end: r.get::<_, i64>(7)? as u64,
    })
}
