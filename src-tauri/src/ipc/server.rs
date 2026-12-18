use axum::{
    extract::{ConnectInfo, State},
    http::{header, HeaderMap, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

/// Loopback port the IPC server binds. SynaptClip connects here.
const IPC_PORT: u16 = 57321;

/// Shared state handed to IPC route handlers. Cheap to clone (all fields are Arc).
#[derive(Clone)]
pub struct IpcState {
    /// Live discovery peer map, snapshotted per request.
    pub peer_map: crate::network::PeerMap,
    /// Device IDs of currently trusted peers.
    pub trusted_ids: Arc<Mutex<HashSet<String>>>,
    /// Persistent store.
    pub db: Arc<crate::storage::Db>,
    /// Local identity used to authenticate outbound transfers.
    pub identity: Arc<crate::trust::LocalIdentity>,
    /// Shared transfer queue the clip transfer is enqueued on.
    pub transfer_queue: Arc<crate::network::TransferQueue>,
    /// App handle so the spawned transfer can emit progress events.
    pub app: tauri::AppHandle,
}

#[derive(Serialize)]
struct HealthResponse {
    api_version: &'static str,
    synapt_version: &'static str,
    status: &'static str,
}

/// Start the loopback IPC server. Binding failure is logged and tolerated so the
/// rest of Synapt continues to run normally.
pub async fn start(state: IpcState) {
    let app = guard(
        Router::new()
            .route("/v1/health", get(health_handler))
            .route("/v1/peers", get(peers_handler))
            .route("/v1/clips/send", post(clips_send_handler))
            .route("/v1/peers/:peer_id/clips", get(peer_clips_handler)),
        IPC_PORT,
    )
    .with_state(state);

    let addr = SocketAddr::from(([127, 0, 0, 1], IPC_PORT));
    tracing::info!("IPC server listening on {}", addr);

    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(
                "IPC server failed to bind on port {}: {} - SynaptClip integration disabled",
                IPC_PORT,
                e
            );
            return;
        }
    };

    // ConnectInfo is required by the loopback middleware to read the remote IP.
    let service = app.into_make_service_with_connect_info::<SocketAddr>();
    if let Err(e) = axum::serve(listener, service).await {
        tracing::error!("IPC server error: {}", e);
    }
}

/// Put every route behind the loopback check and the web page check. `port` is
/// the port the `Host` header must name.
fn guard<S: Clone + Send + Sync + 'static>(routes: Router<S>, port: u16) -> Router<S> {
    routes
        .layer(axum::middleware::from_fn_with_state(port, reject_foreign_requests))
        .layer(axum::middleware::from_fn(require_loopback))
}

/// Why a request must be refused before it reaches a handler, if it must.
///
/// Browsers add `Origin` to cross-site requests, and a DNS rebinding page sends
/// its own domain as `Host`. SynaptClip's HTTP client does neither.
fn foreign_request_reason(headers: &HeaderMap, port: u16) -> Option<&'static str> {
    if headers.contains_key(header::ORIGIN) {
        return Some("Requests from web pages are not accepted.");
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().to_ascii_lowercase());
    let allowed = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    match host {
        Some(h) if allowed.contains(&h) => None,
        _ => Some("Only local requests to 127.0.0.1 or localhost are accepted."),
    }
}

/// Refuse requests with an `Origin` header or an unexpected `Host` with 403, so
/// web pages cannot list peers, read their clips or send clips.
async fn reject_foreign_requests(
    State(port): State<u16>,
    req: Request<axum::body::Body>,
    next: Next,
) -> Response {
    if let Some(reason) = foreign_request_reason(req.headers(), port) {
        tracing::warn!("ipc: refused a request to {}", req.uri().path());
        return api_error(StatusCode::FORBIDDEN, "forbidden", reason).into_response();
    }
    next.run(req).await
}

