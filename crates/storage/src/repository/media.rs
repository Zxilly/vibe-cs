use chrono::{DateTime, Utc};
use rusqlite::{Connection, TransactionBehavior, params};
use uuid::Uuid;
use vibe_cs_domain::{MediaAsset, MediaProxyStatus, RecordedClip};

use super::{Storage, collect_documents, encode, get_document};
use crate::Result;

#[derive(Debug, Clone, PartialEq)]
pub enum MediaAssetUpdate {
    Updated(Box<MediaAsset>),
    NotFound,
    Busy,
    Conflict,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaProxyCleanupPlan {
    pub detached_paths: Vec<String>,
    pub generating_asset_ids: Vec<Uuid>,
}

impl Storage {
    pub async fn list_recorded_clips(&self) -> Result<Vec<RecordedClip>> {
        self.list_documents("recorded_clips", "created_at DESC")
            .await
    }

    pub async fn list_recorded_clips_limited(&self, limit: u32) -> Result<Vec<RecordedClip>> {
        self.run(move |connection| {
            let mut statement = connection.prepare(
                "SELECT document_json FROM recorded_clips ORDER BY created_at DESC LIMIT ?1",
            )?;
            let mut rows = statement.query([limit])?;
            collect_documents(&mut rows)
        })
        .await
    }

    pub async fn get_recorded_clip(&self, id: Uuid) -> Result<Option<RecordedClip>> {
        self.run(move |connection| get_document(connection, "recorded_clips", id))
            .await
    }

    pub async fn put_recorded_clip(&self, clip: RecordedClip) -> Result<RecordedClip> {
        self.run(move |connection| {
            let spec_fingerprint = clip
                .metadata
                .get("spec_fingerprint")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned);
            connection.execute(
                "INSERT INTO recorded_clips(id, demo_id, title, category, path, spec_fingerprint, created_at, document_json) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
                 ON CONFLICT(id) DO UPDATE SET demo_id = excluded.demo_id, title = excluded.title, \
                 category = excluded.category, path = excluded.path, spec_fingerprint = excluded.spec_fingerprint, \
                 document_json = excluded.document_json",
                params![
                    clip.id.to_string(),
                    clip.demo_id.map(|id| id.to_string()),
                    clip.title,
                    clip.category,
                    clip.path,
                    spec_fingerprint,
                    clip.created_at.to_rfc3339(),
                    encode(&clip)?
                ],
            )?;
            Ok(clip)
        })
        .await
    }

    /// Returns persisted recorded clips matching an exact recording specification fingerprint,
    /// ordered from newest to oldest.
    pub async fn find_recorded_clips_by_spec_fingerprint(
        &self,
        spec_fingerprint: String,
    ) -> Result<Vec<RecordedClip>> {
        self.run(move |connection| {
            let mut statement = connection.prepare(
                "SELECT document_json FROM recorded_clips \
                 WHERE spec_fingerprint = ?1 \
                    OR (spec_fingerprint IS NULL AND json_extract(document_json, '$.metadata.spec_fingerprint') = ?1) \
                 ORDER BY created_at DESC",
            )?;
            let mut rows = statement.query([spec_fingerprint])?;
            collect_documents(&mut rows)
        })
        .await
    }

    pub async fn delete_recorded_clip(&self, id: Uuid) -> Result<bool> {
        self.delete_document("recorded_clips", id).await
    }

    pub async fn list_assets(
        &self,
        project_id: Option<Uuid>,
    ) -> Result<Vec<vibe_cs_domain::MediaAsset>> {
        self.run(move |connection| {
            let mut statement = connection.prepare(
                "SELECT document_json FROM media_assets \
                 WHERE (?1 IS NULL OR project_id = ?1) ORDER BY created_at DESC",
            )?;
            let mut rows = statement.query([project_id.map(|id| id.to_string())])?;
            collect_documents(&mut rows)
        })
        .await
    }

    pub async fn get_asset(&self, id: Uuid) -> Result<Option<vibe_cs_domain::MediaAsset>> {
        self.run(move |connection| get_document(connection, "media_assets", id))
            .await
    }

    pub async fn put_asset(
        &self,
        asset: vibe_cs_domain::MediaAsset,
    ) -> Result<vibe_cs_domain::MediaAsset> {
        self.run(move |connection| {
            put_asset_row(connection, &asset)?;
            Ok(asset)
        })
        .await
    }

