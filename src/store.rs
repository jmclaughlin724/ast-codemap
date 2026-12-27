use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
    types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef},
};

use crate::{facts::ImportKind, repo::Lang};

pub const SCHEMA_VERSION: u32 = 12;
const BUSY_TIMEOUT_SECS: u64 = 30;

pub fn acquire_file_lock(path: &Path) -> Result<std::fs::File> {
    let file =
        std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let timeout = Duration::from_secs(BUSY_TIMEOUT_SECS);
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                if start.elapsed() >= timeout {
                    bail!(
                        "timed out after {}s waiting for {}",
                        BUSY_TIMEOUT_SECS,
                        path.display()
                    );
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(std::fs::TryLockError::Error(error)) => {
                return Err(error).with_context(|| format!("locking {}", path.display()));
            }
        }
    }
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(BUSY_TIMEOUT_SECS))?;
        let mut store = Store { conn };
        let journal: String = store
            .conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .context("reading journal_mode")?;
        if journal != "wal" || store.user_version()? != SCHEMA_VERSION {
            store.initialize(path)?;
        }
        store
            .conn
            .pragma_update(None, "synchronous", "NORMAL")
            .context("setting synchronous = NORMAL")?;
        store
            .conn
            .pragma_update(None, "foreign_keys", "ON")
            .context("setting foreign_keys = ON")?;
        Ok(store)
    }

    pub fn open_readonly(path: &Path) -> Result<Option<Store>> {
        if !path.is_file() {
            return Ok(None);
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        match open_readonly_attempt(path, flags) {
            Ok(store) => Ok(store),
            Err(err) if is_readonly_or_cannot_open(&err) => {
                if has_non_empty_wal(path)? {
                    return Ok(None);
                }
                let uri = immutable_file_uri(path)?;
                let uri_flags = flags | OpenFlags::SQLITE_OPEN_URI;
                open_readonly_attempt(&uri, uri_flags)
                    .with_context(|| format!("opening {} read-only immutable", path.display()))
            }
            Err(err) => Err(err).with_context(|| format!("opening {} read-only", path.display())),
        }
    }

    pub fn open_snapshot(path: &Path) -> Result<Store> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let store = open_readonly_attempt(path, flags)
            .with_context(|| format!("opening {} read-only", path.display()))?
            .with_context(|| {
                format!(
                    "{} does not hold index schema {SCHEMA_VERSION}",
                    path.display()
                )
            })?;
        store
            .conn
            .execute_batch("BEGIN")
            .context("starting the snapshot read transaction")?;
        store
            .conn
            .query_row("SELECT count(*) FROM sqlite_schema", [], |r| {
                r.get::<_, i64>(0)
            })
            .context("pinning the snapshot")?;
        Ok(store)
    }

    fn initialize(&mut self, path: &Path) -> Result<()> {
        let lock_path = path.with_extension("lock");
        let _lock = acquire_file_lock(&lock_path)?;
        let journal: String = self
            .conn
            .pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))
            .context("setting journal_mode = WAL")?;
        if !journal.eq_ignore_ascii_case("wal") {
            bail!(
                "{} stays in journal mode {journal:?}: SQLite could not switch it to WAL, which the index needs so a hook can compare the index before and after its sync; keep the index on a local file system",
                path.display()
            );
        }
        self.write(|tx| {
            match tx.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))? {
                0 => {
                    tx.execute_batch(include_str!("schema.sql"))?;
                    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                    Ok(())
                }
                SCHEMA_VERSION => Ok(()),
                other => bail!(
                    "{} has schema version {other}, expected {SCHEMA_VERSION}",
                    path.display()
                ),
            }
        })
        .context("creating the index schema")
    }

    fn user_version(&self) -> Result<u32> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn write<T>(&mut self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }
}

fn open_readonly_attempt(
    path: impl AsRef<Path>,
    flags: OpenFlags,
) -> rusqlite::Result<Option<Store>> {
    let conn = Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(std::time::Duration::from_secs(BUSY_TIMEOUT_SECS))?;
    let store = Store { conn };
    let version: u32 = store
        .conn
        .pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version != SCHEMA_VERSION {
        return Ok(None);
    }
    Ok(Some(store))
}

fn is_readonly_or_cannot_open(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(inner, _)
            if matches!(inner.code, ErrorCode::ReadOnly | ErrorCode::CannotOpen)
    )
}

fn has_non_empty_wal(path: &Path) -> Result<bool> {
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    match std::fs::metadata(&wal) {
        Ok(m) => Ok(m.len() > 0),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => {
            Err(err).with_context(|| format!("reading metadata of {}", Path::new(&wal).display()))
        }
    }
}

