use std::{fmt::Write, path::Path};

use kosmo_agent::FactKind;
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::{Result, Store, StoreError, now};

const DAY_MS: i64 = 86_400_000;
/// How much of the memories goes into the system prompt in full, in bytes.
const FULL: usize = 6000;
/// The same for the titles of the others.
const TITLES: usize = 2000;

/// Something known beyond one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memory {
    pub id: i64,
    pub scope: Scope,
    pub kind: FactKind,
    pub title: String,
    pub content: String,
    pub pinned: bool,
    pub origin: Origin,
    /// The session and event it comes from.
    pub session: Option<(String, u64)>,
    pub created_ms: i64,
    /// When it was last found to be true.
    pub confirmed_ms: i64,
    pub expires_ms: Option<i64>,
}

/// Where a memory applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Everywhere the user works.
    User,
    Project,
}

impl Scope {
    /// Where facts of this kind belong.
    pub fn of(kind: FactKind) -> Self {
        if kind == FactKind::User { Self::User } else { Self::Project }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
        }
    }
}

/// How a memory came to be, which says how far to trust it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Origin {
    /// The user wrote it themselves.
    User,
    /// The agent decided to keep it.
    Agent,
    /// Taken from a conversation when it was summarized.
    Summary,
    /// From the PHP version.
    Imported,
}

impl Origin {
    const ALL: [Self; 4] = [Self::User, Self::Agent, Self::Summary, Self::Imported];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Agent => "agent",
            Self::Summary => "summary",
            Self::Imported => "imported",
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewMemory {
    pub scope: Scope,
    pub kind: FactKind,
    pub title: String,
    pub content: String,
    pub pinned: bool,
    pub origin: Origin,
    pub session: Option<(String, u64)>,
    pub expires_ms: Option<i64>,
    /// The memory this one takes the place of.
    pub replaces: Option<i64>,
}

impl NewMemory {
    pub fn new(scope: Scope, kind: FactKind, title: &str, content: &str) -> Self {
        Self {
            scope,
            kind,
            title: title.trim().to_owned(),
            content: content.trim().to_owned(),
            pinned: false,
            origin: Origin::Agent,
            session: None,
            expires_ms: None,
            replaces: None,
        }
    }

    pub fn expire_after_days(mut self, days: u32) -> Self {
        self.expires_ms = Some(now() + i64::from(days) * DAY_MS);
        self
    }
}

pub fn kind_name(kind: FactKind) -> &'static str {
    match kind {
        FactKind::Project => "project",
        FactKind::User => "user",
        FactKind::Decision => "decision",
    }
}

/// The memories that apply in one project: its own and the user's.
#[derive(Clone)]
pub struct Memories {
    store: Store,
    project: String,
}

impl Store {
    pub fn memories(&self, project: &Path) -> Memories {
        Memories { store: self.clone(), project: project.to_string_lossy().into_owned() }
    }
}

const COLUMNS: &str =
    "id, scope, kind, title, content, pinned, origin, session, seq, created_ms, confirmed_ms, expires_ms";
const CURRENT: &str = "superseded_by IS NULL AND forgotten_ms IS NULL AND (expires_ms IS NULL OR expires_ms > ?1)
     AND ((scope = 'project' AND owner = ?2) OR scope = 'user')";

fn memory(row: &Row<'_>) -> rusqlite::Result<Memory> {
    let kind: String = row.get(2)?;
    let origin: String = row.get(6)?;
    let session: Option<String> = row.get(7)?;
    let seq: Option<i64> = row.get(8)?;
    Ok(Memory {
        id: row.get(0)?,
        scope: if row.get::<_, String>(1)? == "user" { Scope::User } else { Scope::Project },
        kind: [FactKind::User, FactKind::Decision]
            .into_iter()
            .find(|known| kind_name(*known) == kind)
            .unwrap_or(FactKind::Project),
        title: row.get(3)?,
        content: row.get(4)?,
        pinned: row.get(5)?,
        origin: Origin::ALL.into_iter().find(|known| known.as_str() == origin).unwrap_or(Origin::Imported),
        session: session.map(|session| (session, seq.unwrap_or(0).cast_unsigned())),
        created_ms: row.get(9)?,
        confirmed_ms: row.get(10)?,
        expires_ms: row.get(11)?,
    })
}

