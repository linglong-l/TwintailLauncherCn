use crate::DownloadState;
use crate::downloading::{QueueJobPayload, queue::QueueJobKind};
use crate::utils::download_policy::{self, DownloadError};
use crate::utils::mirror_prompt::{self, DownloadUrlPlan};
use crate::utils::{
    compare_version, db_manager::get_settings, empty_dir, find_package_version, run_async_command,
    show_dialog_with_callback,
};
use fischl::download::Extras;
use fischl::utils::TTLManifest;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager, Runtime};

#[cfg(target_os = "linux")]
use crate::downloading::queue::QueueJobOutcome;
#[cfg(target_os = "linux")]
use crate::downloading::{RunnerDownloadPayload, SteamrtDownloadPayload};
#[cfg(target_os = "linux")]
use crate::utils::db_manager::update_installed_runner_is_installed_by_version;
#[cfg(target_os = "linux")]
use fischl::compat::download_steamrt;
#[cfg(target_os = "linux")]
use std::sync::Mutex;

#[cfg(target_os = "linux")]
pub fn download_or_update_steamrt3<R: Runtime>(app: &AppHandle<R>) {
    let gs = get_settings(app);
    if let Some(s) = gs {
        let rp = Path::new(&s.default_runner_path);
        let steamrt = rp.join("steamrt").join("steamrt3");
        if !steamrt.exists() {
            if let Err(e) = fs::create_dir_all(&steamrt) {
                let err = e.to_string();
                show_dialog_with_callback(
                    &app,
                    "error",
                    crate::utils::APP_NAME,
                    "dialogs.steamrt3_dir_prepare_failed",
                    None,
                    None,
                    Some(std::collections::HashMap::from([("error", err.as_str())])),
                );
                return;
            }
        }
        let steamrt_path = steamrt.to_str().unwrap().to_string();
        let remote_version = match run_async_command(fischl::compat::get_steamrt_version(
            "steamrt3".to_string(),
            "latest-public-beta".to_string(),
        )) {
            Some(v) => v,
            None => {
                let reason =
                    "无法获取 SteamLinuxRuntime 3 版本信息（repo.steampowered.com 请求失败）";
                log::warn!("{}", reason);
                show_dialog_with_callback(
                    app,
                    "error",
                    crate::utils::APP_NAME,
                    "dialogs.steamrt3_dl_error",
                    Some(vec!["dialogs.buttons.ok"]),
                    Some("dialog_steamrt3_dl_fail"),
                    Some(std::collections::HashMap::from([("error", reason)])),
                );
                return;
            }
        };

        if fs::read_dir(&steamrt).unwrap().next().is_none() {
            // Fresh download - enqueue via queue system
            log::info!("Queuing SteamLinuxRuntime 3 download");
            let state = app.state::<DownloadState>();
            let q = state.queue.lock().unwrap().clone();
            if let Some(queue) = q {
                queue.enqueue(
                    QueueJobKind::SteamrtDownload,
                    QueueJobPayload::Steamrt(SteamrtDownloadPayload {
                        steamrt_path,
                        version: remote_version,
                        is_update: false,
                    }),
                );
            }
        } else {
            // Check for updates
            let vp = steamrt.join("VERSIONS.txt");
            if !vp.exists() {
                return;
            }
            if fischl::utils::steamrt_up_to_date(steamrt.as_path(), &remote_version) == Some(true) {
                log::info!("SteamLinuxRuntime 3 is up to date!");
                #[cfg(debug_assertions)]
                println!("SteamLinuxRuntime 3 is up to date!");
                return;
            }
            log::info!("Queuing SteamLinuxRuntime 3 update");
            empty_dir(steamrt.as_path()).unwrap();
            let state = app.state::<DownloadState>();
            let q = state.queue.lock().unwrap().clone();
            if let Some(queue) = q {
                queue.enqueue(
                    QueueJobKind::SteamrtDownload,
                    QueueJobPayload::Steamrt(SteamrtDownloadPayload {
                        steamrt_path,
                        version: remote_version,
                        is_update: true,
                    }),
                );
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub fn run_steamrt3_download<R: Runtime>(
    app: AppHandle<R>,
    payload: SteamrtDownloadPayload,
    job_id: String,
) -> QueueJobOutcome {
    let job_id = Arc::new(job_id);
    let dlpayload: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let steamrt_path = PathBuf::from(&payload.steamrt_path);
    let event_name = if payload.is_update {
        "update_progress"
    } else {
        "download_progress"
    };
    let complete_event = if payload.is_update {
        "update_complete"
    } else {
        "download_complete"
    };
    {
        let mut dlp = dlpayload.lock().unwrap();
        dlp.insert("job_id".to_string(), job_id.to_string());
        dlp.insert("name".to_string(), String::from("SteamLinuxRuntime 3"));
        dlp.insert("progress".to_string(), "0".to_string());
        dlp.insert("total".to_string(), "1000".to_string());
        dlp.insert("speed".to_string(), "0".to_string());
        dlp.insert("disk".to_string(), "0".to_string());
        dlp.insert("install_progress".to_string(), "0".to_string());
        dlp.insert("install_total".to_string(), "1000".to_string());
        app.emit(event_name, dlp.clone()).unwrap();
    }

    log::debug!(
        "Starting SteamLinuxRuntime 3 {} process",
        if payload.is_update {
            "update"
        } else {
            "download"
        }
    );
    let success = run_async_command(async {
        download_steamrt(
            steamrt_path.clone(),
            steamrt_path.clone(),
            "steamrt3".to_string(),
            payload.version,
            {
                let app = app.clone();
                let dlpayload = dlpayload.clone();
                let job_id = job_id.clone();
                let event_name = event_name.to_string();
                move |current, total, net_speed, disk_speed| {
                    let mut dlp = dlpayload.lock().unwrap();
                    dlp.insert("job_id".to_string(), job_id.to_string());
                    dlp.insert("name".to_string(), "SteamLinuxRuntime 3".to_string());
                    dlp.insert("progress".to_string(), current.to_string());
                    dlp.insert("total".to_string(), total.to_string());
                    dlp.insert("speed".to_string(), net_speed.to_string());
                    dlp.insert("disk".to_string(), disk_speed.to_string());
                    dlp.insert("install_progress".to_string(), "0".to_string());
                    dlp.insert("install_total".to_string(), "1000".to_string());
                    dlp.insert("phase".to_string(), "2".to_string()); // downloading phase
                    app.emit(&event_name, dlp.clone()).unwrap();
                }
            },
            {
                let app = app.clone();
                let dlpayload = dlpayload.clone();
                let job_id = job_id.clone();
                let event_name = event_name.to_string();
                move |current, total| {
                    let mut dlp = dlpayload.lock().unwrap();
                    dlp.insert("job_id".to_string(), job_id.to_string());
                    dlp.insert("name".to_string(), "SteamLinuxRuntime 3".to_string());
                    dlp.insert("install_progress".to_string(), current.to_string());
                    dlp.insert("install_total".to_string(), total.to_string());
                    dlp.insert("phase".to_string(), "3".to_string()); // installing phase
                    app.emit(&event_name, dlp.clone()).unwrap();
                }
            },
        )
        .await
    });

    if success {
        app.emit(complete_event, String::from("SteamLinuxRuntime 3"))
            .unwrap();
        log::info!(
            "Finished {} SteamLinuxRuntime 3",
            if payload.is_update {
                "updating"
            } else {
                "downloading"
            }
        );
        QueueJobOutcome::Completed
    } else {
        let reason = format!(
            "{} SteamLinuxRuntime 3 失败（已重试，可能是网络、校验或磁盘错误）",
            if payload.is_update {
                "更新"
            } else {
                "下载或解压"
            }
        );
        show_dialog_with_callback(
            &app,
            "error",
            crate::utils::APP_NAME,
            if payload.is_update {
                "dialogs.steamrt3_update_error"
            } else {
                "dialogs.steamrt3_dl_error"
            },
            Some(vec!["dialogs.buttons.ok"]),
            Some("dialog_steamrt3_dl_fail"),
            Some(std::collections::HashMap::from([(
                "error",
                reason.as_str(),
            )])),
        );
        app.emit(complete_event, String::from("SteamLinuxRuntime 3"))
            .unwrap();
        log::warn!(
            "Failed to {} SteamLinuxRuntime 3: {}",
            if payload.is_update {
                "update"
            } else {
                "download"
            },
            reason
        );
        QueueJobOutcome::Failed(Some(reason))
    }
}

#[cfg(target_os = "linux")]
pub fn download_or_update_steamrt4<R: Runtime>(app: &AppHandle<R>) {
    let gs = get_settings(app);
    if let Some(s) = gs {
        let rp = Path::new(&s.default_runner_path);
        let steamrt = rp.join("steamrt").join("steamrt4");
        if !steamrt.exists() {
            if let Err(e) = fs::create_dir_all(&steamrt) {
                let err = e.to_string();
                show_dialog_with_callback(
                    &app,
                    "error",
                    crate::utils::APP_NAME,
                    "dialogs.steamrt4_dir_prepare_failed",
                    None,
                    None,
                    Some(std::collections::HashMap::from([("error", err.as_str())])),
                );
                return;
            }
        }
        let steamrt_path = steamrt.to_str().unwrap().to_string();
        let remote_version = match run_async_command(fischl::compat::get_steamrt_version(
            "steamrt4".to_string(),
            "latest-public-beta".to_string(),
        )) {
            Some(v) => v,
            None => {
                let reason =
                    "无法获取 SteamLinuxRuntime 4 版本信息（repo.steampowered.com 请求失败）";
                log::warn!("{}", reason);
                show_dialog_with_callback(
                    app,
                    "error",
                    crate::utils::APP_NAME,
                    "dialogs.steamrt4_dl_error",
                    Some(vec!["dialogs.buttons.ok"]),
                    Some("dialog_steamrt4_dl_fail"),
                    Some(std::collections::HashMap::from([("error", reason)])),
                );
                return;
            }
        };

        if fs::read_dir(&steamrt).unwrap().next().is_none() {
            // Fresh download - enqueue via queue system
            log::info!("Queuing SteamLinuxRuntime 4 download");
            let state = app.state::<DownloadState>();
            let q = state.queue.lock().unwrap().clone();
            if let Some(queue) = q {
                queue.enqueue(
                    QueueJobKind::Steamrt4Download,
                    QueueJobPayload::Steamrt4(SteamrtDownloadPayload {
                        steamrt_path,
                        version: remote_version,
                        is_update: false,
                    }),
                );
            }
        } else {
            // Check for updates
            let vp = steamrt.join("VERSIONS.txt");
            if !vp.exists() {
                return;
            }
            if fischl::utils::steamrt_up_to_date(steamrt.as_path(), &remote_version) == Some(true) {
                log::info!("SteamLinuxRuntime 4 is up to date!");
                #[cfg(debug_assertions)]
                println!("SteamLinuxRuntime 4 is up to date!");
                return;
            }
            log::info!("Queuing SteamLinuxRuntime 4 update");
            empty_dir(steamrt.as_path()).unwrap();
            let state = app.state::<DownloadState>();
            let q = state.queue.lock().unwrap().clone();
            if let Some(queue) = q {
                queue.enqueue(
                    QueueJobKind::Steamrt4Download,
                    QueueJobPayload::Steamrt4(SteamrtDownloadPayload {
                        steamrt_path,
                        version: remote_version,
                        is_update: true,
                    }),
                );
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub fn run_steamrt4_download<R: Runtime>(
    app: AppHandle<R>,
    payload: SteamrtDownloadPayload,
    job_id: String,
) -> QueueJobOutcome {
    let job_id = Arc::new(job_id);
    let dlpayload: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let steamrt_path = PathBuf::from(&payload.steamrt_path);
    let event_name = if payload.is_update {
        "update_progress"
    } else {
        "download_progress"
    };
    let complete_event = if payload.is_update {
        "update_complete"
    } else {
        "download_complete"
    };
    {
        let mut dlp = dlpayload.lock().unwrap();
        dlp.insert("job_id".to_string(), job_id.to_string());
        dlp.insert("name".to_string(), String::from("SteamLinuxRuntime 4"));
        dlp.insert("progress".to_string(), "0".to_string());
        dlp.insert("total".to_string(), "1000".to_string());
        dlp.insert("speed".to_string(), "0".to_string());
        dlp.insert("disk".to_string(), "0".to_string());
        dlp.insert("install_progress".to_string(), "0".to_string());
        dlp.insert("install_total".to_string(), "1000".to_string());
        app.emit(event_name, dlp.clone()).unwrap();
    }

    log::debug!(
        "Starting SteamLinuxRuntime 4 {} process",
        if payload.is_update {
            "update"
        } else {
            "download"
        }
    );
    let success = run_async_command(async {
        download_steamrt(
            steamrt_path.clone(),
            steamrt_path.clone(),
            "steamrt4".to_string(),
            payload.version,
            {
                let app = app.clone();
                let dlpayload = dlpayload.clone();
                let job_id = job_id.clone();
                let event_name = event_name.to_string();
                move |current, total, net_speed, disk_speed| {
                    let mut dlp = dlpayload.lock().unwrap();
                    dlp.insert("job_id".to_string(), job_id.to_string());
                    dlp.insert("name".to_string(), "SteamLinuxRuntime 4".to_string());
                    dlp.insert("progress".to_string(), current.to_string());
                    dlp.insert("total".to_string(), total.to_string());
                    dlp.insert("speed".to_string(), net_speed.to_string());
                    dlp.insert("disk".to_string(), disk_speed.to_string());
                    dlp.insert("install_progress".to_string(), "0".to_string());
                    dlp.insert("install_total".to_string(), "1000".to_string());
                    dlp.insert("phase".to_string(), "2".to_string()); // downloading phase
                    app.emit(&event_name, dlp.clone()).unwrap();
                }
            },
            {
                let app = app.clone();
                let dlpayload = dlpayload.clone();
                let job_id = job_id.clone();
                let event_name = event_name.to_string();
                move |current, total| {
                    let mut dlp = dlpayload.lock().unwrap();
                    dlp.insert("job_id".to_string(), job_id.to_string());
                    dlp.insert("name".to_string(), "SteamLinuxRuntime 4".to_string());
                    dlp.insert("install_progress".to_string(), current.to_string());
                    dlp.insert("install_total".to_string(), total.to_string());
                    dlp.insert("phase".to_string(), "3".to_string()); // installing phase
                    app.emit(&event_name, dlp.clone()).unwrap();
                }
            },
        )
        .await
    });

    if success {
        app.emit(complete_event, String::from("SteamLinuxRuntime 4"))
            .unwrap();
        log::info!(
            "Finished {} SteamLinuxRuntime 4",
            if payload.is_update {
                "updating"
            } else {
                "downloading"
            }
        );
        QueueJobOutcome::Completed
    } else {
        let reason = format!(
            "{} SteamLinuxRuntime 4 失败（已重试，可能是网络、校验或磁盘错误）",
            if payload.is_update {
                "更新"
            } else {
                "下载或解压"
            }
        );
        show_dialog_with_callback(
            &app,
            "error",
            crate::utils::APP_NAME,
            if payload.is_update {
                "dialogs.steamrt4_update_error"
            } else {
                "dialogs.steamrt4_dl_error"
            },
            Some(vec!["dialogs.buttons.ok"]),
            Some("dialog_steamrt4_dl_fail"),
            Some(std::collections::HashMap::from([(
                "error",
                reason.as_str(),
            )])),
        );
        app.emit(complete_event, String::from("SteamLinuxRuntime 4"))
            .unwrap();
        log::warn!(
            "Failed to {} SteamLinuxRuntime 4: {}",
            if payload.is_update {
                "update"
            } else {
                "download"
            },
            reason
        );
        QueueJobOutcome::Failed(Some(reason))
    }
}

fn archive_name_from_url(url: &str) -> String {
    let clean = url.split('?').next().unwrap_or(url);
    match clean.rsplit('/').next() {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => "runner.archive".to_string(),
    }
}

pub async fn download_runner_archive_with_policy<F, G>(
    plan: &DownloadUrlPlan,
    dest_dir: &PathBuf,
    checksum: &str,
    progress: Arc<F>,
    extract_progress: Arc<G>,
    cancel_token: Option<Arc<AtomicBool>>,
) -> Result<(), DownloadError>
where
    F: Fn(u64, u64, u64, u64) + Send + Sync + 'static,
    G: Fn(u64, u64) + Send + Sync + 'static,
{
    if !dest_dir.exists() {
        fs::create_dir_all(dest_dir).map_err(|e| {
            DownloadError::new(
                "创建 Runner 目录",
                dest_dir.display().to_string(),
                e.to_string(),
            )
        })?;
    }
    let archive_path = dest_dir.join(archive_name_from_url(&plan.original));
    let expected = if checksum.trim().is_empty() {
        None
    } else {
        Some(checksum.trim())
    };
    download_policy::download_verified_file_with_policy(
        plan,
        &archive_path,
        expected,
        "下载 Runner",
        progress,
        cancel_token,
    )
    .await?;
    let archive_str = archive_path
        .to_str()
        .ok_or_else(|| {
            DownloadError::new(
                "解压 Runner",
                archive_path.display().to_string(),
                "无效的归档路径",
            )
        })?
        .to_string();
    let dest_str = dest_dir
        .to_str()
        .ok_or_else(|| {
            DownloadError::new(
                "解压 Runner",
                dest_dir.display().to_string(),
                "无效的目标路径",
            )
        })?
        .to_string();
    let ok = fischl::utils::extract_archive_with_progress(
        archive_str.clone(),
        dest_str,
        true,
        None,
        move |current, total| extract_progress(current, total),
    );
    if !ok {
        let _ = fs::remove_file(&archive_path);
        return Err(DownloadError::new("解压 Runner", archive_str, "解压失败"));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn download_runner_sync_with_policy<R: Runtime>(
    app: &AppHandle<R>,
    url: &str,
    dest_dir: &PathBuf,
    checksum: &str,
) -> Result<(), DownloadError> {
    let Some(plan) = mirror_prompt::resolve_target(app, url) else {
        log::info!("Runner download cancelled at mirror prompt: {}", url);
        return Err(DownloadError::new("下载 Runner", url, "用户已取消"));
    };
    let dest = dest_dir.clone();
    run_async_command(async move {
        download_runner_archive_with_policy(
            &plan,
            &dest,
            checksum,
            Arc::new(|_c: u64, _t: u64, _n: u64, _d: u64| {}),
            Arc::new(|_c: u64, _t: u64| {}),
            None,
        )
        .await
    })
}

#[cfg(target_os = "linux")]
pub fn run_runner_download<R: Runtime>(
    app: AppHandle<R>,
    payload: RunnerDownloadPayload,
    job_id: String,
) -> QueueJobOutcome {
    let job_id = Arc::new(job_id);
    let dlpayload: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let runner_name = payload.runner_version.clone();
    {
        let mut dlp = dlpayload.lock().unwrap();
        dlp.insert("job_id".to_string(), job_id.to_string());
        dlp.insert("name".to_string(), runner_name.clone());
        dlp.insert("progress".to_string(), "0".to_string());
        dlp.insert("total".to_string(), "1000".to_string());
        dlp.insert("speed".to_string(), "0".to_string());
        dlp.insert("disk".to_string(), "0".to_string());
        dlp.insert("install_progress".to_string(), "0".to_string());
        dlp.insert("install_total".to_string(), "1000".to_string());
        app.emit("download_progress", dlp.clone()).unwrap();
    }

    log::debug!("Starting download process for runner {}", runner_name);
    let Some(plan) = mirror_prompt::resolve_target(&app, payload.runner_url.as_str()) else {
        log::info!("Runner {} download cancelled at mirror prompt", runner_name);
        app.emit("download_complete", payload.runner_version.clone())
            .unwrap();
        let _ = empty_dir(payload.runner_path.clone());
        return QueueJobOutcome::Cancelled;
    };
    let started = std::time::Instant::now();
    log::info!(
        "Downloading runner {} via {} (attempts: {:?})",
        runner_name,
        plan.original,
        plan.attempts
            .iter()
            .map(|a| (&a.url, a.via_mirror))
            .collect::<Vec<_>>()
    );

    let progress_cb = {
        let app = app.clone();
        let dlpayload = dlpayload.clone();
        let job_id = job_id.clone();
        let runner_name = runner_name.clone();
        Arc::new(
            move |current: u64, total: u64, net_speed: u64, disk_speed: u64| {
                let mut dlp = dlpayload.lock().unwrap();
                dlp.insert("job_id".to_string(), job_id.to_string());
                dlp.insert("name".to_string(), runner_name.clone());
                dlp.insert("progress".to_string(), current.to_string());
                dlp.insert("total".to_string(), total.to_string());
                dlp.insert("speed".to_string(), net_speed.to_string());
                dlp.insert("disk".to_string(), disk_speed.to_string());
                dlp.insert("install_progress".to_string(), "0".to_string());
                dlp.insert("install_total".to_string(), "1000".to_string());
                dlp.insert("phase".to_string(), "2".to_string());
                app.emit("download_progress", dlp.clone()).unwrap();
            },
        )
    };
    let extract_cb = {
        let app = app.clone();
        let dlpayload = dlpayload.clone();
        let job_id = job_id.clone();
        let runner_name = runner_name.clone();
        Arc::new(move |current: u64, total: u64| {
            let mut dlp = dlpayload.lock().unwrap();
            dlp.insert("job_id".to_string(), job_id.to_string());
            dlp.insert("name".to_string(), runner_name.clone());
            dlp.insert("install_progress".to_string(), current.to_string());
            dlp.insert("install_total".to_string(), total.to_string());
            dlp.insert("phase".to_string(), "3".to_string());
            app.emit("download_progress", dlp.clone()).unwrap();
        })
    };

    let runner_path = PathBuf::from(&payload.runner_path);
    let cancel_token = Arc::new(AtomicBool::new(false));
    {
        let state = app.state::<DownloadState>();
        state
            .tokens
            .lock()
            .unwrap()
            .insert(payload.runner_version.clone(), cancel_token.clone());
    }
    let result = run_async_command(async {
        download_runner_archive_with_policy(
            &plan,
            &runner_path,
            &payload.runner_hash,
            progress_cb,
            extract_cb,
            Some(cancel_token.clone()),
        )
        .await
    });
    {
        let state = app.state::<DownloadState>();
        state.tokens.lock().unwrap().remove(&payload.runner_version);
    }

    match result {
        Ok(()) => {
            update_installed_runner_is_installed_by_version(
                &app,
                payload.runner_version.clone(),
                true,
            );
            app.emit("download_complete", payload.runner_version.clone())
                .unwrap();
            log::info!(
                "Finished downloading and extracting runner {} in {:?}",
                runner_name,
                started.elapsed()
            );
            QueueJobOutcome::Completed
        }
        Err(e) => {
            if cancel_token.load(Ordering::Relaxed) {
                log::info!(
                    "Runner {} download interrupted by queue activation",
                    runner_name
                );
                app.emit("download_complete", payload.runner_version.clone())
                    .unwrap();
                let _ = empty_dir(payload.runner_path.clone());
                return QueueJobOutcome::Paused;
            }
            let err = e.to_string();
            show_dialog_with_callback(
                &app,
                "error",
                crate::utils::APP_NAME,
                "dialogs.runner_download_error",
                Some(vec!["dialogs.buttons.ok"]),
                Some("dialog_runner_dl_fail"),
                Some(std::collections::HashMap::from([
                    ("runner_name", runner_name.as_str()),
                    ("error", err.as_str()),
                ])),
            );
            app.emit("download_complete", payload.runner_version.clone())
                .unwrap();
            let _ = empty_dir(payload.runner_path.clone());
            log::warn!("Failed to download runner {}: {}", runner_name, err);
            QueueJobOutcome::Failed(Some(err))
        }
    }
}

pub fn check_extras_update<R: Runtime>(app: &AppHandle<R>) {
    let gs = get_settings(app);
    if gs.is_some() {
        let s = gs.unwrap();
        let fpsunlock = Path::new(&s.fps_unlock_path).to_path_buf();
        let xxmi = Path::new(&s.xxmi_path).to_path_buf();
        let gimi = xxmi.join("gimi");
        let srmi = xxmi.join("srmi");
        let zzmi = xxmi.join("zzmi");
        let himi = xxmi.join("himi");
        let wwmi = xxmi.join("wwmi");
        let efmi = xxmi.join("efmi");

        let ver_fpsunlock = fpsunlock.join("VERSION.txt");
        let ver_xxmi = xxmi.join("VERSION.txt");
        let ver_gimi = gimi.join("VERSION.txt");
        let ver_srmi = srmi.join("VERSION.txt");
        let ver_zzmi = zzmi.join("VERSION.txt");
        let ver_himi = himi.join("VERSION.txt");
        let ver_wwmi = wwmi.join("VERSION.txt");
        let ver_efmi = efmi.join("VERSION.txt");

        log::info!("Starting extras update check");
        if ver_fpsunlock.exists() {
            let _ = download_or_update_extra(
                app,
                fpsunlock,
                "keqingunlock".to_string(),
                "keqing_unlock".to_string(),
                true,
                None,
            );
        } else if fpsunlock.exists()
            && fs::read_dir(&fpsunlock)
                .ok()
                .and_then(|mut d| d.next())
                .is_some()
        {
            empty_dir(&fpsunlock).unwrap();
            let _ = download_or_update_extra(
                app,
                fpsunlock,
                "keqingunlock".to_string(),
                "keqing_unlock".to_string(),
                false,
                None,
            );
        }

        if ver_xxmi.exists() {
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "xxmi".to_string(),
                true,
                None,
            );
        } else if xxmi.exists()
            && fs::read_dir(&xxmi)
                .ok()
                .and_then(|mut d| d.next())
                .is_some()
        {
            empty_dir(&xxmi).unwrap();
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "xxmi".to_string(),
                false,
                None,
            );
        }

        if ver_gimi.exists() {
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "gimi".to_string(),
                true,
                None,
            );
        } else if gimi.exists()
            && fs::read_dir(&gimi)
                .ok()
                .and_then(|mut d| d.next())
                .is_some()
        {
            empty_dir(&gimi).unwrap();
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "gimi".to_string(),
                false,
                None,
            );
        }

        if ver_srmi.exists() {
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "srmi".to_string(),
                true,
                None,
            );
        } else if srmi.exists()
            && fs::read_dir(&srmi)
                .ok()
                .and_then(|mut d| d.next())
                .is_some()
        {
            empty_dir(&srmi).unwrap();
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "srmi".to_string(),
                false,
                None,
            );
        }

        if ver_zzmi.exists() {
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "zzmi".to_string(),
                true,
                None,
            );
        } else if zzmi.exists()
            && fs::read_dir(&zzmi)
                .ok()
                .and_then(|mut d| d.next())
                .is_some()
        {
            empty_dir(&zzmi).unwrap();
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "zzmi".to_string(),
                false,
                None,
            );
        }

        if ver_himi.exists() {
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "himi".to_string(),
                true,
                None,
            );
        } else if himi.exists()
            && fs::read_dir(&himi)
                .ok()
                .and_then(|mut d| d.next())
                .is_some()
        {
            empty_dir(&himi).unwrap();
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "himi".to_string(),
                false,
                None,
            );
        }

        if ver_wwmi.exists() {
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "wwmi".to_string(),
                true,
                None,
            );
        } else if wwmi.exists()
            && fs::read_dir(&wwmi)
                .ok()
                .and_then(|mut d| d.next())
                .is_some()
        {
            empty_dir(&wwmi).unwrap();
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "wwmi".to_string(),
                false,
                None,
            );
        }

        if ver_efmi.exists() {
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "efmi".to_string(),
                true,
                None,
            );
        } else if efmi.exists()
            && fs::read_dir(&efmi)
                .ok()
                .and_then(|mut d| d.next())
                .is_some()
        {
            empty_dir(&efmi).unwrap();
            let _ = download_or_update_extra(
                app,
                xxmi.clone(),
                "xxmi".to_string(),
                "efmi".to_string(),
                false,
                None,
            );
        }
        log::info!("Completed extras update check");
    }
}

