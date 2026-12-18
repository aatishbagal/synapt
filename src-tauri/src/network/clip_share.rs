//! Clipboard sharing between trusted devices, and exact path checks on a peer.
//!
//! Synapt owns trust, so it also owns who may read this device's clipboard
//! history: a peer may fetch clips only when `clipboard_share_all` is on or the
//! user granted that device. Default is off for everyone. The responder runs
//! only after the session handshake (which already requires the requester to be
//! trusted), checks the permission, then asks the local SynaptClip for a
//! snapshot and trims it to the core caps. Raw internal errors never reach the
//! peer, and logs record the peer and the outcome, never clip content.
//!
//! The path check answers whether an exact path exists on this device, only
//! inside the shared folders. A path outside them gets the same "not found" as
//! a missing one, so a peer cannot probe the rest of the disk.
//!
//! Compatibility: an older Synapt fails to parse an unknown message type and
//! closes the connection without replying. The requester treats a closed
//! connection after a successful handshake as [`PeerRequestError::Unsupported`].

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use synapt_core::{clamp_clip_limit, truncate_chars, ClipSnapshot, CLIP_QUERY_MAX_CHARS};
use tokio::net::TcpStream;

use crate::ipc::clip_client::{self, ClipAccessKind};
use crate::network::search_server::SearchMsg;
use crate::network::{read_enc, session_handshake_client, write_enc, SessionError};
use crate::search::path_list::{self, PathStyle};
use crate::storage::Db;
use crate::trust::LocalIdentity;

/// Settings key: share this device's clipboard with every trusted device.
pub const SHARE_ALL_KEY: &str = "clipboard_share_all";

/// Time the responder allows the local SynaptClip to answer.
pub const RESPONDER_CLIP_TIMEOUT: Duration = Duration::from_secs(2);

/// Overall time a request to a peer may take, connect to answer.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Reason sent when the user has not shared their clipboard with the requester.
pub const DENIED_NOT_SHARED: &str = "not_shared";

/// Reasons sent when sharing is allowed but no clips can be produced.
pub const UNAVAILABLE_NOT_RUNNING: &str = "synaptclip_not_running";
/// SynaptClip on the responder is too old to list clips.
pub const UNAVAILABLE_UNSUPPORTED: &str = "synaptclip_unsupported";
/// Any other failure on the responder, without details.
pub const UNAVAILABLE_ERROR: &str = "error";

/// Whether a peer may read this device's clips.
pub fn may_share_clipboard(share_all: bool, has_grant: bool) -> bool {
    share_all || has_grant
}

/// Read the share-all setting; anything but "true" is off.
pub async fn share_all_enabled(db: &Db) -> bool {
    matches!(db.get_setting(SHARE_ALL_KEY).await, Ok(Some(v)) if v == "true")
}

async fn peer_label(db: &Db, peer_id: &str) -> String {
    db.get_trusted_peers()
        .await
        .ok()
        .and_then(|peers| peers.into_iter().find(|p| p.device_id == peer_id))
        .map(|p| p.device_name)
        .unwrap_or_else(|| peer_id.to_string())
}

/// Answer a peer's `clips_request`. `clip_base` is SynaptClip's local API.
pub async fn respond_clips(
    db: &Db,
    peer_id: &str,
    limit: usize,
    query: Option<String>,
    clip_base: &str,
) -> SearchMsg {
    let name = peer_label(db, peer_id).await;
    let has_grant = db.has_clipboard_grant(peer_id).await.unwrap_or(false);
    if !may_share_clipboard(share_all_enabled(db).await, has_grant) {
        tracing::info!("clipboard request from {name}: denied (not shared)");
        return SearchMsg::ClipsDenied { reason: DENIED_NOT_SHARED.to_string() };
    }
    let limit = clamp_clip_limit(Some(limit));
    let query = query.map(|q| truncate_chars(&q, CLIP_QUERY_MAX_CHARS).0);
    match clip_client::fetch_clips(clip_base, Some(limit), query.as_deref(), RESPONDER_CLIP_TIMEOUT).await {
        Ok(mut snapshot) => {
            snapshot.enforce_caps(limit);
            tracing::info!(
                "clipboard request from {name}: sent {} clips{}",
                snapshot.clips.len(),
                if snapshot.truncated { " (truncated)" } else { "" }
            );
            SearchMsg::ClipsSnapshot { snapshot }
        }
        Err(e) => {
            let reason = match e.kind {
                ClipAccessKind::NotRunning => UNAVAILABLE_NOT_RUNNING,
                ClipAccessKind::Unsupported => UNAVAILABLE_UNSUPPORTED,
                ClipAccessKind::Other => UNAVAILABLE_ERROR,
            };
            tracing::info!("clipboard request from {name}: unavailable ({reason})");
            SearchMsg::ClipsUnavailable { reason: reason.to_string() }
        }
    }
}