/// Decide whether a remote address is permitted: loopback only, otherwise 403.
fn check_loopback(addr: &SocketAddr) -> Result<(), StatusCode> {
    if addr.ip().is_loopback() {
        Ok(())
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

/// Reject any request that does not originate from a loopback address.
pub async fn require_loopback(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    req: Request<axum::body::Body>,
    next: Next,
) -> Result<Response, StatusCode> {
    if let Err(status) = check_loopback(&addr) {
        tracing::warn!("ipc: rejected non-loopback request from {}", addr);
        return Err(status);
    }
    Ok(next.run(req).await)
}

/// Map a failed peer clipboard request to the contract's status and error code.
fn peer_clips_error(
    kind: crate::network::clip_share::PeerRequestError,
) -> (StatusCode, Json<serde_json::Value>) {
    use crate::network::clip_share::PeerRequestError as E;
    let (status, code) = match kind {
        E::PeerNotFound => (StatusCode::NOT_FOUND, "peer_not_found"),
        E::NotShared => (StatusCode::FORBIDDEN, "not_shared"),
        E::ClipboardUnavailable => (StatusCode::BAD_GATEWAY, "peer_clipboard_unavailable"),
        E::Unsupported => (StatusCode::BAD_GATEWAY, "peer_unsupported"),
        E::Timeout => (StatusCode::GATEWAY_TIMEOUT, "peer_timeout"),
        E::Other => (StatusCode::BAD_GATEWAY, "peer_request_failed"),
    };
    api_error(status, code, kind.message())
}

/// Parse the optional `limit` and `query` parameters. A missing or invalid
/// limit means the default; the core caps apply either way.
fn peer_clips_params(params: &std::collections::HashMap<String, String>) -> (Option<usize>, Option<String>) {
    let limit = params.get("limit").and_then(|v| v.trim().parse::<usize>().ok());
    let query = params.get("query").map(|q| q.trim().to_string()).filter(|q| !q.is_empty());
    (limit, query)
}

/// GET /v1/peers/{peer_id}/clips: fetch a trusted, online peer's shared clips.
async fn peer_clips_handler(
    State(state): State<IpcState>,
    axum::extract::Path(peer_id): axum::extract::Path<String>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> (StatusCode, Json<serde_json::Value>) {
    use crate::network::clip_share;
    let (limit, query) = peer_clips_params(&params);
    let target = match clip_share::resolve_peer(&state.db, &state.peer_map, &peer_id).await {
        Ok(target) => target,
        Err(kind) => return peer_clips_error(kind),
    };
    match clip_share::request_clips(target.addr, &state.identity, &target.pubkey_b64, limit, query).await {
        Ok(snapshot) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "api_version": "1",
                "device":      { "id": target.device_id, "name": target.device_name },
                "fetched_at":  snapshot.fetched_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                "clips":       snapshot.clips,
                "truncated":   snapshot.truncated,
            })),
        ),
        Err(kind) => {
            tracing::info!("ipc: clipboard request to {} failed: {:?}", target.device_name, kind);
            peer_clips_error(kind)
        }
    }
}

async fn health_handler() -> Json<HealthResponse> {
    Json(HealthResponse {
        api_version: "1",
        synapt_version: env!("CARGO_PKG_VERSION"),
        status: "ok",
    })
}

/// Build the GET /v1/peers response body from a peer snapshot, keeping only peers
/// that are both trusted and online.
///
/// Trusted means the device completed the pairing ceremony and is in the trust
/// store; online means discovery still holds a presence entry for it, since stale
/// entries are evicted on timeout. Untrusted peers are excluded because Synapt has
/// no session key for them, so any clip send SynaptClip attempted would fail.
/// `online` is therefore always true and `last_seen` reflects the snapshot time.
fn peers_response(
    peers: &[synapt_core::Peer],
    trusted_ids: &HashSet<String>,
) -> serde_json::Value {
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let peer_list: Vec<serde_json::Value> = peers
        .iter()
        .filter(|p| trusted_ids.contains(&p.device_id.to_string()))
        .map(|p| {
            serde_json::json!({
                "id":        p.device_id.to_string(),
                "name":      p.device_name,
                "ip":        p.ip.to_string(),
                "port":      crate::network::TRANSFER_PORT,
                "online":    true,
                "last_seen": now,
            })
        })
        .collect();

    serde_json::json!({
        "api_version": "1",
        "peers": peer_list,
    })
}