#[derive(Debug, Clone)]
pub enum ExtraDownloadOutcome {
    Cancelled,
    Failed(String),
}

fn extra_failed(message: impl Into<String>) -> ExtraDownloadOutcome {
    ExtraDownloadOutcome::Failed(message.into())
}

enum ExtraMode {
    File,
    Raw,
}

struct ExtraPlan {
    mode: ExtraMode,
    entries: Vec<(String, DownloadUrlPlan)>,
}

fn fetch_extra_manifest(package_id: &str) -> Result<TTLManifest, ExtraDownloadOutcome> {
    match Extras::fetch_ttl_manifest(package_id.to_string()) {
        Some(manifest) => Ok(manifest),
        None => Err(extra_failed(format!(
            "无法获取组件 {package_id} 的清单（dl-public.twintaillauncher.app）"
        ))),
    }
}

fn find_extra_package<'a>(
    manifest: &'a TTLManifest,
    package_type: &str,
) -> Option<&'a fischl::utils::ManifestPackage> {
    manifest.data.as_ref()?.packages.iter().find(|e| {
        e.package_name
            .to_ascii_lowercase()
            .contains(package_type.to_ascii_lowercase().as_str())
    })
}

fn prepare_extra_plan<R: Runtime>(
    app: &AppHandle<R>,
    pkg: &fischl::utils::ManifestPackage,
) -> Result<ExtraPlan, ExtraDownloadOutcome> {
    let mode_name = pkg.default_download_mode.as_str();
    let (mode, items): (ExtraMode, Vec<(String, String)>) = match mode_name {
        "DOWNLOAD_MODE_FILE" => {
            if pkg.git_url.is_empty() {
                return Err(extra_failed("组件清单缺少 FILE 下载地址"));
            }
            (
                ExtraMode::File,
                vec![(pkg.package_name.clone(), pkg.git_url.clone())],
            )
        }
        "DOWNLOAD_MODE_RAW" => {
            if pkg.raw_url.is_empty() {
                return Err(extra_failed("组件清单缺少 RAW 下载地址"));
            }
            let base = pkg.raw_url.trim_end_matches('/');
            let items: Vec<(String, String)> = pkg
                .file_list
                .iter()
                .filter(|f| !f.ends_with('/'))
                .map(|f| (f.clone(), format!("{base}/{f}")))
                .collect();
            if items.is_empty() {
                return Err(extra_failed("组件清单 RAW 文件列表为空"));
            }
            (ExtraMode::Raw, items)
        }
        other => return Err(extra_failed(format!("不支持的组件下载模式: {other}"))),
    };
    let refs: Vec<&str> = items.iter().map(|(_, url)| url.as_str()).collect();
    let Some(plans) = mirror_prompt::resolve_targets(app, &refs) else {
        return Err(ExtraDownloadOutcome::Cancelled);
    };
    let entries = items
        .into_iter()
        .zip(plans.into_iter())
        .map(|((name, _), plan)| (name, plan))
        .collect();
    Ok(ExtraPlan { mode, entries })
}