fn immutable_file_uri(path: &Path) -> Result<String> {
    let raw = path
        .to_str()
        .with_context(|| format!("{} is not valid UTF-8", path.display()))?;
    let normalized = raw.replace('\\', "/");
    let mut encoded = String::with_capacity(normalized.len() + 32);
    encoded.push_str("file:");
    if !normalized.starts_with('/') {
        encoded.push('/');
    }
    for ch in normalized.chars() {
        match ch {
            '%' => encoded.push_str("%25"),
            '?' => encoded.push_str("%3F"),
            '#' => encoded.push_str("%23"),
            other => encoded.push(other),
        }
    }
    encoded.push_str("?mode=ro&immutable=1");
    Ok(encoded)
}

const FINDING_PREFIX: &str = "/finding/";
const FINDING_RECEIPTS: &str = "finding_receipts";

pub(crate) fn finding_key(conn: &Connection, path: &str, identity: &str) -> Result<String> {
    let content: Option<String> = conn
        .query_row(
            "SELECT lower(hex(hash)) FROM files WHERE path = ?1",
            [path],
            |row| row.get(0),
        )
        .optional()?;
    Ok(format!(
        "{FINDING_PREFIX}{}/{identity}",
        content.unwrap_or_default()
    ))
}

fn finding_identity(key: &str) -> Option<&str> {
    let (_, identity) = key.strip_prefix(FINDING_PREFIX)?.split_once('/')?;
    Some(identity)
}

pub(crate) fn delivered_findings(
    store: &mut Store,
    context: &str,
    live: &BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    let (kept, resolved): (BTreeSet<_>, BTreeSet<_>) = store
        .conn()
        .prepare("SELECT path FROM hook_seen WHERE session_id = ?1 AND path GLOB ?2")?
        .query_map([context, &format!("{FINDING_PREFIX}*")], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .partition(|key| finding_identity(key).is_some_and(|id| live.contains(id)));
    if !resolved.is_empty() {
        store.write(|tx| {
            for key in &resolved {
                tx.execute(
                    "DELETE FROM hook_seen WHERE session_id = ?1 AND path = ?2",
                    [context, key],
                )?;
            }
            Ok(())
        })?;
    }
    Ok(kept)
}

pub(crate) fn retire_resolved_deliveries(
    tx: &Transaction<'_>,
    before: &BTreeMap<String, Vec<String>>,
    after: &BTreeMap<String, Vec<String>>,
) -> Result<()> {
    let mut resolved: HashSet<_> = before.values().flatten().map(String::as_str).collect();
    for id in after.values().flatten() {
        resolved.remove(id.as_str());
    }
    if resolved.is_empty() {
        return Ok(());
    }
    let mut stale = Vec::new();
    let mut stmt = tx.prepare("SELECT rowid, path FROM hook_seen WHERE path GLOB ?1")?;
    let mut rows = stmt.query([format!("{FINDING_PREFIX}*")])?;
    while let Some(row) = rows.next()? {
        if finding_identity(&row.get::<_, String>(1)?).is_some_and(|id| resolved.contains(id)) {
            stale.push(row.get::<_, i64>(0)?);
        }
    }
    if !stale.is_empty() {
        tx.execute(
            "DELETE FROM hook_seen WHERE rowid IN (SELECT value FROM json_each(?1))",
            [serde_json::to_string(&stale)?],
        )?;
    }
    Ok(())
}

pub(crate) fn load_finding_receipts(
    conn: &Connection,
    receipts: &mut BTreeMap<String, ([u8; 32], String, String)>,
) -> Result<()> {
    match get_meta(conn, FINDING_RECEIPTS)? {
        Some(json) => {
            *receipts = serde_json::from_str(&json).context("reading finding receipts")?
        }
        None => receipts.clear(),
    }
    Ok(())
}

pub(crate) fn save_finding_receipts(
    tx: &Transaction<'_>,
    receipts: &BTreeMap<String, ([u8; 32], String, String)>,
) -> Result<()> {
    if receipts.is_empty() {
        delete_meta(tx, FINDING_RECEIPTS)
    } else {
        set_meta(tx, FINDING_RECEIPTS, &serde_json::to_string(receipts)?)
    }
}

pub fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

pub fn set_meta(tx: &Transaction<'_>, key: &str, value: &str) -> Result<()> {
    tx.execute("INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [key, value])?;
    Ok(())
}

pub fn delete_meta(tx: &Transaction<'_>, key: &str) -> Result<()> {
    tx.execute("DELETE FROM meta WHERE key = ?1", [key])?;
    Ok(())
}

impl ToSql for ImportKind {
    fn to_sql(&self, a: Assign<'_>) -> rusqlite::Result<()> {
        <&'static str>::from(self).to_sql(a)
    }
}

impl FromSql for ImportKind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        value
            .as_str()?
            .parse()
            .map_err(|e| FromSqlError::Other(Box::new(e)))
    }
}