    pub async fn begin_media_proxy_generation(
        &self,
        id: Uuid,
        lease_id: Uuid,
        started_at: DateTime<Utc>,
        expires_at: DateTime<Utc>,
    ) -> Result<MediaAssetUpdate> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(mut asset) = get_document::<MediaAsset>(&transaction, "media_assets", id)?
            else {
                return Ok(MediaAssetUpdate::NotFound);
            };
            if matches!(
                &asset.proxy_status,
                MediaProxyStatus::Generating {
                    lease_id: current_lease,
                    expires_at: current_expiry,
                    ..
                } if *current_lease != Uuid::nil() && *current_expiry > started_at
            ) {
                return Ok(MediaAssetUpdate::Busy);
            }
            asset.proxy_status = MediaProxyStatus::Generating {
                started_at,
                lease_id,
                expires_at,
            };
            put_asset_row(&transaction, &asset)?;
            transaction.commit()?;
            Ok(MediaAssetUpdate::Updated(Box::new(asset)))
        })
        .await
    }

    pub async fn finish_media_proxy_generation(
        &self,
        asset: MediaAsset,
        lease_id: Uuid,
    ) -> Result<MediaAssetUpdate> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(current) = get_document::<MediaAsset>(&transaction, "media_assets", asset.id)?
            else {
                return Ok(MediaAssetUpdate::NotFound);
            };
            let owns_generation = matches!(
                &current.proxy_status,
                MediaProxyStatus::Generating { lease_id: current_lease, .. }
                    if *current_lease == lease_id
            );
            if !owns_generation || current.path != asset.path {
                return Ok(MediaAssetUpdate::Conflict);
            }
            put_asset_row(&transaction, &asset)?;
            transaction.commit()?;
            Ok(MediaAssetUpdate::Updated(Box::new(asset)))
        })
        .await
    }

    /// Converts expired proxy leases into retryable failures.
    pub async fn recover_expired_media_proxy_generations(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<MediaAsset>> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut statement = transaction.prepare("SELECT document_json FROM media_assets")?;
            let mut rows = statement.query([])?;
            let mut assets = collect_documents::<MediaAsset>(&mut rows)?;
            drop(rows);
            drop(statement);
            let mut recovered = Vec::new();
            for asset in &mut assets {
                let expired = matches!(
                    &asset.proxy_status,
                    MediaProxyStatus::Generating {
                        lease_id,
                        expires_at,
                        ..
                    } if *lease_id == Uuid::nil() || *expires_at <= now
                );
                if !expired {
                    continue;
                }
                asset.proxy_status = MediaProxyStatus::Failed {
                    message: "proxy generation lease expired and is safe to retry".to_owned(),
                    failed_at: now,
                };
                put_asset_row(&transaction, asset)?;
                recovered.push(asset.clone());
            }
            transaction.commit()?;
            Ok(recovered)
        })
        .await
    }

    pub async fn relink_media_asset(
        &self,
        id: Uuid,
        expected_path: String,
        mut replacement: MediaAsset,
    ) -> Result<MediaAssetUpdate> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(current) = get_document::<MediaAsset>(&transaction, "media_assets", id)?
            else {
                return Ok(MediaAssetUpdate::NotFound);
            };
            if matches!(&current.proxy_status, MediaProxyStatus::Generating { .. }) {
                return Ok(MediaAssetUpdate::Busy);
            }
            if current.path != expected_path {
                return Ok(MediaAssetUpdate::Conflict);
            }
            replacement.id = current.id;
            replacement.project_id = current.project_id;
            replacement.created_at = current.created_at;
            put_asset_row(&transaction, &replacement)?;
            transaction.commit()?;
            Ok(MediaAssetUpdate::Updated(Box::new(replacement)))
        })
        .await
    }

    /// Detaches reusable proxy files in one transaction. Callers can then
    /// delete the returned controlled paths; orphan scanning makes a failed
    /// deletion retryable without retaining a stale media reference.
    pub async fn prepare_media_proxy_cleanup(&self) -> Result<MediaProxyCleanupPlan> {
        self.run(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut statement = transaction.prepare("SELECT document_json FROM media_assets")?;
            let mut rows = statement.query([])?;
            let mut assets = collect_documents::<MediaAsset>(&mut rows)?;
            drop(rows);
            drop(statement);
            let mut plan = MediaProxyCleanupPlan::default();
            for asset in &mut assets {
                if matches!(&asset.proxy_status, MediaProxyStatus::Generating { .. }) {
                    plan.generating_asset_ids.push(asset.id);
                    continue;
                }
                let Some(path) = asset.proxy_path.take() else {
                    continue;
                };
                plan.detached_paths.push(path);
                asset.proxy_status = MediaProxyStatus::NotRequested;
                put_asset_row(&transaction, asset)?;
            }
            transaction.commit()?;
            Ok(plan)
        })
        .await
    }

    pub async fn delete_asset(&self, id: Uuid) -> Result<bool> {
        self.delete_document("media_assets", id).await
    }
}

fn put_asset_row(connection: &Connection, asset: &MediaAsset) -> Result<()> {
    connection.execute(
        "INSERT INTO media_assets(id, project_id, kind, name, path, created_at, document_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
         ON CONFLICT(id) DO UPDATE SET project_id = excluded.project_id, kind = excluded.kind, \
         name = excluded.name, path = excluded.path, document_json = excluded.document_json",
        params![
            asset.id.to_string(),
            asset.project_id.map(|id| id.to_string()),
            asset.kind,
            asset.name,
            asset.path,
            asset.created_at.to_rfc3339(),
            encode(asset)?
        ],
    )?;
    Ok(())
}
