//! `/v1/channels*`: the owner's, and nobody else's (no key, ember or friend
//! reaches it; the owner's other nodes get what they show by sync). What lets
//! more out needs the vault open too; stopping never does.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde_json::{json, Value};

use crate::http::{require_owner, ApiError, AuthInfo};
use crate::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/channels", get(list))
        .route("/v1/channels/{id}/connect", post(connect))
        .route("/v1/channels/{id}/pair", post(pair))
        .route("/v1/channels/{id}/places", get(places))
        .route("/v1/channels/{id}/settings", post(settings))
        .route("/v1/channels/{id}/test", post(test))
        .route("/v1/channels/{id}/{act}", post(act))
}

fn wrong(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
}

fn may_change(state: &AppState, auth: &AuthInfo) -> Result<(), ApiError> {
    require_owner(auth, "change your messaging channels")?;
    if state.store.vault_status().0 {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "unlock the vault to change what leaves Hearthloom".into(),
        ));
    }
    Ok(())
}

/// The list as it is now: what every change answers with.
async fn now(state: AppState) -> Result<Json<Value>, ApiError> {
    let view = crate::scoped::spawn_blocking(move || -> anyhow::Result<Value> {
        let mut view = super::view(&state)?;
        if view["vault_open"] == true {
            view["choices"] = crate::http::compartment_choices(&state);
        }
        Ok(view)
    })
    .await
    .map_err(anyhow::Error::from)??;
    Ok(Json(view))
}

async fn list(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthInfo>,
) -> Result<Json<Value>, ApiError> {
    require_owner(&auth, "see your messaging channels")?;
    now(state).await
}

async fn connect(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthInfo>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    may_change(&state, &auth)?;
    let said = super::connect(&state, &id, &body["tokens"], body["take_over"] == true)
        .await
        .map_err(wrong)?;
    let mut view = now(state).await?;
    view["said"] = json!(said);
    Ok(view)
}

async fn pair(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthInfo>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    may_change(&state, &auth)?;
    Ok(Json(super::pair(&state, &id).await.map_err(wrong)?))
}

async fn places(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthInfo>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_owner(&auth, "see your messaging channels")?;
    Ok(Json(super::places(&state, &id).await.map_err(wrong)?))
}

async fn settings(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthInfo>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    may_change(&state, &auth)?;
    super::settings(&state, &id, &body).await.map_err(wrong)?;
    now(state).await
}

async fn test(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthInfo>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    require_owner(&auth, "send a test")?;
    let sent = super::test(&state, &id, body["agent"].as_str())
        .await
        .map_err(wrong)?;
    Ok(Json(json!(sent)))
}

async fn act(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthInfo>,
    Path((id, act)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    if ["resume", "answer-on"].contains(&act.as_str()) {
        may_change(&state, &auth)?;
    } else {
        require_owner(&auth, "stop your messaging channels")?;
    }
    let st = state.clone();
    crate::scoped::spawn_blocking(move || super::act(&st, &id, &act))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(wrong)?;
    now(state).await
}