impl ToSql for Lang {
    fn to_sql(&self, a: Assign<'_>) -> rusqlite::Result<()> {
        <&'static str>::from(self).to_sql(a)
    }
}

impl FromSql for Lang {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        value
            .as_str()?
            .parse()
            .map_err(|e| FromSqlError::Other(Box::new(e)))
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Result;

    use super::{Store, get_meta, set_meta};
    use crate::{facts::ImportKind, repo::Lang};
    use anyhow::bail;
    use strum::IntoEnumIterator;

    #[test]
    fn docs_edge_kinds_are_current() -> Result<()> {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/_generated/_edge-kinds.md");
        let kinds = |load_time: bool| {
            ImportKind::iter()
                .filter(|kind| kind.is_load_time() == load_time)
                .map(|kind| format!("`{kind}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let expected = format!(
            "An edge's `kind` is one of these. Load-time kinds, which can form an import cycle: {}. Other kinds, which cannot: {}.\n",
            kinds(true),
            kinds(false)
        );
        match std::fs::read_to_string(&path) {
            Ok(text) if text == expected => return Ok(()),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if std::env::var_os("CODEMAP_UPDATE_DOCS").is_none() {
            bail!(
                "stale {}. Run CODEMAP_UPDATE_DOCS=1 cargo test --lib --locked docs_edge_kinds_are_current",
                path.display()
            );
        }
        std::fs::create_dir_all(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/_generated"),
        )?;
        std::fs::write(path, expected)?;
        Ok(())
    }

    #[test]
    fn open_creates_schema_and_round_trips_enums() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(&dir.path().join("i.sqlite3"))?;
        store.write(|tx| {
            tx.execute(
                "INSERT INTO files(path, lang, mtime_ns, size, hash, parsed) VALUES ('a.ts', ?1, 0, 0, x'00', 1)",
                [Lang::TypeScript],
            )?;
            tx.execute(
                "INSERT INTO imports(src, specifier, target, kind, line, external) VALUES (1, './b', 'b.ts', ?1, 1, 0)",
                [ImportKind::Type],
            )?;
            set_meta(tx, "k", "v")?;
            Ok(())
        })?;
        let (lang, kind): (Lang, ImportKind) = store.conn().query_row(
            "SELECT f.lang, i.kind FROM files f JOIN imports i ON i.src = f.id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if (lang, kind) != (Lang::TypeScript, ImportKind::Type) {
            bail!("unexpected (lang, kind): {:?}", (lang, kind));
        }
        if get_meta(store.conn(), "k")?.as_deref() != Some("v") {
            bail!("unexpected meta k");
        }
        drop(store);
        let store = Store::open(&dir.path().join("i.sqlite3"))?;
        if get_meta(store.conn(), "k")?.as_deref() != Some("v") {
            bail!("reopened store lost meta k");
        }
        Ok(())
    }

    #[test]
    fn open_refuses_an_index_that_cannot_switch_to_wal() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir()?;
        let db = dir.path().join("i.sqlite3");
        rusqlite::Connection::open(&db)?.execute_batch("CREATE TABLE seed(x)")?;
        std::fs::File::create(dir.path().join("i.lock"))?;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555))?;
        let opened = Store::open(&db);
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))?;
        match opened {
            Ok(_) => bail!("an index that cannot use WAL opened without it"),
            Err(err) if format!("{err:#}").contains("WAL") => Ok(()),
            Err(err) => bail!("the error does not name WAL: {err:#}"),
        }
    }

    #[test]
    fn trigram_fts_matches_camel_case_substrings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(&dir.path().join("i.sqlite3"))?;
        store.write(|tx| {
            tx.execute(
                "INSERT INTO files(path, lang, mtime_ns, size, hash, parsed) VALUES ('a.ts', 'typescript', 0, 0, x'00', 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO symbols(file_id, name, kind, line, end_line, exported, signature) VALUES (1, 'handleAuthRequest', 'function', 1, 1, 1, '')",
                [],
            )?;
            Ok(())
        })?;
        let n: i64 = store.conn().query_row(
            "SELECT count(*) FROM symbols_fts WHERE symbols_fts MATCH '\"Auth\"'",
            [],
            |r| r.get(0),
        )?;
        if n != 1 {
            bail!("expected 1 FTS hit, got {n}");
        }
        Ok(())
    }
}