async fn peers_handler(State(state): State<IpcState>) -> Json<serde_json::Value> {
    let trusted_ids = match state.trusted_ids.lock() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    let peers = crate::network::list_peers(&state.peer_map);
    Json(peers_response(&peers, &trusted_ids))
}

/// Body of POST /v1/clips/send. Fields default to empty so a body missing a field
/// is rejected by our own validation with the contract error shape, rather than by
/// the extractor with a non-conforming body.
#[derive(Deserialize)]
struct ClipSendRequest {
    #[serde(default)]
    peer_id: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    content_type: String,
}

/// Build a contract-shaped error response: { api_version, error, message }.
fn api_error(
    status: StatusCode,
    error: &str,
    message: &str,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        status,
        Json(serde_json::json!({
            "api_version": "1",
            "error":       error,
            "message":     message,
        })),
    )
}

/// Validate a clip-send request and resolve its target to a trusted, online peer.
/// On rejection returns (status, error_code, message) for `api_error`.
fn validate_and_resolve(
    body: &ClipSendRequest,
    peer_map: &crate::network::PeerMap,
    trusted_ids: &Arc<Mutex<HashSet<String>>>,
) -> Result<synapt_core::Peer, (StatusCode, &'static str, &'static str)> {
    // Only text is supported in v1.
    if body.content_type != "text" {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "unsupported_content_type",
            "Only content_type 'text' is supported in v1",
        ));
    }

    // Required fields must be present and non-empty.
    if body.peer_id.is_empty() || body.content.is_empty() {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "missing_fields",
            "peer_id and content are required",
        ));
    }

    // Resolve the peer; an unparseable id cannot match any known peer.
    let peer_id_uuid = uuid::Uuid::parse_str(&body.peer_id).map_err(|_| {
        (
            StatusCode::NOT_FOUND,
            "peer_not_found",
            "Invalid peer_id format",
        )
    })?;
    let peer = crate::network::list_peers(peer_map)
        .into_iter()
        .find(|p| p.device_id == peer_id_uuid)
        .ok_or((
            StatusCode::NOT_FOUND,
            "peer_not_found",
            "No peer with that ID is currently online",
        ))?;

    // The transfer layer rejects untrusted peers, so refuse early with a clear error.
    let is_trusted = trusted_ids
        .lock()
        .map(|set| set.contains(&peer.device_id.to_string()))
        .unwrap_or(false);
    if !is_trusted {
        return Err((
            StatusCode::NOT_FOUND,
            "peer_not_found",
            "Peer is not trusted. Pair the device first.",
        ));
    }

    Ok(peer)
}

// Own the temporary file so completion, errors, timeout and task cancellation
// all remove it. The OS may still leave it behind after a process crash.
struct ClipTempFile(std::path::PathBuf);

impl ClipTempFile {
    fn create(transfer_id: uuid::Uuid, content: &str) -> std::io::Result<Self> {
        use std::io::Write;
        let directory = std::env::temp_dir().join("synapt-clips");
        std::fs::create_dir_all(&directory)?;
        let path = directory.join(format!("{transfer_id}.txt"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        let temporary = Self(path);
        let result = file.write_all(content.as_bytes());
        drop(file);
        result?;
        Ok(temporary)
    }
}

impl Drop for ClipTempFile {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.0) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("ipc: could not remove clip temp file: {error}");
            }
        }
    }
}

async fn send_temp_clip(
    temporary: ClipTempFile,
    transfer: impl std::future::Future<Output = Result<(), crate::network::transfer::TransferError>>,
) -> Result<(), crate::network::transfer::TransferError> {
    let result = transfer.await;
    drop(temporary);
    result
}

