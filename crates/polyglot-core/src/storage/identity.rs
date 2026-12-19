//! People and teams identity storage backed by stable UUIDv4 identifiers.

use crate::error::PolyglotError;
use crate::storage::{TranslationStore, now_epoch_ms};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A person recorded in the Polyglot database.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersonRecord {
    /// Stable UUIDv4 identifier for the person.
    pub id: String,
    /// Human-readable display name.
    pub display_name: String,
    /// Optional email address.
    pub email: Option<String>,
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

/// Ensures a default local person (`is_local = 1`) exists and returns it.
pub(crate) fn ensure_local_person(conn: &Connection) -> Result<PersonRecord, PolyglotError> {
    if let Some(existing) = load_local_person(conn)? {
        return Ok(existing);
    }

    let now = now_epoch_ms();
    let id = Uuid::new_v4().to_string();
    let display_name = detect_os_display_name();

    conn.execute(
        "INSERT INTO people (id, display_name, email, is_local, created_at, updated_at)
         VALUES (?1, ?2, NULL, 1, ?3, ?4)",
        params![id, display_name, now, now],
    )?;

    Ok(PersonRecord {
        id,
        display_name,
        email: None,
        is_local: true,
        created_at: now,
        updated_at: now,
    })
}

fn load_local_person(conn: &Connection) -> Result<Option<PersonRecord>, PolyglotError> {
    let row = conn
        .query_row(
            "SELECT id, display_name, email, is_local, created_at, updated_at
             FROM people WHERE is_local = 1 LIMIT 1",
            [],
            map_person_row,
        )
        .optional()?;
    Ok(row)
}

fn map_person_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PersonRecord> {
    Ok(PersonRecord {
        id: row.get(0)?,
        display_name: row.get(1)?,
        email: row.get(2)?,
        is_local: row.get::<_, i64>(3)? != 0,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

impl TranslationStore {
    /// Creates a new non-local person with a fresh UUIDv4.
    pub fn create_person(
        &self,
        display_name: &str,
        email: Option<&str>,
    ) -> Result<PersonRecord, PolyglotError> {
        let now = now_epoch_ms();
        let id = Uuid::new_v4().to_string();
        self.conn.execute(
            "INSERT INTO people (id, display_name, email, is_local, created_at, updated_at)
             VALUES (?1, ?2, ?3, 0, ?4, ?5)",
            params![id, display_name, email, now, now],
        )?;
        Ok(PersonRecord {
            id,
            display_name: display_name.to_string(),
            email: email.map(str::to_string),
            is_local: false,
            created_at: now,
            updated_at: now,
        })
    }

    /// Lists all people ordered by local user first, then display name.
    pub fn list_people(&self) -> Result<Vec<PersonRecord>, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, display_name, email, is_local, created_at, updated_at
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