/// What a peer learns about a path that exists in a shared folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemotePathInfo {
    /// Full path on the peer, usable with a file request.
    pub path: String,
    /// File or folder name.
    pub name: String,
    /// Whether it is a folder.
    pub is_dir: bool,
    /// Size in bytes, for files.
    #[serde(default)]
    pub size: Option<u64>,
    /// Last modification time in Unix seconds.
    #[serde(default)]
    pub modified: Option<i64>,
}

/// Resolve typed input (quoted or not) to a full path with this device's rules.
fn typed_path(input: &str, style: PathStyle, home: Option<&Path>, system_root: &Path) -> Option<PathBuf> {
    let text = path_list::unquote(input, style).unwrap_or_else(|| input.trim().to_string());
    let parsed = path_list::parse_path(&text, style)?;
    let root = match &parsed.root {
        path_list::PathRoot::Absolute => system_root.to_path_buf(),
        path_list::PathRoot::Home => home?.to_path_buf(),
        path_list::PathRoot::Drive(letter) => PathBuf::from(format!("{letter}:\\")),
        path_list::PathRoot::Unc { server, share } => PathBuf::from(format!(r"\\{server}\{share}\")),
    };
    let mut full = parsed.dirs.iter().fold(root, |p, seg| p.join(seg));
    if !parsed.filter.is_empty() {
        full = full.join(&parsed.filter);
    }
    Some(full)
}

/// Check one exact path for a peer, only inside `shared_dirs`. Blocking.
pub fn check_shared_path(
    input: &str,
    shared_dirs: &[String],
    style: PathStyle,
    home: Option<&Path>,
    system_root: &Path,
) -> Option<RemotePathInfo> {
    let full = typed_path(input, style, home, system_root)?;
    if !crate::network::transfer::is_path_allowed(&full, shared_dirs) {
        return None;
    }
    let meta = std::fs::metadata(&full).ok()?;
    Some(RemotePathInfo {
        name: full
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| full.to_string_lossy().to_string()),
        path: full.to_string_lossy().to_string(),
        is_dir: meta.is_dir(),
        size: meta.is_file().then_some(meta.len()),
        modified: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64),
    })
}

/// Answer a peer's `path_check_request`.
pub async fn respond_path_check(db: &Db, peer_id: &str, input: String) -> SearchMsg {
    let name = peer_label(db, peer_id).await;
    let shared_dirs = db.get_shared_dirs().await.unwrap_or_default();
    let ctx = path_list::ListContext::for_platform(false, 1);
    let entry = tokio::task::spawn_blocking(move || {
        check_shared_path(&input, &shared_dirs, ctx.style, ctx.home.as_deref(), &ctx.system_root)
    })
    .await
    .ok()
    .flatten();
    tracing::info!(
        "path check from {name}: {}",
        if entry.is_some() { "found in a shared folder" } else { "not found" }
    );
    SearchMsg::PathCheckResult { found: entry.is_some(), entry }
}

/// Why a request to a peer failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerRequestError {
    /// Not trusted here, or not online.
    PeerNotFound,
    /// The peer has not shared its clipboard with this device, or no longer trusts it.
    NotShared,
    /// SynaptClip on the peer is not running or too old.
    ClipboardUnavailable,
    /// The peer runs a Synapt without this request.
    Unsupported,
    /// No answer within [`REQUEST_TIMEOUT`].
    Timeout,
    /// Anything else.
    Other,
}