/// POST /v1/clips/send - accept text from the local SynaptClip and deliver it to a
/// trusted peer over the existing encrypted transfer layer. Returns 202 immediately;
/// the transfer runs asynchronously.
async fn clips_send_handler(
    State(state): State<IpcState>,
    Json(body): Json<ClipSendRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let peer = match validate_and_resolve(&body, &state.peer_map, &state.trusted_ids) {
        Ok(p) => p,
        Err((status, error, message)) => return api_error(status, error, message),
    };

    // Preserve the <uuid>.txt name recognized by the receiver's clip webhook.
    let transfer_id = uuid::Uuid::new_v4();
    let temporary = match ClipTempFile::create(transfer_id, &body.content) {
        Ok(file) => file,
        Err(error) => {
            tracing::error!("ipc: failed to write clip temp file: {error}");
            return api_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "transfer_unavailable",
                "Could not prepare clip for transfer",
            );
        }
    };

    let identity = Arc::clone(&state.identity);
    let db = Arc::clone(&state.db);
    let queue = Arc::clone(&state.transfer_queue);
    let app = state.app.clone();
    let path = temporary.0.clone();
    let peer_name = peer.device_name.clone();
    let peer_ip = peer.ip;
    let peer_id = peer.device_id.to_string();

    tokio::spawn(async move {
        let transfer_id = transfer_id.to_string();
        let result = send_temp_clip(
            temporary,
            crate::network::transfer::push_clip_file(
                &transfer_id,
                &peer_id,
                peer_ip,
                &path,
                &identity,
                &db,
                &peer_name,
                &app,
                &queue,
            ),
        )
        .await;

        if let Err(e) = result {
            tracing::error!("ipc: clip transfer failed: {}", e);
        }
    });

    (
        StatusCode::ACCEPTED,
        Json(serde_json::json!({
            "api_version": "1",
            "transfer_id": transfer_id.to_string(),
            "status":      "queued",
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn clip_temp_file_is_removed_after_success_and_failure() {
        for fail in [false, true] {
            let temporary = ClipTempFile::create(uuid::Uuid::new_v4(), "clipboard text").unwrap();
            let path = temporary.0.clone();
            assert!(crate::ipc::webhook::is_synaptclip_clip(&path));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "clipboard text");
            let result = send_temp_clip(temporary, async {
                if fail {
                    Err(crate::network::transfer::TransferError::NotTrusted)
                } else {
                    Ok(())
                }
            })
            .await;
            assert_eq!(result.is_err(), fail);
            assert!(!path.exists());
        }
    }

    #[tokio::test]
    async fn clip_temp_file_is_removed_when_transfer_times_out() {
        let temporary = ClipTempFile::create(uuid::Uuid::new_v4(), "clipboard text").unwrap();
        let path = temporary.0.clone();
        let result = send_temp_clip(temporary, async {
            tokio::time::timeout(
                std::time::Duration::from_millis(1),
                std::future::pending::<()>(),
            )
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "test timeout"))?;
            Ok(())
        })
        .await;
        assert!(result.is_err());
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn clip_temp_file_is_removed_when_task_is_cancelled() {
        let temporary = ClipTempFile::create(uuid::Uuid::new_v4(), "clipboard text").unwrap();
        let path = temporary.0.clone();
        let (started, ready) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(send_temp_clip(temporary, async move {
            let _ = started.send(());
            std::future::pending().await
        }));
        ready.await.unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(!path.exists());
    }

    #[test]
    fn clip_temp_file_does_not_overwrite_or_remove_an_existing_file() {
        let id = uuid::Uuid::new_v4();
        let first = ClipTempFile::create(id, "original").unwrap();
        assert!(ClipTempFile::create(id, "replacement").is_err());
        assert_eq!(std::fs::read_to_string(&first.0).unwrap(), "original");
    }

    #[cfg(unix)]
    #[test]
    fn clip_temp_file_is_private_to_its_owner() {
        use std::os::unix::fs::PermissionsExt;
        let temporary = ClipTempFile::create(uuid::Uuid::new_v4(), "private").unwrap();
        assert_eq!(
            std::fs::metadata(&temporary.0)
                .unwrap()
                .permissions()
                .mode()
                & 0o077,
            0
        );
    }

    #[tokio::test]
    async fn health_handler_returns_version_one_and_ok() {
        let Json(resp) = health_handler().await;
        assert_eq!(resp.api_version, "1");
        assert_eq!(resp.status, "ok");
    }

    #[test]
    fn require_loopback_rejects_non_loopback() {
        let addr: SocketAddr = "192.168.1.1:1234".parse().unwrap();
        assert_eq!(check_loopback(&addr), Err(StatusCode::FORBIDDEN));
    }

    #[test]
    fn require_loopback_allows_loopback() {
        let addr: SocketAddr = "127.0.0.1:1234".parse().unwrap();
        assert_eq!(check_loopback(&addr), Ok(()));
    }

    /// Serve the real guard over HTTP and return the status for raw headers.
    async fn guarded_status(port: u16, method: &str, path: &str, headers: &str) -> (u16, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let request = format!("{method} {path} HTTP/1.1\r\n{headers}Connection: close\r\n\r\n");
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).await.unwrap();
        let status = response.split(' ').nth(1).unwrap().parse().unwrap();
        (status, response)
    }

    #[tokio::test]
    async fn web_page_requests_are_refused_on_every_route() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let ok = || async { "reached" };
        let app = guard(
            Router::new()
                .route("/v1/peers/:peer_id/clips", get(ok))
                .route("/v1/clips/send", post(ok)),
            port,
        );
        let server = tokio::spawn(async move {
            let service = app.into_make_service_with_connect_info::<SocketAddr>();
            axum::serve(listener, service).await.unwrap();
        });

        for (method, path) in [("GET", "/v1/peers/a/clips"), ("POST", "/v1/clips/send")] {
            for host in [format!("127.0.0.1:{port}"), format!("LOCALHOST:{port}")] {
                let (status, body) =
                    guarded_status(port, method, path, &format!("Host: {host}\r\n")).await;
                assert_eq!(status, 200, "{method} {path} {host}");
                assert!(body.ends_with("reached"));
            }
            for headers in [
                format!("Host: evil.example:{port}\r\n"),
                format!("Host: 127.0.0.1.evil.example:{port}\r\n"),
                "Host: 127.0.0.1\r\n".to_string(),
                format!("Host: 127.0.0.1:{}\r\n", port ^ 1),
                "Host: \r\n".to_string(),
                format!("Host: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\n"),
                format!("Host: 127.0.0.1:{port}\r\nOrigin: null\r\n"),
                format!("Host: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n"),
            ] {
                let (status, body) = guarded_status(port, method, path, &headers).await;
                assert_eq!(status, 403, "{method} {path} {headers}");
                assert!(body.contains(r#""error":"forbidden""#));
                assert!(!body.contains("reached"));
                assert!(!body.to_ascii_lowercase().contains("access-control-"));
            }
        }
        server.abort();
    }

    #[test]
    fn a_missing_host_is_refused() {
        assert!(foreign_request_reason(&HeaderMap::new(), IPC_PORT).is_some());
    }

    #[test]
    fn peers_handler_returns_api_version_one() {
        let body = peers_response(&[], &HashSet::new());
        assert_eq!(body["api_version"], "1");
    }

    #[test]
    fn peers_handler_empty_map_returns_empty_array() {
        let body = peers_response(&[], &HashSet::new());
        let arr = body["peers"].as_array().expect("peers must be an array");
        assert!(arr.is_empty());
    }

    /// Build an online discovery peer with a fixed id for the trust-filter tests.
    fn online_peer(device_id: uuid::Uuid) -> synapt_core::Peer {
        synapt_core::Peer {
            device_id,
            device_name: "Test Device".into(),
            ip: "192.168.1.42".parse().expect("literal is a valid IP"),
            pairing_port: crate::network::PAIRING_PORT,
            status: synapt_core::PeerStatus::Discovered,
        }
    }

    #[test]
    fn peers_handler_omits_online_peer_that_is_not_trusted() {
        let peer = online_peer(uuid::Uuid::nil());
        let body = peers_response(&[peer], &HashSet::new());
        let arr = body["peers"].as_array().expect("peers must be an array");
        assert!(
            arr.is_empty(),
            "an online but unpaired peer must not be advertised to SynaptClip"
        );
    }

    #[test]
    fn peers_handler_returns_peer_that_is_both_online_and_trusted() {
        let id = uuid::Uuid::nil();
        let trusted: HashSet<String> = std::iter::once(id.to_string()).collect();
        let body = peers_response(&[online_peer(id)], &trusted);
        let arr = body["peers"].as_array().expect("peers must be an array");
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["id"], id.to_string());
        assert_eq!(arr[0]["online"], true);
        assert_eq!(arr[0]["port"], crate::network::TRANSFER_PORT);
    }

    #[test]
    fn peers_handler_keeps_only_the_trusted_peer_of_a_mixed_set() {
        let trusted_id = uuid::Uuid::from_u128(1);
        let stranger_id = uuid::Uuid::from_u128(2);
        let trusted: HashSet<String> = std::iter::once(trusted_id.to_string()).collect();
        let body = peers_response(
            &[online_peer(trusted_id), online_peer(stranger_id)],
            &trusted,
        );
        let arr = body["peers"].as_array().expect("peers must be an array");
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["id"], trusted_id.to_string());
    }

    fn empty_state() -> (crate::network::PeerMap, Arc<Mutex<HashSet<String>>>) {
        (
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            Arc::new(Mutex::new(HashSet::new())),
        )
    }

    #[test]
    fn clips_send_rejects_unsupported_content_type() {
        let (peers, trusted) = empty_state();
        let body = ClipSendRequest {
            peer_id: "some-id".into(),
            content: "data".into(),
            content_type: "image".into(),
        };
        let err = validate_and_resolve(&body, &peers, &trusted).unwrap_err();
        assert_eq!(err.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(err.1, "unsupported_content_type");
    }

    #[test]
    fn clips_send_rejects_empty_peer_id() {
        let (peers, trusted) = empty_state();
        let body = ClipSendRequest {
            peer_id: String::new(),
            content: "data".into(),
            content_type: "text".into(),
        };
        let err = validate_and_resolve(&body, &peers, &trusted).unwrap_err();
        assert_eq!(err.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(err.1, "missing_fields");
    }

    #[test]
    fn clips_send_rejects_peer_not_in_map() {
        let (peers, trusted) = empty_state();
        let body = ClipSendRequest {
            peer_id: "00000000-0000-0000-0000-000000000000".into(),
            content: "data".into(),
            content_type: "text".into(),
        };
        let err = validate_and_resolve(&body, &peers, &trusted).unwrap_err();
        assert_eq!(err.0, StatusCode::NOT_FOUND);
        assert_eq!(err.1, "peer_not_found");
    }

    #[test]
    fn api_error_has_contract_shape() {
        let (status, Json(v)) =
            api_error(StatusCode::NOT_FOUND, "peer_not_found", "nope");
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(v["api_version"], "1");
        assert_eq!(v["error"], "peer_not_found");
        assert_eq!(v["message"], "nope");
    }

    #[test]
    fn peer_clip_errors_follow_the_contract() {
        use crate::network::clip_share::PeerRequestError as E;
        let cases = [
            (E::PeerNotFound, 404, "peer_not_found"),
            (E::NotShared, 403, "not_shared"),
            (E::ClipboardUnavailable, 502, "peer_clipboard_unavailable"),
            (E::Unsupported, 502, "peer_unsupported"),
            (E::Timeout, 504, "peer_timeout"),
        ];
        for (kind, status, code) in cases {
            let (s, Json(v)) = peer_clips_error(kind);
            assert_eq!(s.as_u16(), status);
            assert_eq!(v["api_version"], "1");
            assert_eq!(v["error"], code);
            assert!(v["message"].as_str().is_some_and(|m| !m.is_empty()));
        }
    }

    #[test]
    fn peer_clip_params_are_lenient() {
        let mut p = std::collections::HashMap::new();
        assert_eq!(peer_clips_params(&p), (None, None));
        p.insert("limit".to_string(), "abc".to_string());
        p.insert("query".to_string(), "  ".to_string());
        assert_eq!(peer_clips_params(&p), (None, None));
        p.insert("limit".to_string(), "7".to_string());
        p.insert("query".to_string(), " git ".to_string());
        assert_eq!(peer_clips_params(&p), (Some(7), Some("git".to_string())));
    }
}
