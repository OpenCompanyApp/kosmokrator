use std::{
    fs::{self, File, TryLockError},
    path::Path,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use kosmo_agent::{AgentEvent, Envelope, InputSource, Recorder};
use kosmo_llm::Message;
use rusqlite::{Connection, Row, params};

use crate::{Memories, NewMemory, Origin, Result, Scope, Store, StoreError, create_private_folder, now};

/// An open session. It records what happens; only one program can have it open.
pub struct Session {
    store: Store,
    id: String,
    project: String,
    model: Mutex<String>,
    /// Whether it is in the database. A session nobody used leaves no trace.
    exists: AtomicBool,
    /// Released when the session is closed, also after a crash.
    _lock: File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub project: String,
    /// The start of the first message.
    pub title: String,
    pub model: String,
    pub created_ms: i64,
    pub updated_ms: i64,
}

/// A place in an earlier conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub session: String,
    pub title: String,
    pub seq: u64,
    pub role: String,
    pub at_ms: i64,
    /// The text around what was found.
    pub excerpt: String,
}

/// Something that was said in a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub seq: u64,
    pub at_ms: i64,
    pub role: String,
    pub text: String,
}

const COLUMNS: &str = "id, project, title, model, created_ms, updated_ms";

fn info(row: &Row<'_>) -> rusqlite::Result<SessionInfo> {
    Ok(SessionInfo {
        id: row.get(0)?,
        project: row.get(1)?,
        title: row.get(2)?,
        model: row.get(3)?,
        created_ms: row.get(4)?,
        updated_ms: row.get(5)?,
    })
}

impl Store {
    pub fn start_session(&self, project: &Path, model: &str) -> Result<Session> {
        let random: i64 = self.connection().query_row("SELECT random()", [], |row| row.get(0))?;
        // Sorts by time and is unique enough; short enough to type.
        let id = format!("{:x}{:04x}", now(), random & 0xffff);
        Ok(Session {
            store: self.clone(),
            _lock: self.lock(&id)?,
            id,
            project: project.to_string_lossy().into_owned(),
            model: Mutex::new(model.to_owned()),
            exists: AtomicBool::new(false),
        })
    }

    /// Opens a session to go on with it, and returns everything that happened.
    /// The beginning of an id is enough when it is clear.
    pub fn resume_session(&self, id: &str) -> Result<(Session, Vec<Envelope>)> {
        let info = self.find_session(id)?;
        let lock = self.lock(&info.id)?;
        let events = self.events(&info.id)?;
        let session = Session {
            store: self.clone(),
            id: info.id,
            project: info.project,
            model: Mutex::new(info.model),
            exists: AtomicBool::new(true),
            _lock: lock,
        };
        Ok((session, events))
    }

