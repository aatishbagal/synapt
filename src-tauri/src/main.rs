#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod build_info;
mod commands;
mod hotkey;
mod crash;
mod entrance;
mod network;
mod trust;
mod storage;
mod platform;
mod search;
mod share;
mod notify;
mod updates;
mod ipc;
mod window_placement;

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::sync::OnceLock;
use tauri::AppHandle;
use tauri::Emitter;
use tauri::Manager;
use tokio::sync::Mutex;
use tokio::sync::RwLock;
use crate::network::PeerMap;
use crate::network::TransferQueue;
use crate::trust::LocalIdentity;
use crate::storage::Db;
use crate::search::index::FileIndex;
use crate::search::engine::SearchEngine;

/// All live runtime state shared across Tauri commands.
pub struct AppState {
    pub db:           Arc<Db>,
    /// Local identity, behind a lock so the device name can be changed at runtime.
    pub identity:     Arc<RwLock<LocalIdentity>>,
    pub peer_map:     PeerMap,
    pub trusted_ids:  Arc<std::sync::Mutex<HashSet<String>>>,
    /// Device name shared with the discovery thread so renames take effect live.
    pub discovery_name: Arc<std::sync::Mutex<String>>,
    /// Set to force the discovery thread to emit a presence packet immediately.
    pub rebroadcast:  Arc<AtomicBool>,
    /// When true, the overlay does not auto-hide on focus loss (e.g. while a
    /// native folder picker, which steals focus, is open).
    pub suppress_hide: Arc<AtomicBool>,
    /// Channel sender for accepting/rejecting incoming pair requests.
    pub pair_tx:      Arc<Mutex<Option<tokio::sync::oneshot::Sender<bool>>>>,
    /// Pending outbound pairing (initiator side, waiting for user confirmation).
    pub pending_pair: Arc<Mutex<Option<crate::network::peer::PendingPairing>>>,
    /// Full-text file index.
    pub file_index:   Arc<FileIndex>,
    /// Local search engine (Bloom -> Trie -> tantivy -> fuzzy with LRU cache).
    pub search_engine: Arc<SearchEngine>,
    /// True once the initial scan and full-text index rebuild have completed.
    pub index_ready: Arc<AtomicBool>,
    /// True while a file-system scan / index rebuild is in progress.
    pub is_indexing: Arc<AtomicBool>,
    /// In-memory view of active, queued, and recently completed transfers.
    pub transfer_queue: Arc<TransferQueue>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Installed before anything else so a panic during startup is still logged.
    crash::install_panic_hook();

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let build = build_info::current();
    tracing::info!(
        "{} {} ({}, commit {})",
        crash::APP_NAME,
        env!("CARGO_PKG_VERSION"),
        build.label.as_deref().map_or("no test build label".to_string(), |l| format!("test build {l}")),
        build.commit_text().as_deref().unwrap_or("unknown"),
    );

    let db = Arc::new(Db::open().await?);
    let identity = Arc::new(trust::init_identity(&db).await?);
    tracing::info!("identity: {} / {}", identity.device_id, identity.device_name);

    let trusted_rows = db.get_trusted_peers().await?;
    let trusted_ids = Arc::new(std::sync::Mutex::new(
        trusted_rows.iter().map(|r| r.device_id.clone()).collect::<HashSet<_>>(),
    ));

    let discovery_name = Arc::new(std::sync::Mutex::new(identity.device_name.clone()));
    let rebroadcast = Arc::new(AtomicBool::new(false));
    // The AppHandle does not exist until setup() runs, so discovery receives a
    // deferred handle it reads once available (to notify on trusted peers coming online).
    let discovery_app_handle: Arc<OnceLock<AppHandle>> = Arc::new(OnceLock::new());
    let peer_map = network::start_discovery(
        identity.device_id,
        Arc::clone(&discovery_name),
        Arc::clone(&trusted_ids),
        Arc::clone(&rebroadcast),
        Arc::clone(&db),
        Arc::clone(&discovery_app_handle),
    )?;

    let pair_tx: Arc<Mutex<Option<tokio::sync::oneshot::Sender<bool>>>> = Arc::new(Mutex::new(None));
    let pending_pair: Arc<Mutex<Option<network::peer::PendingPairing>>> = Arc::new(Mutex::new(None));