fn extra_cancel_token<R: Runtime>(
    app: &AppHandle<R>,
    package_type: &str,
) -> Option<Arc<AtomicBool>> {
    let state = app.state::<DownloadState>();
    let tokens = state.tokens.lock().unwrap();
    tokens.get(package_type).cloned()
}

async fn execute_extra_plan(
    plan: ExtraPlan,
    package_id: &str,
    package_type: &str,
    pkg: &fischl::utils::ManifestPackage,
    dest_root: &Path,
    extract_mode: bool,
    append_package_to_dest: bool,
    progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
    cancel_token: Option<Arc<AtomicBool>>,
) -> Result<(), String> {
    if !dest_root.exists() {
        fs::create_dir_all(dest_root)
            .map_err(|e| format!("创建组件目录 {} 失败: {e}", dest_root.display()))?;
    }
    match plan.mode {
        ExtraMode::File => {
            let (package_name, url_plan) = plan
                .entries
                .into_iter()
                .next()
                .ok_or_else(|| "组件清单缺少文件下载项".to_string())?;
            let archive_path = dest_root.join(&package_name);
            let expected = pkg.zip_sha256.trim();
            let expected_opt = if expected.is_empty() {
                None
            } else {
                Some(expected)
            };
            let p = progress.clone();
            let net_progress = Arc::new(move |cur: u64, total: u64, _net: u64, _disk: u64| {
                p(cur, total);
            });
            download_policy::download_verified_file_with_policy(
                &url_plan,
                &archive_path,
                expected_opt,
                "下载组件",
                net_progress,
                cancel_token.clone(),
            )
            .await
            .map_err(|e| e.to_string())?;
            let ver_file = dest_root.join("VERSION.txt");
            let pn = if package_id == "jadeite" || package_id == "keqingunlock" {
                package_id
            } else {
                package_type
            };
            fs::write(
                &ver_file,
                format!("{}={}", pn.to_ascii_uppercase(), pkg.version),
            )
            .map_err(|e| format!("写入 {} 失败: {e}", ver_file.display()))?;
            if extract_mode {
                let archive_str = archive_path
                    .to_str()
                    .ok_or_else(|| "无效的组件归档路径".to_string())?
                    .to_string();
                let dest_str = dest_root
                    .to_str()
                    .ok_or_else(|| "无效的组件目标路径".to_string())?
                    .to_string();
                let ok = fischl::utils::extract_archive_with_progress(
                    archive_str.clone(),
                    dest_str,
                    false,
                    None,
                    |_c, _t| {},
                );
                if !ok {
                    return Err(format!("解压组件归档 {archive_str} 失败"));
                }
            }
            Ok(())
        }
        ExtraMode::Raw => {
            for f in &pkg.file_list {
                if f.ends_with('/') {
                    let dir_path = if append_package_to_dest {
                        dest_root.join(package_type).join(f.trim_end_matches('/'))
                    } else {
                        dest_root.join(f.trim_end_matches('/'))
                    };
                    fs::create_dir_all(&dir_path)
                        .map_err(|e| format!("创建目录 {} 失败: {e}", dir_path.display()))?;
                }
            }
            for (f, url_plan) in plan.entries {
                let dest_path = if append_package_to_dest {
                    dest_root.join(package_type).join(&f)
                } else {
                    dest_root.join(&f)
                };
                if let Some(parent) = dest_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("创建目录 {} 失败: {e}", parent.display()))?;
                }
                let p = progress.clone();
                let net_progress = Arc::new(move |cur: u64, total: u64, _net: u64, _disk: u64| {
                    p(cur, total);
                });
                download_policy::download_to_file_with_policy(
                    &url_plan,
                    &dest_path,
                    "下载组件",
                    net_progress,
                    cancel_token.clone(),
                )
                .await
                .map_err(|e| e.to_string())?;
            }
            Ok(())
        }
    }
}

