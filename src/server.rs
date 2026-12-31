use crate::safety;
use crate::scanner::{
    NodeResponse, ScanProgress, ScanTree, SkippedEntry, SnapshotNode, SummaryResponse,
};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

const INDEX_HTML: &str = include_str!("../web/index.html");
const APP_CSS: &str = include_str!("../web/app.css");
const APP_JS: &str = include_str!("../web/app.js");

pub struct AppState {
    pub tree: RwLock<Option<ScanTree>>,
    pub scan_error: RwLock<Option<String>>,
    pub progress: Arc<ScanProgress>,
    pub token: String,
}

#[derive(Serialize)]
struct ProgressResponse {
    status: &'static str,
    root_path: String,
    files_scanned: u64,
    dirs_scanned: u64,
    bytes_scanned: u64,
    elapsed_ms: u64,
    current_path: String,
    error: Option<String>,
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
    exported_at_unix: Option<u64>,
}

#[derive(Serialize)]
struct StaticSnapshot {
    info: InfoResponse,
    tree: SnapshotNode,
    summary: SummaryResponse,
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
        .route("/api/progress", get(get_progress))
        .route("/api/info", get(get_info))
        .route("/api/node/{id}", get(get_node))
        .route("/api/summary/{id}", get(get_summary))
        .route("/api/export", get(get_export))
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

fn build_info_response(tree: &ScanTree, exported_at_unix: Option<u64>) -> InfoResponse {
    let root = &tree.nodes[0];
    InfoResponse {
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
        exported_at_unix,
    }
}

fn err_response(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<ErrorResponse>) {
    (status, Json(ErrorResponse { error: msg.into() }))
}

async fn get_progress(State(state): State<Arc<AppState>>) -> Json<ProgressResponse> {
    let has_tree = state.tree.read().map(|g| g.is_some()).unwrap_or(false);
    let scan_err = state.scan_error.read().ok().and_then(|g| g.clone());

    let status = if has_tree {
        "ready"
    } else if scan_err.is_some() {
        "error"
    } else {
        "scanning"
    };

    let current_path = state
        .progress
        .current_path
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();

    Json(ProgressResponse {
        status,
        root_path: state.progress.root_path.to_string_lossy().to_string(),
        files_scanned: state.progress.files_scanned.load(Ordering::Relaxed),
        dirs_scanned: state.progress.dirs_scanned.load(Ordering::Relaxed),
        bytes_scanned: state.progress.bytes_scanned.load(Ordering::Relaxed),
        elapsed_ms: state.progress.started_at.elapsed().as_millis() as u64,
        current_path,
        error: scan_err,
    })
}

async fn get_info(
    State(state): State<Arc<AppState>>,
) -> Result<Json<InfoResponse>, (StatusCode, Json<ErrorResponse>)> {
    let guard = state
        .tree
        .read()
        .map_err(|_| err_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to lock scan tree."))?;
    let tree = guard
        .as_ref()
        .ok_or_else(|| err_response(StatusCode::SERVICE_UNAVAILABLE, "Scan is still in progress."))?;

    Ok(Json(build_info_response(tree, None)))
}

async fn get_node(
    State(state): State<Arc<AppState>>,
    Path(id): Path<usize>,
    Query(query): Query<NodeQuery>,
) -> Result<Json<NodeResponse>, (StatusCode, Json<ErrorResponse>)> {
    let guard = state
        .tree
        .read()
        .map_err(|_| err_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to lock scan tree."))?;
    let tree = guard
        .as_ref()
        .ok_or_else(|| err_response(StatusCode::SERVICE_UNAVAILABLE, "Scan is still in progress."))?;

    let depth = query.depth.unwrap_or(3).min(5);
    let max_children = query.max_children.unwrap_or(60).clamp(10, 200);
    let max_rows = query.max_rows.unwrap_or(500).clamp(20, 5000);
    let root_path = tree.root_path.clone();

    match tree.query_node(id, depth, max_children, max_rows, |p| {
        safety::can_delete_path(&root_path, p)
    }) {
        Some(resp) => Ok(Json(resp)),
        None => Err(err_response(StatusCode::NOT_FOUND, format!("Node {id} not found."))),
    }
}

async fn get_summary(
    State(state): State<Arc<AppState>>,
    Path(id): Path<usize>,
    Query(query): Query<SummaryQuery>,
) -> Result<Json<SummaryResponse>, (StatusCode, Json<ErrorResponse>)> {
    let guard = state
        .tree
        .read()
        .map_err(|_| err_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to lock scan tree."))?;
    let tree = guard
        .as_ref()
        .ok_or_else(|| err_response(StatusCode::SERVICE_UNAVAILABLE, "Scan is still in progress."))?;

    let limit = query.limit.unwrap_or(50).clamp(5, 200);
    let root_path = tree.root_path.clone();

    match tree.summary(id, limit, |p| safety::can_delete_path(&root_path, p)) {
        Some(resp) => Ok(Json(resp)),
        None => Err(err_response(StatusCode::NOT_FOUND, format!("Node {id} not found."))),
    }
}

async fn get_export(
    State(state): State<Arc<AppState>>,
) -> Result<Response, (StatusCode, Json<ErrorResponse>)> {
    let guard = state
        .tree
        .read()
        .map_err(|_| err_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to lock scan tree."))?;
    let tree = guard
        .as_ref()
        .ok_or_else(|| err_response(StatusCode::SERVICE_UNAVAILABLE, "Scan is still in progress."))?;

    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let summary = tree
        .summary(0, 100, |_| false)
        .ok_or_else(|| err_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to build summary."))?;

    let snapshot = StaticSnapshot {
        info: build_info_response(tree, Some(now_unix)),
        tree: tree.build_snapshot_tree(6, 80),
        summary,
    };

    let json = serde_json::to_string(&snapshot).map_err(|err| {
        err_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to serialize snapshot: {err}"),
        )
    })?;

    // Escape closing script sequences and line separators for safe inline HTML embedding
    let safe_json = json
        .replace("</", "<\\/")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");

    let safe_js = APP_JS.replace("</script>", "<\\/script>");
    let html = INDEX_HTML
        .replace("{{SESSION_TOKEN}}", "")
        .replace(
            r#"<link rel="stylesheet" href="/app.css" />"#,
            &format!("<style>\n{APP_CSS}\n</style>"),
        )
        .replace(
            r#"<script src="/app.js"></script>"#,
            &format!(
                "<script>window.__STATIC_SNAPSHOT__ = {safe_json};</script>\n<script>\n{safe_js}\n</script>"
            ),
        );

    let filename = format!("space-analyzer-snapshot-{now_unix}.html");
    let disposition = format!("attachment; filename=\"{filename}\"");

    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        html,
    )
        .into_response())
}

fn verify_token(headers: &HeaderMap, expected: &str) -> Result<(), (StatusCode, Json<ErrorResponse>)> {
    let provided = headers
        .get("x-session-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if provided != expected {
        return Err(err_response(StatusCode::FORBIDDEN, "Invalid session token."));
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
        let guard = state
            .tree
            .read()
            .map_err(|_| err_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to lock scan tree."))?;
        let tree = guard
            .as_ref()
            .ok_or_else(|| err_response(StatusCode::SERVICE_UNAVAILABLE, "Scan is still in progress."))?;
        let path = tree
            .node_path(req.id)
            .ok_or_else(|| err_response(StatusCode::NOT_FOUND, format!("Node {} not found.", req.id)))?;
        (tree.root_path.clone(), path)
    };

    safety::reveal_in_finder(&root_path, &target_path)
        .map_err(|err| err_response(StatusCode::BAD_REQUEST, err))?;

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
        let guard = state
            .tree
            .read()
            .map_err(|_| err_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to lock scan tree."))?;
        let tree = guard
            .as_ref()
            .ok_or_else(|| err_response(StatusCode::SERVICE_UNAVAILABLE, "Scan is still in progress."))?;
        let node = tree
            .nodes
            .get(req.id)
            .ok_or_else(|| err_response(StatusCode::NOT_FOUND, format!("Node {} not found.", req.id)))?;
        if node.deleted {
            return Err(err_response(StatusCode::BAD_REQUEST, "Item is already deleted."));
        }
        let path = tree
            .node_path(req.id)
            .ok_or_else(|| err_response(StatusCode::NOT_FOUND, "Path not found."))?;
        (tree.root_path.clone(), path, node.size)
    };

    let move_root = root_path.clone();
    let move_target = target_path.clone();
    tokio::task::spawn_blocking(move || safety::move_to_trash(&move_root, &move_target))
        .await
        .map_err(|err| err_response(StatusCode::INTERNAL_SERVER_ERROR, format!("Task failed: {err}")))?
        .map_err(|err| err_response(StatusCode::BAD_REQUEST, err))?;

    let root_size = {
        let mut guard = state
            .tree
            .write()
            .map_err(|_| err_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to update scan tree."))?;
        let tree = guard
            .as_mut()
            .ok_or_else(|| err_response(StatusCode::SERVICE_UNAVAILABLE, "Scan is still in progress."))?;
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
        let mut guard = state_clone
            .tree
            .write()
            .map_err(|_| "Failed to lock scan tree.".to_string())?;
        let tree = guard
            .as_mut()
            .ok_or_else(|| "Scan is still in progress.".to_string())?;
        let updated = tree
            .rescan_node(node_id)
            .map_err(|err| format!("Rescan failed: {err}"))?;
        if !updated {
            return Err(format!("Node {node_id} cannot be rescanned."));
        }
        Ok(tree.nodes[0].size)
    })
    .await
    .map_err(|err| err_response(StatusCode::INTERNAL_SERVER_ERROR, format!("Task failed: {err}")))?
    .map_err(|err| err_response(StatusCode::BAD_REQUEST, err))?;

    Ok(Json(ActionResponse {
        ok: true,
        message: "Rescan complete.".to_string(),
        freed_bytes: None,
        root_size: Some(root_size),
    }))
}
