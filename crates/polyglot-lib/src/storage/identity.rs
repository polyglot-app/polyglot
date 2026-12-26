//! People and teams identity storage backed by stable UUIDv4 identifiers.

use crate::error::PolyglotError;
use crate::locales::detect_os_locale;
use crate::storage::person_doc::{PersonDoc, normalize_languages};
use crate::storage::{TranslationStore, now_epoch_ms};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const PERSON_DOC_COMPACT_THRESHOLD: i64 = 32;

/// A person recorded in the Polyglot database.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersonRecord {
    /// Stable UUIDv4 identifier for the person.
    pub id: String,
    /// Human-readable display name.
    pub display_name: String,
    /// Optional email address.
    pub email: Option<String>,
    /// Canonical BCP 47 language tags the person knows.
    #[serde(default)]
    pub languages: Vec<String>,
    /// Whether this record represents the local user on this machine.
    pub is_local: bool,
    /// Creation timestamp in Unix epoch milliseconds.
    pub created_at: i64,
    /// Last modification timestamp in Unix epoch milliseconds.
    pub updated_at: i64,
}

/// Role held by a person within a team.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TeamRole {
    /// Team owner with full administrative privileges.
    Owner,
    /// Team maintainer who can manage members and projects.
    Maintainer,
    /// Contributor who authors and edits translations.
    #[default]
    Translator,
    /// Reviewer who inspects and approves translations.
    Reviewer,
}

impl TeamRole {
    /// Returns the snake_case string representation of this role.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Maintainer => "maintainer",
            Self::Translator => "translator",
            Self::Reviewer => "reviewer",
        }
    }

    /// Parses a role string, defaulting to [`TeamRole::Translator`] for unrecognized values.
    pub fn parse(raw: &str) -> Self {
        match raw {
            "owner" => Self::Owner,
            "maintainer" => Self::Maintainer,
            "reviewer" => Self::Reviewer,
            _ => Self::Translator,
        }
    }
}

/// A team recorded in the Polyglot database.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TeamRecord {
    /// Stable UUIDv4 identifier for the team.
    pub id: String,
    /// Team display name.
    pub name: String,
    /// Optional description of the team.
    pub description: Option<String>,
    /// Creation timestamp in Unix epoch milliseconds.
    pub created_at: i64,
    /// Last modification timestamp in Unix epoch milliseconds.
    pub updated_at: i64,
}

/// Membership binding a person to a team with a role.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TeamMemberRecord {
    /// UUID of the team.
    pub team_id: String,
    /// UUID of the member person.
    pub person_id: String,
    /// Role assigned to the person in this team.
    pub role: TeamRole,
    /// Timestamp when the person joined the team in Unix epoch milliseconds.
    pub joined_at: i64,
}

