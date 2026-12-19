//! Persistence for durable Agent conversations embedded in Projects.

mod helpers;

#[cfg(test)]
mod tests;

use chrono::Utc;
use rusqlite::{TransactionBehavior, params};
use uuid::Uuid;
use vibe_cs_domain::{
    AgentSession, AgentSessionEntry, AgentSessionEntryDraft, AgentSessionPage, AgentSessionQuery,
    AgentSessionSummary, AgentTurnStatus, AgentTurnUpdate, DomainError, normalize_session_title,
};

pub(super) use self::helpers::recover_interrupted_turns;
use self::helpers::{
    append_entry, like_pattern, parse_uuid, read_session, session_exists, touch_session,
};
use super::{Storage, decode, encode, parse_repository_datetime};
use crate::{Result, StorageError};

impl Storage {
    pub async fn create_agent_session(&self, title: String) -> Result<AgentSession> {
        let title = normalize_session_title(&title)?;
        self.run(move |connection| {
            let now = Utc::now();
            let session = AgentSession {
                id: Uuid::new_v4(),
                title,
                created_at: now,
                updated_at: now,
                entries: Vec::new(),
            };
            connection.execute(
                "INSERT INTO agent_sessions(id, title, title_key, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    session.id.to_string(),
                    session.title,
                    session.title.to_lowercase(),
                    session.created_at.to_rfc3339(),
                    session.updated_at.to_rfc3339(),
                ],
            )?;
            Ok(session)
        })
        .await
    }

    pub async fn get_agent_session(&self, id: Uuid) -> Result<Option<AgentSession>> {
        self.run(move |connection| read_session(connection, id))
            .await
    }

    pub async fn list_agent_sessions(&self, query: AgentSessionQuery) -> Result<AgentSessionPage> {
        query.validate()?;
        self.run(move |connection| {
            let search = query.q.as_deref().map(like_pattern);
            let total = connection.query_row(
                r"SELECT COUNT(*) FROM agent_sessions WHERE ?1 IS NULL OR title_key LIKE ?1 ESCAPE '\' OR EXISTS (SELECT 1 FROM agent_session_entries WHERE session_id = agent_sessions.id AND search_text LIKE ?1 ESCAPE '\')",
                params![search],
                |row| row.get::<_, i64>(0),
            )?;
            let mut statement = connection.prepare(
                r"SELECT id, title, created_at, updated_at, (SELECT COUNT(*) FROM agent_session_entries WHERE session_id = agent_sessions.id) FROM agent_sessions WHERE ?1 IS NULL OR title_key LIKE ?1 ESCAPE '\' OR EXISTS (SELECT 1 FROM agent_session_entries WHERE session_id = agent_sessions.id AND search_text LIKE ?1 ESCAPE '\') ORDER BY updated_at DESC, id LIMIT ?2",
            )?;
            let rows = statement.query_map(
                params![search, i64::from(query.effective_limit())],
                |row| {
                    Ok(AgentSessionSummary {
                        id: parse_uuid(&row.get::<_, String>(0)?)?,
                        title: row.get(1)?,
                        created_at: parse_repository_datetime(&row.get::<_, String>(2)?)?,
                        updated_at: parse_repository_datetime(&row.get::<_, String>(3)?)?,
                        entry_count: u32::try_from(row.get::<_, i64>(4)?).unwrap_or(u32::MAX),
                    })
                },
            )?;
            let items = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(AgentSessionPage {
                items,
                total: u64::try_from(total).unwrap_or_default(),
            })
        })
        .await
    }

    pub async fn rename_agent_session(
        &self,
        id: Uuid,
        title: String,
    ) -> Result<Option<AgentSession>> {
        let title = normalize_session_title(&title)?;
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if transaction.execute(
                "UPDATE agent_sessions SET title = ?2, title_key = ?3, updated_at = ?4 WHERE id = ?1",
                params![
                    id.to_string(),
                    title,
                    title.to_lowercase(),
                    Utc::now().to_rfc3339(),
                ],
            )? == 0
            {
                return Ok(None);
            }
            let session = read_session(&transaction, id)?;
            transaction.commit()?;
            Ok(session)
        })
        .await
    }

    pub async fn delete_agent_session(&self, id: Uuid) -> Result<bool> {
        self.run(move |connection| {
            Ok(
                connection.execute("DELETE FROM agent_sessions WHERE id = ?1", [id.to_string()])?
                    > 0,
            )
        })
        .await
    }

    pub async fn append_agent_session_entry(
        &self,
        session_id: Uuid,
        draft: AgentSessionEntryDraft,
    ) -> Result<Option<AgentSessionEntry>> {
        let draft = draft.normalize()?;
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !session_exists(&transaction, session_id)? {
                return Ok(None);
            }
            let at = Utc::now();
            let AgentSessionEntryDraft::ToolDecision {
                tool_call_id,
                decision,
                content,
            } = draft;
            let entry = AgentSessionEntry::ToolDecision {
                id: Uuid::new_v4(),
                at,
                tool_call_id,
                decision,
                content,
            };
            append_entry(&transaction, session_id, &entry)?;
            touch_session(&transaction, session_id)?;
            transaction.commit()?;
            Ok(Some(entry))
        })
        .await
    }

    /// Starts one host-owned turn. Its request and placeholder are always adjacent and atomic.
    pub async fn begin_agent_turn(
        &self,
        session_id: Uuid,
        request_id: Uuid,
        message: String,
        retry_of: Option<Uuid>,
    ) -> Result<AgentSessionEntry> {
        let message = message.trim().to_owned();
        if message.is_empty() || message.chars().count() > 8_000 {
            return Err(StorageError::Domain(DomainError::InvalidInput(
                "agent message must contain 1 to 8000 characters".to_owned(),
            )));
        }
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let session = read_session(&transaction, session_id)?
                .ok_or_else(|| StorageError::Domain(DomainError::NotFound("agent session".to_owned())))?;
            if session.entries.iter().any(|entry| {
                matches!(entry, AgentSessionEntry::Assistant { request_id: Some(id), .. } if *id == request_id)
            }) {
                return Err(StorageError::Domain(DomainError::Conflict(
                    "Agent request already exists".to_owned(),
                )));
            }
            if retry_of.is_some_and(|id| {
                !session.entries.iter().any(|entry| {
                    matches!(
                        entry,
                        AgentSessionEntry::Assistant {
                            id: candidate,
                            status: Some(AgentTurnStatus::Failed | AgentTurnStatus::Cancelled),
                            ..
                        } if *candidate == id
                    )
                })
            }) {
                return Err(StorageError::Domain(DomainError::InvalidInput(
                    "retry must refer to a failed or cancelled turn in this session".to_owned(),
                )));
            }
            let at = Utc::now();
            let user = AgentSessionEntry::User {
                id: Uuid::new_v4(),
                at,
                content: message,
            };
            let turn = AgentSessionEntry::Assistant {
                id: Uuid::new_v4(),
                at,
                content: String::new(),
                tool_calls: Vec::new(),
                status: Some(AgentTurnStatus::Streaming),
                request_id: Some(request_id),
                retry_of,
                error: None,
                metadata: None,
            };
            append_entry(&transaction, session_id, &user)?;
            append_entry(&transaction, session_id, &turn)?;
            touch_session(&transaction, session_id)?;
            transaction.commit()?;
            Ok(turn)
        })
        .await
    }

    pub async fn finish_agent_turn(
        &self,
        session_id: Uuid,
        request_id: Uuid,
        entry_id: Uuid,
        update: AgentTurnUpdate,
    ) -> Result<Option<AgentSessionEntry>> {
        let update = update.normalize()?;
        if !matches!(
            update.status,
            AgentTurnStatus::Completed | AgentTurnStatus::Failed | AgentTurnStatus::Cancelled
        ) {
            return Err(StorageError::Domain(DomainError::InvalidInput(
                "Agent turn must finish in a terminal state".to_owned(),
            )));
        }
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !session_exists(&transaction, session_id)? {
                return Ok(None);
            }
            let mut statement = transaction.prepare(
                "SELECT sequence, document_json FROM agent_session_entries WHERE session_id = ?1 AND kind = 'assistant' ORDER BY sequence",
            )?;
            let rows = statement
                .query_map([session_id.to_string()], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(statement);
            let (sequence, entry) = rows
                .into_iter()
                .map(|(sequence, json)| Ok((sequence, decode::<AgentSessionEntry>(&json)?)))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .find(|(_, entry)| entry.id() == entry_id)
                .ok_or_else(|| StorageError::Domain(DomainError::NotFound("agent turn".to_owned())))?;
            let AgentSessionEntry::Assistant {
                id,
                at,
                status,
                request_id: stored_request_id,
                retry_of,
                ..
            } = entry
            else {
                return Err(StorageError::Domain(DomainError::InvalidInput(
                    "agent turn is not an assistant entry".to_owned(),
                )));
            };
            if stored_request_id != Some(request_id) {
                return Err(StorageError::Domain(DomainError::Conflict(
                    "Agent turn belongs to a different request".to_owned(),
                )));
            }
            let current = status.unwrap_or(AgentTurnStatus::Completed);
            if current != update.expected_status {
                return Err(StorageError::Domain(DomainError::Conflict(format!(
                    "agent turn is {current:?}, not {:?}",
                    update.expected_status
                ))));
            }
            let next = AgentSessionEntry::Assistant {
                id,
                at,
                content: update.content,
                tool_calls: update.tool_calls,
                status: Some(update.status),
                request_id: Some(request_id),
                retry_of,
                error: update.error,
                metadata: update.metadata,
            };
            transaction.execute(
                "UPDATE agent_session_entries SET search_text = ?3, document_json = ?4 WHERE session_id = ?1 AND sequence = ?2",
                params![
                    session_id.to_string(),
                    sequence,
                    next.search_text(),
                    encode(&next)?,
                ],
            )?;
            touch_session(&transaction, session_id)?;
            transaction.commit()?;
            Ok(Some(next))
        })
        .await
    }

    pub async fn clear_agent_sessions(&self) -> Result<u64> {
        self.run(|connection| {
            Ok(
                u64::try_from(connection.execute("DELETE FROM agent_sessions", [])?)
                    .unwrap_or_default(),
            )
        })
        .await
    }
}
