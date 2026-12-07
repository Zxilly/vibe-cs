use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;
use vibe_cs_domain::{DemoRecord, DemoStatus};

use super::put_demo_row;
use crate::Result;
use crate::repository::{Storage, decode, get_document};

#[derive(Debug, Clone, PartialEq)]
pub enum ContentAddressedDemoPut {
    Inserted(DemoRecord),
    Existing(DemoRecord),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoContentIdentity {
    pub id: Uuid,
    pub path: String,
    pub status: DemoStatus,
    pub content_sha256: String,
    pub file_size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoCatalogIdentity {
    pub id: Uuid,
    pub path: String,
    pub status: DemoStatus,
    pub content_sha256: Option<String>,
    pub file_size: u64,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoContentRecovery {
    pub expected: DemoContentIdentity,
    pub verified_path: String,
    pub verified_file_name: String,
    pub verified_size: u64,
    pub verified_sha256: String,
}

impl ContentAddressedDemoPut {
    pub fn demo(&self) -> &DemoRecord {
        match self {
            Self::Inserted(demo) | Self::Existing(demo) => demo,
        }
    }

    pub fn into_demo(self) -> DemoRecord {
        match self {
            Self::Inserted(demo) | Self::Existing(demo) => demo,
        }
    }

    pub const fn was_inserted(&self) -> bool {
        matches!(self, Self::Inserted(_))
    }
}

impl Storage {
    /// Atomically claims a non-null content hash for one Demo. If the bytes are
    /// already cataloged, only a previously unknown trusted match date may be
    /// added; conflicting known dates are rejected without changing either row.
    pub async fn put_content_addressed_demo(
        &self,
        demo: DemoRecord,
    ) -> Result<ContentAddressedDemoPut> {
        self.put_content_addressed_demo_observed(demo, None).await
    }

    /// Content-addressed insertion with a claim-time identity guard for an
    /// existing Demo whose ID may be reused for repaired bytes.
    pub async fn put_content_addressed_demo_observed(
        &self,
        demo: DemoRecord,
        expected_same_id: Option<DemoCatalogIdentity>,
    ) -> Result<ContentAddressedDemoPut> {
        let hash = demo.content_sha256.clone().ok_or_else(|| {
            vibe_cs_domain::DomainError::InvalidInput(
                "content-addressed Demo requires a SHA-256 fingerprint".to_owned(),
            )
        })?;
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(expected) = expected_same_id.as_ref() {
                if expected.id != demo.id {
                    return Err(vibe_cs_domain::DomainError::InvalidInput(
                        "observed Demo identity does not match the replacement ID".to_owned(),
                    )
                    .into());
                }
                let Some(current) = get_document::<DemoRecord>(&transaction, "demos", expected.id)?
                else {
                    return Err(vibe_cs_domain::DomainError::Conflict(
                        "linked Demo disappeared after the download claim".to_owned(),
                    )
                    .into());
                };
                if !demo_catalog_identity_matches(expected, &current) {
                    return Err(vibe_cs_domain::DomainError::Conflict(
                        "linked Demo changed after the download claim".to_owned(),
                    )
                    .into());
                }
            }
            let existing_json = transaction
                .query_row(
                    "SELECT document_json FROM demos WHERE content_sha256 = ?1 LIMIT 1",
                    [hash],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if let Some(existing_json) = existing_json {
                let mut existing = decode::<DemoRecord>(&existing_json)?;
                let match_date_changed = merge_trusted_match_date(&mut existing, demo.match_date)?;
                let requested_recovery = existing.id == demo.id && existing.path != demo.path;
                let recovered_missing =
                    if existing.status == DemoStatus::Missing || requested_recovery {
                        existing.path = demo.path;
                        existing.file_name = demo.file_name;
                        existing.file_size = demo.file_size;
                        existing.status = if transaction
                            .query_row(
                                "SELECT 1 FROM analyses WHERE demo_id = ?1 LIMIT 1",
                                [existing.id.to_string()],
                                |_| Ok(()),
                            )
                            .optional()?
                            .is_some()
                        {
                            DemoStatus::Ready
                        } else {
                            DemoStatus::Discovered
                        };
                        existing.updated_at = Utc::now();
                        true
                    } else {
                        false
                    };
                if match_date_changed || recovered_missing {
                    put_demo_row(&transaction, &existing)?;
                }
                transaction.commit()?;
                return Ok(ContentAddressedDemoPut::Existing(existing));
            }
            let mut demo = demo;
            if let Some(current) = get_document::<DemoRecord>(&transaction, "demos", demo.id)? {
                if current.path == demo.path && expected_same_id.is_none() {
                    return Err(vibe_cs_domain::DomainError::Conflict(
                        "content-addressed Demo replacement requires the atomic replacement API"
                            .to_owned(),
                    )
                    .into());
                }
                transaction.execute(
                    "DELETE FROM analyses WHERE demo_id = ?1",
                    [demo.id.to_string()],
                )?;
                demo.created_at = current.created_at;
                demo.display_name = current.display_name;
                demo.remark = current.remark;
            }
            put_demo_row(&transaction, &demo)?;
            transaction.commit()?;
            Ok(ContentAddressedDemoPut::Inserted(demo))
        })
        .await
    }

    /// Atomically replaces the bytes represented by one Demo and invalidates
    /// its analysis only after the new content hash is proven unclaimed.
    pub async fn replace_demo_content(&self, demo: DemoRecord) -> Result<DemoRecord> {
        let hash = demo.content_sha256.clone().ok_or_else(|| {
            vibe_cs_domain::DomainError::InvalidInput(
                "Demo content replacement requires a SHA-256 fingerprint".to_owned(),
            )
        })?;
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(current) = get_document::<DemoRecord>(&transaction, "demos", demo.id)? else {
                return Err(vibe_cs_domain::DomainError::NotFound("Demo".to_owned()).into());
            };
            if current.path != demo.path {
                return Err(vibe_cs_domain::DomainError::Conflict(
                    "Demo content replacement cannot change its cataloged path".to_owned(),
                )
                .into());
            }
            let conflicting_id = transaction
                .query_row(
                    "SELECT id FROM demos WHERE content_sha256 = ?1 AND id <> ?2 LIMIT 1",
                    params![hash, demo.id.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if conflicting_id.is_some() {
                return Err(vibe_cs_domain::DomainError::Conflict(
                    "Demo content is already cataloged at another path".to_owned(),
                )
                .into());
            }
            transaction.execute(
                "DELETE FROM analyses WHERE demo_id = ?1",
                [demo.id.to_string()],
            )?;
            put_demo_row(&transaction, &demo)?;
            transaction.commit()?;
            Ok(demo)
        })
        .await
    }

    /// Moves a content-addressed catalog row to a separately verified copy if
    /// and only if its database identity still matches the stale observation.
    pub async fn recover_content_addressed_demo(
        &self,
        recovery: DemoContentRecovery,
    ) -> Result<Option<DemoRecord>> {
        if recovery.expected.content_sha256 != recovery.verified_sha256 {
            return Err(vibe_cs_domain::DomainError::InvalidInput(
                "Demo recovery bytes do not match the cataloged fingerprint".to_owned(),
            )
            .into());
        }
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(mut current) =
                get_document::<DemoRecord>(&transaction, "demos", recovery.expected.id)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            if current.path != recovery.expected.path
                || current.status != recovery.expected.status
                || current.content_sha256.as_deref()
                    != Some(recovery.expected.content_sha256.as_str())
                || current.file_size != recovery.expected.file_size
            {
                return Err(vibe_cs_domain::DomainError::Conflict(
                    "content-addressed Demo changed before recovery".to_owned(),
                )
                .into());
            }
            current.path = recovery.verified_path;
            current.file_name = recovery.verified_file_name;
            current.file_size = recovery.verified_size;
            current.status = if transaction
                .query_row(
                    "SELECT 1 FROM analyses WHERE demo_id = ?1 LIMIT 1",
                    [current.id.to_string()],
                    |_| Ok(()),
                )
                .optional()?
                .is_some()
            {
                DemoStatus::Ready
            } else {
                DemoStatus::Discovered
            };
            current.updated_at = Utc::now();
            put_demo_row(&transaction, &current)?;
            transaction.commit()?;
            Ok(Some(current))
        })
        .await
    }

