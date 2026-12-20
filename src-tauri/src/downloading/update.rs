use crate::DownloadState;
use crate::downloading::queue::{QueueJobKind, QueueJobOutcome};
use crate::downloading::{DownloadGamePayload, QueueJobPayload};
use crate::utils::db_manager::{
    get_install_info_by_id, get_manifest_info_by_id, update_install_after_update_by_id,
};
use crate::utils::repo_manager::get_manifest;
use crate::utils::{
    models::{DiffGameFile, FullGameFile, GameVersion},
    run_async_command, show_dialog_with_callback,
};
use fischl::download::game::{Game, Kuro, Sophon, Yostar, Zipped};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Listener, Manager, Runtime};

pub fn register_update_handler<R: Runtime>(app: &AppHandle<R>) {
    let a = app.clone();
    app.listen("start_game_update", move |event| {
        let payload: DownloadGamePayload = serde_json::from_str(event.payload()).unwrap();
        let state = a.state::<DownloadState>();
        let q = state.queue.lock().unwrap().clone();
        if let Some(queue) = q {
            queue.enqueue(QueueJobKind::GameUpdate, QueueJobPayload::Game(payload));
        } else {
            let h5 = a.clone();
            std::thread::spawn(move || {
                let job_id = format!(
                    "direct_update_{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis()
                );
                let _ = run_game_update(h5, payload, job_id);
            });
        }
    });
}