impl PeerRequestError {
    /// A short message for logs and the UI.
    pub fn message(self) -> &'static str {
        match self {
            PeerRequestError::PeerNotFound => "That device is not paired or not online",
            PeerRequestError::NotShared => "That device has not shared its clipboard with this one",
            PeerRequestError::ClipboardUnavailable => {
                "SynaptClip is not running on that device, or needs an update"
            }
            PeerRequestError::Unsupported => "That device needs a newer version of Synapt",
            PeerRequestError::Timeout => "That device did not answer in time",
            PeerRequestError::Other => "The request to that device failed",
        }
    }
}

/// A trusted, online peer ready to be contacted.
#[derive(Debug, Clone)]
pub struct PeerTarget {
    /// Device id.
    pub device_id: String,
    /// Display name.
    pub device_name: String,
    /// Stored public key, for the session handshake.
    pub pubkey_b64: String,
    /// Address of the peer's search server.
    pub addr: SocketAddr,
}

/// Find a peer that is both trusted and online.
pub async fn resolve_peer(
    db: &Db,
    peer_map: &crate::network::PeerMap,
    device_id: &str,
) -> Result<PeerTarget, PeerRequestError> {
    let trusted = db
        .get_trusted_peers()
        .await
        .map_err(|_| PeerRequestError::Other)?
        .into_iter()
        .find(|p| p.device_id == device_id)
        .ok_or(PeerRequestError::PeerNotFound)?;
    let ip = {
        let map = peer_map.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        map.get(device_id).map(|e| e.peer.ip).ok_or(PeerRequestError::PeerNotFound)?
    };
    Ok(PeerTarget {
        device_id: trusted.device_id,
        device_name: trusted.device_name,
        pubkey_b64: trusted.pubkey_b64,
        addr: SocketAddr::new(ip, crate::network::SEARCH_PORT),
    })
}

/// Send one request and read one answer, mapping a closed connection after
/// the handshake to [`PeerRequestError::Unsupported`].
async fn exchange(
    addr: SocketAddr,
    identity: &LocalIdentity,
    peer_pubkey_b64: &str,
    request: &SearchMsg,
) -> Result<SearchMsg, PeerRequestError> {
    let mut stream = TcpStream::connect(addr).await.map_err(|_| PeerRequestError::PeerNotFound)?;
    let local_id = identity.device_id.to_string();
    let key = session_handshake_client(&mut stream, &local_id, identity, peer_pubkey_b64)
        .await
        .map_err(|e| match e {
            SessionError::NotTrusted => PeerRequestError::NotShared,
            _ => PeerRequestError::Other,
        })?;
    let bytes = serde_json::to_vec(request).map_err(|_| PeerRequestError::Other)?;
    write_enc(&mut stream, &key, &bytes).await.map_err(|_| PeerRequestError::Other)?;
    let reply = match read_enc(&mut stream, &key).await {
        Ok(reply) => reply,
        Err(SessionError::Io(e))
            if matches!(
                e.kind(),
                std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
            ) =>
        {
            return Err(PeerRequestError::Unsupported)
        }
        Err(_) => return Err(PeerRequestError::Other),
    };
    serde_json::from_slice(&reply).map_err(|_| PeerRequestError::Unsupported)
}

/// Fetch a peer's clipboard snapshot, re-applying the core caps to its answer.
pub async fn request_clips(
    addr: SocketAddr,
    identity: &LocalIdentity,
    peer_pubkey_b64: &str,
    limit: Option<usize>,
    query: Option<String>,
) -> Result<ClipSnapshot, PeerRequestError> {
    request_clips_within(addr, identity, peer_pubkey_b64, limit, query, REQUEST_TIMEOUT).await
}

async fn request_clips_within(
    addr: SocketAddr,
    identity: &LocalIdentity,
    peer_pubkey_b64: &str,
    limit: Option<usize>,
    query: Option<String>,
    timeout: Duration,
) -> Result<ClipSnapshot, PeerRequestError> {
    let limit = clamp_clip_limit(limit);
    let request = SearchMsg::ClipsRequest {
        limit,
        query: query.map(|q| truncate_chars(q.trim(), CLIP_QUERY_MAX_CHARS).0).filter(|q| !q.is_empty()),
    };
    let reply = tokio::time::timeout(timeout, exchange(addr, identity, peer_pubkey_b64, &request))
        .await
        .map_err(|_| PeerRequestError::Timeout)??;
    match reply {
        SearchMsg::ClipsSnapshot { mut snapshot } => {
            snapshot.enforce_caps(limit);
            Ok(snapshot)
        }
        SearchMsg::ClipsDenied { .. } => Err(PeerRequestError::NotShared),
        SearchMsg::ClipsUnavailable { .. } => Err(PeerRequestError::ClipboardUnavailable),
        _ => Err(PeerRequestError::Other),
    }
}

