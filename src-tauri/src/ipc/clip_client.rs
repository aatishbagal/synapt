//! Client for SynaptClip's local clip API on 127.0.0.1:57322.
//!
//! Contract (SynaptClip implements it in 0.7.0; additive within api_version 1):
//! - `GET /v1/clips?limit=&query=` returns
//!   `{api_version, clips: [{id, content, created_at, source_label, pinned}], truncated}`
//!   with text clips only, newest or best match first.
//! - `POST /v1/clips/{id}/copy` puts that clip on the clipboard through
//!   SynaptClip's own copy path, so it is not captured again as a new clip.
//!   Answers 200 (or 204); 404 with `{"error": "clip_not_found"}` when the id is
//!   unknown.
//!
//! An older SynaptClip has neither route and answers a bare 404, which maps to
//! [`ClipAccessKind::Unsupported`]. Calls are made only on a user action (typing
//! after the `clip:` prefix, choosing a clip, or a peer's request); nothing here
//! polls.

use std::time::Duration;

use chrono::{DateTime, Utc};
use synapt_core::{
    clamp_clip_limit, truncate_chars, ClipSnapshot, ClipSummary, CLIP_QUERY_MAX_CHARS,
    CLIP_SNAPSHOT_MAX_BYTES,
};

/// SynaptClip's local API base URL.
pub const SYNAPTCLIP_BASE: &str = "http://127.0.0.1:57322";

/// Time allowed for a call from this device's UI.
pub const LOCAL_TIMEOUT: Duration = Duration::from_millis(1500);

/// Largest raw response body accepted before parsing. Generous compared to the
/// snapshot cap, since an older or misbehaving SynaptClip may not trim its
/// payload; anything larger is refused rather than buffered.
const MAX_RESPONSE_BYTES: usize = 4 * CLIP_SNAPSHOT_MAX_BYTES;

/// Characters kept in a single-line preview.
pub const PREVIEW_CHARS: usize = 160;

/// Why a clip call failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipAccessKind {
    /// Nothing is listening on SynaptClip's port.
    NotRunning,
    /// SynaptClip is running but too old to have the route.
    Unsupported,
    /// Timeouts, bad responses, unknown clip ids and anything else.
    Other,
}

/// A typed clip error the UI can show something useful for.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, thiserror::Error)]
#[error("{message}")]
pub struct ClipAccessError {
    /// Machine-readable kind.
    pub kind: ClipAccessKind,
    /// Human-readable description for logs and the UI.
    pub message: String,
}

impl ClipAccessError {
    fn new(kind: ClipAccessKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
}

fn map_send_error(e: &reqwest::Error) -> ClipAccessError {
    if e.is_timeout() {
        ClipAccessError::new(ClipAccessKind::Other, "SynaptClip did not answer in time")
    } else if e.is_connect() {
        ClipAccessError::new(ClipAccessKind::NotRunning, "SynaptClip is not running")
    } else {
        ClipAccessError::new(ClipAccessKind::Other, "Could not reach SynaptClip")
    }
}

fn client(timeout: Duration) -> Result<reqwest::Client, ClipAccessError> {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| ClipAccessError::new(ClipAccessKind::Other, format!("http client: {e}")))
}

#[derive(serde::Deserialize)]
struct ClipsResponse {
    #[serde(default)]
    clips: Vec<ClipSummary>,
    #[serde(default)]
    truncated: bool,
}

#[derive(serde::Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: String,
}

/// Read a body, refusing anything over `max` bytes.
async fn read_capped(mut response: reqwest::Response, max: usize) -> Result<Vec<u8>, ClipAccessError> {
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if body.len() + chunk.len() > max {
                    return Err(ClipAccessError::new(
                        ClipAccessKind::Other,
                        "SynaptClip sent a response that is too large",
                    ));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => return Ok(body),
            Err(e) => return Err(map_send_error(&e)),
        }
    }
}

/// Fetch recent or matching clips from SynaptClip at `base`, then apply every
/// core cap (count, characters per clip, total size).
pub async fn fetch_clips(
    base: &str,
    limit: Option<usize>,
    query: Option<&str>,
    timeout: Duration,
) -> Result<ClipSnapshot, ClipAccessError> {
    let limit = clamp_clip_limit(limit);
    let mut params: Vec<(&str, String)> = vec![("limit", limit.to_string())];
    if let Some(q) = query.map(str::trim).filter(|q| !q.is_empty()) {
        params.push(("query", truncate_chars(q, CLIP_QUERY_MAX_CHARS).0));
    }
    let response = client(timeout)?
        .get(format!("{base}/v1/clips"))
        .query(&params)
        .send()
        .await
        .map_err(|e| map_send_error(&e))?;

    match response.status().as_u16() {
        200 => {}
        404 | 405 => {
            return Err(ClipAccessError::new(
                ClipAccessKind::Unsupported,
                "This SynaptClip version cannot share clips. Update SynaptClip.",
            ))
        }
        code => {
            return Err(ClipAccessError::new(
                ClipAccessKind::Other,
                format!("SynaptClip answered with status {code}"),
            ))
        }
    }
    let body = read_capped(response, MAX_RESPONSE_BYTES).await?;
    let parsed: ClipsResponse = serde_json::from_slice(&body).map_err(|_| {
        ClipAccessError::new(ClipAccessKind::Other, "SynaptClip sent an unreadable clip list")
    })?;
    let mut snapshot = ClipSnapshot {
        clips: parsed.clips,
        truncated: parsed.truncated,
        fetched_at: Utc::now(),
    };
    snapshot.enforce_caps(limit);
    Ok(snapshot)
}

