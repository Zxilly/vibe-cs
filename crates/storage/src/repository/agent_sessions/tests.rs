use chrono::Utc;
use rusqlite::params;
use uuid::Uuid;
use vibe_cs_domain::{AgentSessionEntry, AgentTurnStatus, AgentTurnUpdate};

use crate::Storage;

fn terminal(status: AgentTurnStatus) -> AgentTurnUpdate {
    AgentTurnUpdate {
        expected_status: AgentTurnStatus::Streaming,
        status,
        content: "saved partial text".to_owned(),
        tool_calls: Vec::new(),
        error: None,
        metadata: None,
    }
}

#[tokio::test]
async fn host_turn_start_is_atomic_and_retry_is_session_owned() {
    let storage = Storage::open_in_memory().await.unwrap();
    let session = storage
        .create_agent_session("Session".to_owned())
        .await
        .unwrap();
    storage
        .run(|connection| {
            connection.execute_batch("CREATE TEMP TRIGGER fail_agent_placeholder BEFORE INSERT ON agent_session_entries WHEN NEW.kind = 'assistant' BEGIN SELECT RAISE(ABORT, 'test placeholder failure'); END;")?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(
        storage
            .begin_agent_turn(session.id, Uuid::new_v4(), "hello".to_owned(), None)
            .await
            .is_err()
    );
    assert_eq!(
        storage
            .get_agent_session(session.id)
            .await
            .unwrap()
            .unwrap()
            .entries
            .len(),
        0
    );
    storage
        .run(|connection| {
            connection.execute_batch("DROP TRIGGER fail_agent_placeholder")?;
            Ok(())
        })
        .await
        .unwrap();
    let request = Uuid::new_v4();
    let turn = storage
        .begin_agent_turn(session.id, request, "hello".to_owned(), None)
        .await
        .unwrap();
    let entries = storage
        .get_agent_session(session.id)
        .await
        .unwrap()
        .unwrap()
        .entries;
    assert!(matches!(
        &entries[..],
        [
            AgentSessionEntry::User { .. },
            AgentSessionEntry::Assistant { .. }
        ]
    ));
    assert!(
        storage
            .begin_agent_turn(session.id, request, "duplicate".to_owned(), None)
            .await
            .is_err()
    );
    assert!(
        storage
            .begin_agent_turn(
                session.id,
                Uuid::new_v4(),
                "retry".to_owned(),
                Some(turn.id())
            )
            .await
            .is_err()
    );
    storage
        .finish_agent_turn(
            session.id,
            request,
            turn.id(),
            terminal(AgentTurnStatus::Failed),
        )
        .await
        .unwrap();
    storage
        .begin_agent_turn(
            session.id,
            Uuid::new_v4(),
            "retry".to_owned(),
            Some(turn.id()),
        )
        .await
        .unwrap();
    assert_eq!(
        storage
            .get_agent_session(session.id)
            .await
            .unwrap()
            .unwrap()
            .entries
            .len(),
        4
    );
}

#[tokio::test]
async fn deleted_session_is_not_recreated_by_a_late_terminal_write() {
    let storage = Storage::open_in_memory().await.unwrap();
    let session = storage
        .create_agent_session("deleted".to_owned())
        .await
        .unwrap();
    let request = Uuid::new_v4();
    let turn = storage
        .begin_agent_turn(session.id, request, "hello".to_owned(), None)
        .await
        .unwrap();
    let project_id = Uuid::new_v4();
    storage
        .run(move |connection| {
            connection.execute("INSERT INTO projects(id,name,revision,document_json,created_at,updated_at) VALUES (?1,'test',1,'{}','2026-09-30T00:00:00Z','2026-09-30T00:00:00Z')",[project_id.to_string()])?;
            connection.execute("INSERT INTO project_edit_leases(project_id,id,session_id,turn_id,base_revision,acquired_at,heartbeat_at) VALUES (?1,?2,?3,?4,1,?5,?5)",params![project_id.to_string(),Uuid::new_v4().to_string(),session.id.to_string(),request.to_string(),Utc::now().to_rfc3339()])?;
            Ok(())
        })
        .await
        .unwrap();
    storage.delete_agent_session(session.id).await.unwrap();
    assert!(
        storage
            .finish_agent_turn(
                session.id,
                request,
                turn.id(),
                terminal(AgentTurnStatus::Cancelled)
            )
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        storage
            .get_agent_session(session.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn reopening_storage_terminalizes_interrupted_host_turns() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("agent.db");
    let storage = Storage::open(&path).await.unwrap();
    let session = storage
        .create_agent_session("Session".to_owned())
        .await
        .unwrap();
    storage
        .begin_agent_turn(session.id, Uuid::new_v4(), "unfinished".to_owned(), None)
        .await
        .unwrap();
    drop(storage);
    let reopened = Storage::open(&path).await.unwrap();
    let entries = reopened
        .get_agent_session(session.id)
        .await
        .unwrap()
        .unwrap()
        .entries;
    assert!(matches!(
        &entries[1],
        AgentSessionEntry::Assistant {
            status: Some(AgentTurnStatus::Cancelled),
            error: Some(_),
            ..
        }
    ));
}

#[tokio::test]
async fn terminal_failure_rolls_back_turn_and_lease_then_retry_commits_both() {
    let storage = Storage::open_in_memory().await.unwrap();
    let session = storage
        .create_agent_session("Session".to_owned())
        .await
        .unwrap();
    let request = Uuid::new_v4();
    let turn = storage
        .begin_agent_turn(session.id, request, "hello".to_owned(), None)
        .await
        .unwrap();
    let project_id = Uuid::new_v4();
    storage
        .run(move |connection| {
            connection.execute("INSERT INTO projects(id,name,revision,document_json,created_at,updated_at) VALUES (?1,'test',1,'{}','2026-09-30T00:00:00Z','2026-09-30T00:00:00Z')",[project_id.to_string()])?;
            connection.execute("INSERT INTO project_edit_leases(project_id,id,session_id,turn_id,base_revision,acquired_at,heartbeat_at) VALUES (?1,?2,?3,?4,1,?5,?5)",params![project_id.to_string(),Uuid::new_v4().to_string(),session.id.to_string(),request.to_string(),Utc::now().to_rfc3339()])?;
            connection.execute_batch("CREATE TEMP TRIGGER fail_agent_finish BEFORE UPDATE ON agent_session_entries BEGIN SELECT RAISE(ABORT,'test terminal failure'); END;")?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(
        storage
            .finish_agent_turn(
                session.id,
                request,
                turn.id(),
                terminal(AgentTurnStatus::Completed)
            )
            .await
            .is_err()
    );
    assert!(
        storage
            .get_project_edit_lease(project_id)
            .await
            .unwrap()
            .is_some()
    );
    assert!(matches!(
        &storage
            .get_agent_session(session.id)
            .await
            .unwrap()
            .unwrap()
            .entries[1],
        AgentSessionEntry::Assistant {
            status: Some(AgentTurnStatus::Streaming),
            ..
        }
    ));
    storage
        .run(|connection| {
            connection.execute_batch("DROP TRIGGER fail_agent_finish")?;
            Ok(())
        })
        .await
        .unwrap();
    storage
        .finish_agent_turn(
            session.id,
            request,
            turn.id(),
            terminal(AgentTurnStatus::Completed),
        )
        .await
        .unwrap();
    assert!(
        storage
            .get_project_edit_lease(project_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        &storage
            .get_agent_session(session.id)
            .await
            .unwrap()
            .unwrap()
            .entries[1],
        AgentSessionEntry::Assistant {
            status: Some(AgentTurnStatus::Completed),
            ..
        }
    ));
}