    pub fn find_session(&self, id: &str) -> Result<SessionInfo> {
        let missing = || StoreError::NoSession(id.to_owned());
        // The PHP version wrote its ids with dashes.
        let id = id.replace('-', "");
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(missing());
        }
        let connection = self.connection();
        let mut query = connection.prepare(&format!("SELECT {COLUMNS} FROM sessions WHERE id GLOB ?1 LIMIT 2"))?;
        let mut found = query.query_map([format!("{id}*")], info)?.collect::<rusqlite::Result<Vec<_>>>()?;
        if found.len() == 1 { found.pop().ok_or_else(missing) } else { Err(missing()) }
    }

    /// The most recent sessions, of one project or of all.
    pub fn sessions(&self, project: Option<&Path>, limit: usize) -> Result<Vec<SessionInfo>> {
        let connection = self.connection();
        let mut query = connection.prepare(&format!(
            "SELECT {COLUMNS} FROM sessions WHERE ?1 IS NULL OR project = ?1 ORDER BY updated_ms DESC LIMIT ?2"
        ))?;
        let project = project.map(|project| project.to_string_lossy());
        let rows = query.query_map(params![project, limit as i64], info)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_session(&self, id: &str) -> Result<()> {
        let info = self.find_session(id)?;
        let _lock = self.lock(&info.id)?;
        let mut connection = self.connection();
        let transaction = connection.transaction()?;
        transaction.execute("DELETE FROM texts WHERE session = ?1", [&info.id])?;
        transaction.execute("DELETE FROM sessions WHERE id = ?1", [&info.id])?;
        transaction.commit()?;
        Ok(())
    }

    fn events(&self, id: &str) -> Result<Vec<Envelope>> {
        let connection = self.connection();
        let mut query = connection.prepare("SELECT body FROM events WHERE session = ?1 ORDER BY seq")?;
        let bodies = query.query_map([id], |row| row.get::<_, String>(0))?;
        bodies.map(|body| Ok(serde_json::from_str(&body?)?)).collect()
    }

    /// Finds words in what users and agents wrote. The best matches come first.
    pub fn search(&self, words: &str, project: Option<&Path>, limit: usize) -> Result<Vec<Hit>> {
        // Quoted, so that nothing in it has a special meaning.
        let expression = words
            .split(|c: char| c.is_whitespace() || c == '"')
            .filter(|word| word.chars().any(char::is_alphanumeric))
            .map(|word| format!("\"{word}\"*"))
            .collect::<Vec<_>>()
            .join(" ");
        if expression.is_empty() {
            return Ok(Vec::new());
        }
        let connection = self.connection();
        let mut query = connection.prepare(
            "SELECT texts.session, sessions.title, texts.seq, texts.role, events.at_ms,
                    snippet(texts, 0, '', '', ' … ', 40)
             FROM texts
             JOIN sessions ON sessions.id = texts.session
             JOIN events ON events.session = texts.session AND events.seq = texts.seq
             WHERE texts MATCH ?1 AND (?2 IS NULL OR sessions.project = ?2)
             ORDER BY rank LIMIT ?3",
        )?;
        let project = project.map(|project| project.to_string_lossy());
        let rows = query.query_map(params![expression, project, limit as i64], |row| {
            Ok(Hit {
                session: row.get(0)?,
                title: row.get(1)?,
                seq: row.get::<_, i64>(2)?.cast_unsigned(),
                role: row.get(3)?,
                at_ms: row.get(4)?,
                excerpt: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What the user wrote in a project, the latest last.
    pub fn prompts(&self, project: &Path, limit: usize) -> Result<Vec<String>> {
        let connection = self.connection();
        let mut query = connection.prepare(
            "SELECT texts.body FROM texts
             JOIN sessions ON sessions.id = texts.session
             JOIN events ON events.session = texts.session AND events.seq = texts.seq
             WHERE texts.role = 'user' AND events.agent = 'main' AND sessions.project = ?1
             ORDER BY texts.rowid DESC LIMIT ?2",
        )?;
        let rows = query.query_map(params![project.to_string_lossy(), limit as i64], |row| row.get(0))?;
        let mut prompts = rows.collect::<rusqlite::Result<Vec<String>>>()?;
        prompts.reverse();
        Ok(prompts)
    }

    /// What was said in a session, starting at an event.
    pub fn read(&self, id: &str, from: u64, limit: usize) -> Result<(SessionInfo, Vec<Line>)> {
        let info = self.find_session(id)?;
        let connection = self.connection();
        let mut query = connection
            .prepare("SELECT body FROM events WHERE session = ?1 AND seq >= ?2 AND kind = 'appended' ORDER BY seq")?;
        let mut rows = query.query(params![info.id, from.cast_signed()])?;
        let mut lines = Vec::new();
        while let Some(row) = rows.next()?
            && lines.len() < limit
        {
            let envelope: Envelope = serde_json::from_str(&row.get::<_, String>(0)?)?;
            if let Some((role, text)) = spoken(&envelope.event) {
                let at_ms = envelope.at_ms.cast_signed();
                lines.push(Line { seq: envelope.seq, at_ms, role: role.to_owned(), text: text.to_owned() });
            }
        }
        Ok((info, lines))
    }

    /// Whether somebody has this session open right now.
    pub fn is_open(&self, id: &str) -> bool {
        matches!(self.lock(id), Err(StoreError::InUse))
    }

    fn lock(&self, id: &str) -> Result<File> {
        let folder = self.folder.join("locks");
        create_private_folder(&folder)?;
        let file = File::options().write(true).create(true).truncate(false).open(folder.join(id))?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => Err(StoreError::InUse),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }
}

impl Session {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The memories of the project this session belongs to.
    pub fn memories(&self) -> Memories {
        self.store.memories(Path::new(&self.project))
    }

    /// Remembers which model the session goes on with.
    pub fn set_model(&self, model: &str) -> Result<()> {
        model.clone_into(&mut self.model.lock().unwrap_or_else(PoisonError::into_inner));
        self.store.connection().execute("UPDATE sessions SET model = ?2 WHERE id = ?1", [&self.id, model])?;
        Ok(())
    }

    fn add(&self, envelope: &Envelope) -> Result<()> {
        let mut connection = self.store.connection();
        let transaction = connection.transaction()?;
        let at_ms = envelope.at_ms.cast_signed();
        if !self.exists.load(Ordering::Relaxed) {
            transaction.execute(
                "INSERT INTO sessions (id, project, model, created_ms, updated_ms) VALUES (?1, ?2, ?3, ?4, ?4)",
                params![self.id, self.project, *self.model.lock().unwrap_or_else(PoisonError::into_inner), at_ms],
            )?;
        }
        self.add_to(&transaction, envelope)?;
        transaction.commit()?;
        self.exists.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn add_to(&self, connection: &Connection, envelope: &Envelope) -> Result<()> {
        add_event(connection, &self.id, envelope)?;
        if let AgentEvent::Learned { facts } = &envelope.event {
            for fact in facts {
                let memory = NewMemory {
                    origin: Origin::Summary,
                    session: Some((self.id.clone(), envelope.seq)),
                    ..NewMemory::new(Scope::of(fact.kind), fact.kind, &fact.title, &fact.content)
                };
                self.memories().save_with(connection, &memory)?;
            }
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.store.folder.join("locks").join(&self.id));
    }
}

impl Recorder for Session {
    fn record(&self, envelope: &Envelope) -> Result<(), String> {
        self.add(envelope).map_err(|error| error.to_string())
    }
}

/// Writes an event and what can be searched of it.
pub(crate) fn add_event(connection: &Connection, session: &str, envelope: &Envelope) -> Result<()> {
    let body = serde_json::to_value(envelope)?;
    let (seq, at_ms) = (envelope.seq.cast_signed(), envelope.at_ms.cast_signed());
    connection
        .prepare_cached("INSERT INTO events (session, seq, at_ms, agent, kind, body) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?
        .execute(params![
            session,
            seq,
            at_ms,
            envelope.agent.as_str(),
            body["type"].as_str().unwrap_or_default(),
            body.to_string(),
        ])?;
    connection.prepare_cached("UPDATE sessions SET updated_ms = ?2 WHERE id = ?1")?.execute(params![session, at_ms])?;

    if let Some((role, text)) = spoken(&envelope.event) {
        connection
            .prepare_cached("INSERT INTO texts (body, session, seq, role) VALUES (?1, ?2, ?3, ?4)")?
            .execute(params![text, session, seq, role])?;
    }
    if let AgentEvent::Appended { message: Message::User { text }, source } = &envelope.event
        && !matches!(source, Some(InputSource::Agent(_)))
    {
        connection
            .prepare_cached("UPDATE sessions SET title = ?2 WHERE id = ?1 AND title = ''")?
            .execute(params![session, title(text)])?;
    }
    Ok(())
}

/// What a person would call the conversation; the rest is machinery.
fn spoken(event: &AgentEvent) -> Option<(&'static str, &str)> {
    match event {
        AgentEvent::Appended { message: Message::User { text }, .. } => Some(("user", text)),
        AgentEvent::Appended { message: Message::Assistant(message), .. } if !message.text.trim().is_empty() => {
            Some(("agent", &message.text))
        }
        _ => None,
    }
}

pub(crate) fn title(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let mut title: String = line.chars().take(80).collect();
    if title.len() < line.len() {
        title.push('…');
    }
    title
}

#[cfg(test)]
mod tests {
    use kosmo_agent::{AgentId, Conversation, EventBus, Fact, FactKind, SegmentReason};
    use kosmo_llm::AssistantMessage;
    use std::sync::Arc;

    use super::*;

    fn say(bus: &EventBus, message: Message) {
        bus.emit(&AgentId::main(), AgentEvent::Appended { message, source: None });
    }

    fn agent(text: &str) -> Message {
        Message::Assistant(AssistantMessage { text: text.into(), ..Default::default() })
    }

    #[test]
    fn sessions_come_back_as_they_were() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        let project = Path::new("/project");
        drop(store.start_session(project, "m").unwrap());
        assert_eq!(store.sessions(None, 9).unwrap(), [], "an unused session leaves nothing");

        let session = Arc::new(store.start_session(project, "m").unwrap());
        let id = session.id().to_owned();
        let bus = EventBus::recording(session.clone(), 0);
        let segment = AgentEvent::SegmentStarted {
            reason: SegmentReason::Started,
            system: "sys".into(),
            tools: Vec::new(),
            messages: Vec::new(),
        };
        bus.emit(&AgentId::main(), segment);
        say(&bus, Message::user("\nFix the Größe parser\nplease"));
        bus.emit(&AgentId::main(), AgentEvent::TextDelta { text: "not kept".into() });
        say(&bus, agent("The parser is fixed."));
        assert!(matches!(store.resume_session(&id), Err(StoreError::InUse)));
        drop((bus, session));

        let (session, events) = store.resume_session(&id[..id.len() - 2]).unwrap();
        assert_eq!(events.iter().map(|event| event.seq).collect::<Vec<_>>(), [1, 2, 4]);
        let conversation = Conversation::replay(&events, &AgentId::main());
        assert_eq!((conversation.system.as_str(), conversation.messages.len()), ("sys", 2));
        session.set_model("other").unwrap();
        let session = Arc::new(session);
        say(&EventBus::recording(session, 4), Message::user("thanks"));

        let info = &store.sessions(Some(project), 9).unwrap()[0];
        assert_eq!((info.title.as_str(), info.model.as_str()), ("Fix the Größe parser", "other"));
        assert_eq!(store.prompts(project, 9).unwrap(), ["\nFix the Größe parser\nplease", "thanks"]);
        assert_eq!(store.prompts(project, 1).unwrap(), ["thanks"]);
        assert_eq!(store.sessions(Some(Path::new("/other")), 9).unwrap(), []);

        let hits = store.search("grosse OR \"pars", None, 9).unwrap();
        assert_eq!(hits, [], "words are taken literally");
        let hits = store.search("GROSSE pars", None, 9).unwrap();
        assert!(hits.is_empty(), "ß is not ss");
        let hits = store.search("größe pars", None, 9).unwrap();
        assert_eq!((hits.len(), hits[0].seq, hits[0].role.as_str()), (1, 2, "user"));
        let (_, lines) = store.read(&id, 3, 9).unwrap();
        assert_eq!(lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>(), ["The parser is fixed.", "thanks"]);

        store.delete_session(&id).unwrap();
        assert!(store.search("parser", None, 9).unwrap().is_empty());
        assert!(matches!(store.resume_session(&id), Err(StoreError::NoSession(_))));
        assert!(matches!(store.find_session("*"), Err(StoreError::NoSession(_))));
    }

    #[test]
    fn a_second_program_can_use_the_file_too() {
        let folder = tempfile::tempdir().unwrap();
        let stores = [Store::open(folder.path()).unwrap(), Store::open(folder.path()).unwrap()];
        let sessions = stores.each_ref().map(|store| Arc::new(store.start_session(Path::new("/p"), "m").unwrap()));
        std::thread::scope(|scope| {
            for session in &sessions {
                scope.spawn(|| {
                    let bus = EventBus::recording(session.clone(), 0);
                    let mut events = bus.subscribe();
                    for number in 0..200 {
                        say(&bus, Message::user(format!("{number}")));
                    }
                    while let Ok(event) = events.try_recv() {
                        assert!(!matches!(event.event, AgentEvent::Warning { .. }), "{event:?}");
                    }
                });
            }
        });
        assert_eq!(stores[0].sessions(None, 9).unwrap().len(), 2);
    }

    #[test]
    fn facts_from_summaries_become_memories() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        let session = Arc::new(store.start_session(Path::new("/p"), "m").unwrap());
        let bus = EventBus::recording(session.clone(), 0);
        let fact = |kind, title: &str| Fact { kind, title: title.into(), content: "text".into() };
        let facts = vec![fact(FactKind::User, "Likes tea"), fact(FactKind::Decision, "No ORM")];
        bus.emit(&AgentId::main(), AgentEvent::Learned { facts });
        let memories = session.memories().all().unwrap();
        assert_eq!(memories.len(), 2);
        assert!(memories.iter().all(|memory| memory.origin == Origin::Summary && memory.session.is_some()));
        assert_eq!(store.memories(Path::new("/other")).all().unwrap()[0].title, "Likes tea");
        assert_eq!(store.memories(Path::new("/other")).all().unwrap().len(), 1);
    }
}