pub fn run_game_update<R: Runtime>(
    h5: AppHandle<R>,
    payload: DownloadGamePayload,
    job_id: String,
) -> QueueJobOutcome {
    let job_id = Arc::new(job_id);
    let install_id = payload.install.clone();
    let install = match get_install_info_by_id(&h5, payload.install) {
        Some(v) => v,
        None => return QueueJobOutcome::Failed(Some("找不到游戏安装记录".to_string())),
    };
    if !crate::utils::install_manifest_source_ok(&h5, &install) {
        log::error!(
            "Refusing update for install {}: manifest source mismatch",
            install.id
        );
        crate::utils::show_dialog_with_callback(
            &h5,
            "error",
            crate::utils::APP_NAME,
            "dialogs.manifest_source_mismatch",
            Some(vec!["dialogs.buttons.ok"]),
            None,
            None,
        );
        return QueueJobOutcome::Failed(Some("清单来源校验失败，已阻止更新".to_string()));
    }
    let gid = match get_manifest_info_by_id(&h5, install.manifest_id.clone()) {
        Some(v) => v,
        None => return QueueJobOutcome::Failed(Some("找不到清单记录".to_string())),
    };

    let mm = get_manifest(&h5, gid.filename);
    if let Some(gm) = mm {
        let lv = gm.latest_version.clone();
        let version = gm
            .game_versions
            .iter()
            .filter(|e| e.metadata.version == lv)
            .collect::<Vec<&GameVersion>>();
        let picked = match version.get(0) {
            Some(v) => *v,
            None => return QueueJobOutcome::Failed(Some("找不到最新版本清单".to_string())),
        };
        let version_urls = crate::downloading::collect_version_urls(picked);
        let Some(url_plans) = crate::utils::mirror_prompt::resolve_url_plan_map(&h5, &version_urls)
        else {
            log::info!(
                "Game update for \"{}\" cancelled at mirror prompt",
                install.name
            );
            return QueueJobOutcome::Cancelled;
        };
        let map_url = |url: &str| crate::utils::mirror_prompt::first_url_for(&url_plans, url);
        let default_failure =
            "更新或校验失败（可能是网络、校验或磁盘错误），详情请查看应用日志".to_string();
        let tmp = Arc::new(h5.clone());
        let vn = picked.metadata.versioned_name.clone();
        let vc = picked.metadata.version.clone();
        let ig = picked.assets.game_icon.clone();
        #[cfg(target_os = "linux")]
        let gb = picked.assets.game_background.clone();
        #[cfg(not(target_os = "linux"))]
        let gb = if install.game_background.ends_with(".webm")
            || install.game_background.ends_with(".mp4")
        {
            if let Some(ref lbg) = picked.assets.game_live_background {
                if !lbg.is_empty() {
                    lbg.clone()
                } else {
                    picked.assets.game_background.clone()
                }
            } else {
                picked.assets.game_background.clone()
            }
        } else {
            picked.assets.game_background.clone()
        };
        let gbiz = gm.biz.clone();

        let instn = Arc::new(install.name.clone());
        log::info!(
            "Starting game update for \"{}\" ({})",
            install.name,
            install.id
        );
        let dlpayload = Arc::new(Mutex::new(HashMap::new()));

        let mut dlp = dlpayload.lock().unwrap();
        dlp.insert("job_id", job_id.to_string());
        dlp.insert("name", install.name.clone());
        dlp.insert("progress", "0".to_string());
        dlp.insert("total", "1000".to_string());
        h5.emit("update_progress", dlp.clone()).unwrap();
        drop(dlp);

        let cancel_token = Arc::new(AtomicBool::new(false));
        {
            let state = h5.state::<DownloadState>();
            let mut tokens = state.tokens.lock().unwrap();
            tokens.insert(install_id.clone(), cancel_token.clone());
        }

        let verified_files = {
            let state = h5.state::<DownloadState>();
            let mut vf = state.verified_files.lock().unwrap();
            vf.entry(install_id.clone())
                .or_insert_with(|| Arc::new(Mutex::new(std::collections::HashSet::new())))
                .clone()
        };

        // If the local game files already match the latest version but the database
        // still points at an older one (e.g. the official launcher updated the game),
        // verify the installed files first instead of re-downloading diff packages.
        // Passing verification marks the install as up to date; failing falls through
        // to the regular update logic.
        let local_version = crate::utils::read_local_game_version(&install.directory);
        let needs_verification = picked.metadata.download_mode == "DOWNLOAD_MODE_CHUNK"
            && install.version != gm.latest_version
            && local_version.as_deref() == Some(gm.latest_version.as_str());
        if needs_verification {
            log::info!(
                "Local game version of \"{}\" is already {} but install record is {}; verifying files against the latest manifest",
                install.name,
                gm.latest_version,
                install.version
            );
            let install_dir = Path::new(&install.directory);
            if !install_dir.exists() {
                fs::create_dir_all(install_dir).unwrap_or_default();
            }
            let urls = if gbiz == "bh3_global" {
                picked
                    .game
                    .full
                    .clone()
                    .into_iter()
                    .filter(|e| e.region_code == install.region_code)
                    .collect::<Vec<FullGameFile>>()
            } else {
                picked.game.full.clone()
            };
            let combined_download_total: u64 = urls
                .iter()
                .map(|e| e.compressed_size.parse::<u64>().unwrap_or(0))
                .sum();
            let combined_install_total: u64 = urls
                .iter()
                .map(|e| e.decompressed_size.parse::<u64>().unwrap_or(0))
                .sum();
            let cumulative_download = Arc::new(AtomicU64::new(0));
            let cumulative_install = Arc::new(AtomicU64::new(0));
            let total_manifests = urls.len();
            let keep_files = Arc::new(Mutex::new(std::collections::HashSet::new()));
            let mut verified = !urls.is_empty();
            for (manifest_idx, e) in urls.clone().into_iter().enumerate() {
                let h5c = h5.clone();
                let cancel_token = cancel_token.clone();
                let cumulative_download = cumulative_download.clone();
                let cumulative_install = cumulative_install.clone();
                let is_last_manifest = manifest_idx == total_manifests - 1;
                let rslt = run_async_command(async {
                    <Game as Sophon>::repair_game(
                        map_url(&e.file_url),
                        e.file_path.clone(),
                        install.directory.clone(),
                        install.skip_hash_check,
                        {
                            let dlpayload = dlpayload.clone();
                            let instn = instn.clone();
                            let job_id = job_id.clone();
                            let cumulative_download = cumulative_download.clone();
                            let cumulative_install = cumulative_install.clone();
                            move |download_current,
                                  _download_total,
                                  install_current,
                                  _install_total,
                                  net_speed,
                                  disk_speed,
                                  phase| {
                                let mut dlp = dlpayload.lock().unwrap();
                                let total_download_progress =
                                    cumulative_download.load(Ordering::SeqCst) + download_current;
                                let total_install_progress =
                                    cumulative_install.load(Ordering::SeqCst) + install_current;
                                dlp.insert("job_id", job_id.to_string());
                                dlp.insert("name", instn.to_string());
                                dlp.insert("progress", total_download_progress.to_string());
                                dlp.insert("total", combined_download_total.to_string());
                                dlp.insert("speed", net_speed.to_string());
                                dlp.insert("disk", disk_speed.to_string());
                                dlp.insert("install_progress", total_install_progress.to_string());
                                dlp.insert("install_total", combined_install_total.to_string());
                                let effective_phase = if phase == 5 && !is_last_manifest {
                                    2
                                } else if phase == 0 {
                                    1
                                } else {
                                    phase
                                };
                                dlp.insert("phase", effective_phase.to_string());
                                h5c.emit("update_progress", dlp.clone()).unwrap();
                                drop(dlp);
                            }
                        },
                        Some(cancel_token.clone()),
                        Some(verified_files.clone()),
                        Some(keep_files.clone()),
                    )
                    .await
                });
                if !rslt {
                    verified = false;
                    break;
                }
                cumulative_download.fetch_add(
                    e.compressed_size.parse::<u64>().unwrap_or(0),
                    Ordering::SeqCst,
                );
                cumulative_install.fetch_add(
                    e.decompressed_size.parse::<u64>().unwrap_or(0),
                    Ordering::SeqCst,
                );
            }
            if verified {
                for dir in ["patching", "repairing"] {
                    let p = Path::new(&install.directory).join(dir);
                    if p.exists() {
                        let _ = fs::remove_dir_all(&p);
                    }
                }
                update_install_after_update_by_id(
                    &h5,
                    install.id.clone(),
                    vn.clone(),
                    ig.clone(),
                    gb.clone(),
                    vc.clone(),
                );
                h5.emit("update_complete", ()).unwrap();
                log::info!(
                    "Verification passed for \"{}\"; local files already match {}, install record updated without downloading",
                    install.name,
                    gm.latest_version
                );
                #[cfg(target_os = "linux")]
                crate::utils::shortcuts::sync_desktop_shortcut(
                    &h5,
                    install.id.clone(),
                    picked.metadata.versioned_name.clone(),
                );
                {
                    let state = h5.state::<DownloadState>();
                    let mut tokens = state.tokens.lock().unwrap();
                    tokens.remove(&install_id);
                }
                verified_files.lock().unwrap().clear();
                return QueueJobOutcome::Completed;
            }
            if cancel_token.load(Ordering::Relaxed) {
                let state = h5.state::<DownloadState>();
                state.tokens.lock().unwrap().remove(&install_id);
                verified_files.lock().unwrap().clear();
                let mut dlp = HashMap::new();
                dlp.insert("job_id", job_id.to_string());
                dlp.insert("name", install.name.clone());
                h5.emit("update_paused", dlp).unwrap();
                return QueueJobOutcome::Paused;
            }
            log::warn!(
                "Verification for \"{}\" failed; falling back to update",
                install.name
            );
        }

        let mut success = false;
        match picked.metadata.download_mode.as_str() {
            "DOWNLOAD_MODE_FILE" => {
                let urls = picked
                    .game
                    .diff
                    .iter()
                    .filter(|e| e.original_version.as_str() == install.version.clone().as_str())
                    .collect::<Vec<&DiffGameFile>>();
                if urls.is_empty() {
                    log::debug!(
                        "No diff files found for this update using DOWNLOAD_MODE_FILE, treating as full download"
                    );
                    let install_dir = Path::new(&install.directory);
                    if !install_dir.exists() {
                        fs::create_dir_all(install_dir).unwrap_or_default();
                    }
                    let files = picked.game.full.clone();
                    log::debug!(
                        "Starting full download of {} using DOWNLOAD_MODE_FILE with {} file(s)",
                        install.name,
                        files.len()
                    );
                    let file_urls = files
                        .iter()
                        .map(|v| v.file_url.clone())
                        .collect::<Vec<String>>();
                    let combined_download_total: u64 = files
                        .iter()
                        .map(|e| e.compressed_size.parse::<u64>().unwrap_or(0))
                        .sum();
                    let combined_install_total: u64 = files
                        .iter()
                        .map(|e| e.decompressed_size.parse::<u64>().unwrap_or(0))
                        .sum();
                    let cumulative_download = Arc::new(AtomicU64::new(0));
                    let mut ok = true;
                    for e in files.iter() {
                        let url = map_url(&e.file_url);
                        let hash = e.file_hash.clone();
                        let cancel_token = cancel_token.clone();
                        let dl_ok = run_async_command(async {
                            <Game as Zipped>::download(
                                url.clone(),
                                hash.clone(),
                                install.directory.clone(),
                                true,
                                false,
                                {
                                    let dlpayload = dlpayload.clone();
                                    let h5 = h5.clone();
                                    let instn = instn.clone();
                                    let job_id = job_id.clone();
                                    let cumulative_download = cumulative_download.clone();
                                    move |current, _total, net_speed, disk_speed| {
                                        let mut dlp = dlpayload.lock().unwrap();
                                        let total_dl_progress =
                                            cumulative_download.load(Ordering::SeqCst) + current;
                                        dlp.insert("job_id", job_id.to_string());
                                        dlp.insert("name", instn.to_string());
                                        dlp.insert("progress", total_dl_progress.to_string());
                                        dlp.insert("total", combined_download_total.to_string());
                                        dlp.insert("speed", net_speed.to_string());
                                        dlp.insert("disk", disk_speed.to_string());
                                        dlp.insert("install_progress", "0".to_string());
                                        dlp.insert(
                                            "install_total",
                                            combined_install_total.to_string(),
                                        );
                                        dlp.insert("phase", "2".to_string());
                                        h5.emit("update_progress", dlp.clone()).unwrap();
                                        drop(dlp);
                                    }
                                },
                                Some(cancel_token.clone()),
                                Some(verified_files.clone()),
                            )
                            .await
                        });
                        if !dl_ok {
                            ok = false;
                            break;
                        }
                        cumulative_download.fetch_add(
                            e.compressed_size.parse::<u64>().unwrap_or(0),
                            Ordering::SeqCst,
                        );
                    }
                    if ok {
                        let patching_path = Path::new(&install.directory).join("patching");
                        let first = file_urls.get(0).unwrap();
                        let fnn = first.split('/').last().unwrap_or_default().to_string();
                        let archive_path = patching_path.join("staging").join(fnn);
                        let far = archive_path.to_str().unwrap().to_string();
                        let ext = fischl::utils::extract_archive_with_progress(
                            far,
                            install.directory.clone(),
                            false,
                            None,
                            {
                                let dlpayload = dlpayload.clone();
                                let h5 = h5.clone();
                                let instn = instn.clone();
                                let job_id = job_id.clone();
                                move |current, total| {
                                    let mut dlp = dlpayload.lock().unwrap();
                                    dlp.insert("job_id", job_id.to_string());
                                    dlp.insert("name", instn.to_string());
                                    dlp.insert("install_progress", current.to_string());
                                    dlp.insert("install_total", total.to_string());
                                    dlp.insert("phase", "3".to_string());
                                    h5.emit("update_progress", dlp.clone()).unwrap();
                                }
                            },
                        );
                        if ext {
                            if patching_path.exists() {
                                let _ = fs::remove_dir_all(&patching_path);
                            }
                            update_install_after_update_by_id(
                                &h5,
                                install.id.clone(),
                                vn.clone(),
                                ig.clone(),
                                gb.clone(),
                                vc.clone(),
                            );
                            h5.emit("update_complete", ()).unwrap();
                            log::debug!(
                                "Successfully updated {} using DOWNLOAD_MODE_FILE (full), marking as complete",
                                install.name
                            );
                            success = true;
                            #[cfg(target_os = "linux")]
                            crate::utils::shortcuts::sync_desktop_shortcut(
                                &h5,
                                install.id.clone(),
                                picked.metadata.versioned_name.clone(),
                            );
                        } else {
                            if !cancel_token.load(Ordering::Relaxed) {
                                show_dialog_with_callback(
                                    &h5,
                                    "warning",
                                    crate::utils::APP_NAME,
                                    "dialogs.game_update_error",
                                    Some(vec!["dialogs.buttons.ok"]),
                                    None,
                                    Some(std::collections::HashMap::from([(
                                        "install_name",
                                        install.name.as_str(),
                                    )])),
                                );
                            }
                            h5.emit("update_complete", ()).unwrap();
                            log::debug!(
                                "Error occurred during DOWNLOAD_MODE_FILE full extraction for {}, marking as failed",
                                install.name
                            );
                        }
                    } else {
                        if !cancel_token.load(Ordering::Relaxed) {
                            show_dialog_with_callback(
                                &h5,
                                "warning",
                                crate::utils::APP_NAME,
                                "dialogs.game_update_error",
                                Some(vec!["dialogs.buttons.ok"]),
                                None,
                                Some(std::collections::HashMap::from([(
                                    "install_name",
                                    install.name.as_str(),
                                )])),
                            );
                        }
                        h5.emit("update_complete", ()).unwrap();
                        log::debug!(
                            "Error occurred during DOWNLOAD_MODE_FILE full download for {}, marking as failed",
                            install.name
                        );
                    }
                } else {
                    // we have diffs update the game
                    match gbiz.as_str() {
                        "endfield_global" => {
                            let diff_files = urls;
                            log::debug!(
                                "Starting update of {} using DOWNLOAD_MODE_FILE (endfield_global) with {} diff file(s)",
                                install.name,
                                diff_files.len()
                            );
                            let combined_download_total: u64 = diff_files
                                .iter()
                                .map(|e| e.compressed_size.parse::<u64>().unwrap_or(0))
                                .sum();
                            let combined_install_total: u64 = diff_files
                                .iter()
                                .map(|e| e.decompressed_size.parse::<u64>().unwrap_or(0))
                                .sum();
                            let cumulative_download = Arc::new(AtomicU64::new(0));
                            let mut ok = true;
                            for e in diff_files.iter() {
                                let url = map_url(&e.file_url);
                                let hash = e.file_hash.clone();
                                let cancel_token = cancel_token.clone();
                                let dl_ok = run_async_command(async {
                                    <Game as Zipped>::download(
                                        url.clone(),
                                        hash.clone(),
                                        install.directory.clone(),
                                        true,
                                        false,
                                        {
                                            let dlpayload = dlpayload.clone();
                                            let h5 = h5.clone();
                                            let instn = instn.clone();
                                            let job_id = job_id.clone();
                                            let cumulative_download = cumulative_download.clone();
                                            move |current, _total, net_speed, disk_speed| {
                                                let mut dlp = dlpayload.lock().unwrap();
                                                let total_dl_progress = cumulative_download
                                                    .load(Ordering::SeqCst)
                                                    + current;
                                                dlp.insert("job_id", job_id.to_string());
                                                dlp.insert("name", instn.to_string());
                                                dlp.insert(
                                                    "progress",
                                                    total_dl_progress.to_string(),
                                                );
                                                dlp.insert(
                                                    "total",
                                                    combined_download_total.to_string(),
                                                );
                                                dlp.insert("speed", net_speed.to_string());
                                                dlp.insert("disk", disk_speed.to_string());
                                                dlp.insert("install_progress", "0".to_string());
                                                dlp.insert(
                                                    "install_total",
                                                    combined_install_total.to_string(),
                                                );
                                                dlp.insert("phase", "2".to_string());
                                                h5.emit("update_progress", dlp.clone()).unwrap();
                                                drop(dlp);
                                            }
                                        },
                                        Some(cancel_token.clone()),
                                        Some(verified_files.clone()),
                                    )
                                    .await
                                });
                                if !dl_ok {
                                    ok = false;
                                    break;
                                }
                                cumulative_download.fetch_add(
                                    e.compressed_size.parse::<u64>().unwrap_or(0),
                                    Ordering::SeqCst,
                                );
                            }
                            if ok {
                                let patching_path = Path::new(&install.directory).join("patching");
                                let first = diff_files.get(0).unwrap();
                                let fnn = first
                                    .file_url
                                    .split('/')
                                    .last()
                                    .unwrap_or_default()
                                    .to_string();
                                let archive_path = patching_path.join("staging").join(fnn);
                                let far = archive_path.to_str().unwrap().to_string();
                                let hash = first.file_hash.clone();
                                let ext = run_async_command(async {
                                    <Game as Zipped>::patch(far, hash, install.directory.clone(), Some(map_url(&picked.metadata.diff_list_url.game)), {
                                        let dlpayload = dlpayload.clone();
                                        let h5 = h5.clone();
                                        let instn = instn.clone();
                                        let job_id = job_id.clone();
                                        move |_download_current, _download_total, install_current, install_total, _net_speed, _disk_speed, phase| {
                                            let mut dlp = dlpayload.lock().unwrap();
                                            dlp.insert("job_id", job_id.to_string());
                                            dlp.insert("name", instn.to_string());
                                            dlp.insert("install_progress", install_current.to_string());
                                            dlp.insert("install_total", install_total.to_string());
                                            dlp.insert("phase", phase.to_string());
                                            h5.emit("update_progress", dlp.clone()).unwrap();
                                        }
                                    }, Some(cancel_token.clone()), Some(verified_files.clone())).await
                                });
                                ok = ext;
                                if ok {
                                    if patching_path.exists() {
                                        let _ = fs::remove_dir_all(&patching_path);
                                    }
                                    update_install_after_update_by_id(
                                        &h5,
                                        install.id.clone(),
                                        vn.clone(),
                                        ig.clone(),
                                        gb.clone(),
                                        vc.clone(),
                                    );
                                    h5.emit("update_complete", ()).unwrap();
                                    log::debug!(
                                        "Successfully updated {} using DOWNLOAD_MODE_FILE (endfield_global), marking as complete",
                                        install.name
                                    );
                                    success = true;
                                    #[cfg(target_os = "linux")]
                                    crate::utils::shortcuts::sync_desktop_shortcut(
                                        &h5,
                                        install.id.clone(),
                                        picked.metadata.versioned_name.clone(),
                                    );
                                } else {
                                    if !cancel_token.load(Ordering::Relaxed) {
                                        show_dialog_with_callback(
                                            &h5,
                                            "warning",
                                            crate::utils::APP_NAME,
                                            "dialogs.game_update_error",
                                            Some(vec!["dialogs.buttons.ok"]),
                                            None,
                                            Some(std::collections::HashMap::from([(
                                                "install_name",
                                                install.name.as_str(),
                                            )])),
                                        );
                                    }
                                    h5.emit("update_complete", ()).unwrap();
                                    log::debug!(
                                        "Error occurred during DOWNLOAD_MODE_FILE (endfield_global) extraction for {}, marking as failed",
                                        install.name
                                    );
                                }
                            } else {
                                if !cancel_token.load(Ordering::Relaxed) {
                                    show_dialog_with_callback(
                                        &h5,
                                        "warning",
                                        crate::utils::APP_NAME,
                                        "dialogs.game_update_error",
                                        Some(vec!["dialogs.buttons.ok"]),
                                        None,
                                        Some(std::collections::HashMap::from([(
                                            "install_name",
                                            install.name.as_str(),
                                        )])),
                                    );
                                }
                                h5.emit("update_complete", ()).unwrap();
                                log::debug!(
                                    "Error occurred during DOWNLOAD_MODE_FILE (endfield_global) download for {}, marking as failed",
                                    install.name
                                );
                            }
                        }
                        _ => {
                            h5.emit("update_complete", ()).unwrap();
                            log::warn!(
                                "Diff files found for this update using DOWNLOAD_MODE_FILE, but this mode does not support patching, marking as failed"
                            );
                        }
                    }
                }
            }
            "DOWNLOAD_MODE_CHUNK" => {
                let urls = picked
                    .game
                    .diff
                    .iter()
                    .filter(|e| e.original_version.as_str() == install.version.clone().as_str())
                    .cloned()
                    .collect::<Vec<DiffGameFile>>();
                if urls.is_empty() {
                    log::debug!(
                        "No diff files found for this update using DOWNLOAD_MODE_CHUNK, treating as full download"
                    );
                    let install_dir = Path::new(&install.directory);
                    if !install_dir.exists() {
                        fs::create_dir_all(install_dir).unwrap_or_default();
                    }
                    let full_urls = if gbiz == "bh3_global" {
                        picked
                            .game
                            .full
                            .clone()
                            .iter()
                            .filter(|e| e.region_code.clone() == install.region_code.clone())
                            .cloned()
                            .collect::<Vec<FullGameFile>>()
                    } else {
                        picked.game.full.clone()
                    };
                    log::debug!(
                        "Starting full download of {} using DOWNLOAD_MODE_CHUNK with {} manifest(s)",
                        install.name,
                        full_urls.len()
                    );
                    let combined_download_total: u64 = full_urls
                        .iter()
                        .map(|e| e.compressed_size.parse::<u64>().unwrap_or(0))
                        .sum();
                    let combined_install_total: u64 = full_urls
                        .iter()
                        .map(|e| e.decompressed_size.parse::<u64>().unwrap_or(0))
                        .sum();
                    let cumulative_download = Arc::new(AtomicU64::new(0));
                    let cumulative_install = Arc::new(AtomicU64::new(0));
                    let total_manifests = full_urls.len();
                    let mut ok = true;
                    for (manifest_idx, e) in full_urls.clone().into_iter().enumerate() {
                        let h5 = h5.clone();
                        let cancel_token = cancel_token.clone();
                        let cumulative_download = cumulative_download.clone();
                        let cumulative_install = cumulative_install.clone();
                        let is_last_manifest = manifest_idx == total_manifests - 1;
                        let rslt = run_async_command(async {
                            <Game as Sophon>::download(
                                map_url(&e.file_url),
                                e.file_path.clone(),
                                install.directory.clone(),
                                {
                                    let dlpayload = dlpayload.clone();
                                    let instn = instn.clone();
                                    let job_id = job_id.clone();
                                    let cumulative_download = cumulative_download.clone();
                                    let cumulative_install = cumulative_install.clone();
                                    move |download_current,
                                          _download_total,
                                          install_current,
                                          _install_total,
                                          net_speed,
                                          disk_speed,
                                          phase| {
                                        let mut dlp = dlpayload.lock().unwrap();
                                        let total_download_progress = cumulative_download
                                            .load(Ordering::SeqCst)
                                            + download_current;
                                        let total_install_progress = cumulative_install
                                            .load(Ordering::SeqCst)
                                            + install_current;
                                        dlp.insert("job_id", job_id.to_string());
                                        dlp.insert("name", instn.to_string());
                                        dlp.insert("progress", total_download_progress.to_string());
                                        dlp.insert("total", combined_download_total.to_string());
                                        dlp.insert("speed", net_speed.to_string());
                                        dlp.insert("disk", disk_speed.to_string());
                                        dlp.insert(
                                            "install_progress",
                                            total_install_progress.to_string(),
                                        );
                                        dlp.insert(
                                            "install_total",
                                            combined_install_total.to_string(),
                                        );
                                        let effective_phase = if phase == 5 && !is_last_manifest {
                                            2
                                        } else {
                                            phase
                                        };
                                        dlp.insert("phase", effective_phase.to_string());
                                        h5.emit("update_progress", dlp.clone()).unwrap();
                                        drop(dlp);
                                    }
                                },
                                Some(cancel_token.clone()),
                                Some(verified_files.clone()),
                            )
                            .await
                        });
                        if !rslt {
                            ok = false;
                            break;
                        }
                        cumulative_download.fetch_add(
                            e.compressed_size.parse::<u64>().unwrap_or(0),
                            Ordering::SeqCst,
                        );
                        cumulative_install.fetch_add(
                            e.decompressed_size.parse::<u64>().unwrap_or(0),
                            Ordering::SeqCst,
                        );
                    }
                    if ok {
                        update_install_after_update_by_id(
                            &h5,
                            install.id.clone(),
                            vn.clone(),
                            ig.clone(),
                            gb.clone(),
                            vc.clone(),
                        );
                        h5.emit("update_complete", ()).unwrap();
                        log::debug!(
                            "Successfully updated {} using DOWNLOAD_MODE_CHUNK (full), marking as complete",
                            install.name
                        );
                        success = true;
                        #[cfg(target_os = "linux")]
                        crate::utils::shortcuts::sync_desktop_shortcut(
                            &h5,
                            install.id.clone(),
                            picked.metadata.versioned_name.clone(),
                        );
                    } else {
                        if !cancel_token.load(Ordering::Relaxed) {
                            show_dialog_with_callback(
                                &h5,
                                "warning",
                                crate::utils::APP_NAME,
                                "dialogs.game_update_error",
                                Some(vec!["dialogs.buttons.ok"]),
                                None,
                                Some(std::collections::HashMap::from([(
                                    "install_name",
                                    install.name.as_str(),
                                )])),
                            );
                        }
                        h5.emit("update_complete", ()).unwrap();
                        log::debug!(
                            "Error occurred during DOWNLOAD_MODE_CHUNK full download for {}, marking as failed",
                            install.name
                        );
                    }
                } else {
                    // we have diffs update the game
                    let total_size: u64 = urls
                        .iter()
                        .map(|e| e.compressed_size.parse::<u64>().unwrap_or(0))
                        .sum();
                    let combined_install_total: u64 = urls
                        .iter()
                        .map(|e| e.decompressed_size.parse::<u64>().unwrap_or(0))
                        .sum();
                    let available = fischl::utils::available(install.directory.clone());
                    let has_space = if let Some(av) = available {
                        av >= total_size
                    } else {
                        false
                    };
                    if has_space {
                        log::debug!(
                            "Starting update of {} using DOWNLOAD_MODE_CHUNK, total size: {}, available space: {:?}",
                            install.name,
                            total_size,
                            available
                        );
                        let patching_marker = Path::new(&install.directory).join("patching");
                        let is_preload = patching_marker.join(".preload").exists();
                        let combined_download_total = total_size;
                        let cumulative_download = Arc::new(AtomicU64::new(0));
                        let cumulative_install = Arc::new(AtomicU64::new(0));
                        let total_manifests = urls.len();
                        let mut ok = true;
                        for (manifest_idx, e) in urls.clone().into_iter().enumerate() {
                            let h5 = h5.clone();
                            let cancel_token = cancel_token.clone();
                            let cumulative_download = cumulative_download.clone();
                            let cumulative_install = cumulative_install.clone();
                            let is_last_manifest = manifest_idx == total_manifests - 1;
                            let rslt = run_async_command(async {
                                <Game as Sophon>::patch(
                                    map_url(&e.file_url),
                                    install.version.clone(),
                                    e.file_path.clone(),
                                    install.directory.clone(),
                                    is_preload,
                                    {
                                        let dlpayload = dlpayload.clone();
                                        let instn = instn.clone();
                                        let job_id = job_id.clone();
                                        let cumulative_download = cumulative_download.clone();
                                        let cumulative_install = cumulative_install.clone();
                                        move |download_current,
                                              _download_total,
                                              install_current,
                                              _install_total,
                                              net_speed,
                                              disk_speed,
                                              phase| {
                                            let mut dlp = dlpayload.lock().unwrap();
                                            let total_download_progress = cumulative_download
                                                .load(Ordering::SeqCst)
                                                + download_current;
                                            let total_install_progress = cumulative_install
                                                .load(Ordering::SeqCst)
                                                + install_current;
                                            dlp.insert("job_id", job_id.to_string());
                                            dlp.insert("name", instn.to_string());
                                            dlp.insert(
                                                "progress",
                                                total_download_progress.to_string(),
                                            );
                                            dlp.insert(
                                                "total",
                                                combined_download_total.to_string(),
                                            );
                                            dlp.insert("speed", net_speed.to_string());
                                            dlp.insert("disk", disk_speed.to_string());
                                            dlp.insert(
                                                "install_progress",
                                                total_install_progress.to_string(),
                                            );
                                            dlp.insert(
                                                "install_total",
                                                combined_install_total.to_string(),
                                            );
                                            let effective_phase = if phase == 5 && !is_last_manifest
                                            {
                                                2
                                            } else {
                                                phase
                                            };
                                            dlp.insert("phase", effective_phase.to_string());
                                            h5.emit("update_progress", dlp.clone()).unwrap();
                                            drop(dlp);
                                        }
                                    },
                                    Some(cancel_token.clone()),
                                    Some(verified_files.clone()),
                                )
                                .await
                            });
                            if !rslt {
                                ok = false;
                                break;
                            }
                            cumulative_download.fetch_add(
                                e.compressed_size.parse::<u64>().unwrap_or(0),
                                Ordering::SeqCst,
                            );
                            cumulative_install.fetch_add(
                                e.decompressed_size.parse::<u64>().unwrap_or(0),
                                Ordering::SeqCst,
                            );
                        }
                        if ok {
                            if patching_marker.exists() {
                                let _ = fs::remove_dir_all(&patching_marker);
                            }
                            update_install_after_update_by_id(
                                &h5,
                                install.id.clone(),
                                picked.metadata.versioned_name.clone(),
                                picked.assets.game_icon.clone(),
                                gb.clone(),
                                picked.metadata.version.clone(),
                            );
                            h5.emit("update_complete", ()).unwrap();
                            log::debug!(
                                "Successfully updated {} using DOWNLOAD_MODE_CHUNK, marking as complete",
                                install.name
                            );
                            #[cfg(target_os = "linux")]
                            crate::utils::shortcuts::sync_desktop_shortcut(
                                &h5,
                                install.id.clone(),
                                picked.metadata.versioned_name.clone(),
                            );
                            success = true;
                        } else {
                            if !cancel_token.load(Ordering::Relaxed) {
                                show_dialog_with_callback(
                                    &h5,
                                    "warning",
                                    crate::utils::APP_NAME,
                                    "dialogs.game_update_error",
                                    Some(vec!["dialogs.buttons.ok"]),
                                    None,
                                    Some(std::collections::HashMap::from([(
                                        "install_name",
                                        install.name.as_str(),
                                    )])),
                                );
                            }
                            h5.emit("update_complete", ()).unwrap();
                            log::debug!(
                                "Error occurred during update of {} using DOWNLOAD_MODE_CHUNK, marking as failed",
                                install.name
                            );
                        }
                    } else {
                        show_dialog_with_callback(
                            &h5,
                            "warning",
                            crate::utils::APP_NAME,
                            "dialogs.update_insufficient_space",
                            Some(vec!["dialogs.buttons.ok"]),
                            None,
                            Some(std::collections::HashMap::from([(
                                "install_name",
                                install.name.as_str(),
                            )])),
                        );
                        h5.emit("update_complete", ()).unwrap();
                        log::debug!(
                            "Not enough space to update {} using DOWNLOAD_MODE_CHUNK, required: {}, available: {:?}",
                            install.name,
                            total_size,
                            available
                        );
                    }
                }
            }
            "DOWNLOAD_MODE_RAW" => {
                let urls = picked
                    .game
                    .diff
                    .iter()
                    .filter(|e| e.original_version.as_str() == install.version.clone().as_str())
                    .collect::<Vec<&DiffGameFile>>();
                if urls.is_empty() {
                    // yostar ships no diffs at all, so a full redownload is the only update path
                    if gbiz == "arknights_global" || gbiz == "stellasora_global" {
                        log::debug!(
                            "No diff files found for this update using DOWNLOAD_MODE_RAW, treating as full download"
                        );
                        let install_dir = Path::new(&install.directory);
                        if !install_dir.exists() {
                            fs::create_dir_all(install_dir).unwrap_or_default();
                        }
                        let downloading_path = install_dir.join("downloading");
                        let full_urls = picked
                            .game
                            .full
                            .iter()
                            .map(|v| map_url(&v.file_url))
                            .collect::<Vec<String>>();
                        log::debug!(
                            "Starting full download of {} using DOWNLOAD_MODE_RAW with {} manifest(s)",
                            install.name,
                            full_urls.len()
                        );
                        let manifest = full_urls.get(0).unwrap();
                        let cancel_token = cancel_token.clone();
                        let rslt = run_async_command(async {
                            <Game as Yostar>::download(
                                map_url(manifest),
                                map_url(&picked.metadata.res_list_url),
                                install.directory.clone(),
                                {
                                    let dlpayload = dlpayload.clone();
                                    let tmp = tmp.clone();
                                    let instn = instn.clone();
                                    let job_id = job_id.clone();
                                    move |download_current,
                                          download_total,
                                          install_current,
                                          install_total,
                                          net_speed,
                                          disk_speed,
                                          phase| {
                                        let mut dlp = dlpayload.lock().unwrap();
                                        dlp.insert("job_id", job_id.to_string());
                                        dlp.insert("name", instn.to_string());
                                        dlp.insert("progress", download_current.to_string());
                                        dlp.insert("total", download_total.to_string());
                                        dlp.insert("speed", net_speed.to_string());
                                        dlp.insert("disk", disk_speed.to_string());
                                        dlp.insert("install_progress", install_current.to_string());
                                        dlp.insert("install_total", install_total.to_string());
                                        // Phase: 0=idle, 1=verifying, 2=downloading, 3=installing, 4=validating, 5=moving
                                        dlp.insert("phase", phase.to_string());
                                        tmp.emit("update_progress", dlp.clone()).unwrap();
                                        drop(dlp);
                                    }
                                },
                                Some(cancel_token.clone()),
                                Some(verified_files.clone()),
                            )
                            .await
                        });
                        if rslt {
                            if downloading_path.exists() {
                                let _ = fs::remove_dir_all(&downloading_path);
                            }
                            update_install_after_update_by_id(
                                &h5,
                                install.id.clone(),
                                vn.clone(),
                                ig.clone(),
                                gb.clone(),
                                vc.clone(),
                            );
                            h5.emit("update_complete", ()).unwrap();
                            log::debug!(
                                "Successfully updated {} using DOWNLOAD_MODE_RAW (full), marking as complete",
                                install.name
                            );
                            success = true;
                            #[cfg(target_os = "linux")]
                            crate::utils::shortcuts::sync_desktop_shortcut(
                                &h5,
                                install.id.clone(),
                                picked.metadata.versioned_name.clone(),
                            );
                        } else {
                            if !cancel_token.load(Ordering::Relaxed) {
                                show_dialog_with_callback(
                                    &h5,
                                    "warning",
                                    crate::utils::APP_NAME,
                                    "dialogs.game_update_error",
                                    Some(vec!["dialogs.buttons.ok"]),
                                    None,
                                    Some(std::collections::HashMap::from([(
                                        "install_name",
                                        install.name.as_str(),
                                    )])),
                                );
                            }
                            h5.emit("update_complete", ()).unwrap();
                            log::debug!(
                                "Error occurred during DOWNLOAD_MODE_RAW full download for {}, marking as failed",
                                install.name
                            );
                        }
                    } else {
                        log::debug!(
                            "No diff found for {} using DOWNLOAD_MODE_RAW - this should never happen, the manifest may be corrupt or the install version is unrecognized",
                            install.name
                        );
                        show_dialog_with_callback(
                            &h5,
                            "warning",
                            crate::utils::APP_NAME,
                            "dialogs.update_no_path",
                            Some(vec!["dialogs.buttons.ok"]),
                            None,
                            Some(std::collections::HashMap::from([(
                                "install_name",
                                install.name.as_str(),
                            )])),
                        );
                        h5.emit("update_complete", ()).unwrap();
                    }
                } else {
                    // we have diffs update the game
                    let total_size: u64 = urls
                        .clone()
                        .into_iter()
                        .map(|e| e.decompressed_size.parse::<u64>().unwrap())
                        .sum();
                    let available = fischl::utils::available(install.directory.clone());
                    let has_space = if let Some(av) = available {
                        av >= total_size
                    } else {
                        false
                    };
                    if has_space {
                        #[cfg(target_os = "linux")]
                        crate::utils::apply_patch(
                            &h5,
                            install.directory.clone(),
                            "aki".to_string(),
                            "remove".to_string(),
                        );
                        log::debug!(
                            "Starting update of {} using DOWNLOAD_MODE_RAW with {} diff manifest(s), total size: {}, available space: {:?}",
                            install.name,
                            urls.len(),
                            total_size,
                            available
                        );
                        let patching_marker = Path::new(&install.directory).join("patching");
                        // capture once, before any manifest is applied
                        let is_preload = patching_marker.join(".preload").exists();
                        // kuro can ship one diff per resource pack for the same version (wuwa: common + hd), apply them all in order
                        let combined_download_total: u64 = urls
                            .iter()
                            .map(|e| e.compressed_size.parse::<u64>().unwrap_or(0))
                            .sum();
                        let combined_install_total: u64 = urls
                            .iter()
                            .map(|e| e.decompressed_size.parse::<u64>().unwrap_or(0))
                            .sum();
                        let cumulative_download = Arc::new(AtomicU64::new(0));
                        let cumulative_install = Arc::new(AtomicU64::new(0));
                        let total_manifests = urls.len();
                        let mut rslt = true;
                        for (manifest_idx, manifest) in urls.clone().into_iter().enumerate() {
                            let cancel_token = cancel_token.clone();
                            let is_last_manifest = manifest_idx == total_manifests - 1;
                            let single = total_manifests == 1;
                            let ok = run_async_command(async {
                                <Game as Kuro>::patch(
                                    map_url(&manifest.file_url),
                                    manifest.file_path.clone(),
                                    map_url(&picked.metadata.res_list_url),
                                    install.directory.clone(),
                                    is_preload,
                                    {
                                        let dlpayload = dlpayload.clone();
                                        let job_id = job_id.clone();
                                        let instn = instn.clone();
                                        let tmp = tmp.clone();
                                        let cumulative_download = cumulative_download.clone();
                                        let cumulative_install = cumulative_install.clone();
                                        move |download_current: u64,
                                              download_total: u64,
                                              install_current: u64,
                                              install_total: u64,
                                              net_speed: u64,
                                              disk_speed: u64,
                                              phase: u8| {
                                            let mut dlp = dlpayload.lock().unwrap();
                                            // single manifest keeps fischl's own totals, multiple manifests add cumulative progress from previous ones
                                            let (p, t, ip, it) = if single {
                                                (
                                                    download_current,
                                                    download_total,
                                                    install_current,
                                                    install_total,
                                                )
                                            } else {
                                                (
                                                    cumulative_download.load(Ordering::SeqCst)
                                                        + download_current,
                                                    combined_download_total,
                                                    cumulative_install.load(Ordering::SeqCst)
                                                        + install_current,
                                                    combined_install_total,
                                                )
                                            };
                                            dlp.insert("job_id", job_id.to_string());
                                            dlp.insert("name", instn.to_string());
                                            dlp.insert("progress", p.to_string());
                                            dlp.insert("total", t.to_string());
                                            dlp.insert("speed", net_speed.to_string());
                                            dlp.insert("disk", disk_speed.to_string());
                                            dlp.insert("install_progress", ip.to_string());
                                            dlp.insert("install_total", it.to_string());
                                            // Phase: 0=idle, 1=verifying, 2=downloading, 3=installing, 4=validating, 5=moving
                                            // Override phase 5 (moving) to phase 2 (downloading) if not on last manifest
                                            let effective_phase = if phase == 5 && !is_last_manifest
                                            {
                                                2
                                            } else {
                                                phase
                                            };
                                            dlp.insert("phase", effective_phase.to_string());
                                            tmp.emit("update_progress", dlp.clone()).unwrap();
                                            drop(dlp);
                                        }
                                    },
                                    Some(cancel_token.clone()),
                                    Some(verified_files.clone()),
                                )
                                .await
                            });
                            if !ok {
                                rslt = false;
                                break;
                            }
                            cumulative_download.fetch_add(
                                manifest.compressed_size.parse::<u64>().unwrap_or(0),
                                Ordering::SeqCst,
                            );
                            cumulative_install.fetch_add(
                                manifest.decompressed_size.parse::<u64>().unwrap_or(0),
                                Ordering::SeqCst,
                            );
                        }
                        if rslt {
                            if patching_marker.exists() {
                                let _ = fs::remove_dir_all(&patching_marker);
                            }
                            update_install_after_update_by_id(
                                &h5,
                                install.id.clone(),
                                picked.metadata.versioned_name.clone(),
                                picked.assets.game_icon.clone(),
                                gb.clone(),
                                picked.metadata.version.clone(),
                            );
                            h5.emit("update_complete", ()).unwrap();
                            log::debug!(
                                "Successfully updated {} using DOWNLOAD_MODE_RAW, marking as complete",
                                install.name
                            );
                            success = true;
                            #[cfg(target_os = "linux")]
                            {
                                crate::utils::shortcuts::sync_desktop_shortcut(
                                    &h5,
                                    install.id.clone(),
                                    picked.metadata.versioned_name.clone(),
                                );
                                crate::utils::apply_patch(
                                    &h5,
                                    install.directory.clone(),
                                    "aki".to_string(),
                                    "add".to_string(),
                                );
                            }
                        } else {
                            if !cancel_token.load(Ordering::Relaxed) {
                                show_dialog_with_callback(
                                    &h5,
                                    "warning",
                                    crate::utils::APP_NAME,
                                    "dialogs.game_update_error",
                                    Some(vec!["dialogs.buttons.ok"]),
                                    None,
                                    Some(std::collections::HashMap::from([(
                                        "install_name",
                                        install.name.as_str(),
                                    )])),
                                );
                            }
                            h5.emit("update_complete", ()).unwrap();
                            log::debug!(
                                "Error occurred during update of {} using DOWNLOAD_MODE_RAW, marking as failed",
                                install.name
                            );
                        }
                    } else {
                        show_dialog_with_callback(
                            &h5,
                            "warning",
                            crate::utils::APP_NAME,
                            "dialogs.update_insufficient_space",
                            Some(vec!["dialogs.buttons.ok"]),
                            None,
                            Some(std::collections::HashMap::from([(
                                "install_name",
                                install.name.as_str(),
                            )])),
                        );
                        h5.emit("update_complete", ()).unwrap();
                        log::debug!(
                            "Not enough space to update {} using DOWNLOAD_MODE_RAW, required: {}, available: {:?}",
                            install.name,
                            total_size,
                            available
                        );
                    }
                }
            }
            "DOWNLOAD_MODE_MULTIFILE" => {}
            _ => {
                log::debug!(
                    "We should not be here... HOW IN THE ABSOLUTE HELL DID WE GET HERE? DOWNLOAD_MODE_???"
                );
                show_dialog_with_callback(
                    &h5,
                    "error",
                    crate::utils::APP_NAME,
                    "dialogs.unsupported_update_mode",
                    Some(vec!["dialogs.buttons.ok"]),
                    None,
                    None,
                );
            }
        }

        let mut cancelled = false;
        {
            let state = h5.state::<DownloadState>();
            let tokens = state.tokens.lock().unwrap();
            if let Some(token) = tokens.get(&install_id) {
                if token.load(Ordering::Relaxed) {
                    cancelled = true;
                }
            }
        }
        {
            let state = h5.state::<DownloadState>();
            let mut tokens = state.tokens.lock().unwrap();
            tokens.remove(&install_id);
        }
        if cancelled {
            log::info!("Update cancelled for \"{}\"", install.name);
            let mut dlp = HashMap::new();
            dlp.insert("job_id", job_id.to_string());
            dlp.insert("name", install.name.clone());
            h5.emit("update_paused", dlp).unwrap();
            return QueueJobOutcome::Paused;
        }
        if success {
            log::info!("Update completed for \"{}\" ({})", install.name, install.id);
            {
                verified_files.lock().unwrap().clear();
            }
            QueueJobOutcome::Completed
        } else {
            log::warn!("Update failed for \"{}\" ({})", install.name, install.id);
            {
                verified_files.lock().unwrap().clear();
            }
            QueueJobOutcome::Failed(Some(default_failure))
        }
    } else {
        log::warn!(
            "Cannot start update: manifest not found for install {}",
            install_id
        );
        QueueJobOutcome::Failed(Some("找不到游戏清单".to_string()))
    }
}
