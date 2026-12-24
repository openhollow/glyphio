// SPDX-License-Identifier: Apache-2.0
//! Encrypted sync of a person's own snippets between their devices.
//!
//! Records arrive sealed with a key this server never sees, so there is nothing here to
//! validate beyond their size and ordering fields. Everything is keyed by the authenticated
//! `sub`: no route takes one, so nobody, an owner included, can name someone else's store.

use axum::extract::{Query, State};
use axum::{Extension, Json};
use serde::Deserialize;
use sync_proto::{
    limits, PersonalAck, PersonalChanges, PersonalInfo, PersonalKey, PersonalPush,
};

use crate::auth::Identity;
use crate::error::ApiError;
use crate::routes::check_short;
use crate::storage::AuditEntry;
use crate::{rbac, AppState};

/// What `/v1/me` says about it: `None` when the operator turned it off.
pub async fn info(state: &AppState, id: &Identity) -> Result<Option<PersonalInfo>, ApiError> {
    if !state.personal {
        return Ok(None);
    }
    Ok(Some(PersonalInfo {
        key_id: state.storage.personal_key(&id.sub).await.map_err(ApiError::Storage)?,
        max_sealed: state.storage.max_sealed(),
    }))
}

fn offered(state: &AppState) -> Result<(), ApiError> {
    if state.personal {
        Ok(())
    } else {
        Err(ApiError::NotFound)
    }
}

fn check_key_id(key_id: &str) -> Result<(), ApiError> {
    if key_id.len() == 32 && key_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(ApiError::Validation("keyId must be 32 hex characters".into()))
    }
}

fn wrong_key() -> ApiError {
    ApiError::Conflict("these snippets are stored under a different sync key".into())
}

pub async fn start(
    State(state): State<AppState>,
    Extension(id): Extension<Identity>,
    Json(body): Json<PersonalKey>,
) -> Result<Json<PersonalInfo>, ApiError> {
    offered(&state)?;
    check_key_id(&body.key_id)?;
    let current =
        state.storage.personal_start(&id.sub, &body.key_id).await.map_err(ApiError::Storage)?;
    if current != body.key_id {
        return Err(wrong_key());
    }
    rbac::audit_log(&state, AuditEntry::new(&id.sub, "personal.start")).await;
    Ok(Json(PersonalInfo { key_id: Some(current), max_sealed: state.storage.max_sealed() }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesParams {
    key_id: String,
    #[serde(default)]
    since: u64,
}

pub async fn changes(
    State(state): State<AppState>,
    Extension(id): Extension<Identity>,
    Query(params): Query<ChangesParams>,
) -> Result<Json<PersonalChanges>, ApiError> {
    offered(&state)?;
    state
        .storage
        .personal_changes(&id.sub, &params.key_id, params.since)
        .await
        .map_err(ApiError::Storage)?
        .map(Json)
        .ok_or_else(wrong_key)
}

pub async fn push(
    State(state): State<AppState>,
    Extension(id): Extension<Identity>,
    Json(batch): Json<PersonalPush>,
) -> Result<Json<PersonalAck>, ApiError> {
    offered(&state)?;
    if batch.records.is_empty() || batch.records.len() > limits::MAX_BATCH {
        return Err(ApiError::Validation(format!(
            "a batch holds 1 to {} records",
            limits::MAX_BATCH
        )));
    }
    for r in &batch.records {
        check_short(&r.id, "id")?;
        check_short(&r.updated_at, "updatedAt")?;
        if r.sealed.len() > state.storage.max_sealed() {
            return Err(ApiError::Validation(format!("record {} too large", r.id)));
        }
    }
    let records = state
        .storage
        .personal_merge(&id.sub, &batch)
        .await
        .map_err(ApiError::Storage)?
        .ok_or_else(wrong_key)?;
    Ok(Json(PersonalAck { records }))
}

pub async fn erase(
    State(state): State<AppState>,
    Extension(id): Extension<Identity>,
) -> Result<Json<serde_json::Value>, ApiError> {
    offered(&state)?;
    state.storage.personal_erase(&id.sub).await.map_err(ApiError::Storage)?;
    rbac::audit_log(&state, AuditEntry::new(&id.sub, "personal.erase")).await;
    Ok(Json(serde_json::json!({ "erased": true })))
}
