use crate::safety;
use crate::scanner::{NodeResponse, ScanTree, SkippedEntry, SummaryResponse};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, RwLock};

const INDEX_HTML: &str = include_str!("../web/index.html");
const APP_CSS: &str = include_str!("../web/app.css");
const APP_JS: &str = include_str!("../web/app.js");

pub struct AppState {
    pub tree: RwLock<ScanTree>,
    pub token: String,
}

#[derive(Serialize)]
struct InfoResponse {
    root_path: String,
    size: u64,
    apparent_size: u64,
    file_count: u64,
    dir_count: u64,
    scan_duration_ms: u64,
    size_mode: &'static str,
    skipped_total: usize,
    skipped: Vec<SkippedEntry>,
    excluded_paths: Vec<String>,
}

#[derive(Deserialize)]
struct NodeQuery {
    depth: Option<usize>,
    max_children: Option<usize>,
    max_rows: Option<usize>,
}

#[derive(Deserialize)]
struct SummaryQuery {
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct NodeActionRequest {
    id: usize,
}

#[derive(Serialize)]
struct ActionResponse {
    ok: bool,
    message: String,
    freed_bytes: Option<u64>,
    root_size: Option<u64>,
}

#[derive(Serialize)]
struct ErrorResponse {
    error: String,
}

pub fn create_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(serve_index))
        .route("/app.css", get(serve_css))
        .route("/app.js", get(serve_js))
        .route("/api/info", get(get_info))
        .route("/api/node/{id}", get(get_node))
        .route("/api/summary/{id}", get(get_summary))
        .route("/api/reveal", post(post_reveal))
        .route("/api/trash", post(post_trash))
        .route("/api/rescan", post(post_rescan))
        .with_state(state)
}

async fn serve_index(State(state): State<Arc<AppState>>) -> Html<String> {
    Html(INDEX_HTML.replace("{{SESSION_TOKEN}}", &state.token))
}

async fn serve_css() -> Response {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        APP_CSS,
    )
        .into_response()
}

async fn serve_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        APP_JS,
    )
        .into_response()
}

async fn get_info(State(state): State<Arc<AppState>>) -> Result<Json<InfoResponse>, StatusCode> {
    let tree = state
        .tree
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let root = &tree.nodes[0];

    Ok(Json(InfoResponse {
        root_path: tree.root_path.to_string_lossy().to_string(),
        size: root.size,
        apparent_size: root.apparent_size,
        file_count: root.file_count,
        dir_count: root.dir_count,
        scan_duration_ms: tree.scan_duration_ms,
        size_mode: if tree.options.use_apparent_size {
            "apparent"
        } else {
            "allocated"
        },
        skipped_total: tree.skipped_total,
        skipped: tree.skipped.clone(),
        excluded_paths: tree
            .excluded_paths
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect(),
    }))
}

async fn get_node(
    State(state): State<Arc<AppState>>,
    Path(id): Path<usize>,
    Query(query): Query<NodeQuery>,
) -> Result<Json<NodeResponse>, (StatusCode, Json<ErrorResponse>)> {
    let tree = state.tree.read().map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: "Failed to lock scan tree.".to_string(),
            }),
        )
    })?;

    let depth = query.depth.unwrap_or(3).min(5);
    let max_children = query.max_children.unwrap_or(60).clamp(10, 200);
    let max_rows = query.max_rows.unwrap_or(500).clamp(20, 5000);
    let root_path = tree.root_path.clone();

    match tree.query_node(id, depth, max_children, max_rows, |p| {
        safety::can_delete_path(&root_path, p)
    }) {
        Some(resp) => Ok(Json(resp)),
        None => Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error: format!("Node {id} not found."),
            }),
        )),
    }
}

async fn get_summary(
    State(state): State<Arc<AppState>>,
    Path(id): Path<usize>,
    Query(query): Query<SummaryQuery>,
) -> Result<Json<SummaryResponse>, (StatusCode, Json<ErrorResponse>)> {
    let tree = state.tree.read().map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: "Failed to lock scan tree.".to_string(),
            }),
        )
    })?;

    let limit = query.limit.unwrap_or(50).clamp(5, 200);
    let root_path = tree.root_path.clone();

    match tree.summary(id, limit, |p| safety::can_delete_path(&root_path, p)) {
        Some(resp) => Ok(Json(resp)),
        None => Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error: format!("Node {id} not found."),
            }),
        )),
    }
}