    let index_path = search::index::index_dir().ok_or("no data dir")?;
    // Checked before opening, because opening creates an empty index.
    let index_on_disk = search::index::index_exists_on_disk(&index_path);
    let file_index = Arc::new(FileIndex::open(index_path)?);
    let search_engine =
        Arc::new(SearchEngine::init(Arc::clone(&db), Arc::clone(&file_index)).await?);

    let transfer_queue = Arc::new(TransferQueue::new(100));
    let index_ready = Arc::new(AtomicBool::new(false));
    let is_indexing = Arc::new(AtomicBool::new(false));

    let hotkey = db
        .get_setting("hotkey")
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| hotkey::DEFAULT_HOTKEY.to_string());

    window_placement::set_cached_mode(window_placement::parse_screen_mode(
        db.get_setting(window_placement::WINDOW_SCREEN_KEY).await.ok().flatten().as_deref(),
    ));

    // The background network servers hold an immutable Arc<LocalIdentity>; the
    // commands layer holds a separate lockable copy whose device name can change.
    let identity_lock = Arc::new(RwLock::new((*identity).clone()));

    let suppress_hide = Arc::new(AtomicBool::new(false));

    let state = AppState {
        db:            Arc::clone(&db),
        identity:      Arc::clone(&identity_lock),
        peer_map:      Arc::clone(&peer_map),
        trusted_ids:   Arc::clone(&trusted_ids),
        discovery_name: Arc::clone(&discovery_name),
        rebroadcast:   Arc::clone(&rebroadcast),
        suppress_hide: Arc::clone(&suppress_hide),
        pair_tx:       Arc::clone(&pair_tx),
        pending_pair:  Arc::clone(&pending_pair),
        file_index:    Arc::clone(&file_index),
        search_engine: Arc::clone(&search_engine),
        index_ready:   Arc::clone(&index_ready),
        is_indexing:   Arc::clone(&is_indexing),
        transfer_queue: Arc::clone(&transfer_queue),
    };

    let builder = tauri::Builder::default();
    let builder = if hotkey::uses_portal() {
        builder
    } else {
        builder.plugin(tauri_plugin_global_shortcut::Builder::new().build())
    };
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(state)
        .setup(move |app| {
            platform::setup_current();

            // Hand the discovery thread a live AppHandle for presence notifications.
            let _ = discovery_app_handle.set(app.handle().clone());

            // macOS: hide the Dock icon (tray-only app).
            #[cfg(target_os = "macos")]
            platform::macos::setup(app);

            // Shared system tray: become the host (owns the single icon) or attach
            // as a client to an already-running Synapt/SynaptClip host.
            share::start(app);

            // Dismiss the overlay when it loses focus (click-away to hide), matching
            // SynaptClip. Suppressed while a native folder picker is open, since that
            // dialog steals focus and would otherwise hide the Settings page under it.
            if let Some(window) = app.get_webview_window("main") {
                let w = window.clone();
                let suppress = Arc::clone(&suppress_hide);
                window.on_window_event(move |event| match event {
                    tauri::WindowEvent::Focused(false) => {
                        if !suppress.load(std::sync::atomic::Ordering::Relaxed) {
                            entrance::hide(&w);
                        }
                    }
                    // The overlay is undecorated so it has no close button, but a
                    // close can still be requested (Cmd+W, or the OS tearing the
                    // window down). Hide it instead: quitting is tray-only.
                    tauri::WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        entrance::hide(&w);
                    }
                    _ => {}
                });
            }

            // Portal consent must not block the UI event loop at startup.
            let hotkey_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = hotkey::register_hotkey(&hotkey_app, &hotkey).await {
                    tracing::warn!("hotkey: registration failed: {error}");
                }
            });

            // Pairing responder server.
            let handle = app.handle().clone();
            let db2 = Arc::clone(&db);
            let id2 = Arc::clone(&identity);
            let tx2 = Arc::clone(&pair_tx);
            let ti2 = Arc::clone(&trusted_ids);
            tokio::spawn(async move {
                if let Err(e) =
                    network::peer::start_pairing_server(id2, db2, handle, tx2, ti2).await
                {
                    tracing::error!("pairing server error: {}", e);
                }
            });

            // Encrypted file transfer server.
            let handle2 = app.handle().clone();
            let db3 = Arc::clone(&db);
            let id3 = Arc::clone(&identity);
            let tq3 = Arc::clone(&transfer_queue);
            tokio::spawn(async move {
                if let Err(e) = network::transfer::start_transfer_server(id3, db3, handle2, tq3).await {
                    tracing::error!("transfer server error: {}", e);
                }
            });

            // Encrypted remote search server.
            let db_s = Arc::clone(&db);
            let id_s = Arc::clone(&identity);
            let se_s = Arc::clone(&search_engine);
            tokio::spawn(async move {
                if let Err(e) = network::start_search_server(id_s, db_s, se_s).await {
                    tracing::error!("search server error: {}", e);
                }
            });

            // Local IPC server for SynaptClip integration.
            let ipc_state = crate::ipc::server::IpcState {
                peer_map:       Arc::clone(&peer_map),
                trusted_ids:    Arc::clone(&trusted_ids),
                db:             Arc::clone(&db),
                identity:       Arc::clone(&identity),
                transfer_queue: Arc::clone(&transfer_queue),
                app:            app.handle().clone(),
            };
            tokio::spawn(async move {
                crate::ipc::server::start(ipc_state).await;
            });

            // Automatic update check: once shortly after startup, so it does not
            // compete with indexing and the network stack, then about once a
            // day while Synapt keeps running in the tray. Each wake-up only
            // checks when the setting is on and the last result is old enough.
            let db_for_updates = Arc::clone(&db);
            let handle_updates = app.handle().clone();
            tokio::spawn(async move {
                tokio::time::sleep(updates::STARTUP_DELAY).await;
                loop {
                    commands::run_auto_update_check(&handle_updates, &db_for_updates).await;
                    tokio::time::sleep(updates::RECHECK_POLL).await;
                }
            });

            // Installed-application scan, independent of the file index.
            let db_for_apps = Arc::clone(&db);
            let se_for_apps = Arc::clone(&search_engine);
            tokio::spawn(async move {
                commands::log_memory_snapshot("before app scan", &se_for_apps);
                match search::app_indexer::run_app_scan(&db_for_apps).await {
                    // Cached queries may predate the new apps, so drop them.
                    Ok(outcome) if outcome.changed => se_for_apps.invalidate_cache(),
                    Ok(_) => {}
                    Err(e) => tracing::warn!("app scan failed: {}", e),
                }
                commands::log_memory_snapshot("after app scan", &se_for_apps);
            });

            // Initial file system scan and full-text index build.
            let db4 = Arc::clone(&db);
            let fi = Arc::clone(&file_index);
            let se = Arc::clone(&search_engine);
            let ready = Arc::clone(&index_ready);
            let indexing = Arc::clone(&is_indexing);
            let handle3 = app.handle().clone();
            tokio::spawn(async move {
                let dir_count = db4.get_indexed_dirs().await.map(|d| d.len()).unwrap_or(0);
                tracing::info!("indexed_dirs: {} directories configured", dir_count);
                if dir_count == 0 {
                    // No directories to scan: tell the frontend so it can prompt
                    // the user to add some in Settings.
                    let _ = handle3.emit("no-indexed-dirs", ());
                    ready.store(true, std::sync::atomic::Ordering::Relaxed);
                    return;
                }

                let include_hidden = db4
                    .get_setting("include_hidden")
                    .await
                    .ok()
                    .flatten()
                    .map(|v| v == "true")
                    .unwrap_or(false);

                // Avoid re-walking the filesystem on every launch: reuse the
                // persisted index unless it is missing or was never fully built.
                let needs_scan = search::indexer::should_run_startup_scan(&db4, index_on_disk).await;

                let total = if needs_scan {
                    // run_full_scan raises is_indexing and, on error, emits Failed
                    // and clears the flag itself.
                    let total = match search::indexer::run_full_scan(&db4, include_hidden, &handle3, &indexing).await {
                        Ok(total) => total,
                        Err(e) => {
                            tracing::error!("index scan error: {}", e);
                            return;
                        }
                    };
                    if let Err(e) = search::indexer::prune_deleted(&db4).await {
                        tracing::error!("index prune error: {}", e);
                    }
                    total
                } else {
                    0
                };

                // Rewrite the full-text index only when a scan changed the rows or
                // it no longer matches the database (schema reset, interrupted
                // rescan). Otherwise the committed index on disk is already current.
                let row_count = db4.count_files().await.unwrap_or(0);
                let indexed_docs = fi.num_docs();
                if needs_scan || i64::try_from(indexed_docs).ok() != Some(row_count) {
                    match fi.rebuild_from_db(&db4).await {
                        Ok(n) => tracing::info!("tantivy: index rebuilt with {} documents", n),
                        Err(e) => {
                            tracing::error!("full-text index rebuild error: {}", e);
                            if needs_scan {
                                search::indexer::finish_err(&handle3, &indexing, e.to_string());
                            }
                            return;
                        }
                    }
                } else {
                    tracing::info!("tantivy: existing index matches the database ({} documents); skipping rebuild", indexed_docs);
                }
                // SearchEngine::init already built the Trie and Bloom filter from
                // these rows, so they only need rebuilding after a scan.
                if needs_scan {
                    if let Err(e) = se.rebuild().await {
                        tracing::error!("search engine rebuild error: {}", e);
                        search::indexer::finish_err(&handle3, &indexing, e.to_string());
                        return;
                    }
                }
                ready.store(true, std::sync::atomic::Ordering::Relaxed);
                commands::log_memory_snapshot("index ready", &se);
                if needs_scan {
                    if let Err(e) = search::indexer::record_full_scan(&db4).await {
                        tracing::warn!("indexer: could not record the completed scan: {}", e);
                    }
                    search::indexer::finish_ok(&handle3, &indexing, total);
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_local_device,
            commands::get_peers,
            commands::get_trusted_peers,
            commands::begin_pairing_cmd,
            commands::generate_invite_code,
            commands::redeem_invite_code,
            commands::pair_by_ip,
            commands::get_local_ip,
            commands::confirm_pairing_cmd,
            commands::accept_pair_cmd,
            commands::reject_pair_cmd,
            commands::revoke_peer_cmd,
            commands::get_shared_dirs,
            commands::add_shared_dir,
            commands::remove_shared_dir,
            commands::get_setting,
            commands::set_setting,
            commands::restart_app,
            commands::get_all_settings,
            commands::get_indexed_dir_stats,
            commands::set_device_name,
            commands::get_local_identity,
            commands::open_dir_picker,
            commands::set_autostart,
            commands::get_autostart,
            commands::get_ipc_status,
            commands::set_hotkey,
            commands::get_hotkey_info,
            commands::configure_hotkey,
            commands::request_file_cmd,
            commands::request_files_cmd,
            commands::send_files_cmd,
            commands::get_transfer_queue,
            commands::get_transfer_history,
            commands::trigger_reindex,
            commands::get_indexed_dirs,
            commands::add_indexed_dir,
            commands::remove_indexed_dir,
            commands::get_index_status,
            commands::get_is_indexing,
            commands::search_local,
            commands::search_remote,
            commands::remote_launch_app,
            commands::evaluate_expr,
            commands::open_file_path,
            commands::launch_app,
            commands::reveal_in_files,
            commands::dirs_indexed,
            commands::get_app_icon,
            commands::trigger_app_scan,
            commands::get_app_scan_locations,
            commands::get_app_index_summary,
            commands::hide_window,
            commands::get_crash_log_path,
            commands::is_first_launch,
            commands::show_main_window,
            commands::get_window_placement_support,
            commands::list_path_entries,
            commands::clear_usage_history,
            commands::search_local_clips,
            commands::copy_local_clip,
            commands::get_clipboard_sharing,
            commands::set_clipboard_share_all,
            commands::set_clipboard_grant,
            commands::search_peer_clips,
            commands::check_remote_path,
            commands::check_crash_log,
            commands::dismiss_crash_log,
            commands::open_crash_report_email,
            commands::get_core_update_status,
            commands::get_update_status,
            commands::check_core_update,
            commands::check_for_update,
            commands::install_update,
            commands::get_app_version,
            commands::get_build_label,
            commands::get_whats_new,
            commands::get_last_seen_version,
            commands::set_last_seen_version,
            commands::open_changelog,
        ])
        .build(tauri::generate_context!())?
        .run(|_app, event| {
            // Suppress Cmd+Q, the app menu's Quit and the Dock's Quit. `code` is
            // None only when the OS asked on the user's behalf; the tray menu
            // quits via AppHandle::exit, which arrives with Some(code) and is
            // allowed through so the confirmed quit still works.
            if let tauri::RunEvent::ExitRequested { code: None, api, .. } = event {
                api.prevent_exit();
                tracing::debug!("ignored an OS quit request; quit from the tray menu instead");
            }
        });

    Ok(())
}