    /// Atomically invalidates a Demo whose observed file no longer validates,
    /// removing all byte-derived analysis and summary truth in the same write.
    pub async fn invalidate_demo_content(
        &self,
        expected: DemoRecord,
        observed_file_size: u64,
    ) -> Result<Option<DemoRecord>> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(mut current) = get_document::<DemoRecord>(&transaction, "demos", expected.id)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            if current.path != expected.path
                || current.status != expected.status
                || current.content_sha256 != expected.content_sha256
                || current.file_size != expected.file_size
                || current.updated_at != expected.updated_at
            {
                return Err(vibe_cs_domain::DomainError::Conflict(
                    "Demo changed before invalid content could be recorded".to_owned(),
                )
                .into());
            }
            transaction.execute(
                "DELETE FROM analyses WHERE demo_id = ?1",
                [current.id.to_string()],
            )?;
            current.status = DemoStatus::Failed;
            current.content_sha256 = None;
            current.file_size = observed_file_size;
            current.map_name = None;
            current.match_date = None;
            current.duration_seconds = None;
            current.total_rounds = None;
            current.team_a_name = None;
            current.team_b_name = None;
            current.team_a_score = None;
            current.team_b_score = None;
            current.player_names.clear();
            current.updated_at = Utc::now();
            put_demo_row(&transaction, &current)?;
            transaction.commit()?;
            Ok(Some(current))
        })
        .await
    }

    /// Reconciles a trusted match date with an existing Demo in one transaction.
    /// `None` never manufactures a date, and two different known dates conflict.
    pub async fn reconcile_demo_match_date(
        &self,
        id: Uuid,
        match_date: Option<DateTime<Utc>>,
    ) -> Result<Option<DemoRecord>> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(mut demo) = get_document::<DemoRecord>(&transaction, "demos", id)? else {
                transaction.commit()?;
                return Ok(None);
            };
            if merge_trusted_match_date(&mut demo, match_date)? {
                put_demo_row(&transaction, &demo)?;
            }
            transaction.commit()?;
            Ok(Some(demo))
        })
        .await
    }
}