/// Fetch an extras manifest, ask for mirror choice when needed (FPS/XXMI releases are GitHub URLs)
/// and download with mirror failure falling back to direct.
pub fn download_extra_package_with_policy<R: Runtime>(
    app: &AppHandle<R>,
    package_id: &str,
    package_type: &str,
    extract_mode: bool,
    append_package_to_dest: bool,
    dest_root: &Path,
    progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
) -> Result<(), ExtraDownloadOutcome> {
    let manifest = fetch_extra_manifest(package_id)?;
    if manifest.retcode != 0 {
        return Err(extra_failed(format!(
            "组件清单服务返回错误 {}: {}",
            manifest.retcode, manifest.message
        )));
    }
    let pkg = find_extra_package(&manifest, package_type)
        .ok_or_else(|| extra_failed(format!("组件清单中未找到 {package_type}")))?;
    let plan = prepare_extra_plan(app, pkg)?;
    let dest = dest_root.to_path_buf();
    let cancel_token = extra_cancel_token(app, package_type);
    let cancel_token_for_result = cancel_token.clone();
    let result = run_async_command(async move {
        execute_extra_plan(
            plan,
            package_id,
            package_type,
            pkg,
            &dest,
            extract_mode,
            append_package_to_dest,
            progress,
            cancel_token,
        )
        .await
    });
    result.map_err(|reason| {
        if cancel_token_for_result
            .as_ref()
            .map(|t| t.load(Ordering::Relaxed))
            .unwrap_or(false)
        {
            ExtraDownloadOutcome::Cancelled
        } else {
            ExtraDownloadOutcome::Failed(reason)
        }
    })
}

