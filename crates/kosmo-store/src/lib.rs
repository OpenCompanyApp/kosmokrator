//! Sessions and memories, kept in one SQLite file.
//!
//! A session is its events: they are only ever added, and replaying them
//! restores it. Memories outlive sessions and know where they came from.

mod import;
mod memory;
mod session;

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rusqlite::Connection;

pub use import::{Imported, OldDatabase};
pub use memory::{Memories, Memory, NewMemory, Origin, Scope, kind_name};
pub use session::{Hit, Line, Session, SessionInfo};

const FILE: &str = "sessions.db";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the database failed: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("an entry can't be read: {0}")]
    Format(#[from] serde_json::Error),
    #[error("it was made by a newer version of KosmoKrator")]
    TooNew,
    #[error("there is no session {0}")]
    NoSession(String),
    #[error("this session is open in another KosmoKrator")]
    InUse,
    #[error("there is no memory {0}")]
    NoMemory(i64),
}

pub type Result<T, E = StoreError> = std::result::Result<T, E>;

/// The database. Cheap to clone.
#[derive(Clone)]
pub struct Store {
    connection: Arc<Mutex<Connection>>,
    folder: PathBuf,
}

/// Each step brings the schema one version further.
const MIGRATIONS: [&str; 2] = [
    "
    CREATE TABLE sessions (
        id TEXT PRIMARY KEY,
        project TEXT NOT NULL,
        title TEXT NOT NULL DEFAULT '',
        model TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    CREATE INDEX sessions_by_project ON sessions (project, updated_ms);

    CREATE TABLE events (
        session TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        at_ms INTEGER NOT NULL,
        agent TEXT NOT NULL,
        kind TEXT NOT NULL,
        body TEXT NOT NULL,
        PRIMARY KEY (session, seq)
    ) WITHOUT ROWID;

    CREATE VIRTUAL TABLE texts USING fts5 (
        body, session UNINDEXED, seq UNINDEXED, role UNINDEXED, tokenize = 'unicode61 remove_diacritics 2'
    );

    CREATE TABLE memories (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        scope TEXT NOT NULL,
        owner TEXT NOT NULL,
        kind TEXT NOT NULL,
        title TEXT NOT NULL,
        content TEXT NOT NULL,
        pinned INTEGER NOT NULL DEFAULT 0,
        origin TEXT NOT NULL,
        session TEXT,
        seq INTEGER,
        created_ms INTEGER NOT NULL,
        confirmed_ms INTEGER NOT NULL,
        expires_ms INTEGER,
        superseded_by INTEGER REFERENCES memories (id),
        forgotten_ms INTEGER
    );
    CREATE INDEX memories_by_owner ON memories (scope, owner);
",
    "CREATE TABLE imports (file TEXT PRIMARY KEY, at_ms INTEGER NOT NULL);",
];

impl Store {
    /// Opens or creates the database in this folder.
    pub fn open(folder: &Path) -> Result<Self> {
        create_private_folder(folder)?;
        let file = folder.join(FILE);
        if !file.exists() {
            // Created here, so that nobody else can ever read it.
            let mut options = fs::OpenOptions::new();
            options.write(true).create(true).truncate(false);
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            options.open(&file)?;
        }
        Self::prepare(Connection::open(file)?, folder)
    }

    fn prepare(mut connection: Connection, folder: &Path) -> Result<Self> {
        connection.busy_timeout(Duration::from_secs(10))?;
        connection.pragma_update(None, "journal_mode", "wal")?;
        connection.pragma_update(None, "synchronous", "normal")?;
        connection.pragma_update(None, "foreign_keys", true)?;

        // Taking the lock first keeps two starting programs from doing it both.
        let transaction = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: u32 = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let version = version as usize;
        if version > MIGRATIONS.len() {
            return Err(StoreError::TooNew);
        }
        for step in &MIGRATIONS[version..] {
            transaction.execute_batch(step)?;
        }
        transaction.pragma_update(None, "user_version", MIGRATIONS.len() as u32)?;
        transaction.commit()?;
        Ok(Self { connection: Arc::new(Mutex::new(connection)), folder: folder.to_owned() })
    }

    fn connection(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn create_private_folder(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}
