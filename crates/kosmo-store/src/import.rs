//! Takes over what the PHP version kept, without changing its database.

use std::{collections::BTreeMap, path::Path};

use kosmo_agent::{AgentEvent, AgentId, Envelope, FactKind, SegmentReason};
use kosmo_llm::{AssistantMessage, Message, ToolCall, ToolResult};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params};
use serde_json::Value;

use crate::{
    Origin, Result, Scope, Store,
    memory::kind_name,
    now,
    session::{add_event, title},
};

/// The database of the PHP version, opened only to read.
pub struct OldDatabase {
    connection: Connection,
    file: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Imported {
    pub sessions: usize,
    pub memories: usize,
}

/// Older versions wrote some times as seconds and others as text.
macro_rules! milliseconds {
    ($column:literal) => {
        concat!("CAST(iif(instr(", $column, ", '-') > 0, unixepoch(", $column, "), ", $column, ") * 1000 AS INTEGER)")
    };
}

impl OldDatabase {
    pub fn open(file: &Path) -> Result<Self> {
        let connection = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        // Fails here when it is something else.
        connection.query_row("SELECT count(*) FROM sessions, messages, settings WHERE 0", [], |_| Ok(()))?;
        Ok(Self { connection, file: file.to_string_lossy().into_owned() })
    }