pub fn download_or_update_extra<R: Runtime>(
    app: &AppHandle<R>,
    path: PathBuf,
    package_id: String,
    package_type: String,
    update_mode: bool,
    job_id: Option<String>,
) -> Result<bool, ExtraDownloadOutcome> {
    if job_id.is_none() {
        if !update_mode {
            let state = app.state::<DownloadState>();
            let q = state.queue.lock().unwrap().clone();
            if let Some(queue) = q {
                if !queue.has_job_for_id(package_type.clone()) {
                    log::info!("Queuing {} ({}) for download", package_id, package_type);
                    queue.enqueue(
                        QueueJobKind::ExtrasDownload,
                        QueueJobPayload::Extras(crate::downloading::ExtrasDownloadPayload {
                            path: path.to_str().unwrap().to_string(),
                            package_id,
                            package_type,
                            update_mode: false,
                        }),
                    );
                }
            }
        } else {
            let app = app.clone();
            let path = path.clone();
            std::thread::spawn(move || {
                let _ = download_or_update_extra(
                    &app,
                    path,
                    package_id,
                    package_type,
                    true,
                    Some(String::new()),
                );
            });
        }
        return Ok(true);
    }
    let app = app.clone();
    let show_error = |dialog_key: &str, reason: &str| {
        show_dialog_with_callback(
            &app,
            "error",
            crate::utils::APP_NAME,
            dialog_key,
            Some(vec!["dialogs.buttons.ok"]),
            Some("dialog_extra_dl_fail"),
            Some(std::collections::HashMap::from([
                ("package_id", package_id.as_str()),
                ("error", reason),
            ])),
        );
    };
    if update_mode {
        if fs::read_dir(&path)
            .map(|mut d| d.next().is_some())
            .unwrap_or(false)
        {
            let m = match fetch_extra_manifest(&package_id) {
                Ok(m) => m,
                Err(ExtraDownloadOutcome::Cancelled) => {
                    return Err(ExtraDownloadOutcome::Cancelled);
                }
                Err(ExtraDownloadOutcome::Failed(reason)) => {
                    show_error("dialogs.package_update_error", &reason);
                    app.emit("update_complete", package_id.clone()).unwrap();
                    return Err(ExtraDownloadOutcome::Failed(reason));
                }
            };
            if m.retcode != 0 {
                let reason = format!("组件清单服务返回错误 {}: {}", m.retcode, m.message);
                show_error("dialogs.package_update_error", &reason);
                app.emit("update_complete", package_id.clone()).unwrap();
                log::debug!(
                    "Failed to fetch TTL manifest for {package_id} during update check: {reason}"
                );
                return Err(ExtraDownloadOutcome::Failed(reason));
            }
            let ap = if package_type.as_str() == "xxmi" || package_id == "keqingunlock" {
                path.clone()
            } else {
                path.join(&package_type)
            };
            let ver_path = if package_id == "keqingunlock" || package_type == "xxmi" {
                path.join("VERSION.txt")
            } else {
                path.join(package_type.clone()).join("VERSION.txt")
            };
            if !ver_path.exists() {
                return Ok(true);
            }
            let pkg_type = if package_id == "keqingunlock" {
                package_id.as_str()
            } else {
                package_type.as_str()
            };
            let local_ver = find_package_version(ver_path.clone(), &pkg_type);
            if let Some(lv) = local_ver {
                if let Some(p) = find_extra_package(&m, package_type.as_str()) {
                    if compare_version(lv.as_str(), p.version.as_str()).is_lt() {
                        if job_id.as_ref().map(|s| s.is_empty()).unwrap_or(false) {
                            let state = app.state::<DownloadState>();
                            let q = state.queue.lock().unwrap().clone();
                            if let Some(queue) = q {
                                if !queue.has_job_for_id(package_type.clone()) {
                                    queue.enqueue(
                                        QueueJobKind::ExtrasDownload,
                                        QueueJobPayload::Extras(
                                            crate::downloading::ExtrasDownloadPayload {
                                                path: path.to_str().unwrap().to_string(),
                                                package_id: package_id.clone(),
                                                package_type: package_type.clone(),
                                                update_mode: true,
                                            },
                                        ),
                                    );
                                }
                            }
                            return Ok(true);
                        }
                        // Ask for mirror choice BEFORE deleting existing files so cancel preserves the old install.
                        let plan = match prepare_extra_plan(&app, p) {
                            Ok(plan) => plan,
                            Err(ExtraDownloadOutcome::Cancelled) => {
                                log::info!(
                                    "Extra {package_id} ({package_type}) update cancelled at mirror prompt"
                                );
                                app.emit("update_complete", package_id.clone()).unwrap();
                                return Err(ExtraDownloadOutcome::Cancelled);
                            }
                            Err(ExtraDownloadOutcome::Failed(reason)) => {
                                show_error("dialogs.package_update_error", &reason);
                                app.emit("update_complete", package_id.clone()).unwrap();
                                return Err(ExtraDownloadOutcome::Failed(reason));
                            }
                        };
                        if package_type == "xxmi" {
                            for file in &p.file_list {
                                let f_path = path.join(file);
                                if f_path.exists() {
                                    let _ = fs::remove_file(f_path);
                                }
                            }
                        } else {
                            empty_dir(&ap).unwrap();
                        }
                        let needs_extract = !(package_type.as_str() == "keqing_unlock"
                            || package_type.as_str() == "xxmi");
                        let needs_append = matches!(
                            package_type.as_str(),
                            "gimi" | "srmi" | "zzmi" | "himi" | "wwmi" | "ssmi" | "efmi"
                        );
                        let no_progress: Arc<dyn Fn(u64, u64) + Send + Sync> =
                            Arc::new(|_c: u64, _t: u64| {});
                        let cancel_token = extra_cancel_token(&app, &package_type);
                        let cancel_token_for_result = cancel_token.clone();
                        let dl = run_async_command(async {
                            execute_extra_plan(
                                plan,
                                &package_id,
                                &package_type,
                                p,
                                &ap,
                                needs_extract,
                                needs_append,
                                no_progress,
                                cancel_token,
                            )
                            .await
                        });
                        match dl {
                            Ok(()) => {
                                let mi_variants = if package_type == "xxmi" {
                                    vec!["gimi", "srmi", "zzmi", "wwmi", "himi", "efmi"]
                                } else if matches!(
                                    package_type.as_str(),
                                    "gimi" | "srmi" | "zzmi" | "himi" | "wwmi" | "ssmi" | "efmi"
                                ) {
                                    vec![package_type.as_str()]
                                } else {
                                    vec![]
                                };
                                for mi in mi_variants {
                                    // Do not touch variants the user does not have installed, creating their dirs makes them look installed
                                    if !path.join(mi).exists() {
                                        continue;
                                    }
                                    for lib in ["d3d11.dll", "d3dcompiler_47.dll"] {
                                        let linkedpath = path.join(mi).join(lib);
                                        let _ = fs::remove_file(&linkedpath);
                                        let source_lib = path.join(lib);
                                        if !linkedpath.exists() && source_lib.exists() {
                                            #[cfg(target_os = "linux")]
                                            let _ = std::os::unix::fs::symlink(
                                                &source_lib,
                                                &linkedpath,
                                            );
                                            #[cfg(target_os = "windows")]
                                            let _ = fs::copy(&source_lib, &linkedpath);
                                        }
                                    }
                                    // FFS create empty Mods/ folder if its not extracted for a package... just why we cant package software properly
                                    if !path.join(mi).join("Mods").exists() {
                                        let _ = fs::create_dir_all(path.join(mi).join("Mods"));
                                    }
                                }
                                app.emit("update_complete", package_id.clone()).unwrap();
                                log::debug!(
                                    "Successfully updated {package_id} to version {}",
                                    p.version
                                );
                                return Ok(true);
                            }
                            Err(err) => {
                                if cancel_token_for_result
                                    .as_ref()
                                    .map(|t| t.load(Ordering::Relaxed))
                                    .unwrap_or(false)
                                {
                                    log::info!(
                                        "Extra {package_id} ({package_type}) update cancelled by queue activation"
                                    );
                                    app.emit("update_complete", package_id.clone()).unwrap();
                                    return Err(ExtraDownloadOutcome::Cancelled);
                                }
                                show_error("dialogs.package_update_error", &err);
                                app.emit("update_complete", package_id.clone()).unwrap();
                                empty_dir(&path).unwrap();
                                log::debug!(
                                    "Failed to update {package_id} to version {}: {}",
                                    p.version,
                                    err
                                );
                                return Err(ExtraDownloadOutcome::Failed(err));
                            }
                        }
                    }
                }
            }
        }
        Ok(true) // Nothing to update
    } else {
        let ap = if package_type.as_str() == "gimi"
            || package_type.as_str() == "srmi"
            || package_type.as_str() == "zzmi"
            || package_type.as_str() == "himi"
            || package_type.as_str() == "wwmi"
            || package_type.as_str() == "ssmi"
            || package_type.as_str() == "efmi"
        {
            path.join(&package_type)
        } else {
            path.clone()
        };
        let entries: Vec<_> = fs::read_dir(&ap)
            .ok()
            .map(|r| r.filter_map(|e| e.ok()).collect())
            .unwrap_or_default();
        let is_effectively_empty = if package_type == "xxmi" {
            entries.iter().all(|e| {
                let name = e.file_name();
                e.path().is_dir()
                    && (name == "gimi"
                        || name == "srmi"
                        || name == "zzmi"
                        || name == "himi"
                        || name == "wwmi"
                        || name == "ssmi"
                        || name == "efmi")
            })
        } else {
            entries.is_empty()
                || entries.iter().all(|e| {
                    e.file_name().to_str().unwrap().contains("Mods")
                        || e.file_name().to_str().unwrap().contains("ShaderCache")
                        || e.file_name() == "d3dx_user.ini"
                        || e.file_name() == "d3d11.dll"
                        || e.file_name() == "d3dcompiler_47.dll"
                })
        };
        if is_effectively_empty {
            let mut dlpayload = HashMap::new();
            dlpayload.insert(
                "name",
                package_id
                    .clone()
                    .chars()
                    .next()
                    .map(|first| {
                        first.to_uppercase().collect::<String>() + &package_id[first.len_utf8()..]
                    })
                    .unwrap_or_default(),
            );
            dlpayload.insert("progress", "0".to_string());
            dlpayload.insert("total", "1000".to_string());
            if let Some(ref jid) = job_id {
                if !jid.is_empty() {
                    dlpayload.insert("job_id", jid.clone());
                }
            }
            app.emit("download_progress", dlpayload.clone()).unwrap();

            log::debug!("Starting download process for {package_id} ({package_type})");
            let needs_extract =
                !(package_type.as_str() == "keqing_unlock" || package_type.as_str() == "xxmi");
            let needs_append = matches!(
                package_type.as_str(),
                "gimi" | "srmi" | "zzmi" | "himi" | "wwmi" | "ssmi" | "efmi"
            );
            let progress_cb: Arc<dyn Fn(u64, u64) + Send + Sync> = {
                let app = app.clone();
                let pkg_id = package_id.clone();
                let dlpayload = dlpayload.clone();
                Arc::new(move |current, total| {
                    let mut dlpayload = dlpayload.clone();
                    dlpayload.insert(
                        "name",
                        pkg_id
                            .clone()
                            .chars()
                            .next()
                            .map(|first| {
                                first.to_uppercase().collect::<String>()
                                    + &pkg_id[first.len_utf8()..]
                            })
                            .unwrap_or_default(),
                    );
                    dlpayload.insert("progress", current.to_string());
                    dlpayload.insert("total", total.to_string());
                    app.emit("download_progress", dlpayload.clone()).unwrap();
                })
            };
            let dl = download_extra_package_with_policy(
                &app,
                &package_id,
                &package_type,
                needs_extract,
                needs_append,
                &ap,
                progress_cb,
            );
            match dl {
                Ok(()) => {
                    let mi_variants = if package_type == "xxmi" {
                        vec!["gimi", "srmi", "zzmi", "wwmi", "himi", "efmi"]
                    } else if matches!(
                        package_type.as_str(),
                        "gimi" | "srmi" | "zzmi" | "himi" | "wwmi" | "ssmi" | "efmi"
                    ) {
                        vec![package_type.as_str()]
                    } else {
                        vec![]
                    };
                    for mi in mi_variants {
                        // Do not touch variants the user does not have installed, creating their dirs makes them look installed
                        if !path.join(mi).exists() {
                            continue;
                        }
                        for lib in ["d3d11.dll", "d3dcompiler_47.dll"] {
                            let linkedpath = path.join(mi).join(lib);
                            let _ = fs::remove_file(&linkedpath);
                            let source_lib = path.join(lib);
                            if !linkedpath.exists() && source_lib.exists() {
                                #[cfg(target_os = "linux")]
                                let _ = std::os::unix::fs::symlink(&source_lib, &linkedpath);
                                #[cfg(target_os = "windows")]
                                let _ = fs::copy(&source_lib, &linkedpath);
                            }
                        }
                        // FFS create empty Mods/ folder if its not extracted for a package... just why we cant package software properly
                        if !path.join(mi).join("Mods").exists() {
                            let _ = fs::create_dir_all(path.join(mi).join("Mods"));
                        }
                    }
                    app.emit("download_complete", package_id.clone()).unwrap();
                    log::debug!("Finished downloading {package_id}");
                    Ok(true)
                }
                Err(ExtraDownloadOutcome::Cancelled) => {
                    log::info!("Extra {package_id} ({package_type}) download cancelled");
                    app.emit("download_complete", package_id.clone()).unwrap();
                    Err(ExtraDownloadOutcome::Cancelled)
                }
                Err(ExtraDownloadOutcome::Failed(reason)) => {
                    show_error("dialogs.package_download_error", &reason);
                    app.emit("download_complete", package_id.clone()).unwrap();
                    let _ = empty_dir(&path);
                    log::debug!("Failed downloading {package_id}: {reason}");
                    Err(ExtraDownloadOutcome::Failed(reason))
                }
            }
        } else {
            log::debug!(
                "Skipping {} ({}) download, already present",
                package_id,
                package_type
            );
            Ok(true) // Already downloaded
        }
    }
}
