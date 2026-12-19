use chrono::Utc;
use rusqlite::{Connection, OptionalExtension as _, TransactionBehavior, params};
use uuid::Uuid;
use vibe_cs_domain::{AgentSession, AgentSessionEntry, AgentTurnStatus};

use crate::Result;
use crate::repository::{decode, encode, parse_repository_datetime};

pub(crate) fn recover_interrupted_turns(connection: &mut Connection) -> Result<()> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut statement = transaction.prepare(
        "SELECT session_id, sequence, document_json FROM agent_session_entries WHERE kind = 'assistant'",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    for (session_id, sequence, document) in rows {
        let mut entry: AgentSessionEntry = decode(&document)?;
        if let AgentSessionEntry::Assistant { status, error, .. } = &mut entry
            && matches!(
                status,
                Some(AgentTurnStatus::Pending | AgentTurnStatus::Streaming)
            )
        {
            *status = Some(AgentTurnStatus::Cancelled);
            *error = Some("Agent turn was interrupted when the application stopped".to_owned());
            transaction.execute(
                "UPDATE agent_session_entries SET document_json = ?3 WHERE session_id = ?1 AND sequence = ?2",
                params![session_id, sequence, encode(&entry)?],
            )?;
        }
    }
    transaction.commit()?;
    Ok(())
}

pub(super) fn session_exists(connection: &Connection, id: Uuid) -> Result<bool> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_sessions WHERE id = ?1)",
        [id.to_string()],
        |row| row.get::<_, bool>(0),
    )?)
}

pub(super) fn touch_session(connection: &Connection, id: Uuid) -> Result<()> {
    connection.execute(
        "UPDATE agent_sessions SET updated_at = ?2 WHERE id = ?1",
        params![id.to_string(), Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

pub(super) fn append_entry(
    connection: &Connection,
    session_id: Uuid,
    entry: &AgentSessionEntry,
) -> Result<()> {
    let sequence = connection.query_row(
        "SELECT COALESCE(MAX(sequence), -1) + 1 FROM agent_session_entries WHERE session_id = ?1",
        [session_id.to_string()],
        |row| row.get::<_, i64>(0),
    )?;
    connection.execute(
        "INSERT INTO agent_session_entries(session_id, sequence, kind, created_at, search_text, document_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            session_id.to_string(),
            sequence,
            match entry {
                AgentSessionEntry::User { .. } => "user",
                AgentSessionEntry::ToolDecision { .. } => "tool_decision",
                AgentSessionEntry::Assistant { .. } => "assistant",
            },
            entry.at().to_rfc3339(),
            entry.search_text(),
            encode(entry)?,
        ],
    )?;
    Ok(())
}

pub(super) fn read_session(connection: &Connection, id: Uuid) -> Result<Option<AgentSession>> {
    let header = connection
        .query_row(
            "SELECT title, created_at, updated_at FROM agent_sessions WHERE id = ?1",
            [id.to_string()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((title, created_at, updated_at)) = header else {
        return Ok(None);
    };
    let mut statement = connection.prepare(
        "SELECT document_json FROM agent_session_entries WHERE session_id = ?1 ORDER BY sequence",
    )?;
    let rows = statement.query_map([id.to_string()], |row| row.get::<_, String>(0))?;
    let mut entries = Vec::new();
    for row in rows {
        entries.push(decode(&row?)?);
    }
    Ok(Some(AgentSession {
        id,
        title,
        created_at: parse_repository_datetime(&created_at)?,
        updated_at: parse_repository_datetime(&updated_at)?,
        entries,
    }))
}

pub(super) fn like_pattern(value: &str) -> String {
    format!(
        "%{}%",
        value
            .to_lowercase()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

pub(super) fn parse_uuid(value: &str) -> rusqlite::Result<Uuid> {
    Uuid::parse_str(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            value.len(),
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}