/// Ask SynaptClip at `base` to copy clip `id` to the clipboard.
pub async fn copy_clip(base: &str, id: i64, timeout: Duration) -> Result<(), ClipAccessError> {
    let response = client(timeout)?
        .post(format!("{base}/v1/clips/{id}/copy"))
        .header("Content-Type", "application/json")
        .body("{}")
        .send()
        .await
        .map_err(|e| map_send_error(&e))?;
    match response.status().as_u16() {
        200..=299 => Ok(()),
        404 => {
            let body = read_capped(response, 64 * 1024).await.unwrap_or_default();
            let known = serde_json::from_slice::<ErrorBody>(&body)
                .map(|b| b.error == "clip_not_found")
                .unwrap_or(false);
            if known {
                Err(ClipAccessError::new(ClipAccessKind::Other, "That clip no longer exists"))
            } else {
                Err(ClipAccessError::new(
                    ClipAccessKind::Unsupported,
                    "This SynaptClip version cannot copy clips for Synapt. Update SynaptClip.",
                ))
            }
        }
        code => Err(ClipAccessError::new(
            ClipAccessKind::Other,
            format!("SynaptClip answered with status {code}"),
        )),
    }
}

/// A clip as the overlay lists it: a one-line preview, not the full content.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ClipPreview {
    /// SynaptClip's id, passed back to `copy_local_clip`.
    pub id: i64,
    /// First characters of the clip with all whitespace runs collapsed to one space.
    pub preview: String,
    /// Length of the clip text in characters, as received.
    pub length: usize,
    /// When the clip was captured.
    pub created_at: DateTime<Utc>,
    /// Where the clip came from.
    pub source_label: Option<String>,
    /// Whether the user pinned it.
    pub pinned: bool,
    /// Whether the clip was cut to the size cap before it reached Synapt.
    pub content_truncated: bool,
}

/// The overlay's clip list.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ClipPreviewList {
    /// Clips in SynaptClip's order.
    pub clips: Vec<ClipPreview>,
    /// Whether more clips matched than were returned.
    pub truncated: bool,
}

/// Collapse whitespace to single spaces and cut to [`PREVIEW_CHARS`].
pub fn single_line_preview(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, PREVIEW_CHARS).0
}