impl Memories {
    /// What is known now: nothing that was replaced, forgotten or has expired.
    /// The most important come first.
    pub fn all(&self) -> Result<Vec<Memory>> {
        let connection = self.store.connection();
        let mut query = connection.prepare(&format!("SELECT {COLUMNS} FROM memories WHERE {CURRENT}"))?;
        let rows = query.query_map(params![now(), self.project], memory)?;
        let mut memories = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        memories.sort_by_key(|memory| std::cmp::Reverse((memory.pinned, memory.confirmed_ms, memory.id)));
        Ok(memories)
    }

    /// Saves a memory and returns its id. Saying the same again confirms the one
    /// that is there; another text under the same title replaces it.
    pub fn save(&self, new: &NewMemory) -> Result<i64> {
        let mut connection = self.store.connection();
        let transaction = connection.transaction()?;
        let id = self.save_with(&transaction, new)?;
        transaction.commit()?;
        Ok(id)
    }

    pub(crate) fn save_with(&self, connection: &Connection, new: &NewMemory) -> Result<i64> {
        let now = now();
        let find = |condition: &str, value: &dyn rusqlite::ToSql| {
            connection
                .query_row(
                    &format!("SELECT {COLUMNS} FROM memories WHERE {CURRENT} AND {condition}"),
                    params![now, self.project, value],
                    memory,
                )
                .optional()
        };
        let old = match new.replaces {
            Some(id) => Some(find("id = ?3", &id)?.ok_or(StoreError::NoMemory(id))?),
            None => find("title = ?3 COLLATE NOCASE ORDER BY confirmed_ms DESC LIMIT 1", &new.title)?
                .filter(|old| old.scope == new.scope),
        };
        if let Some(old) = &old {
            // What a summary picked up doesn't overrule what was saved on purpose.
            let weaker = new.origin == Origin::Summary && old.origin != Origin::Summary;
            if weaker || (old.content == new.content && old.title == new.title && old.kind == new.kind) {
                connection.execute(
                    "UPDATE memories SET confirmed_ms = ?2, pinned = pinned OR ?3, expires_ms = iif(?5, expires_ms, ?4)
                     WHERE id = ?1",
                    params![old.id, now, new.pinned, new.expires_ms, weaker],
                )?;
                return Ok(old.id);
            }
        }
        let (session, seq) = new.session.clone().unzip();
        connection.execute(
            "INSERT INTO memories (scope, owner, kind, title, content, pinned, origin, session, seq, created_ms,
                                   confirmed_ms, expires_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11)",
            params![
                new.scope.as_str(),
                if new.scope == Scope::User { "" } else { &self.project },
                kind_name(new.kind),
                new.title,
                new.content,
                new.pinned || old.as_ref().is_some_and(|old| old.pinned),
                new.origin.as_str(),
                session,
                seq.map(u64::cast_signed),
                now,
                new.expires_ms,
            ],
        )?;
        let id = connection.last_insert_rowid();
        if let Some(old) = old {
            connection.execute("UPDATE memories SET superseded_by = ?2 WHERE id = ?1", [old.id, id])?;
        }
        Ok(id)
    }

    pub fn forget(&self, id: i64) -> Result<()> {
        let connection = self.store.connection();
        let changed = connection.execute(
            &format!("UPDATE memories SET forgotten_ms = ?1 WHERE id = ?3 AND {CURRENT}"),
            params![now(), self.project, id],
        )?;
        if changed == 1 { Ok(()) } else { Err(StoreError::NoMemory(id)) }
    }

    /// The memories that fit the words best. Without words, the most important.
    pub fn search(&self, words: &str, kind: Option<FactKind>, limit: usize) -> Result<Vec<Memory>> {
        let words = words.to_lowercase();
        let terms: Vec<&str> = words
            .split(|c: char| c.is_whitespace() || "\"'(),;:?!".contains(c))
            .filter(|term| term.chars().count() >= 3 || term.contains(['/', '.', '_', '-']))
            .collect();
        let mut memories = self.all()?;
        memories.retain(|memory| kind.is_none_or(|kind| memory.kind == kind));
        if !words.trim().is_empty() {
            let score = |memory: &Memory| -> usize {
                let (title, content) = (memory.title.to_lowercase(), memory.content.to_lowercase());
                let phrase =
                    usize::from(title.contains(words.trim())) * 4 + usize::from(content.contains(words.trim())) * 2;
                let single = terms.iter().map(|term| {
                    // Names of files and functions say more than plain words.
                    let weight = if term.contains(['/', '.', '_', '-']) { 2 } else { 1 };
                    weight * (usize::from(title.contains(term)) * 2 + usize::from(content.contains(term)))
                });
                phrase + single.sum::<usize>()
            };
            let mut scored: Vec<(usize, Memory)> =
                memories.into_iter().map(|memory| (score(&memory), memory)).filter(|(score, _)| *score > 0).collect();
            // Keeps the order of importance among equals.
            scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
            memories = scored.into_iter().map(|(_, memory)| memory).collect();
        }
        memories.truncate(limit);
        Ok(memories)
    }

    /// The memories as the system prompt shows them. Empty when there are none.
    pub fn brief(&self) -> Result<String> {
        let mut text = String::new();
        let mut memories = self.all()?.into_iter().peekable();
        while let Some(memory) = memories.next_if(|memory| text.len() + memory.content.len() < FULL) {
            let _ = writeln!(
                text,
                "- {}: {} (#{}, {})",
                memory.title,
                one_line(&memory.content),
                memory.id,
                kind_name(memory.kind)
            );
        }
        if memories.peek().is_some() {
            text.push_str("\nMore, of which you can get the text with memory_search:\n");
            let limit = text.len() + TITLES;
            while let Some(memory) = memories.next_if(|memory| text.len() + memory.title.len() < limit) {
                let _ = writeln!(text, "- {} (#{})", memory.title, memory.id);
            }
            let rest = memories.count();
            if rest > 0 {
                let _ = writeln!(text, "- and {rest} others");
            }
        }
        Ok(text.trim_end().to_owned())
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memories() -> (tempfile::TempDir, Memories) {
        let folder = tempfile::tempdir().unwrap();
        let memories = Store::open(folder.path()).unwrap().memories(Path::new("/p"));
        (folder, memories)
    }

    fn new(title: &str, content: &str) -> NewMemory {
        NewMemory::new(Scope::Project, FactKind::Project, title, content)
    }

    #[test]
    fn memories_are_confirmed_replaced_and_forgotten() {
        let (_folder, memories) = memories();
        let first = memories.save(&new("Build", "make")).unwrap();
        assert_eq!(memories.save(&new("Build", "make")).unwrap(), first);
        let second = memories.save(&NewMemory { pinned: true, ..new("build", "just") }).unwrap();
        assert_ne!(first, second);
        let all = memories.all().unwrap();
        assert_eq!((all.len(), all[0].content.as_str()), (1, "just"));
        assert!(matches!(
            memories.save(&NewMemory { replaces: Some(first), ..new("x", "y") }),
            Err(StoreError::NoMemory(_))
        ));
        let third = memories.save(&NewMemory { replaces: Some(second), ..new("Tests", "cargo test") }).unwrap();
        assert!(memories.all().unwrap()[0].pinned, "stays pinned");

        let guess = NewMemory { origin: Origin::Summary, ..new("Tests", "wrong") };
        assert_eq!(memories.save(&guess).unwrap(), third);
        assert_eq!(memories.all().unwrap()[0].content, "cargo test");

        memories.forget(third).unwrap();
        assert!(memories.forget(third).is_err());
        memories.save(&new("Old", "x").expire_after_days(0)).unwrap();
        assert_eq!(memories.all().unwrap(), []);
    }

    #[test]
    fn finds_what_fits_best() {
        let (_folder, memories) = memories();
        memories.save(&new("Deploys", "Run scripts/deploy.sh after the tests")).unwrap();
        memories.save(&new("Tests", "Slow; run one file")).unwrap();
        memories.save(&NewMemory::new(Scope::User, FactKind::User, "Style", "Short answers")).unwrap();
        let titles = |words, kind| -> Vec<String> {
            memories.search(words, kind, 9).unwrap().into_iter().map(|memory| memory.title).collect()
        };
        assert_eq!(titles("how do the tests run?", None), ["Tests", "Deploys"]);
        assert_eq!(titles("scripts/deploy.sh", None), ["Deploys"]);
        assert_eq!(titles("", Some(FactKind::User)), ["Style"]);
        assert!(titles("kubernetes", None).is_empty());
    }

    #[test]
    fn the_brief_stays_short() {
        let (_folder, memories) = memories();
        assert_eq!(memories.brief().unwrap(), "");
        memories.save(&NewMemory { pinned: true, ..new("Pinned", "first\nline") }).unwrap();
        for number in 0..200 {
            memories.save(&new(&format!("Memory number {number}"), &"word ".repeat(60))).unwrap();
        }
        let brief = memories.brief().unwrap();
        assert!(brief.starts_with("- Pinned: first line (#1, project)"), "{brief}");
        assert!(brief.len() < FULL + TITLES + 500 && brief.contains("others"), "{}", brief.len());
    }
}