    /// The settings that were kept in the database, keys among them.
    pub fn settings(&self) -> Result<BTreeMap<String, String>> {
        let mut query = self.connection.prepare("SELECT key, value FROM settings WHERE scope = 'global'")?;
        let rows = query.query_map([], |row| Ok((text(row, 0)?, text(row, 1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn messages(&self, session: &str) -> Result<Vec<(i64, Message)>> {
        let mut query = self.connection.prepare_cached(concat!(
            "SELECT role, content, tool_calls, tool_results, coalesce(",
            milliseconds!("created_at"),
            ", 0) FROM messages WHERE session_id = ?1 AND compacted = 0 ORDER BY id"
        ))?;
        let mut rows = query.query([session])?;
        let mut messages = Vec::new();
        while let Some(row) = rows.next()? {
            let content = text(row, 1)?;
            let message = match text(row, 0)?.as_str() {
                "user" => Message::User { text: content },
                "system" => Message::Notice { text: content },
                "assistant" => {
                    let tool_calls = entries(&text(row, 2)?).iter().map(call).collect();
                    Message::Assistant(AssistantMessage { text: content, tool_calls, ..Default::default() })
                }
                "tool_result" => {
                    Message::ToolResults { results: entries(&text(row, 3)?).into_iter().map(result).collect() }
                }
                _ => continue,
            };
            messages.push((row.get(4)?, message));
        }
        Ok(tidy(messages))
    }
}

impl Store {
    /// Whether this database was taken over before, or that failed.
    pub fn knows_import(&self, old: &Path) -> Result<bool> {
        let query = "SELECT 1 FROM imports WHERE file = ?1";
        let found = self.connection().query_row(query, [old.to_string_lossy()], |_| Ok(())).optional()?;
        Ok(found.is_some())
    }

    /// Doesn't try this database again on its own.
    pub fn remember_import(&self, old: &Path) -> Result<()> {
        remember(&self.connection(), &old.to_string_lossy())
    }

    /// Adds the sessions and memories that are not here yet.
    pub fn import(&self, old: &OldDatabase) -> Result<Imported> {
        let mut connection = self.connection();
        let transaction = connection.transaction()?;
        let imported = Imported {
            sessions: import_sessions(&transaction, old)?,
            memories: import_memories(&transaction, &old.connection)?,
        };
        remember(&transaction, &old.file)?;
        transaction.commit()?;
        Ok(imported)
    }
}

fn remember(connection: &Connection, file: &str) -> Result<()> {
    connection.execute("INSERT OR REPLACE INTO imports (file, at_ms) VALUES (?1, ?2)", params![file, now()])?;
    Ok(())
}

fn import_sessions(new: &Connection, old: &OldDatabase) -> Result<usize> {
    let mut query = old.connection.prepare(concat!(
        "SELECT id, project, title, model, coalesce(",
        milliseconds!("created_at"),
        ", 0), coalesce(",
        milliseconds!("updated_at"),
        ", 0) FROM sessions"
    ))?;
    let mut rows = query.query([])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let old_id = text(row, 0)?;
        let messages = old.messages(&old_id)?;
        if messages.is_empty() {
            continue;
        }
        let id = new_id(&old_id);
        let (created, updated): (i64, i64) = (row.get(4)?, row.get(5)?);
        let added = new.execute(
            "INSERT OR IGNORE INTO sessions (id, project, title, model, created_ms, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, text(row, 1)?, title(&text(row, 2)?), text(row, 3)?, created, updated],
        )?;
        if added == 0 {
            continue;
        }
        let start = AgentEvent::SegmentStarted {
            reason: SegmentReason::Started,
            system: String::new(),
            tools: Vec::new(),
            messages: Vec::new(),
        };
        let events = messages.into_iter().map(|(at, message)| (at, AgentEvent::Appended { message, source: None }));
        for (seq, (at, event)) in (1..).zip([(created, start)].into_iter().chain(events)) {
            let envelope = Envelope { seq, at_ms: at.max(0).cast_unsigned(), agent: AgentId::main(), event };
            add_event(new, &id, &envelope)?;
        }
        new.execute("UPDATE sessions SET updated_ms = ?2 WHERE id = ?1", params![id, updated])?;
        count += 1;
    }
    Ok(count)
}

/// Ids are typed by hand, so they have no dashes any more.
fn new_id(old: &str) -> String {
    old.replace('-', "")
}

fn import_memories(new: &Connection, old: &Connection) -> Result<usize> {
    let has = |column: &str| {
        old.query_row("SELECT count(*) FROM pragma_table_info('memories') WHERE name = ?1", [column], |row| {
            row.get::<_, i64>(0)
        })
        .map(|count| count > 0)
    };
    // The first versions had less.
    let pinned = if has("memory_class")? { "pinned OR memory_class = 'priority'" } else { "0" };
    let expires = if has("expires_at")? { milliseconds!("expires_at") } else { "NULL" };
    let mut query = old.prepare(&format!(
        "SELECT * FROM (
            SELECT project, type, title, content, session_id, {pinned}, {expires} AS expires,
                   coalesce({}, 0), coalesce({}, 0) AS updated
            FROM memories WHERE type != 'compaction'
         ) WHERE expires IS NULL OR expires > ?1 ORDER BY updated DESC",
        milliseconds!("created_at"),
        milliseconds!("updated_at"),
    ))?;
    let mut rows = query.query([now()])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let (project, kind) = (text(row, 0)?, text(row, 1)?);
        let kind = [FactKind::User, FactKind::Decision]
            .into_iter()
            .find(|known| kind_name(*known) == kind)
            .unwrap_or(FactKind::Project);
        let scope = if project.is_empty() { Scope::User } else { Scope::of(kind) };
        // Of those with the same title the newest counts, unless there is a newer one here.
        count += new.execute(
            "INSERT INTO memories (scope, owner, kind, title, content, session, pinned, expires_ms, created_ms,
                                   confirmed_ms, origin)
             SELECT ?1, ?2, ?3, ?4, ?5, (SELECT id FROM sessions WHERE id = ?6), ?7, ?8, ?9, ?10, ?11
             WHERE NOT EXISTS (
                SELECT 1 FROM memories WHERE scope = ?1 AND owner = ?2 AND title = ?4 COLLATE NOCASE
             )",
            params![
                scope.as_str(),
                if scope == Scope::User { "" } else { &project },
                kind_name(kind),
                text(row, 2)?.trim(),
                text(row, 3)?.trim(),
                new_id(&text(row, 4)?),
                row.get::<_, bool>(5)?,
                row.get::<_, Option<i64>>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                Origin::Imported.as_str(),
            ],
        )?;
    }
    Ok(count)
}

/// Whatever is there, as text.
fn text(row: &Row<'_>, column: usize) -> rusqlite::Result<String> {
    use rusqlite::types::ValueRef;
    Ok(match row.get_ref(column)? {
        ValueRef::Null => String::new(),
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => String::from_utf8_lossy(bytes).into_owned(),
    })
}

fn entries(json: &str) -> Vec<Value> {
    serde_json::from_str(json).unwrap_or_default()
}

fn call(entry: &Value) -> ToolCall {
    // PHP can't tell an empty object from an empty list.
    let arguments = Some(entry["arguments"].clone()).filter(Value::is_object);
    ToolCall {
        id: entry["id"].as_str().unwrap_or_default().to_owned(),
        name: entry["name"].as_str().unwrap_or_default().to_owned(),
        arguments: arguments.unwrap_or_else(|| Value::Object(Default::default())),
    }
}

fn result(entry: Value) -> ToolResult {
    let output = match &entry["result"] {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    ToolResult {
        call_id: entry["toolCallId"].as_str().unwrap_or_default().to_owned(),
        name: entry["toolName"].as_str().unwrap_or_default().to_owned(),
        output,
        is_error: false,
    }
}

/// Puts messages into an order that models accept: summaries first, and every tool call followed by its result.
fn tidy(messages: Vec<(i64, Message)>) -> Vec<(i64, Message)> {
    // A summary was added after the messages that it doesn't cover.
    let (summaries, messages): (Vec<_>, Vec<_>) =
        messages.into_iter().partition(|(_, message)| matches!(message, Message::Notice { .. }));
    let mut tidy: Vec<_> = summaries.into_iter().filter(|(_, message)| !is_empty(message)).collect();
    let mut messages = messages.into_iter().peekable();
    while let Some((at, message)) = messages.next() {
        // Results without a call belong to what was summarized.
        if is_empty(&message) || matches!(message, Message::ToolResults { .. }) {
            continue;
        }
        let calls = if let Message::Assistant(message) = &message { message.tool_calls.clone() } else { Vec::new() };
        tidy.push((at, message));
        let (mut found, mut last) = (Vec::new(), at);
        while let Some((at, Message::ToolResults { results })) =
            messages.next_if(|(_, message)| matches!(message, Message::ToolResults { .. }))
        {
            found.extend(results);
            last = at;
        }
        if calls.is_empty() {
            continue;
        }
        let results = calls.into_iter().map(|call| match found.iter().position(|result| result.call_id == call.id) {
            Some(position) => ToolResult { name: call.name, ..found.remove(position) },
            None => ToolResult {
                call_id: call.id,
                name: call.name,
                output: "There is no record of the result.".to_owned(),
                is_error: true,
            },
        });
        tidy.push((last, Message::ToolResults { results: results.collect() }));
    }
    tidy
}

fn is_empty(message: &Message) -> bool {
    match message {
        Message::User { text } | Message::Notice { text } => text.trim().is_empty(),
        Message::Assistant(message) => message.text.trim().is_empty() && message.tool_calls.is_empty(),
        Message::ToolResults { results } => results.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use kosmo_agent::Conversation;
    use serde_json::json;

    use super::*;

    /// Written by the PHP version, see tests/old/make.php.
    const OLD: &str = include_str!("../tests/old/old.sql");

    fn world() -> (tempfile::TempDir, Store, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("kosmo.db");
        Connection::open(&file).unwrap().execute_batch(OLD).unwrap();
        let store = Store::open(&folder.path().join("new")).unwrap();
        (folder, store, file)
    }

    #[test]
    fn sessions_go_on_where_they_were() {
        let (_folder, store, file) = world();
        assert!(!store.knows_import(&file).unwrap());
        let old = OldDatabase::open(&file).unwrap();
        assert_eq!(store.import(&old).unwrap(), Imported { sessions: 2, memories: 5 });
        assert!(store.knows_import(&file).unwrap());

        let mut sessions = store.sessions(Some(Path::new("/project")), 9).unwrap();
        sessions.sort_by(|a, b| b.title.cmp(&a.title));
        assert_eq!(sessions.iter().map(|session| session.title.as_str()).collect::<Vec<_>>(), ["two", "Parser"]);
        assert_eq!((sessions[1].model.as_str(), sessions[1].updated_ms), ("GLM-5.1", 1_797_976_507_544));

        let (_session, events) = store.resume_session("21f1255f-3809").unwrap();
        assert_eq!(events[1].at_ms, 1_797_976_507_000);
        let messages = Conversation::replay(&events, &AgentId::main()).messages;
        assert_eq!(messages[0], Message::user("Fix the parser\nplease"));
        let Message::Assistant(message) = &messages[1] else { panic!("{messages:?}") };
        assert_eq!((message.text.as_str(), &message.tool_calls[1].arguments), ("Let me look.", &json!({})));
        let Message::ToolResults { results } = &messages[2] else { panic!("{messages:?}") };
        assert_eq!((results[0].output.as_str(), results[1].output.as_str()), ("<?php // Größe\n", "{\"open\":2}"));
        let Message::ToolResults { results } = &messages[6] else { panic!("{messages:?}") };
        assert!(results[0].call_id == "call_3" && results[0].is_error, "a result was never written");
        assert_eq!(messages.len(), 7);
        assert_eq!(store.search("parser fixed", None, 9).unwrap().len(), 1);

        let (_session, events) = store.resume_session("3f72aa").unwrap();
        let messages = Conversation::replay(&events, &AgentId::main()).messages;
        assert_eq!(messages[0], Message::notice("The user asked for one."), "the summary goes first");
        assert_eq!((messages.len(), &messages[3]), (4, &Message::user("three")));
    }

    #[test]
    fn memories_keep_their_age() {
        let (_folder, store, file) = world();
        let old = OldDatabase::open(&file).unwrap();
        store.import(&old).unwrap();
        let mut memories = store.memories(Path::new("/project")).all().unwrap();
        memories.sort_by(|a, b| a.title.cmp(&b.title));
        let seen = memories.iter().map(|memory| (memory.title.as_str(), memory.content.as_str(), memory.pinned));
        let expected = [
            ("Build", "Use make", false),
            ("Everywhere", "Applies to all projects", false),
            ("Later", "Still true", false),
            ("No ORM", "Plain SQL", true),
            ("Tea", "Likes tea", true),
        ];
        assert_eq!(seen.collect::<Vec<_>>(), expected);
        assert!(memories.iter().all(|memory| memory.origin == Origin::Imported));
        assert_eq!((memories[0].created_ms, memories[0].confirmed_ms), (1_767_319_445_000, 1_797_976_507_000));
        assert!(memories[0].session.is_some() && memories[2].expires_ms.is_some());
        assert_eq!(store.memories(Path::new("/other")).all().unwrap().len(), 2);

        // What was forgotten in the meantime doesn't come back.
        store.memories(Path::new("/project")).forget(memories[0].id).unwrap();
        assert_eq!(store.import(&old).unwrap(), Imported::default());
        assert_eq!(store.memories(Path::new("/project")).all().unwrap().len(), 4);
    }

    #[test]
    fn older_and_broken_databases() {
        let (folder, store, _) = world();
        let file = folder.path().join("first.db");
        let first = "CREATE TABLE settings (scope, key, value);
            CREATE TABLE sessions (id, project, title, model, created_at, updated_at);
            CREATE TABLE messages (id, session_id, role, content, tool_calls, tool_results, compacted, created_at);
            CREATE TABLE memories (id, project, session_id, type, title, content, created_at, updated_at);
            INSERT INTO sessions VALUES ('ab', NULL, NULL, NULL, NULL, NULL);
            INSERT INTO messages VALUES (1, 'ab', 'tool_result', NULL, NULL, '[{\"toolCallId\": \"gone\"}]', 0, NULL),
                (2, 'ab', 'user', x'68ff', '{', NULL, 0, 'soon'), (3, 'ab', 'other', 'x', NULL, NULL, 0, NULL);
            INSERT INTO memories VALUES (1, '/p', NULL, 'project', 'A', 'b', NULL, NULL);";
        Connection::open(&file).unwrap().execute_batch(first).unwrap();
        let imported = store.import(&OldDatabase::open(&file).unwrap()).unwrap();
        assert_eq!(imported, Imported { sessions: 1, memories: 1 });
        let (_, lines) = store.read("ab", 0, 9).unwrap();
        assert_eq!(lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>(), ["h\u{fffd}"]);

        std::fs::write(&file, "not a database").unwrap();
        assert!(OldDatabase::open(&file).is_err());
        assert!(OldDatabase::open(&folder.path().join("missing.db")).is_err());
    }

    #[test]
    fn nothing_changes_in_the_old_file() {
        let (_folder, store, file) = world();
        let before = std::fs::read(&file).unwrap();
        store.import(&OldDatabase::open(&file).unwrap()).unwrap();
        assert!(before == std::fs::read(&file).unwrap());
    }
}
