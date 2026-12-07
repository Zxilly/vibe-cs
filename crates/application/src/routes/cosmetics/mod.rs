use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use vibe_cs_cosmetics::{
    CosmeticInspectionReport, CosmeticPatch, RewriteLimits, RewriteReport, RewriteRequest,
};
use vibe_cs_domain::{CosmeticPlan, DemoRecord};

use crate::{ApiError, ApiJson, ApiResult, AppState};
use ts_rs::TS;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/cosmetics/catalog", get(cosmetic_catalog))
        .route(
            "/api/cosmetics/catalog/items/{item_definition_index}/paint-kits/{paint_kit}/image",
            get(cosmetic_image),
        )
        .route("/api/demos/{id}/cosmetics", get(inspect_cosmetics))
        .route("/api/demos/{id}/cosmetics/rewrite", post(rewrite_cosmetics))
        .route(
            "/api/demos/{id}/cosmetics/plans",
            get(list_cosmetic_plans).post(create_cosmetic_plan),
        )
        .route(
            "/api/demos/{id}/cosmetics/plans/{plan_id}",
            put(update_cosmetic_plan).delete(delete_cosmetic_plan),
        )
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CosmeticPlanBody {
    name: String,
    patches: Vec<CosmeticPatch>,
}

async fn list_cosmetic_plans(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Vec<CosmeticPlan>>> {
    let demo = registered_demo(&state, &id).await?;
    Ok(Json(state.storage.list_cosmetic_plans(demo.id).await?))
}

async fn create_cosmetic_plan(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    ApiJson(body): ApiJson<CosmeticPlanBody>,
) -> ApiResult<(StatusCode, Json<CosmeticPlan>)> {
    let demo = registered_demo(&state, &id).await?;
    let (name, patches) = validated_plan_body(body)?;
    let now = Utc::now();
    let plan = state
        .storage
        .put_cosmetic_plan(CosmeticPlan {
            id: Uuid::new_v4(),
            demo_id: demo.id,
            name,
            patches,
            created_at: now,
            updated_at: now,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(plan)))
}

async fn update_cosmetic_plan(
    State(state): State<AppState>,
    AxumPath((id, plan_id)): AxumPath<(String, String)>,
    ApiJson(body): ApiJson<CosmeticPlanBody>,
) -> ApiResult<Json<CosmeticPlan>> {
    let demo = registered_demo(&state, &id).await?;
    let plan_id = parsed_uuid(&plan_id, "cosmetic plan id")?;
    let current = state
        .storage
        .get_cosmetic_plan(plan_id)
        .await?
        .filter(|plan| plan.demo_id == demo.id)
        .ok_or_else(|| ApiError::not_found("cosmetic plan"))?;
    let (name, patches) = validated_plan_body(body)?;
    Ok(Json(
        state
            .storage
            .put_cosmetic_plan(CosmeticPlan {
                name,
                patches,
                updated_at: Utc::now(),
                ..current
            })
            .await?,
    ))
}

async fn delete_cosmetic_plan(
    State(state): State<AppState>,
    AxumPath((id, plan_id)): AxumPath<(String, String)>,
) -> ApiResult<StatusCode> {
    let demo = registered_demo(&state, &id).await?;
    let plan_id = parsed_uuid(&plan_id, "cosmetic plan id")?;
    let current = state
        .storage
        .get_cosmetic_plan(plan_id)
        .await?
        .filter(|plan| plan.demo_id == demo.id)
        .ok_or_else(|| ApiError::not_found("cosmetic plan"))?;
    if state.storage.delete_cosmetic_plan(current.id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("cosmetic plan"))
    }
}

fn validated_plan_body(body: CosmeticPlanBody) -> ApiResult<(String, serde_json::Value)> {
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(ApiError::invalid(
            "cosmetic plan name must contain 1 to 80 characters",
        ));
    }
    RewriteRequest {
        patches: body.patches.clone(),
    }
    .validate(&RewriteLimits::default())
    .map_err(|error| ApiError::invalid(error.to_string()))?;
    let patches = serde_json::to_value(body.patches).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "serialization_failed",
            error.to_string(),
        )
    })?;
    Ok((name.to_owned(), patches))
}

fn parsed_uuid(value: &str, label: &str) -> ApiResult<Uuid> {
    Uuid::parse_str(value).map_err(|_| ApiError::invalid(format!("{label} must be a UUID")))
}

async fn cosmetic_catalog(
    State(state): State<AppState>,
) -> ApiResult<Json<crate::CosmeticCatalogDto>> {
    Ok(Json(state.cosmetics.catalog().await?))
}

async fn cosmetic_image(
    State(state): State<AppState>,
    AxumPath((item_definition_index, paint_kit)): AxumPath<(u16, u32)>,
) -> ApiResult<Response> {
    let image = state
        .cosmetics
        .image(item_definition_index, paint_kit)
        .await?;
    Ok((
        [
            (header::CONTENT_TYPE, image.mime_type),
            (
                header::CACHE_CONTROL,
                "private, max-age=86400, immutable".to_owned(),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        image.bytes,
    )
        .into_response())
}

async fn inspect_cosmetics(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<CosmeticInspectionReport>> {
    let demo = registered_demo(&state, &id).await?;
    Ok(Json(state.cosmetics.inspect(demo).await?))
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
struct CosmeticRewriteResponse {
    demo: DemoRecord,
    report: RewriteReport,
}

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
struct CosmeticRewriteBody {
    confirm_new_file: bool,
    patches: Vec<CosmeticPatch>,
}

async fn rewrite_cosmetics(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    ApiJson(request): ApiJson<CosmeticRewriteBody>,
) -> ApiResult<(StatusCode, Json<CosmeticRewriteResponse>)> {
    if !request.confirm_new_file {
        return Err(ApiError::invalid(
            "confirm_new_file must be true because rewriting creates a separate managed demo",
        ));
    }
    let demo = registered_demo(&state, &id).await?;
    let output = state
        .cosmetics
        .rewrite(
            demo,
            RewriteRequest {
                patches: request.patches,
            },
        )
        .await?;
    state
        .events
        .publish("demo", "created", Some(output.demo.id));
    Ok((
        StatusCode::CREATED,
        Json(CosmeticRewriteResponse {
            demo: output.demo,
            report: output.report,
        }),
    ))
}

async fn registered_demo(state: &AppState, id: &str) -> ApiResult<DemoRecord> {
    let id = parsed_uuid(id, "demo id")?;
    state
        .storage
        .get_demo(id)
        .await?
        .ok_or_else(|| ApiError::not_found("demo"))
}

#[cfg(test)]
mod tests;