pub(crate) fn demo_catalog_identity(demo: &DemoRecord) -> DemoCatalogIdentity {
    DemoCatalogIdentity {
        id: demo.id,
        path: demo.path.clone(),
        status: demo.status,
        content_sha256: demo.content_sha256.clone(),
        file_size: demo.file_size,
        updated_at: demo.updated_at,
    }
}

fn demo_catalog_identity_matches(expected: &DemoCatalogIdentity, current: &DemoRecord) -> bool {
    expected.id == current.id
        && expected.path == current.path
        && expected.status == current.status
        && expected.content_sha256 == current.content_sha256
        && expected.file_size == current.file_size
        && expected.updated_at == current.updated_at
}

pub(crate) fn merge_trusted_match_date(
    demo: &mut DemoRecord,
    trusted_match_date: Option<DateTime<Utc>>,
) -> Result<bool> {
    match (demo.match_date.as_ref(), trusted_match_date) {
        (Some(existing), Some(trusted)) if existing != &trusted => {
            Err(vibe_cs_domain::DomainError::Conflict(
                "trusted match date conflicts with the cataloged Demo".to_owned(),
            )
            .into())
        }
        (None, Some(trusted)) => {
            demo.match_date = Some(trusted);
            demo.updated_at = Utc::now();
            Ok(true)
        }
        _ => Ok(false),
    }
}