/// Turn a snapshot into the small list the overlay needs.
pub fn to_previews(snapshot: ClipSnapshot) -> ClipPreviewList {
    ClipPreviewList {
        truncated: snapshot.truncated,
        clips: snapshot
            .clips
            .into_iter()
            .map(|c| ClipPreview {
                id: c.id,
                preview: single_line_preview(&c.content),
                length: c.content.chars().count(),
                created_at: c.created_at,
                source_label: c.source_label,
                pinned: c.pinned,
                content_truncated: c.content_truncated,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::{Path, Query},
        http::StatusCode,
        routing::{get, post},
        Json, Router,
    };
    use std::collections::HashMap;

    async fn serve(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    fn clip_json(id: i64, content: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "content": content,
            "created_at": "2026-12-01T10:00:00Z",
            "source_label": "Terminal",
            "pinned": false
        })
    }

    #[tokio::test]
    async fn success_passes_limit_and_query() {
        let app = Router::new().route(
            "/v1/clips",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                let echo = format!("{}|{}", q.get("limit").cloned().unwrap_or_default(), q.get("query").cloned().unwrap_or_default());
                Json(serde_json::json!({
                    "api_version": "1",
                    "clips": [clip_json(1, &echo), clip_json(2, "second\n\n  line")],
                    "truncated": true
                }))
            }),
        );
        let base = serve(app).await;
        let snap = fetch_clips(&base, Some(5), Some(" hello world "), LOCAL_TIMEOUT).await.expect("fetch");
        assert_eq!(snap.clips.len(), 2);
        assert_eq!(snap.clips[0].content, "5|hello world");
        assert!(snap.truncated);
        let list = to_previews(snap);
        assert_eq!(list.clips[1].preview, "second line");
        assert_eq!(list.clips[1].length, "second\n\n  line".chars().count());
    }

    #[tokio::test]
    async fn empty_list() {
        let app = Router::new().route(
            "/v1/clips",
            get(|| async { Json(serde_json::json!({"api_version": "1", "clips": [], "truncated": false})) }),
        );
        let base = serve(app).await;
        let snap = fetch_clips(&base, None, None, LOCAL_TIMEOUT).await.expect("fetch");
        assert!(snap.clips.is_empty());
        assert!(!snap.truncated);
    }

    #[tokio::test]
    async fn synaptclip_down_is_not_running() {
        // Bind and drop to get a port nothing listens on.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        drop(listener);
        let err = fetch_clips(&base, None, None, LOCAL_TIMEOUT).await.expect_err("down");
        assert_eq!(err.kind, ClipAccessKind::NotRunning);
        let err = copy_clip(&base, 1, LOCAL_TIMEOUT).await.expect_err("down");
        assert_eq!(err.kind, ClipAccessKind::NotRunning);
    }

    #[tokio::test]
    async fn older_synaptclip_404_is_unsupported() {
        // An older SynaptClip only knows /v1/clips/receive.
        let app = Router::new().route("/v1/clips/receive", post(|| async { "ok" }));
        let base = serve(app).await;
        let err = fetch_clips(&base, None, None, LOCAL_TIMEOUT).await.expect_err("old");
        assert_eq!(err.kind, ClipAccessKind::Unsupported);
        let err = copy_clip(&base, 3, LOCAL_TIMEOUT).await.expect_err("old");
        assert_eq!(err.kind, ClipAccessKind::Unsupported);
    }

    #[tokio::test]
    async fn copy_success_and_unknown_clip() {
        let app = Router::new().route(
            "/v1/clips/:id/copy",
            post(|Path(id): Path<i64>| async move {
                if id == 7 {
                    (StatusCode::OK, Json(serde_json::json!({"api_version": "1", "status": "copied"})))
                } else {
                    (
                        StatusCode::NOT_FOUND,
                        Json(serde_json::json!({"api_version": "1", "error": "clip_not_found", "message": "no"})),
                    )
                }
            }),
        );
        let base = serve(app).await;
        assert!(copy_clip(&base, 7, LOCAL_TIMEOUT).await.is_ok());
        let err = copy_clip(&base, 8, LOCAL_TIMEOUT).await.expect_err("missing");
        assert_eq!(err.kind, ClipAccessKind::Other);
    }

    #[tokio::test]
    async fn slow_synaptclip_times_out() {
        let app = Router::new().route(
            "/v1/clips",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                Json(serde_json::json!({"clips": []}))
            }),
        );
        let base = serve(app).await;
        let started = std::time::Instant::now();
        let err = fetch_clips(&base, None, None, Duration::from_millis(200)).await.expect_err("slow");
        assert_eq!(err.kind, ClipAccessKind::Other);
        assert!(err.message.contains("in time"));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn oversized_response_is_trimmed_to_the_caps() {
        let app = Router::new().route(
            "/v1/clips",
            get(|| async {
                let long = "x".repeat(synapt_core::CLIP_MAX_CHARS * 3);
                let clips: Vec<_> = (0..200).map(|i| clip_json(i, if i == 0 { &long } else { "y" })).collect();
                Json(serde_json::json!({"api_version": "1", "clips": clips, "truncated": false}))
            }),
        );
        let base = serve(app).await;
        let snap = fetch_clips(&base, Some(1000), None, LOCAL_TIMEOUT).await.expect("fetch");
        assert_eq!(snap.clips.len(), synapt_core::CLIP_SNAPSHOT_MAX_LIMIT);
        assert!(snap.truncated);
        assert_eq!(snap.clips[0].content.chars().count(), synapt_core::CLIP_MAX_CHARS);
        assert!(snap.clips[0].content_truncated);
    }

    #[tokio::test]
    async fn huge_body_is_refused() {
        let app = Router::new().route(
            "/v1/clips",
            get(|| async { "z".repeat(MAX_RESPONSE_BYTES + 10) }),
        );
        let base = serve(app).await;
        let err = fetch_clips(&base, None, None, LOCAL_TIMEOUT).await.expect_err("huge");
        assert_eq!(err.kind, ClipAccessKind::Other);
    }

    #[test]
    fn preview_is_one_line_and_short() {
        let text = format!("first\tline\r\n{}", "w ".repeat(500));
        let preview = single_line_preview(&text);
        assert!(!preview.contains('\n'));
        assert!(preview.starts_with("first line w w"));
        assert_eq!(preview.chars().count(), PREVIEW_CHARS);
    }
}
