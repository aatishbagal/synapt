use std::sync::MutexGuard;
use tauri::Emitter;

/// Lock a std mutex, recovering the guard if a holder thread panicked.
fn lock<T>(m: &std::sync::Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Local device identity exposed to the UI (no private key material).
#[derive(serde::Serialize)]
pub struct LocalDeviceInfo {
    pub device_id: String,
    pub device_name: String,
    pub pubkey_b64: String,
    pub fingerprint: String,
}

/// Get the local device identity and key fingerprint.
#[tauri::command]
pub async fn get_local_device(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LocalDeviceInfo, String> {
    let identity = state.identity.read().await;
    let fingerprint =
        crate::trust::fingerprint(&identity.pubkey_b64).map_err(|e| e.to_string())?;
    Ok(LocalDeviceInfo {
        device_id: identity.device_id.to_string(),
        device_name: identity.device_name.clone(),
        pubkey_b64: identity.pubkey_b64.clone(),
        fingerprint,
    })
}

/// List peers currently visible on the LAN.
#[tauri::command]
pub async fn get_peers(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<synapt_core::Peer>, String> {
    Ok(crate::network::list_peers(&state.peer_map))
}

/// List all paired (trusted) peers.
#[tauri::command]
pub async fn get_trusted_peers(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<synapt_core::TrustedPeer>, String> {
    crate::trust::list_trusted_peers(&state.db).await.map_err(|e| e.to_string())
}

/// Resolve a discovered peer's address and pairing port by device id.
fn resolve_pairing_target(
    peer_map: &crate::network::PeerMap,
    device_id: &str,
) -> Result<(std::net::IpAddr, u16), String> {
    let map = lock(peer_map);
    let entry = map.get(device_id).ok_or_else(|| "peer not found".to_string())?;
    Ok((entry.peer.ip, entry.peer.pairing_port))
}

/// Find a trusted peer's public key by device id, or an error if not trusted.
fn trusted_pubkey(
    peers: &[synapt_core::TrustedPeer],
    device_id: &str,
) -> Result<String, String> {
    peers
        .iter()
        .find(|p| p.device_id.to_string() == device_id)
        .map(|p| p.pubkey_b64.clone())
        .ok_or_else(|| "Device is not trusted".to_string())
}

/// Begin pairing with a discovered peer; returns the verification code to display.
#[tauri::command]
pub async fn begin_pairing_cmd(
    device_id: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<String, String> {
    let (ip, port) = resolve_pairing_target(&state.peer_map, &device_id)?;
    let pending = {
        let identity = state.identity.read().await;
        crate::network::peer::begin_pairing(ip, port, &identity)
            .await
            .map_err(|e| e.to_string())?
    };
    let code = pending.verify_code.clone();
    *state.pending_pair.lock().await = Some(pending);
    Ok(code)
}

/// Invite code plus the address it encodes, for display on the host device.
#[derive(serde::Serialize)]
pub struct InviteCodeInfo {
    pub code:         String,
    pub local_ip:     String,
    pub pairing_port: u16,
}

/// Generate an invite code naming this device, for the user to read out or paste.
#[tauri::command]
pub fn generate_invite_code() -> Result<InviteCodeInfo, String> {
    let local_ip = crate::network::manual_pair::get_local_ip()
        .ok_or_else(|| "Could not determine this device's local IP address".to_string())?;
    Ok(InviteCodeInfo {
        code: crate::network::manual_pair::encode_invite(
            local_ip,
            crate::network::PAIRING_PORT,
        ),
        local_ip: local_ip.to_string(),
        pairing_port: crate::network::PAIRING_PORT,
    })
}

/// This device's local IP address, for display in the manual pairing UI.
#[tauri::command]
pub fn get_local_ip() -> Option<String> {
    crate::network::manual_pair::get_local_ip().map(|ip| ip.to_string())
}

/// Begin pairing with the device an invite code names.
///
/// Runs the same ceremony as `begin_pairing_cmd`; only the way the address is
/// obtained differs. Returns the verification code for the user to compare.
#[tauri::command]
pub async fn redeem_invite_code(
    code: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<String, String> {
    let (ip, port) = crate::network::manual_pair::decode_invite(&code)
        .ok_or_else(|| "That invite code is not valid. Check it and try again.".to_string())?;
    start_manual_pairing(std::net::IpAddr::V4(ip), port, &state).await
}

/// Begin pairing with a device at a manually entered IP address.
///
/// Returns the verification code for the user to compare.
#[tauri::command]
pub async fn pair_by_ip(
    ip: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<String, String> {
    let ip_addr: std::net::IpAddr = ip
        .trim()
        .parse()
        .map_err(|_| format!("Not a valid IP address: {}", ip.trim()))?;
    start_manual_pairing(ip_addr, crate::network::PAIRING_PORT, &state).await
}

/// Shared body of the manual pairing commands: dial the address, park the
/// pending pairing, and hand the verification code back to the UI.
async fn start_manual_pairing(
    ip: std::net::IpAddr,
    port: u16,
    state: &tauri::State<'_, crate::AppState>,
) -> Result<String, String> {
    let pending = {
        let identity = state.identity.read().await;
        crate::network::peer::begin_pairing(ip, port, &identity)
            .await
            .map_err(|e| match e {
                crate::network::peer::PairingError::Timeout => format!(
                    "Could not reach {ip}. Check the address and make sure Synapt is running on the other device."
                ),
                other => other.to_string(),
            })?
    };
    let code = pending.verify_code.clone();
    *state.pending_pair.lock().await = Some(pending);
    Ok(code)
}

/// Confirm a pending outbound pairing after the user verified the code.
#[tauri::command]
pub async fn confirm_pairing_cmd(
    state: tauri::State<'_, crate::AppState>,
    app: tauri::AppHandle,
) -> Result<synapt_core::TrustedPeer, String> {
    let pending = state
        .pending_pair
        .lock()
        .await
        .take()
        .ok_or_else(|| "no pending pairing".to_string())?;
    let peer = {
        let identity = state.identity.read().await;
        crate::network::peer::confirm_pairing(pending, &identity, &state.db)
            .await
            .map_err(|e| e.to_string())?
    };
    lock(&state.trusted_ids).insert(peer.device_id.to_string());
    if crate::notify::enabled(&state.db).await {
        crate::notify::peer_paired(&app, &peer.device_name);
    }
    Ok(peer)
}

/// Accept an incoming pair request awaiting a decision.
#[tauri::command]
pub async fn accept_pair_cmd(state: tauri::State<'_, crate::AppState>) -> Result<(), String> {
    let tx = state
        .pair_tx
        .lock()
        .await
        .take()
        .ok_or_else(|| "no pending pair request".to_string())?;
    tx.send(true).map_err(|_| "failed to deliver decision".to_string())
}

/// Reject an incoming pair request awaiting a decision.
#[tauri::command]
pub async fn reject_pair_cmd(state: tauri::State<'_, crate::AppState>) -> Result<(), String> {
    let tx = state
        .pair_tx
        .lock()
        .await
        .take()
        .ok_or_else(|| "no pending pair request".to_string())?;
    tx.send(false).map_err(|_| "failed to deliver decision".to_string())
}

/// Revoke a trusted peer by device id.
#[tauri::command]
pub async fn revoke_peer_cmd(
    device_id: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    crate::trust::revoke_peer(&state.db, &device_id).await.map_err(|e| e.to_string())?;
    lock(&state.trusted_ids).remove(&device_id);
    Ok(())
}

/// Get the configured shared directories.
#[tauri::command]
pub async fn get_shared_dirs(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<String>, String> {
    state.db.get_shared_dirs().await.map_err(|e| e.to_string())
}

/// Add a shared directory after validating it exists.
#[tauri::command]
pub async fn add_shared_dir(
    path: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    if !std::path::Path::new(&path).is_dir() {
        return Err("path is not a directory".to_string());
    }
    state.db.add_shared_dir(&path).await.map_err(|e| e.to_string())
}

/// Remove a shared directory.
#[tauri::command]
pub async fn remove_shared_dir(
    path: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    state.db.remove_shared_dir(&path).await.map_err(|e| e.to_string())
}

/// Get a setting value by key.
#[tauri::command]
pub async fn get_setting(
    key: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<Option<String>, String> {
    state.db.get_setting(&key).await.map_err(|e| e.to_string())
}

/// Set a setting value.
#[tauri::command]
pub async fn set_setting(
    key: String,
    value: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    use crate::window_placement as placement;
    if key == placement::WINDOW_SCREEN_KEY && !placement::is_valid_screen_value(&value) {
        return Err(format!("window_screen must be cursor or primary, not {value:?}"));
    }
    if key == crate::network::clip_share::SHARE_ALL_KEY && value != "true" && value != "false" {
        return Err(format!("clipboard_share_all must be true or false, not {value:?}"));
    }
    if key == crate::search::frecency::RANKING_MODE_KEY
        && !crate::search::frecency::is_valid_ranking_value(&value)
    {
        return Err(format!("ranking_mode must be relevance or blended, not {value:?}"));
    }
    state.db.set_setting(&key, &value).await.map_err(|e| e.to_string())?;
    if key == placement::WINDOW_SCREEN_KEY {
        placement::set_cached_mode(placement::parse_screen_mode(Some(&value)));
    }
    Ok(())
}

/// Whether the overlay can open on the screen with the cursor in this session.
#[tauri::command]
pub fn get_window_placement_support() -> crate::window_placement::PlacementSupport {
    crate::window_placement::current_support()
}

/// Get every setting as a key/value map (loaded once by the Settings page).
#[tauri::command]
pub async fn get_all_settings(
    state: tauri::State<'_, crate::AppState>,
) -> Result<std::collections::HashMap<String, String>, String> {
    state.db.get_all_settings().await.map_err(|e| e.to_string())
}

/// List indexed directories with their file counts and last-scan times.
#[tauri::command]
pub async fn get_indexed_dir_stats(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<crate::storage::IndexedDirRow>, String> {
    state.db.get_indexed_dir_stats().await.map_err(|e| e.to_string())
}

/// Local identity fields exposed to the Settings page.
#[derive(serde::Serialize)]
pub struct LocalIdentityInfo {
    pub device_id:   String,
    pub device_name: String,
    pub fingerprint: String,
}

/// Get the local device id, name, and key fingerprint.
#[tauri::command]
pub async fn get_local_identity(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LocalIdentityInfo, String> {
    let identity = state.identity.read().await;
    let fingerprint =
        crate::trust::fingerprint(&identity.pubkey_b64).map_err(|e| e.to_string())?;
    Ok(LocalIdentityInfo {
        device_id:   identity.device_id.to_string(),
        device_name: identity.device_name.clone(),
        fingerprint,
    })
}

/// Rename the local device, persist it, and re-announce presence immediately.
#[tauri::command]
pub async fn set_device_name(
    name: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 64 {
        return Err("device name must be between 1 and 64 characters".to_string());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("device name must not contain control characters".to_string());
    }

    state.db.update_local_device_name(trimmed).await.map_err(|e| e.to_string())?;
    {
        let mut identity = state.identity.write().await;
        identity.device_name = trimmed.to_string();
    }
    *lock(&state.discovery_name) = trimmed.to_string();
    state.rebroadcast.store(true, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// Enable or disable launching Synapt automatically on login.
#[tauri::command]
pub async fn set_autostart(enabled: bool, _app: tauri::AppHandle) -> Result<(), String> {
    let exe_path = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .to_string();
    if enabled {
        crate::platform::autostart::enable(&exe_path).map_err(|e| e.to_string())
    } else {
        crate::platform::autostart::disable().map_err(|e| e.to_string())
    }
}

/// Report whether Synapt is configured to launch on login.
#[tauri::command]
pub async fn get_autostart() -> Result<bool, String> {
    crate::platform::autostart::is_enabled().map_err(|e| e.to_string())
}

/// Reachability of Synapt's own API plus whether SynaptClip is detected.
#[derive(serde::Serialize)]
pub struct IpcStatus {
    /// True when Synapt's own /v1/health responds 200.
    pub api_active: bool,
    /// True when SynaptClip's listener on port 57322 is reachable.
    pub synaptclip_present: bool,
    /// Number of currently online peers.
    pub peer_count: usize,
}

/// Report whether Synapt's integration API is responding, whether SynaptClip is
/// running, and how many peers are online. Used by the Settings page and overlay.
#[tauri::command]
pub async fn get_ipc_status(
    state: tauri::State<'_, crate::AppState>,
) -> Result<IpcStatus, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(1))
        .build()
        .map_err(|e| e.to_string())?;

    let api_active = client
        .get("http://127.0.0.1:57321/v1/health")
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false);

    // A TCP connect is cheaper than an HTTP request and works even if SynaptClip is
    // up but not yet serving HTTP.
    let synaptclip_present = tokio::net::TcpStream::connect("127.0.0.1:57322")
        .await
        .is_ok();

    let peer_count = crate::network::list_peers(&state.peer_map).len();

    Ok(IpcStatus {
        api_active,
        synaptclip_present,
        peer_count,
    })
}

/// Show a native folder picker. Returns the chosen path, or None if cancelled.
#[tauri::command]
pub async fn open_dir_picker(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    // Keep the overlay from auto-hiding while the picker (which steals focus) is open.
    state.suppress_hide.store(true, std::sync::atomic::Ordering::Relaxed);
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |picked| {
        let _ = tx.send(picked);
    });
    let result = rx.await.map_err(|e| e.to_string());
    state.suppress_hide.store(false, std::sync::atomic::Ordering::Relaxed);
    let picked = result?;
    Ok(picked.and_then(|p| p.into_path().ok()).map(|p| p.to_string_lossy().to_string()))
}

/// Request a single file from a trusted peer; returns the local download path.
#[tauri::command]
pub async fn request_file_cmd(
    device_id: String,
    remote_path: String,
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
) -> Result<String, String> {
    let peers = crate::trust::list_trusted_peers(&state.db).await.map_err(|e| e.to_string())?;
    let peer = peers
        .iter()
        .find(|p| p.device_id.to_string() == device_id)
        .ok_or_else(|| "peer not trusted".to_string())?;
    let peer_name = peer.device_name.clone();

    let download_dir = match state.db.get_setting("download_dir").await.map_err(|e| e.to_string())? {
        Some(d) if !d.is_empty() => std::path::PathBuf::from(d),
        _ => dirs::download_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("Synapt"),
    };

    let ip = {
        let map = lock(&state.peer_map);
        map.get(&device_id)
            .map(|e| e.peer.ip)
            .ok_or_else(|| "peer not online".to_string())?
    };

    let identity = state.identity.read().await;
    let path = crate::network::transfer::request_transfer_with_retry(
        &device_id,
        ip,
        remote_path,
        &identity,
        &state.db,
        &download_dir,
        &peer_name,
        &app,
        &state.transfer_queue,
    )
    .await
    .map_err(|e| e.to_string())?;

    Ok(path.to_string_lossy().to_string())
}

/// Request multiple files from a trusted peer; returns the local download paths.
#[tauri::command]
pub async fn request_files_cmd(
    device_id: String,
    remote_paths: Vec<String>,
    state: tauri::State<'_, crate::AppState>,
    app: tauri::AppHandle,
) -> Result<Vec<String>, String> {
    let peers = crate::trust::list_trusted_peers(&state.db).await.map_err(|e| e.to_string())?;
    let peer = peers
        .iter()
        .find(|p| p.device_id.to_string() == device_id)
        .ok_or_else(|| "peer not trusted".to_string())?;
    let peer_name = peer.device_name.clone();

    let download_dir = match state.db.get_setting("download_dir").await.map_err(|e| e.to_string())? {
        Some(d) if !d.is_empty() => std::path::PathBuf::from(d),
        _ => dirs::download_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("Synapt"),
    };

    let ip = {
        let map = lock(&state.peer_map);
        map.get(&device_id)
            .map(|e| e.peer.ip)
            .ok_or_else(|| "peer not online".to_string())?
    };

    let identity = state.identity.read().await;
    let paths = crate::network::transfer::request_batch_transfer_with_retry(
        &device_id,
        ip,
        remote_paths,
        &identity,
        &state.db,
        &download_dir,
        &peer_name,
        &app,
        &state.transfer_queue,
    )
    .await
    .map_err(|e| e.to_string())?;

    Ok(paths.into_iter().map(|p| p.to_string_lossy().to_string()).collect())
}

/// Return the in-memory transfer queue, most recent first.
#[tauri::command]
pub async fn get_transfer_queue(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<crate::network::QueueEntry>, String> {
    Ok(state.transfer_queue.list())
}

/// Re-register the global hotkey and persist it to settings.
#[tauri::command]
pub async fn set_hotkey(
    hotkey: String,
    state: tauri::State<'_, crate::AppState>,
    app: tauri::AppHandle,
) -> Result<(), String> {
    if crate::hotkey::uses_portal() {
        return Err("Change this shortcut through desktop shortcut settings".into());
    }
    crate::hotkey::register_hotkey(&app, &hotkey).await?;

    state.db.set_setting("hotkey", &hotkey).await.map_err(|e| e.to_string())?;
    Ok(())
}

/// Send (push) one or more local files to a trusted peer.
#[tauri::command]
pub async fn send_files_cmd(
    device_id: String,
    local_paths: Vec<String>,
    state: tauri::State<'_, crate::AppState>,
    app: tauri::AppHandle,
) -> Result<(), String> {
    for path in &local_paths {
        let meta = std::fs::metadata(path).map_err(|e| format!("{path}: {e}"))?;
        if !meta.is_file() {
            return Err(format!("{path} is not a file"));
        }
    }

    let peers = crate::trust::list_trusted_peers(&state.db).await.map_err(|e| e.to_string())?;
    let peer = peers
        .iter()
        .find(|p| p.device_id.to_string() == device_id)
        .ok_or_else(|| "peer not trusted".to_string())?;
    let peer_name = peer.device_name.clone();

    let ip = {
        let map = lock(&state.peer_map);
        map.get(&device_id)
            .map(|e| e.peer.ip)
            .ok_or_else(|| "peer not online".to_string())?
    };

    let identity = state.identity.read().await;
    crate::network::transfer::push_files(
        &device_id,
        ip,
        local_paths,
        &identity,
        &state.db,
        &peer_name,
        &app,
        &state.transfer_queue,
    )
    .await
    .map_err(|e| e.to_string())?;

    Ok(())
}

/// Get the transfer history, most recent first.
#[tauri::command]
pub async fn get_transfer_history(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<crate::storage::TransferHistoryRow>, String> {
    state.db.get_transfer_history().await.map_err(|e| e.to_string())
}

/// Rescan the indexed directories, prune deleted files, and rebuild the index.
#[tauri::command]
pub async fn trigger_reindex(
    state: tauri::State<'_, crate::AppState>,
    app: tauri::AppHandle,
) -> Result<u64, String> {
    let include_hidden = state
        .db
        .get_setting("include_hidden")
        .await
        .map_err(|e| e.to_string())?
        .map(|v| v == "true")
        .unwrap_or(false);
    // run_full_scan emits Failed and clears the flag itself on scan error.
    let total = crate::search::indexer::run_full_scan(&state.db, include_hidden, &app, &state.is_indexing)
        .await
        .map_err(|e| e.to_string())?;
    let rebuilt =
        crate::search::indexer::complete_full_scan(&state.db, &state.file_index, &state.search_engine).await;
    if let Err(e) = rebuilt {
        crate::search::indexer::finish_err(&app, &state.is_indexing, e.clone());
        return Err(e);
    }
    tracing::info!("tantivy: index rebuilt after reindex");
    state.index_ready.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::search::indexer::finish_ok(&app, &state.is_indexing, total);
    Ok(total)
}

/// List the directories currently configured for the search index.
#[tauri::command]
pub async fn get_indexed_dirs(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<crate::storage::IndexedDirRow>, String> {
    state.db.get_indexed_dirs().await.map_err(|e| e.to_string())
}

/// Add a directory to the search index and rescan it in the background.
#[tauri::command]
pub async fn add_indexed_dir(
    path: String,
    state: tauri::State<'_, crate::AppState>,
    app: tauri::AppHandle,
) -> Result<(), String> {
    let p = std::path::Path::new(&path);
    if !p.is_dir() {
        return Err(format!("not a directory: {}", path));
    }
    state.db.add_indexed_dir(&path).await.map_err(|e| e.to_string())?;
    // Rescan in the foreground so the caller can refresh results immediately.
    let include_hidden = state
        .db
        .get_setting("include_hidden")
        .await
        .map_err(|e| e.to_string())?
        .map(|v| v == "true")
        .unwrap_or(false);
    let total = crate::search::indexer::run_full_scan(&state.db, include_hidden, &app, &state.is_indexing)
        .await
        .map_err(|e| e.to_string())?;
    // The scan covered every indexed folder, so it counts as a full scan and
    // the next launch can reuse the index.
    let rebuilt =
        crate::search::indexer::complete_full_scan(&state.db, &state.file_index, &state.search_engine).await;
    if let Err(e) = rebuilt {
        crate::search::indexer::finish_err(&app, &state.is_indexing, e.clone());
        return Err(e);
    }
    state.index_ready.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::search::indexer::finish_ok(&app, &state.is_indexing, total);
    Ok(())
}

/// Remove a directory from the search index and drop its files from results.
#[tauri::command]
pub async fn remove_indexed_dir(
    path: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    state.db.remove_indexed_dir(&path).await.map_err(|e| e.to_string())?;
    let removed = crate::search::indexer::prune_removed_dir(&state.db, &path)
        .await
        .map_err(|e| e.to_string())?;
    if removed > 0 {
        state.file_index.rebuild_from_db(&state.db).await.map_err(|e| e.to_string())?;
        state.search_engine.rebuild().await.map_err(|e| e.to_string())?;
        tracing::info!(removed, "indexer: removed folder's files from the index");
    }
    Ok(())
}

/// Current state of the file index, for surfacing in Settings and the overlay.
#[derive(serde::Serialize)]
pub struct IndexStatus {
    pub indexed_dirs_count: usize,
    pub file_count: i64,
    pub tantivy_ready: bool,
    pub last_scan: Option<i64>,
}

/// Report the current file index status.
#[tauri::command]
pub async fn get_index_status(
    state: tauri::State<'_, crate::AppState>,
) -> Result<IndexStatus, String> {
    let dirs = state.db.get_indexed_dirs().await.map_err(|e| e.to_string())?;
    let file_count = state.db.count_files().await.map_err(|e| e.to_string())?;
    let last_scan = state.db.get_last_scan().await.map_err(|e| e.to_string())?;
    Ok(IndexStatus {
        indexed_dirs_count: dirs.len(),
        file_count,
        tantivy_ready: state.index_ready.load(std::sync::atomic::Ordering::Relaxed),
        last_scan,
    })
}

/// Report whether a file-system scan / index rebuild is currently running.
#[tauri::command]
pub async fn get_is_indexing(state: tauri::State<'_, crate::AppState>) -> Result<bool, String> {
    Ok(state.is_indexing.load(std::sync::atomic::Ordering::Relaxed))
}

/// Evaluate an inline arithmetic expression.
#[tauri::command]
pub fn evaluate_expr(input: String) -> Result<f64, String> {
    crate::search::calc::evaluate(&input).map_err(|e| e.to_string())
}

/// Whether the index contains directory entries yet, so the UI can prompt for a
/// rescan when folder search has nothing to return.
#[tauri::command]
pub async fn dirs_indexed(state: tauri::State<'_, crate::AppState>) -> Result<bool, String> {
    state.db.count_dirs().await.map(|c| c > 0).map_err(|e| e.to_string())
}

/// Record one use of a local file or app for blended ranking. A failure is
/// logged and never fails the user's action.
async fn note_usage(state: &crate::AppState, kind: crate::search::frecency::UsageKind, key: &str) {
    let now = chrono::Utc::now().timestamp();
    if let Err(e) = state.db.record_usage(kind.as_str(), key, now).await {
        tracing::warn!("usage: could not record an open: {e}");
    }
}

/// Open a file or folder path with the platform's default handler and record
/// the open for blended ranking.
#[tauri::command]
pub async fn open_file_path(
    path: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    use std::process::Command;
    #[cfg(target_os = "linux")]
    Command::new("xdg-open").arg(&path).spawn().map_err(|e| e.to_string())?;
    #[cfg(target_os = "windows")]
    Command::new("explorer").arg(&path).spawn().map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    Command::new("open").arg(&path).spawn().map_err(|e| e.to_string())?;
    note_usage(&state, crate::search::frecency::UsageKind::File, &path).await;
    Ok(())
}

/// Launch an installed application from the overlay and record the launch for
/// blended ranking. `source_path` identifies the app; when the UI does not pass
/// it, it is looked up from the exec string.
#[tauri::command]
pub async fn launch_app(
    exec: String,
    source_path: Option<String>,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    spawn_app(exec.clone()).await?;
    let key = match source_path {
        Some(path) => Some(path),
        None => state.db.app_source_path_by_exec(&exec).await.ok().flatten(),
    };
    match key {
        Some(key) => note_usage(&state, crate::search::frecency::UsageKind::App, &key).await,
        None => tracing::debug!("usage: launched app is not in the index, not recorded"),
    }
    Ok(())
}

/// Launch an installed application by its platform-specific exec string/path.
/// Shared by the overlay and by launch requests from trusted peers; it records
/// nothing, so a peer's request never shapes this device's ranking.
pub async fn spawn_app(exec: String) -> Result<(), String> {
    use std::process::Command;
    #[cfg(target_os = "linux")]
    {
        // `exec` has already had its .desktop field codes stripped at index time.
        let mut parts = exec.split_whitespace();
        let program = parts.next().ok_or_else(|| "empty exec".to_string())?;
        let args: Vec<&str> = parts.collect();
        Command::new(program).args(args).spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "windows")]
    {
        // Use the shell to resolve .lnk shortcuts and launch executables alike.
        Command::new("cmd")
            .args(["/c", "start", "", &exec])
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(&exec).spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Reveal a file in the platform file manager, selecting it where supported.
#[tauri::command]
pub async fn reveal_in_files(path: String) -> Result<(), String> {
    use std::process::Command;
    #[cfg(target_os = "linux")]
    {
        // Open the parent directory; selecting a specific file is not portable
        // across Linux file managers, so we reveal the containing folder.
        let parent = std::path::Path::new(&path)
            .parent()
            .ok_or_else(|| "no parent dir".to_string())?
            .to_string_lossy()
            .to_string();
        Command::new("xdg-open").arg(&parent).spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer").args(["/select,", &path]).spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").args(["-R", &path]).spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Read an application icon file and return it as a data URI the webview can
/// render. Supports PNG and SVG; rejects files larger than 512 KB.
#[tauri::command]
pub async fn get_app_icon(icon_path: String) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
    const MAX_ICON_BYTES: u64 = 512 * 1024;

    let lower = icon_path.to_lowercase();
    let mime = if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".png") {
        "image/png"
    } else {
        return Err("unsupported icon format".to_string());
    };

    let meta = std::fs::metadata(&icon_path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_ICON_BYTES {
        return Err("icon file too large".to_string());
    }
    let bytes = std::fs::read(&icon_path).map_err(|e| e.to_string())?;
    Ok(format!("data:{};base64,{}", mime, BASE64.encode(&bytes)))
}

/// Rescan installed applications and return how many were found.
#[tauri::command]
pub async fn trigger_app_scan(state: tauri::State<'_, crate::AppState>) -> Result<usize, String> {
    let outcome = crate::search::app_indexer::run_app_scan(&state.db)
        .await
        .map_err(|e| e.to_string())?;
    if outcome.changed {
        state.search_engine.invalidate_cache();
    }
    Ok(outcome.count)
}

/// What Settings shows about the application index.
#[derive(serde::Serialize)]
pub struct AppIndexSummary {
    /// Applications currently in the index.
    pub count: i64,
    /// True on Windows, where the scan reads Start Menu shortcuts only and so
    /// cannot see Microsoft Store apps.
    pub store_apps_excluded: bool,
}

/// How many applications are indexed, and whether Store apps are left out on this OS.
#[tauri::command]
pub async fn get_app_index_summary(
    state: tauri::State<'_, crate::AppState>,
) -> Result<AppIndexSummary, String> {
    let count = state.db.count_apps().await.map_err(|e| e.to_string())?;
    Ok(AppIndexSummary {
        count,
        store_apps_excluded: cfg!(target_os = "windows"),
    })
}

/// The folders the application scan uses on this OS, each marked with whether it exists.
#[tauri::command]
pub fn get_app_scan_locations() -> Vec<crate::search::app_indexer::AppScanLocation> {
    crate::search::app_indexer::app_scan_locations()
}

/// Hide the main overlay window.
#[tauri::command]
pub async fn hide_window(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    let window = app.get_webview_window("main").ok_or_else(|| "no window".to_string())?;
    crate::entrance::hide(&window);
    Ok(())
}

/// Run a local search and return ranked results.
#[tauri::command]
pub async fn search_local(
    query: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<crate::search::engine::SearchResult>, String> {
    use crate::search::{engine, frecency};

    let max_results = state
        .db
        .get_setting("max_results")
        .await
        .map_err(|e| e.to_string())?
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50);
    let show_apps = engine::show_app_results(
        state
            .db
            .get_setting(engine::SHOW_APP_RESULTS_KEY)
            .await
            .map_err(|e| e.to_string())?
            .as_deref(),
    );
    // Always fetch the same amount so cached results stay valid whichever way
    // the setting is set, then trim to what the user asked for.
    let results = state
        .search_engine
        .search(&query, engine::search_fetch_limit(max_results))
        .await
        .map_err(|e| e.to_string())?;
    // Blending runs after the engine's cache, so new opens apply immediately.
    let mode = frecency::parse_ranking_mode(
        state
            .db
            .get_setting(frecency::RANKING_MODE_KEY)
            .await
            .map_err(|e| e.to_string())?
            .as_deref(),
    );
    let results = match mode {
        frecency::RankingMode::Relevance => results,
        frecency::RankingMode::Blended => blend_with_usage(&state, results).await,
    };
    Ok(engine::apply_app_visibility(results, show_apps, max_results))
}

/// Reorder results by usage, fetching usage for the whole result set in one
/// query. Falls back to the engine's order if the lookup fails.
async fn blend_with_usage(
    state: &crate::AppState,
    results: Vec<crate::search::engine::SearchResult>,
) -> Vec<crate::search::engine::SearchResult> {
    use crate::search::frecency::{self, Usage, UsageKind};
    let keys: Vec<String> = results.iter().map(|r| frecency::key_of(r).1).collect();
    let rows = match state.db.usage_for_keys(&keys).await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!("usage: lookup failed, using relevance order: {e}");
            return results;
        }
    };
    let usage: std::collections::HashMap<(UsageKind, String), Usage> = rows
        .into_iter()
        .filter_map(|(kind, key, open_count, last_opened)| {
            UsageKind::parse(&kind).map(|k| ((k, key), Usage { open_count, last_opened }))
        })
        .collect();
    frecency::blend(results, &usage, chrono::Utc::now().timestamp())
}

/// Delete all usage history used by blended ranking.
#[tauri::command]
pub async fn clear_usage_history(state: tauri::State<'_, crate::AppState>) -> Result<u64, String> {
    let removed = state.db.clear_usage().await.map_err(|e| e.to_string())?;
    tracing::info!("usage: cleared {removed} rows");
    Ok(removed)
}

/// Read a boolean setting stored as "true"/"false".
async fn bool_setting(state: &crate::AppState, key: &str) -> Result<bool, String> {
    Ok(state.db.get_setting(key).await.map_err(|e| e.to_string())?.as_deref() == Some("true"))
}

/// The user's `max_results` setting (default 50).
async fn max_results_setting(state: &crate::AppState) -> Result<usize, String> {
    Ok(state
        .db
        .get_setting("max_results")
        .await
        .map_err(|e| e.to_string())?
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50))
}

/// Indexed folders named like the first typed segment, best candidates first.
async fn path_alias_candidates(
    state: &crate::AppState,
    name: &str,
) -> Result<Vec<crate::search::path_list::AliasCandidate>, String> {
    use crate::search::path_list::{order_candidates, AliasCandidate, ALIAS_CANDIDATE_LIMIT};
    let wanted = name.to_lowercase();
    let roots: Vec<String> = state
        .db
        .get_indexed_dirs()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|r| r.path)
        .filter(|p| {
            std::path::Path::new(p)
                .file_name()
                .is_some_and(|n| n.to_string_lossy().to_lowercase() == wanted)
        })
        .collect();
    let named = state
        .db
        .dirs_named(name, ALIAS_CANDIDATE_LIMIT as i64)
        .await
        .map_err(|e| e.to_string())?;

    let mut seen = std::collections::HashSet::new();
    let mut candidates: Vec<AliasCandidate> = roots
        .into_iter()
        .map(|p| (p, true))
        .chain(named.into_iter().map(|p| (p, false)))
        .filter(|(p, _)| seen.insert(p.clone()))
        .map(|(p, is_root)| AliasCandidate { path: std::path::PathBuf::from(p), is_root })
        .collect();
    // Folders the user opens often rank first among same-named candidates.
    let keys: Vec<String> = candidates.iter().map(|c| c.path.to_string_lossy().to_string()).collect();
    let now = chrono::Utc::now().timestamp();
    let usage: std::collections::HashMap<String, f64> = state
        .db
        .usage_for_keys(&keys)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|(kind, ..)| kind == "file")
        .map(|(_, key, open_count, last_opened)| {
            let usage = crate::search::frecency::Usage { open_count, last_opened };
            (key, crate::search::frecency::usage_score(&usage, now))
        })
        .collect();
    order_candidates(&mut candidates, &usage);
    Ok(candidates)
}

/// List a folder for terminal-style path search. `input` is the typed path
/// (absolute, `~`, a Windows drive, or quoted for an exact lookup); `limit`
/// is capped by the max_results setting. Local only: never exposed to peers.
#[tauri::command]
pub async fn list_path_entries(
    input: String,
    limit: Option<usize>,
    state: tauri::State<'_, crate::AppState>,
) -> Result<crate::search::path_list::PathListing, String> {
    use crate::search::path_list::{self, ListContext, Plan};

    let max_results = max_results_setting(&state).await?;
    let limit = limit.unwrap_or(max_results).min(max_results).max(1);
    let include_hidden = bool_setting(&state, "include_hidden").await?;
    let ctx = ListContext::for_platform(include_hidden, limit);

    // Quoted input is an exact lookup and never consults the index.
    let quoted = path_list::unquote(&input, ctx.style)
        .is_some_and(|inner| path_list::looks_like_path(&inner, ctx.style));
    let parsed = if quoted { None } else { path_list::parse_path(&input, ctx.style) };

    let needs_alias = match parsed {
        Some(parsed) => {
            let ctx = ctx.clone();
            tokio::task::spawn_blocking(move || path_list::plan(&parsed, &ctx))
                .await
                .map_err(|e| e.to_string())?
        }
        None => Plan::Ready,
    };
    let aliases = match needs_alias {
        Plan::NeedsAlias(name) => Some(path_alias_candidates(&state, &name).await?),
        Plan::Ready => None,
    };

    tokio::task::spawn_blocking(move || path_list::list(&input, &ctx, aliases))
        .await
        .map_err(|e| e.to_string())
}

/// Search this device's SynaptClip history for the overlay's `clip:` prefix.
/// Returns single-line previews only, to keep the payload small.
#[tauri::command]
pub async fn search_local_clips(
    query: Option<String>,
    limit: Option<usize>,
) -> Result<crate::ipc::clip_client::ClipPreviewList, crate::ipc::clip_client::ClipAccessError> {
    use crate::ipc::clip_client::{fetch_clips, to_previews, LOCAL_TIMEOUT, SYNAPTCLIP_BASE};
    let snapshot = fetch_clips(SYNAPTCLIP_BASE, limit, query.as_deref(), LOCAL_TIMEOUT).await?;
    Ok(to_previews(snapshot))
}

/// Ask this device's SynaptClip to put one of its clips on the clipboard.
#[tauri::command]
pub async fn copy_local_clip(id: i64) -> Result<(), crate::ipc::clip_client::ClipAccessError> {
    use crate::ipc::clip_client::{copy_clip, LOCAL_TIMEOUT, SYNAPTCLIP_BASE};
    copy_clip(SYNAPTCLIP_BASE, id, LOCAL_TIMEOUT).await
}

/// One trusted device and whether it may read this device's clipboard.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ClipboardDeviceGrant {
    pub device_id:   String,
    pub device_name: String,
    pub granted:     bool,
    pub granted_at:  Option<i64>,
}

/// Clipboard sharing state for the Settings page.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ClipboardSharing {
    /// Every trusted device may read the clipboard.
    pub share_all: bool,
    /// Every trusted device with its own grant.
    pub devices:   Vec<ClipboardDeviceGrant>,
}

/// Read who may fetch this device's clipboard history.
#[tauri::command]
pub async fn get_clipboard_sharing(
    state: tauri::State<'_, crate::AppState>,
) -> Result<ClipboardSharing, String> {
    let share_all = crate::network::clip_share::share_all_enabled(&state.db).await;
    let grants: std::collections::HashMap<String, i64> =
        state.db.get_clipboard_grants().await.map_err(|e| e.to_string())?.into_iter().collect();
    let devices = state
        .db
        .get_trusted_peers()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|p| ClipboardDeviceGrant {
            granted: grants.contains_key(&p.device_id),
            granted_at: grants.get(&p.device_id).copied(),
            device_id: p.device_id,
            device_name: p.device_name,
        })
        .collect();
    Ok(ClipboardSharing { share_all, devices })
}

/// Share this device's clipboard with every trusted device, or stop. Turning it
/// on does not create per-device grants, so turning it off restores them as they were.
#[tauri::command]
pub async fn set_clipboard_share_all(
    enabled: bool,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    let value = if enabled { "true" } else { "false" };
    state
        .db
        .set_setting(crate::network::clip_share::SHARE_ALL_KEY, value)
        .await
        .map_err(|e| e.to_string())
}

/// Grant or remove one trusted device's access to this device's clipboard.
#[tauri::command]
pub async fn set_clipboard_grant(
    device_id: String,
    granted: bool,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    if granted {
        let trusted = state.db.get_trusted_peers().await.map_err(|e| e.to_string())?;
        if !trusted.iter().any(|p| p.device_id == device_id) {
            return Err("That device is not paired".to_string());
        }
    }
    let now = chrono::Utc::now().timestamp();
    state.db.set_clipboard_grant(&device_id, granted, now).await.map_err(|e| e.to_string())
}

/// A failed request to a peer, typed for the UI.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PeerRequestFailure {
    pub kind:    crate::network::clip_share::PeerRequestError,
    pub message: String,
}

impl From<crate::network::clip_share::PeerRequestError> for PeerRequestFailure {
    fn from(kind: crate::network::clip_share::PeerRequestError) -> Self {
        Self { kind, message: kind.message().to_string() }
    }
}

/// A peer's clips as the overlay lists them.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PeerClipList {
    pub device_id:   String,
    pub device_name: String,
    pub fetched_at:  chrono::DateTime<chrono::Utc>,
    /// Previews only; the full text of a chosen clip is in `contents` at the same index.
    pub clips:       Vec<crate::ipc::clip_client::ClipPreview>,
    /// Full clip text, capped by the core limits, for copying a chosen clip.
    pub contents:    Vec<String>,
    pub truncated:   bool,
}

/// Fetch a trusted, online peer's clips (it must have shared its clipboard).
#[tauri::command]
pub async fn search_peer_clips(
    device_id: String,
    query: Option<String>,
    limit: Option<usize>,
    state: tauri::State<'_, crate::AppState>,
) -> Result<PeerClipList, PeerRequestFailure> {
    use crate::network::clip_share;
    let target = clip_share::resolve_peer(&state.db, &state.peer_map, &device_id).await?;
    let identity = state.identity.read().await.clone();
    let snapshot =
        clip_share::request_clips(target.addr, &identity, &target.pubkey_b64, limit, query).await?;
    let contents = snapshot.clips.iter().map(|c| c.content.clone()).collect();
    let fetched_at = snapshot.fetched_at;
    let list = crate::ipc::clip_client::to_previews(snapshot);
    Ok(PeerClipList {
        device_id: target.device_id,
        device_name: target.device_name,
        fetched_at,
        clips: list.clips,
        contents,
        truncated: list.truncated,
    })
}

/// The answer to an exact path check on a peer.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RemotePathCheck {
    /// The input as received, so the UI can drop stale answers.
    pub input: String,
    /// The path, when it exists in one of the peer's shared folders.
    pub entry: Option<crate::network::clip_share::RemotePathInfo>,
}

/// Check whether an exact (usually quoted) path exists on a trusted peer,
/// inside its shared folders. The peer applies its own path rules.
#[tauri::command]
pub async fn check_remote_path(
    device_id: String,
    input: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<RemotePathCheck, PeerRequestFailure> {
    use crate::network::clip_share;
    let target = clip_share::resolve_peer(&state.db, &state.peer_map, &device_id).await?;
    let identity = state.identity.read().await.clone();
    let entry = clip_share::request_path_check(target.addr, &identity, &target.pubkey_b64, &input).await?;
    Ok(RemotePathCheck { input, entry })
}

/// Search a trusted peer's shared files over the encrypted session channel.
#[tauri::command]
pub async fn search_remote(
    device_id: String,
    query: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<crate::search::engine::SearchResult>, String> {
    use crate::network::search_server::SearchMsg;
    use crate::search::engine::{ResultSource, SearchResult};

    let peers = crate::trust::list_trusted_peers(&state.db).await.map_err(|e| e.to_string())?;
    let (device_name, peer_pubkey) = peers
        .iter()
        .find(|p| p.device_id.to_string() == device_id)
        .map(|p| (p.device_name.clone(), p.pubkey_b64.clone()))
        .ok_or_else(|| "peer not trusted".to_string())?;

    let ip = {
        let map = lock(&state.peer_map);
        map.get(&device_id)
            .map(|e| e.peer.ip)
            .ok_or_else(|| "peer not online".to_string())?
    };

    let max_results = state
        .db
        .get_setting("max_results")
        .await
        .map_err(|e| e.to_string())?
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50);

    let mut stream = tokio::net::TcpStream::connect((ip, crate::network::SEARCH_PORT))
        .await
        .map_err(|e| e.to_string())?;
    let identity = state.identity.read().await;
    let local_id = identity.device_id.to_string();
    let key = crate::network::session_handshake_client(&mut stream, &local_id, &identity, &peer_pubkey)
        .await
        .map_err(|e| e.to_string())?;

    let request = SearchMsg::SearchRequest { query, max_results };
    crate::network::write_enc(&mut stream, &key, &serde_json::to_vec(&request).map_err(|e| e.to_string())?)
        .await
        .map_err(|e| e.to_string())?;

    let response: SearchMsg = serde_json::from_slice(
        &crate::network::read_enc(&mut stream, &key).await.map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    let results = match response {
        SearchMsg::SearchResults { results } => results,
        _ => return Err("unexpected response from peer".to_string()),
    };

    Ok(results
        .into_iter()
        .map(|r| SearchResult {
            name: r.name,
            path: r.path,
            // Preserve the app exec/type and the inlined icon so remote apps
            // appear (sorted above files, as the engine ranks them) with icons
            // and can be launched via remote_launch_app.
            exec: r.exec,
            result_type: r.result_type,
            source: ResultSource::Remote { device_name: device_name.clone() },
            score: r.score,
            icon_path: r.icon_path,
        })
        .collect())
}

/// Ask a trusted, online peer to launch one of its indexed applications. The
/// peer validates the source path against its own application index and only
/// runs the exec it indexed locally.
#[tauri::command]
pub async fn remote_launch_app(
    device_id: String,
    app_source_path: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    use crate::network::search_server::SearchMsg;

    let peers = crate::trust::list_trusted_peers(&state.db).await.map_err(|e| e.to_string())?;
    let peer_pubkey = trusted_pubkey(&peers, &device_id)?;

    let ip = {
        let map = lock(&state.peer_map);
        map.get(&device_id)
            .map(|e| e.peer.ip)
            .ok_or_else(|| "Device is not online".to_string())?
    };

    let mut stream = tokio::net::TcpStream::connect((ip, crate::network::SEARCH_PORT))
        .await
        .map_err(|e| e.to_string())?;
    let identity = state.identity.read().await;
    let local_id = identity.device_id.to_string();
    let key = crate::network::session_handshake_client(&mut stream, &local_id, &identity, &peer_pubkey)
        .await
        .map_err(|e| e.to_string())?;

    let request = SearchMsg::LaunchRequest { source_path: app_source_path };
    crate::network::write_enc(&mut stream, &key, &serde_json::to_vec(&request).map_err(|e| e.to_string())?)
        .await
        .map_err(|e| e.to_string())?;

    let response: SearchMsg = serde_json::from_slice(
        &crate::network::read_enc(&mut stream, &key).await.map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    match response {
        SearchMsg::LaunchResult { success: true, .. } => Ok(()),
        SearchMsg::LaunchResult { success: false, error } => {
            Err(error.unwrap_or_else(|| "remote launch failed".to_string()))
        }
        _ => Err("unexpected response from peer".to_string()),
    }
}

/// Version of the running build.
///
/// Served from the binary so the UI never carries a copy that can drift from
/// Cargo.toml and tauri.conf.json.
#[tauri::command]
pub fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// Test build label and source commit embedded at compile time. Separate
/// from [`get_app_version`] so the update check and What's New never see it.
#[tauri::command]
pub fn get_build_label() -> crate::build_info::BuildLabel {
    crate::build_info::current()
}

/// Settings key holding the last version whose What's New the user has seen.
const LAST_SEEN_VERSION_KEY: &str = "last_seen_version";

/// One release entry from the bundled whatsnew.json.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct VersionEntry {
    /// Version number without the leading "v".
    pub version: String,
    /// Release date as YYYY-MM-DD, or None for versions that were never published.
    pub date: Option<String>,
    /// One-sentence summary of the release.
    pub headline: String,
    /// Up to six user-facing highlights, most important first.
    pub highlights: Vec<String>,
}

#[derive(serde::Deserialize)]
struct WhatsNewFile {
    versions: Vec<VersionEntry>,
}

/// Parse whatsnew.json into its version list, newest first.
fn parse_whats_new(raw: &str) -> Result<Vec<VersionEntry>, String> {
    serde_json::from_str::<WhatsNewFile>(raw)
        .map(|file| file.versions)
        .map_err(|e| format!("invalid whatsnew.json: {e}"))
}

/// Read the release history bundled with the app, newest first.
///
/// Returns every version; the frontend decides which entries are unseen.
#[tauri::command]
pub async fn get_whats_new(app: tauri::AppHandle) -> Result<Vec<VersionEntry>, String> {
    use tauri::Manager;
    let path = app
        .path()
        .resource_dir()
        .map_err(|e| e.to_string())?
        .join("whatsnew.json");
    let raw = tokio::fs::read_to_string(&path)
        .await
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    parse_whats_new(&raw)
}

/// Get the last version whose What's New the user has seen, if any.
#[tauri::command]
pub async fn get_last_seen_version(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Option<String>, String> {
    state
        .db
        .get_setting(LAST_SEEN_VERSION_KEY)
        .await
        .map_err(|e| e.to_string())
}

/// Record that the user has seen What's New for `version`.
#[tauri::command]
pub async fn set_last_seen_version(
    version: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    state
        .db
        .set_setting(LAST_SEEN_VERSION_KEY, &version)
        .await
        .map_err(|e| e.to_string())
}

/// Full release history, opened by "See all changes" in the What's New modal.
const CHANGELOG_URL: &str = "https://github.com/aatishbagal/synapt/blob/main/CHANGELOG.md";

/// Open the full changelog in the default browser.
#[tauri::command]
pub async fn open_changelog(app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(CHANGELOG_URL, None::<&str>)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod whats_new_tests {
    use super::parse_whats_new;

    #[test]
    fn bundled_whatsnew_json_is_valid() {
        let versions = parse_whats_new(include_str!("../../whatsnew.json")).unwrap();
        assert!(!versions.is_empty());
        assert_eq!(versions[0].version, env!("CARGO_PKG_VERSION"));
        for v in &versions {
            assert!(v.highlights.len() <= 6, "{} has more than 6 highlights", v.version);
        }
    }

    #[test]
    fn rejects_missing_versions_field() {
        assert!(parse_whats_new("{}").is_err());
    }
}

// Keep startup results available when Settings opens after the event was emitted.
static CORE_UPDATE_STATUS: std::sync::Mutex<Option<synapt_core::updates::CoreUpdateStatus>> =
    std::sync::Mutex::new(None);

/// Return bundled core compatibility and the last remote check, if any.
#[tauri::command]
pub fn get_core_update_status() -> synapt_core::updates::CoreUpdateStatus {
    CORE_UPDATE_STATUS.lock().ok().and_then(|status| status.clone()).unwrap_or_else(|| {
        synapt_core::updates::bundled_status(
            env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"), env!("SYNAPT_CORE_REQUIREMENT"),
        )
    })
}

/// Check core releases separately from app updates, preserving app-update availability on failure.
#[tauri::command]
pub async fn check_core_update() -> synapt_core::updates::CoreUpdateStatus {
    let status = synapt_core::updates::check_for_update(
        env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"), env!("SYNAPT_CORE_REQUIREMENT"),
    ).await;
    if let Ok(mut cached) = CORE_UPDATE_STATUS.lock() {
        *cached = Some(status.clone());
    }
    status
}

/// Whether automatic update checks are enabled. Defaults to true when unset.
pub async fn auto_update_enabled(db: &crate::storage::Db) -> bool {
    db.get_setting("auto_update_check").await.ok().flatten().as_deref() != Some("false")
}

/// Run the automatic update check (at startup, then about once a day) when
/// the setting allows it and the cached result is old enough.
///
/// The check emits `update-available`, so an open Settings window and the home
/// screen notice show the result without the user asking. A system notification is sent the first time each version is found, since the user is unlikely to be looking at Settings.
pub async fn run_auto_update_check(app: &tauri::AppHandle, db: &crate::storage::Db) {
    let enabled = auto_update_enabled(db).await;
    if !crate::updates::auto_check_due(enabled, crate::updates::last_success(), crate::updates::now()) {
        tracing::debug!(enabled, "automatic update check not due");
        return;
    }
    let ((app_update, newly_found), core_update) = tokio::join!(check_and_record(app), check_core_update());
    if let Some(error) = &core_update.check_error {
        tracing::warn!("core update check failed: {error}");
    }
    if let Err(error) = app.emit("core-update-status", &core_update) {
        tracing::warn!("could not emit core-update-status: {error}");
    }
    match app_update {
        Ok(Some(info)) => {
            tracing::info!("update available: v{}", info.version);
            if newly_found && crate::notify::enabled(db).await {
                crate::notify::update_available(app, &info.version);
            }
        }
        Ok(None) => tracing::info!("update check: already up to date"),
        Err(e) => tracing::warn!("update check failed: {e}"),
    }
}

use crate::updates::UpdateInfo;

/// Ask the update endpoint for a newer version, returning None when already
/// up to date. Does not touch the cache; see [`check_and_record`].
async fn fetch_update(app: &tauri::AppHandle) -> Result<Option<UpdateInfo>, String> {
    use tauri_plugin_updater::UpdaterExt;

    // One line per network check, so cached reads can be told apart in logs.
    tracing::info!("update check: contacting the update endpoint");
    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;

    Ok(update.map(|u| UpdateInfo {
        version: u.version.clone(),
        current: u.current_version.clone(),
        notes: u.body.clone().unwrap_or_default(),
    }))
}

/// Check for an update, store the result in the shared cache, and emit
/// `update-available` when one is found. Every check goes through here so the
/// startup, daily and manual checks all leave the same cached result. The flag
/// is true the first time a version is found.
async fn check_and_record(app: &tauri::AppHandle) -> (Result<Option<UpdateInfo>, String>, bool) {
    let result = fetch_update(app).await;
    let newly_found = crate::updates::record(&result);
    if let Ok(Some(info)) = &result {
        if let Err(e) = app.emit("update-available", info) {
            tracing::warn!("could not emit update-available: {e}");
        }
    }
    (result, newly_found)
}

/// Check the update endpoint now, returning None when already up to date. The
/// Settings "Check for updates" button calls this, so it always goes to the
/// network; the result also refreshes the cache.
#[tauri::command]
pub async fn check_for_update(app: tauri::AppHandle) -> Result<Option<UpdateInfo>, String> {
    check_and_record(&app).await.0
}

/// The cached update check result. Makes no network call.
#[tauri::command]
pub fn get_update_status() -> crate::updates::UpdateStatus {
    crate::updates::current_status()
}

/// Relaunch the app so a setting that is only read at startup (experimental_ui)
/// takes effect. request_restart goes through the event loop, so RunEvent::Exit
/// and plugin cleanup run before the new process starts, and the command can
/// return instead of parking a runtime thread the way restart() does off the
/// main thread. The restart exit code is not blocked by the ExitRequested guard.
#[tauri::command]
pub fn restart_app(app: tauri::AppHandle) {
    tracing::info!("restart requested from Settings");
    app.request_restart();
}

/// Download and install the available update, then restart into it.
///
/// Re-checks rather than taking a handle from [`check_for_update`], since the
/// plugin's update handle is not `Send` across the command boundary.
#[tauri::command]
pub async fn install_update(app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;

    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;

    match update {
        Some(update) => {
            update
                .download_and_install(|_chunk, _total| {}, || {})
                .await
                .map_err(|e| e.to_string())?;
            app.restart();
        }
        None => Err("no update available".to_string()),
    }
}

/// Path of the crash log, or None when no crash has been recorded.
///
/// Returning None for a missing file lets the UI offer the log only when there
/// is actually something in it.
#[tauri::command]
pub fn get_crash_log_path() -> Option<String> {
    crate::crash::log_path()
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().to_string())
}

/// Settings key set once the first-launch setup flow has been finished.
const ONBOARDING_COMPLETE_KEY: &str = "onboarding_complete";

/// Whether onboarding is still pending for a stored `onboarding_complete` value.
fn onboarding_pending(value: Option<&str>) -> bool {
    value != Some("true")
}

/// Whether the first-launch setup flow still needs to run.
#[tauri::command]
pub async fn is_first_launch(state: tauri::State<'_, crate::AppState>) -> Result<bool, String> {
    let value = state
        .db
        .get_setting(ONBOARDING_COMPLETE_KEY)
        .await
        .map_err(|e| e.to_string())?;
    Ok(onboarding_pending(value.as_deref()))
}

/// Show and focus the overlay. It starts hidden and is otherwise only summoned
/// by the hotkey or tray, so the UI calls this on first launch to put the
/// setup flow in front of the user.
#[tauri::command]
pub async fn show_main_window(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "main window not found".to_string())?;
    crate::entrance::note_show();
    window.center().map_err(|e| e.to_string())?;
    crate::window_placement::position_before_show(&window);
    window.show().map_err(|e| e.to_string())?;
    window.set_focus().map_err(|e| e.to_string())?;
    Ok(())
}

/// Address the crash popup's report email goes to.
const CRASH_REPORT_ADDRESS: &str = "synapt.reports@aatish.io";

/// How much of the crash log goes into the report. Reports are appended, so
/// the tail holds the newest crash, and a mailto URL much longer than this
/// once encoded is cut off by some mail clients.
const CRASH_REPORT_MAX_CHARS: usize = 2000;

/// A crash log left by a previous session, as shown in the crash popup.
#[derive(serde::Serialize)]
pub struct CrashReport {
    pub path: String,
    pub content: String,
    pub version: String,
    pub os: String,
}

/// The crash log left by a previous session, or None when there is none.
#[tauri::command]
pub async fn check_crash_log() -> Result<Option<CrashReport>, String> {
    let Some(path) = crate::crash::log_path().filter(|p| p.is_file()) else {
        return Ok(None);
    };
    let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    if content.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(CrashReport {
        path: path.to_string_lossy().to_string(),
        content: tail_chars(&content, CRASH_REPORT_MAX_CHARS),
        version: env!("CARGO_PKG_VERSION").to_string(),
        os: os_label(),
    }))
}

/// Delete the crash log once the user has sent or dismissed it, so the popup
/// does not come back on the next launch.
#[tauri::command]
pub async fn dismiss_crash_log() -> Result<(), String> {
    let Some(path) = crate::crash::log_path() else {
        return Ok(());
    };
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Open the user's email client with a crash report addressed and filled in.
///
/// Nothing is sent from here: the user reviews the draft and sends it, or not.
#[tauri::command]
pub async fn open_crash_report_email(content: String, app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(crash_report_mailto(&content), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Build the mailto: URL for a crash report with `content` as its details.
fn crash_report_mailto(content: &str) -> String {
    crash_report_mailto_for(content, &crate::build_info::current())
}

/// [`crash_report_mailto`] for a given build, so tests can pass a label.
fn crash_report_mailto_for(content: &str, build: &crate::build_info::BuildLabel) -> String {
    let app = crate::crash::APP_NAME;
    let version = env!("CARGO_PKG_VERSION");
    let os = os_label();
    let content = tail_chars(content, CRASH_REPORT_MAX_CHARS);
    let (subject_build, body_build) = match (build.label.as_deref(), build.summary()) {
        (Some(label), Some(summary)) => (format!(" ({label})"), format!(" ({summary})")),
        _ => (String::new(), String::new()),
    };
    let subject = format!("Crash report - {app} v{version}{subject_build} - {os}");
    let body = format!(
        "Hi,\n\nI encountered a crash in {app} v{version}{body_build} on {os}.\n\n\
         Crash details:\n\n{content}\n\n---\n\
         This report was generated automatically from the crash log."
    );
    // RFC 6068 wants CRLF line breaks in a mailto body.
    let body = body.replace("\r\n", "\n").replace('\n', "\r\n");
    format!(
        "mailto:{CRASH_REPORT_ADDRESS}?subject={}&body={}",
        urlencoding::encode(&subject),
        urlencoding::encode(&body),
    )
}

/// Operating system and architecture, e.g. "macos aarch64".
fn os_label() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// The last `max` characters of `s`.
fn tail_chars(s: &str, max: usize) -> String {
    let skip = s.chars().count().saturating_sub(max);
    s.chars().skip(skip).collect()
}

/// Log the current memory footprint at info level, tagged with `phase`.
///
/// Called around the application scan and once the file index is ready, so a
/// single `RUST_LOG=info` run shows what each startup stage costs. Cheap enough
/// to keep: it walks the Trie once per phase, three times per launch.
pub fn log_memory_snapshot(phase: &str, engine: &crate::search::engine::SearchEngine) {
    let report = engine.memory_report();

    #[cfg(target_os = "macos")]
    let process = crate::platform::macos::memory_usage_bytes()
        .map(|(resident, footprint)| {
            format!("resident {} MB, footprint {} MB", resident / 1_000_000, footprint / 1_000_000)
        })
        .unwrap_or_else(|| "unavailable".to_string());
    #[cfg(not(target_os = "macos"))]
    let process = "unavailable".to_string();

    tracing::info!(
        "memory [{}]: trie {} keys / {} nodes / {} MB ({} MB of that paths), bloom {} MB, \
         cache {} entries, icons extracted {}, process {}",
        phase,
        report.trie_keys,
        report.trie_nodes,
        report.trie_heap_bytes / 1_000_000,
        report.trie_value_bytes / 1_000_000,
        report.bloom_heap_bytes / 1_000_000,
        report.cache_entries,
        crate::search::app_indexer::icons_extracted(),
        process,
    );
}

/// Return the effective shortcut binding and any backend failure.
#[tauri::command]
pub fn get_hotkey_info(app: tauri::AppHandle) -> crate::hotkey::HotkeyInfo {
    crate::hotkey::info(&app)
}

/// Configure a Wayland shortcut through the desktop's consent interface.
#[tauri::command]
pub async fn configure_hotkey(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    let hotkey = state.db.get_setting("hotkey").await.map_err(|e| e.to_string())?
        .unwrap_or_else(|| crate::hotkey::DEFAULT_HOTKEY.to_string());
    crate::hotkey::configure(&app, &hotkey).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    #[test]
    fn resolve_pairing_target_errors_when_peer_not_found() {
        // A missing peer must yield a meaningful error, not a panic or serde error.
        let peer_map: crate::network::PeerMap = Arc::new(Mutex::new(HashMap::new()));
        let err = resolve_pairing_target(&peer_map, "missing-device").unwrap_err();
        assert_eq!(err, "peer not found");
    }

    fn sample_trusted_peer(device_id: uuid::Uuid) -> synapt_core::TrustedPeer {
        synapt_core::TrustedPeer {
            device_id,
            device_name: "Peer".to_string(),
            pubkey_b64: "PUBKEY".to_string(),
            fingerprint: "fp".to_string(),
            paired_at: 0,
            last_seen: None,
        }
    }

    #[test]
    fn trusted_pubkey_errors_when_device_not_trusted() {
        // remote_launch_app refuses any device id absent from the trust store.
        let known = uuid::Uuid::new_v4();
        let peers = vec![sample_trusted_peer(known)];
        let err = trusted_pubkey(&peers, &uuid::Uuid::new_v4().to_string()).unwrap_err();
        assert_eq!(err, "Device is not trusted");
    }

    #[test]
    fn trusted_pubkey_returns_key_for_trusted_device() {
        let known = uuid::Uuid::new_v4();
        let peers = vec![sample_trusted_peer(known)];
        assert_eq!(trusted_pubkey(&peers, &known.to_string()).unwrap(), "PUBKEY");
    }

    #[test]
    fn onboarding_pending_until_marked_true() {
        assert!(onboarding_pending(None));
        assert!(onboarding_pending(Some("false")));
        assert!(!onboarding_pending(Some("true")));
    }

    #[test]
    fn tail_chars_keeps_the_newest_end_of_the_log() {
        assert_eq!(tail_chars("first\nsecond", 6), "second");
        assert_eq!(tail_chars("short", 100), "short");
    }

    #[test]
    fn crash_report_mailto_encodes_content_into_the_body() {
        let url = crash_report_mailto("a & b ?subject=x");
        assert!(url.starts_with("mailto:synapt.reports@aatish.io?subject="));
        // Reserved characters in the log must not open new query parameters.
        assert_eq!(url.matches('&').count(), 1);
        assert!(url.contains("a%20%26%20b%20%3Fsubject%3Dx"));
        assert!(url.contains(crate::crash::APP_NAME));
    }

    #[test]
    fn crash_report_mailto_names_the_test_build_only_when_labelled() {
        let none = crate::build_info::build_label(None, Some("a1b2c3d"), false);
        let url = crash_report_mailto_for("x", &none);
        assert!(!url.contains("test%20build"));

        let labelled = crate::build_info::build_label(Some("0.7.0-beta.1"), Some("a1b2c3d"), true);
        let url = crash_report_mailto_for("x", &labelled);
        let (subject, body) = url.split_once("&body=").unwrap();
        assert!(subject.contains("%280.7.0-beta.1%29"));
        assert!(body.contains("test%20build%200.7.0-beta.1%2C%20commit%20a1b2c3d%20with%20uncommitted%20changes"));
    }
}