fn verify_token(headers: &HeaderMap, expected: &str) -> Result<(), (StatusCode, Json<ErrorResponse>)> {
    let provided = headers
        .get("x-session-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if provided != expected {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ErrorResponse {
                error: "Invalid session token.".to_string(),
            }),
        ));
    }
    Ok(())
}

async fn post_reveal(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<NodeActionRequest>,
) -> Result<Json<ActionResponse>, (StatusCode, Json<ErrorResponse>)> {
    verify_token(&headers, &state.token)?;

    let (root_path, target_path) = {
        let tree = state.tree.read().map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "Failed to lock scan tree.".to_string(),
                }),
            )
        })?;
        let path = tree.node_path(req.id).ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: format!("Node {} not found.", req.id),
                }),
            )
        })?;
        (tree.root_path.clone(), path)
    };

    safety::reveal_in_finder(&root_path, &target_path).map_err(|err| {
        (
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse { error: err }),
        )
    })?;

    Ok(Json(ActionResponse {
        ok: true,
        message: format!("Revealed {} in file manager.", target_path.display()),
        freed_bytes: None,
        root_size: None,
    }))
}

async fn post_trash(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<NodeActionRequest>,
) -> Result<Json<ActionResponse>, (StatusCode, Json<ErrorResponse>)> {
    verify_token(&headers, &state.token)?;

    let (root_path, target_path, freed_bytes) = {
        let tree = state.tree.read().map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "Failed to lock scan tree.".to_string(),
                }),
            )
        })?;
        let node = tree.nodes.get(req.id).ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: format!("Node {} not found.", req.id),
                }),
            )
        })?;
        if node.deleted {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "Item is already deleted.".to_string(),
                }),
            ));
        }
        let path = tree.node_path(req.id).ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: "Path not found.".to_string(),
                }),
            )
        })?;
        (tree.root_path.clone(), path, node.size)
    };

    let move_root = root_path.clone();
    let move_target = target_path.clone();
    tokio::task::spawn_blocking(move || safety::move_to_trash(&move_root, &move_target))
        .await
        .map_err(|err| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: format!("Task failed: {err}"),
                }),
            )
        })?
        .map_err(|err| {
            (
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse { error: err }),
            )
        })?;

    let root_size = {
        let mut tree = state.tree.write().map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "Failed to update scan tree.".to_string(),
                }),
            )
        })?;
        tree.mark_deleted(req.id);
        tree.nodes[0].size
    };

    Ok(Json(ActionResponse {
        ok: true,
        message: format!("Moved {} to Trash.", target_path.display()),
        freed_bytes: Some(freed_bytes),
        root_size: Some(root_size),
    }))
}

async fn post_rescan(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<NodeActionRequest>,
) -> Result<Json<ActionResponse>, (StatusCode, Json<ErrorResponse>)> {
    verify_token(&headers, &state.token)?;

    let state_clone = Arc::clone(&state);
    let node_id = req.id;

    let root_size = tokio::task::spawn_blocking(move || {
        let mut tree = state_clone
            .tree
            .write()
            .map_err(|_| "Failed to lock scan tree.".to_string())?;
        let updated = tree
            .rescan_node(node_id)
            .map_err(|err| format!("Rescan failed: {err}"))?;
        if !updated {
            return Err(format!("Node {node_id} cannot be rescanned."));
        }
        Ok(tree.nodes[0].size)
    })
    .await
    .map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: format!("Task failed: {err}"),
            }),
        )
    })?
    .map_err(|err| {
        (
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse { error: err }),
        )
    })?;

    Ok(Json(ActionResponse {
        ok: true,
        message: "Rescan complete.".to_string(),
        freed_bytes: None,
        root_size: Some(root_size),
    }))
}