/// Ask a peer whether an exact path exists in its shared folders.
pub async fn request_path_check(
    addr: SocketAddr,
    identity: &LocalIdentity,
    peer_pubkey_b64: &str,
    input: &str,
) -> Result<Option<RemotePathInfo>, PeerRequestError> {
    let request = SearchMsg::PathCheckRequest { input: input.to_string() };
    let reply = tokio::time::timeout(REQUEST_TIMEOUT, exchange(addr, identity, peer_pubkey_b64, &request))
        .await
        .map_err(|_| PeerRequestError::Timeout)??;
    match reply {
        SearchMsg::PathCheckResult { entry, .. } => Ok(entry),
        _ => Err(PeerRequestError::Other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::TrustedPeerRow;
    use axum::{routing::get, Json, Router};
    use std::sync::Arc;

    async fn trust(db: &Db, other: &LocalIdentity) {
        db.upsert_trusted_peer(&TrustedPeerRow {
            device_id: other.device_id.to_string(),
            device_name: other.device_name.clone(),
            pubkey_b64: other.pubkey_b64.clone(),
            fingerprint: "fp".into(),
            paired_at: 1,
            last_seen: None,
        })
        .await
        .expect("trust");
    }

    /// Two devices in one process: (responder db, responder identity, requester identity).
    async fn pair() -> (Arc<Db>, Arc<LocalIdentity>, LocalIdentity, Db) {
        let a_db = Db::open_in_memory().await.expect("db a");
        let b_db = Db::open_in_memory().await.expect("db b");
        let a = crate::trust::init_identity(&a_db).await.expect("id a");
        let b = crate::trust::init_identity(&b_db).await.expect("id b");
        trust(&a_db, &b).await;
        trust(&b_db, &a).await;
        (Arc::new(a_db), Arc::new(a), b, b_db)
    }

    async fn mock_synaptclip(clips: usize, content: String) -> String {
        let app = Router::new().route(
            "/v1/clips",
            get(move || {
                let content = content.clone();
                async move {
                    let list: Vec<_> = (0..clips)
                        .map(|i| {
                            serde_json::json!({
                                "id": i, "content": content, "created_at": "2026-12-01T10:00:00Z",
                                "source_label": "Notes", "pinned": false
                            })
                        })
                        .collect();
                    Json(serde_json::json!({"api_version": "1", "clips": list, "truncated": false}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    fn closed_base() -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", l.local_addr().expect("addr"));
        drop(l);
        base
    }

    /// Serve sessions with the production dispatcher, minus the search engine.
    async fn responder(db: Arc<Db>, identity: Arc<LocalIdentity>, clip_base: String) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (db, identity, base) = (Arc::clone(&db), Arc::clone(&identity), clip_base.clone());
                tokio::spawn(async move {
                    let _ = crate::network::search_server::serve_session(stream, identity, db, None, &base).await;
                });
            }
        });
        addr
    }

    /// Accepts the handshake, then closes on the request, as Synapt 0.6.x does
    /// for a message type it does not know.
    async fn old_responder(db: Arc<Db>, identity: Arc<LocalIdentity>) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (db, identity) = (Arc::clone(&db), Arc::clone(&identity));
                tokio::spawn(async move {
                    if let Ok((key, _)) = crate::network::session_handshake_server(&mut stream, &identity, &db).await {
                        let raw = read_enc(&mut stream, &key).await.unwrap_or_default();
                        #[derive(Deserialize)]
                        #[serde(tag = "type", rename_all = "snake_case")]
                        #[allow(dead_code)]
                        enum OldMsg {
                            SearchRequest { query: String, max_results: usize },
                            LaunchRequest { source_path: String },
                        }
                        assert!(serde_json::from_slice::<OldMsg>(&raw).is_err());
                    }
                });
            }
        });
        addr
    }

    #[test]
    fn permission_matrix() {
        assert!(!may_share_clipboard(false, false));
        assert!(may_share_clipboard(true, false));
        assert!(may_share_clipboard(false, true));
        assert!(may_share_clipboard(true, true));
    }

    #[tokio::test]
    async fn default_off_then_grant_then_revoke() {
        let (a_db, a, b, _b_db) = pair().await;
        let base = mock_synaptclip(3, "secret clip".into()).await;
        let addr = responder(Arc::clone(&a_db), Arc::clone(&a), base).await;
        let b_id = b.device_id.to_string();

        // Off for everyone by default, and the denial carries no content.
        let denied = respond_clips(&a_db, &b_id, 10, None, &mock_synaptclip(1, "secret".into()).await).await;
        let json = serde_json::to_string(&denied).expect("json");
        assert!(!json.contains("secret"));
        assert_eq!(request_clips(addr, &b, &a.pubkey_b64, None, None).await, Err(PeerRequestError::NotShared));

        a_db.set_clipboard_grant(&b_id, true, 5).await.expect("grant");
        let snap = request_clips(addr, &b, &a.pubkey_b64, Some(2), None).await.expect("clips");
        assert_eq!(snap.clips.len(), 2);
        assert_eq!(snap.clips[0].content, "secret clip");

        a_db.set_clipboard_grant(&b_id, false, 6).await.expect("ungrant");
        assert_eq!(request_clips(addr, &b, &a.pubkey_b64, None, None).await, Err(PeerRequestError::NotShared));

        // Share-all opens it without creating a grant.
        a_db.set_setting(SHARE_ALL_KEY, "true").await.expect("share all");
        assert!(request_clips(addr, &b, &a.pubkey_b64, None, None).await.is_ok());
        assert!(!a_db.has_clipboard_grant(&b_id).await.expect("grant read"));
    }

    #[tokio::test]
    async fn revoking_trust_removes_the_grant_and_access() {
        let (a_db, a, b, _b_db) = pair().await;
        let b_id = b.device_id.to_string();
        a_db.set_clipboard_grant(&b_id, true, 5).await.expect("grant");
        let addr = responder(Arc::clone(&a_db), Arc::clone(&a), mock_synaptclip(1, "x".into()).await).await;
        assert!(request_clips(addr, &b, &a.pubkey_b64, None, None).await.is_ok());

        crate::trust::revoke_peer(&a_db, &b_id).await.expect("revoke");
        assert!(!a_db.has_clipboard_grant(&b_id).await.expect("grant read"));
        // Re-pairing later does not bring the old grant back.
        trust(&a_db, &b).await;
        assert!(!a_db.has_clipboard_grant(&b_id).await.expect("grant read"));
        // While unpaired the handshake itself is refused.
        crate::trust::revoke_peer(&a_db, &b_id).await.expect("revoke");
        assert_eq!(request_clips(addr, &b, &a.pubkey_b64, None, None).await, Err(PeerRequestError::NotShared));
    }

    #[tokio::test]
    async fn limit_is_clamped_and_payload_trimmed() {
        let (a_db, a, b, _b_db) = pair().await;
        a_db.set_setting(SHARE_ALL_KEY, "true").await.expect("share all");
        // About 24 KB per clip: the 80-clip body stays under the client's raw
        // body guard, while 50 clips are still far over the 512 KiB snapshot cap.
        let heavy = "\u{1F600}".repeat(6_000);
        let addr = responder(Arc::clone(&a_db), Arc::clone(&a), mock_synaptclip(80, heavy).await).await;
        let snap = request_clips(addr, &b, &a.pubkey_b64, Some(10_000), None).await.expect("clips");
        assert!(snap.clips.len() <= synapt_core::CLIP_SNAPSHOT_MAX_LIMIT);
        assert!(snap.truncated);
        assert!(snap.clips.iter().all(|c| c.content.chars().count() <= synapt_core::CLIP_MAX_CHARS));
        let size = serde_json::to_vec(&snap).expect("json").len();
        assert!(size <= synapt_core::CLIP_SNAPSHOT_MAX_BYTES);
        assert!(size < crate::network::crypto::MAX_FRAME_BYTES);
    }

    #[tokio::test]
    async fn synaptclip_down_on_the_peer_is_unavailable() {
        let (a_db, a, b, _b_db) = pair().await;
        a_db.set_setting(SHARE_ALL_KEY, "true").await.expect("share all");
        let addr = responder(Arc::clone(&a_db), Arc::clone(&a), closed_base()).await;
        assert_eq!(
            request_clips(addr, &b, &a.pubkey_b64, None, None).await,
            Err(PeerRequestError::ClipboardUnavailable)
        );
    }

    #[tokio::test]
    async fn older_synapt_peer_is_unsupported() {
        let (a_db, a, b, _b_db) = pair().await;
        let addr = old_responder(Arc::clone(&a_db), Arc::clone(&a)).await;
        assert_eq!(
            request_clips(addr, &b, &a.pubkey_b64, None, None).await,
            Err(PeerRequestError::Unsupported)
        );
    }

    #[tokio::test]
    async fn offline_peer_is_not_found_and_silent_peer_times_out() {
        let (_a_db, a, b, _b_db) = pair().await;
        let closed: SocketAddr = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            l.local_addr().expect("addr")
        };
        assert_eq!(
            request_clips(closed, &b, &a.pubkey_b64, None, None).await,
            Err(PeerRequestError::PeerNotFound)
        );

        // Accepts the connection and never answers.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let silent = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((s, _)) = listener.accept().await {
                held.push(s);
            }
        });
        let started = std::time::Instant::now();
        let result =
            request_clips_within(silent, &b, &a.pubkey_b64, None, None, Duration::from_millis(300)).await;
        assert_eq!(result, Err(PeerRequestError::Timeout));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn unknown_peer_is_not_found() {
        let db = Db::open_in_memory().await.expect("db");
        let map: crate::network::PeerMap = Default::default();
        assert_eq!(resolve_peer(&db, &map, "nope").await.err(), Some(PeerRequestError::PeerNotFound));
        // Trusted but offline is also not found.
        let other_db = Db::open_in_memory().await.expect("db");
        let other = crate::trust::init_identity(&other_db).await.expect("id");
        trust(&db, &other).await;
        assert_eq!(
            resolve_peer(&db, &map, &other.device_id.to_string()).await.err(),
            Some(PeerRequestError::PeerNotFound)
        );
    }

    #[tokio::test]
    async fn path_check_only_answers_inside_shared_folders() {
        let base = std::env::temp_dir().join(format!("synapt-pathcheck-{}", uuid::Uuid::new_v4()));
        let shared = base.join("shared");
        let private = base.join("private");
        std::fs::create_dir_all(shared.join("sub")).expect("mkdir");
        std::fs::create_dir_all(&private).expect("mkdir");
        std::fs::write(shared.join("sub").join("a b.txt"), b"hello").expect("write");
        std::fs::write(private.join("secret.txt"), b"no").expect("write");

        let (a_db, a, b, _b_db) = pair().await;
        a_db.add_shared_dir(&shared.to_string_lossy()).await.expect("share");
        let addr = responder(Arc::clone(&a_db), Arc::clone(&a), closed_base()).await;

        let inside = format!("\"{}\"", shared.join("sub").join("a b.txt").display());
        let found = request_path_check(addr, &b, &a.pubkey_b64, &inside).await.expect("check");
        let entry = found.expect("found");
        assert_eq!(entry.name, "a b.txt");
        assert_eq!(entry.size, Some(5));
        assert!(!entry.is_dir);

        // Outside the share and missing look identical to the requester.
        let outside = private.join("secret.txt").display().to_string();
        assert_eq!(request_path_check(addr, &b, &a.pubkey_b64, &outside).await, Ok(None));
        let escape = format!("{}/../private/secret.txt", shared.display());
        assert_eq!(request_path_check(addr, &b, &a.pubkey_b64, &escape).await, Ok(None));
        let missing = shared.join("nope.txt").display().to_string();
        assert_eq!(request_path_check(addr, &b, &a.pubkey_b64, &missing).await, Ok(None));
        std::fs::remove_dir_all(base).ok();
    }
}