/// Detects the current OS user's display name cross-platform via `whoami`.
///
/// Prefers `whoami::realname()`, falls back to `whoami::username()` and finally `"Local User"`.
pub fn detect_os_display_name() -> String {
    if let Ok(real) = whoami::realname() {
        let trimmed = real.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(user) = whoami::username() {
        let trimmed = user.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "Local User".to_string()
}

/// Ensures a default local person (`is_local = 1`) and their Automerge profile document exist.
pub(crate) fn ensure_local_person(conn: &Connection) -> Result<PersonRecord, PolyglotError> {
    if let Some(existing) = load_local_person(conn)? {
        ensure_person_automerge_doc(conn, &existing)?;
        return Ok(existing);
    }

    let now = now_epoch_ms();
    let id = Uuid::new_v4().to_string();
    let display_name = detect_os_display_name();
    let languages: Vec<String> = detect_os_locale().map(str::to_string).into_iter().collect();
    let languages_json = serde_json::to_string(&languages)?;

    conn.execute(
        "INSERT INTO people (id, display_name, email, languages_json, is_local, created_at, updated_at)
         VALUES (?1, ?2, NULL, ?3, 1, ?4, ?5)",
        params![id, display_name, languages_json, now, now],
    )?;

    let record = PersonRecord {
        id,
        display_name,
        email: None,
        languages,
        is_local: true,
        created_at: now,
        updated_at: now,
    };
    ensure_person_automerge_doc(conn, &record)?;
    Ok(record)
}

fn ensure_person_automerge_doc(
    conn: &Connection,
    person: &PersonRecord,
) -> Result<(), PolyglotError> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM person_automerge_docs WHERE person_id = ?1",
            params![person.id],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_some() {
        return Ok(());
    }

    let mut doc = PersonDoc::new(
        &person.id,
        &person.display_name,
        person.email.as_deref(),
        &person.languages,
        person.updated_at,
    )?;
    let snapshot = doc.save();
    let heads = doc.heads_bytes();
    conn.execute(
        "INSERT INTO person_automerge_docs (person_id, doc_snapshot, heads, change_count, updated_at)
         VALUES (?1, ?2, ?3, 0, ?4)",
        params![person.id, snapshot, heads, person.updated_at],
    )?;
    Ok(())
}

fn load_local_person(conn: &Connection) -> Result<Option<PersonRecord>, PolyglotError> {
    let row = conn
        .query_row(
            "SELECT id, display_name, email, languages_json, is_local, created_at, updated_at
             FROM people WHERE is_local = 1 LIMIT 1",
            [],
            map_person_row,
        )
        .optional()?;
    Ok(row)
}

fn load_person_by_id(
    conn: &Connection,
    person_id: &str,
) -> Result<Option<PersonRecord>, PolyglotError> {
    let row = conn
        .query_row(
            "SELECT id, display_name, email, languages_json, is_local, created_at, updated_at
             FROM people WHERE id = ?1 LIMIT 1",
            params![person_id],
            map_person_row,
        )
        .optional()?;
    Ok(row)
}

fn map_person_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PersonRecord> {
    let langs_json: String = row.get(3)?;
    let languages: Vec<String> = serde_json::from_str(&langs_json).unwrap_or_default();
    Ok(PersonRecord {
        id: row.get(0)?,
        display_name: row.get(1)?,
        email: row.get(2)?,
        languages,
        is_local: row.get::<_, i64>(4)? != 0,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn load_person_doc_from_conn(
    conn: &Connection,
    person_id: &str,
) -> Result<Option<PersonDoc>, PolyglotError> {
    let snapshot: Option<Vec<u8>> = conn
        .query_row(
            "SELECT doc_snapshot FROM person_automerge_docs WHERE person_id = ?1",
            params![person_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(snapshot) = snapshot else {
        return Ok(None);
    };
    let mut stmt = conn.prepare(
        "SELECT change_bytes FROM person_automerge_changes WHERE person_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![person_id], |row| row.get::<_, Vec<u8>>(0))?;
    let mut changes = Vec::new();
    for r in rows {
        changes.push(r?);
    }
    Ok(Some(PersonDoc::load_from_parts(&snapshot, &changes)?))
}

impl TranslationStore {
    /// Reads the latest local user [`PersonRecord`] directly from SQLite.
    pub fn load_local_person(&self) -> Result<PersonRecord, PolyglotError> {
        ensure_local_person(&self.conn)
    }

    /// Updates the local user's profile in both the Automerge [`PersonDoc`] (recording an
    /// incremental change for future P2P sync) and the SQLite `people` read-model.
    pub fn update_local_profile(
        &self,
        display_name: &str,
        email: Option<&str>,
        languages: &[String],
    ) -> Result<PersonRecord, PolyglotError> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let res = self.update_local_profile_inner(display_name, email, languages);
        match res {
            Ok(record) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(record)
            }
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
    }

    fn update_local_profile_inner(
        &self,
        display_name: &str,
        email: Option<&str>,
        languages: &[String],
    ) -> Result<PersonRecord, PolyglotError> {
        let current = ensure_local_person(&self.conn)?;
        let now = now_epoch_ms();
        let trimmed_name = display_name.trim();
        let effective_name = if trimmed_name.is_empty() {
            detect_os_display_name()
        } else {
            trimmed_name.to_string()
        };
        let norm_email = email
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(str::to_string);
        let norm_languages = normalize_languages(languages);

        let mut doc = match load_person_doc_from_conn(&self.conn, &current.id)? {
            Some(doc) => doc,
            None => PersonDoc::new(
                &current.id,
                &current.display_name,
                current.email.as_deref(),
                &current.languages,
                current.updated_at,
            )?,
        };

        let changed =
            doc.update_profile(&effective_name, norm_email.as_deref(), &norm_languages, now)?;
        if !changed {
            return Ok(current);
        }

        if let Some(commit) = doc.commit_incremental(Some("update profile"))? {
            self.conn.execute(
                "INSERT OR IGNORE INTO person_automerge_changes
                 (person_id, change_hash, change_bytes, actor_id, message, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    current.id,
                    commit.change_hash,
                    commit.change_bytes,
                    commit.actor_id,
                    "update profile",
                    now
                ],
            )?;
            let new_count: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM person_automerge_changes WHERE person_id = ?1",
                params![current.id],
                |row| row.get(0),
            )?;
            if new_count >= PERSON_DOC_COMPACT_THRESHOLD {
                let compacted = doc.save();
                self.conn.execute(
                    "UPDATE person_automerge_docs
                     SET doc_snapshot = ?1, heads = ?2, change_count = 0, updated_at = ?3
                     WHERE person_id = ?4",
                    params![compacted, commit.heads, now, current.id],
                )?;
                self.conn.execute(
                    "DELETE FROM person_automerge_changes WHERE person_id = ?1",
                    params![current.id],
                )?;
            } else {
                self.conn.execute(
                    "UPDATE person_automerge_docs
                     SET heads = ?1, change_count = ?2, updated_at = ?3
                     WHERE person_id = ?4",
                    params![commit.heads, new_count, now, current.id],
                )?;
            }
        }

        let languages_json = serde_json::to_string(&norm_languages)?;
        self.conn.execute(
            "UPDATE people
             SET display_name = ?1, email = ?2, languages_json = ?3, updated_at = ?4
             WHERE id = ?5",
            params![effective_name, norm_email, languages_json, now, current.id],
        )?;

        Ok(PersonRecord {
            id: current.id,
            display_name: effective_name,
            email: norm_email,
            languages: norm_languages,
            is_local: true,
            created_at: current.created_at,
            updated_at: now,
        })
    }

    /// Loads the hydrated Automerge [`PersonDoc`] for `person_id` (for P2P sync/export).
    pub fn load_person_doc(&self, person_id: &str) -> Result<PersonDoc, PolyglotError> {
        if let Some(doc) = load_person_doc_from_conn(&self.conn, person_id)? {
            return Ok(doc);
        }
        let Some(person) = load_person_by_id(&self.conn, person_id)? else {
            return Err(PolyglotError::Storage(format!(
                "person '{person_id}' not found"
            )));
        };
        ensure_person_automerge_doc(&self.conn, &person)?;
        load_person_doc_from_conn(&self.conn, person_id)?.ok_or_else(|| {
            PolyglotError::Storage(format!("failed to load person doc for '{person_id}'"))
        })
    }

    /// Applies remote Automerge snapshot or incremental change bytes for `person_id`, persists
    /// the merged CRDT document and materializes the updated profile into `people`.
    pub fn apply_remote_person_changes(
        &self,
        person_id: &str,
        change_bytes: &[u8],
    ) -> Result<PersonRecord, PolyglotError> {
        let mut doc = match load_person_doc_from_conn(&self.conn, person_id)? {
            Some(mut existing) => {
                existing.load_incremental(change_bytes)?;
                existing
            }
            None => PersonDoc::load_from_parts(change_bytes, &[])?,
        };
        let snap = doc.snapshot()?;
        let now = if snap.updated_at > 0 {
            snap.updated_at
        } else {
            now_epoch_ms()
        };
        let effective_id = if snap.person_id.is_empty() {
            person_id.to_string()
        } else {
            snap.person_id
        };
        let languages_json = serde_json::to_string(&snap.languages)?;
        let compacted = doc.save();
        let heads = doc.heads_bytes();

        let existing_person = load_person_by_id(&self.conn, &effective_id)?;
        let (is_local, created_at) = match existing_person {
            Some(p) => {
                self.conn.execute(
                    "UPDATE people
                     SET display_name = ?1, email = ?2, languages_json = ?3, updated_at = ?4
                     WHERE id = ?5",
                    params![
                        snap.display_name,
                        snap.email,
                        languages_json,
                        now,
                        effective_id
                    ],
                )?;
                (p.is_local, p.created_at)
            }
            None => {
                self.conn.execute(
                    "INSERT INTO people (id, display_name, email, languages_json, is_local, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6)",
                    params![effective_id, snap.display_name, snap.email, languages_json, now, now],
                )?;
                (false, now)
            }
        };

        self.conn.execute(
            "INSERT INTO person_automerge_docs (person_id, doc_snapshot, heads, change_count, updated_at)
             VALUES (?1, ?2, ?3, 0, ?4)
             ON CONFLICT(person_id) DO UPDATE SET
                 doc_snapshot = excluded.doc_snapshot,
                 heads = excluded.heads,
                 change_count = 0,
                 updated_at = excluded.updated_at",
            params![effective_id, compacted, heads, now],
        )?;
        self.conn.execute(
            "DELETE FROM person_automerge_changes WHERE person_id = ?1",
            params![effective_id],
        )?;

        Ok(PersonRecord {
            id: effective_id,
            display_name: snap.display_name,
            email: snap.email,
            languages: snap.languages,
            is_local,
            created_at,
            updated_at: now,
        })
    }

    /// Creates a new non-local person with a fresh UUIDv4.
    pub fn create_person(
        &self,
        display_name: &str,
        email: Option<&str>,
    ) -> Result<PersonRecord, PolyglotError> {
        let now = now_epoch_ms();
        let id = Uuid::new_v4().to_string();
        self.conn.execute(
            "INSERT INTO people (id, display_name, email, languages_json, is_local, created_at, updated_at)
             VALUES (?1, ?2, ?3, '[]', 0, ?4, ?5)",
            params![id, display_name, email, now, now],
        )?;
        let record = PersonRecord {
            id,
            display_name: display_name.to_string(),
            email: email.map(str::to_string),
            languages: Vec::new(),
            is_local: false,
            created_at: now,
            updated_at: now,
        };
        ensure_person_automerge_doc(&self.conn, &record)?;
        Ok(record)
    }

    /// Lists all people ordered by local user first, then display name.
    pub fn list_people(&self) -> Result<Vec<PersonRecord>, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, display_name, email, languages_json, is_local, created_at, updated_at
             FROM people ORDER BY is_local DESC, display_name ASC",
        )?;
        let rows = stmt.query_map([], map_person_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Creates a new team with a fresh UUIDv4.
    pub fn create_team(
        &self,
        name: &str,
        description: Option<&str>,
    ) -> Result<TeamRecord, PolyglotError> {
        let now = now_epoch_ms();
        let id = Uuid::new_v4().to_string();
        self.conn.execute(
            "INSERT INTO teams (id, name, description, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, name, description, now, now],
        )?;
        Ok(TeamRecord {
            id,
            name: name.to_string(),
            description: description.map(str::to_string),
            created_at: now,
            updated_at: now,
        })
    }

    /// Lists all teams ordered by name.
    pub fn list_teams(&self) -> Result<Vec<TeamRecord>, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, description, created_at, updated_at
             FROM teams ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(TeamRecord {
                id: row.get(0)?,
                name: row.get(1)?,
                description: row.get(2)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Adds or updates a person's membership in a team.
    pub fn upsert_team_member(
        &self,
        team_id: &str,
        person_id: &str,
        role: TeamRole,
    ) -> Result<TeamMemberRecord, PolyglotError> {
        let now = now_epoch_ms();
        self.conn.execute(
            "INSERT INTO team_members (team_id, person_id, role, joined_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(team_id, person_id) DO UPDATE SET role = excluded.role",
            params![team_id, person_id, role.as_str(), now],
        )?;
        Ok(TeamMemberRecord {
            team_id: team_id.to_string(),
            person_id: person_id.to_string(),
            role,
            joined_at: now,
        })
    }

    /// Lists all members of a team.
    pub fn list_team_members(&self, team_id: &str) -> Result<Vec<TeamMemberRecord>, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT team_id, person_id, role, joined_at
             FROM team_members WHERE team_id = ?1 ORDER BY joined_at ASC",
        )?;
        let rows = stmt.query_map(params![team_id], |row| {
            let role_str: String = row.get(2)?;
            Ok(TeamMemberRecord {
                team_id: row.get(0)?,
                person_id: row.get(1)?,
                role: TeamRole::parse(&role_str),
                joined_at: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Associates a project with a team.
    pub fn assign_project_team(&self, project_id: i64, team_id: &str) -> Result<(), PolyglotError> {
        let now = now_epoch_ms();
        self.conn.execute(
            "INSERT OR IGNORE INTO project_teams (project_id, team_id, added_at)
             VALUES (?1, ?2, ?3)",
            params![project_id, team_id, now],
        )?;
        Ok(())
    }
}
