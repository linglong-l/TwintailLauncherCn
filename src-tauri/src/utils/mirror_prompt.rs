use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Runtime};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MirrorChoice {
    Mirror,
    Direct,
    Cancel,
}

static PENDING: OnceLock<Mutex<HashMap<String, Sender<MirrorChoice>>>> = OnceLock::new();
fn pending() -> &'static Mutex<HashMap<String, Sender<MirrorChoice>>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

static FRONTEND_READY: AtomicBool = AtomicBool::new(false);
static READY_STATE: OnceLock<(Mutex<bool>, Condvar)> = OnceLock::new();
fn ready_state() -> &'static (Mutex<bool>, Condvar) {
    READY_STATE.get_or_init(|| (Mutex::new(false), Condvar::new()))
}

/// Serialize mirror dialogs: only one dialog can be shown at a time.
static PROMPT_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone)]
struct SessionChoice {
    prefix: String,
    choice: MirrorChoice,
}

/// In-memory mirror decision for the current process. Never persisted, so every
/// launch asks again; changing the mirror prefix invalidates the cached decision.
static SESSION_CHOICE: OnceLock<Mutex<Option<SessionChoice>>> = OnceLock::new();
fn session_choice() -> &'static Mutex<Option<SessionChoice>> {
    SESSION_CHOICE.get_or_init(|| Mutex::new(None))
}

fn cached_choice(prefix: &str) -> Option<MirrorChoice> {
    let guard = session_choice().lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(saved) if saved.prefix == prefix => Some(saved.choice),
        _ => None,
    }
}

fn remember_choice(prefix: &str, choice: MirrorChoice) {
    *session_choice().lock().unwrap_or_else(|e| e.into_inner()) = Some(SessionChoice {
        prefix: prefix.to_string(),
        choice,
    });
}

/// Forget the current session decision, e.g. after the mirror setting was edited.
pub fn reset_session_choice() {
    *session_choice().lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn choice_to_remember(choice: MirrorChoice) -> MirrorChoice {
    // Cancel still aborts the current operation, but later operations this
    // launch must not prompt again; use direct connection for them.
    match choice {
        MirrorChoice::Cancel => MirrorChoice::Direct,
        other => other,
    }
}

/// Called by the frontend once its dialog listener is registered.
pub fn mark_frontend_ready() {
    FRONTEND_READY.store(true, Ordering::Release);
    let (lock, cv) = ready_state();
    let mut ready = lock.lock().unwrap_or_else(|e| e.into_inner());
    *ready = true;
    cv.notify_all();
}

pub fn is_frontend_ready() -> bool {
    FRONTEND_READY.load(Ordering::Acquire)
}

/// Block until the frontend is ready to show dialogs. Intended only for background/worker threads.
pub fn wait_frontend_ready() {
    if FRONTEND_READY.load(Ordering::Acquire) {
        return;
    }
    let (lock, cv) = ready_state();
    let mut ready = lock.lock().unwrap_or_else(|e| e.into_inner());
    while !*ready && !FRONTEND_READY.load(Ordering::Acquire) {
        ready = cv.wait(ready).unwrap_or_else(|e| e.into_inner());
    }
}

/// A single URL attempt: either through the configured mirror or a direct connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadAttempt {
    pub url: String,
    pub via_mirror: bool,
}

/// Ordered URL attempts for one logical download: mirror first (if chosen) then direct fallback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadUrlPlan {
    pub original: String,
    pub attempts: Vec<DownloadAttempt>,
}

pub fn resolve_prompt(callback_id: &str, button_index: usize) {
    if let Some(tx) = pending().lock().unwrap().remove(callback_id) {
        // Cancel is the first button because dismissing the dialog reports index 0.
        let choice = match button_index {
            0 => MirrorChoice::Cancel,
            1 => MirrorChoice::Direct,
            2 => MirrorChoice::Mirror,
            _ => MirrorChoice::Cancel,
        };
        let _ = tx.send(choice);
    }
}

/// 仅当目标 URL 确实会被镜像改写时通知用户；每次启动首次需要走镜像时询问一次，
/// 同一进程后续复用内存中的选择（修改镜像前缀会失效）；关闭对话框视为取消本次操作，
/// 超时默认走原始（直连）路径。
pub fn confirm_mirror<R: Runtime>(app: &AppHandle<R>, target: &str) -> MirrorChoice {
    if !crate::utils::github::mirror_configured() || !crate::utils::github::would_mirror(target) {
        return MirrorChoice::Direct;
    }
    let _guard = PROMPT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if !crate::utils::github::mirror_configured() || !crate::utils::github::would_mirror(target) {
        return MirrorChoice::Direct;
    }

    let prefix = crate::utils::github::mirror_prefix();
    if let Some(choice) = cached_choice(&prefix) {
        log::debug!(
            "Reusing session mirror choice {:?} for {} (mirror {})",
            choice,
            target,
            prefix
        );
        return choice;
    }

    wait_frontend_ready();

    let id = format!("mirror_prompt_{}", uuid::Uuid::now_v7());
    let (tx, rx) = channel();
    pending().lock().unwrap().insert(id.clone(), tx);
    let vars = HashMap::from([("target", target), ("mirror", prefix.as_str())]);
    crate::utils::show_dialog_with_callback(
        app,
        "confirm",
        crate::utils::APP_NAME,
        "dialogs.mirror_confirm",
        Some(vec![
            "dialogs.buttons.cancel",
            "dialogs.buttons.direct_download",
            "dialogs.buttons.mirror_download",
        ]),
        Some(id.as_str()),
        Some(vars),
    );
    let choice = rx
        .recv_timeout(Duration::from_secs(300))
        .unwrap_or(MirrorChoice::Direct);
    pending().lock().unwrap().remove(&id);
    remember_choice(&prefix, choice_to_remember(choice));
    log::info!(
        "Mirror prompt for {} resolved as {:?} (remembered {:?} for this launch)",
        target,
        choice,
        choice_to_remember(choice)
    );
    choice
}

/// Build URL attempt plans from an already-resolved mirror choice. `None` means the user cancelled.
pub fn build_plans(targets: &[String], choice: MirrorChoice) -> Option<Vec<DownloadUrlPlan>> {
    if choice == MirrorChoice::Cancel {
        return None;
    }
    Some(
        targets
            .iter()
            .map(|original| {
                let mut attempts = Vec::new();
                if choice == MirrorChoice::Mirror && crate::utils::github::would_mirror(original) {
                    attempts.push(DownloadAttempt {
                        url: crate::utils::github::mirrored(original),
                        via_mirror: true,
                    });
                    attempts.push(DownloadAttempt {
                        url: original.clone(),
                        via_mirror: false,
                    });
                } else {
                    attempts.push(DownloadAttempt {
                        url: original.clone(),
                        via_mirror: false,
                    });
                }
                DownloadUrlPlan {
                    original: original.clone(),
                    attempts,
                }
            })
            .collect(),
    )
}

/// Ask once for a group of URLs (only if at least one is a GitHub URL and a mirror is configured).
pub fn resolve_targets<R: Runtime>(
    app: &AppHandle<R>,
    targets: &[&str],
) -> Option<Vec<DownloadUrlPlan>> {
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let github_target = targets
        .iter()
        .find(|t| {
            crate::utils::github::mirror_configured() && crate::utils::github::would_mirror(t)
        })
        .copied();
    let choice = match github_target {
        Some(target) => confirm_mirror(app, target),
        None => MirrorChoice::Direct,
    };
    let owned: Vec<String> = targets.iter().map(|s| s.to_string()).collect();
    build_plans(&owned, choice)
}

pub fn resolve_target<R: Runtime>(app: &AppHandle<R>, target: &str) -> Option<DownloadUrlPlan> {
    resolve_targets(app, &[target]).map(|mut plans| plans.remove(0))
}

/// Resolve a set of URLs to a map keyed by the original URL. Prompts once if any GitHub URL
/// needs mirroring; returns `None` when the user cancels.
pub fn resolve_url_plan_map<R: Runtime>(
    app: &AppHandle<R>,
    urls: &[String],
) -> Option<HashMap<String, DownloadUrlPlan>> {
    let mut unique: Vec<String> = Vec::new();
    for url in urls {
        if !url.is_empty() && !unique.contains(url) {
            unique.push(url.clone());
        }
    }
    let refs: Vec<&str> = unique.iter().map(|url| url.as_str()).collect();
    let plans = resolve_targets(app, &refs)?;
    Some(unique.into_iter().zip(plans.into_iter()).collect())
}

pub fn first_url_for(map: &HashMap<String, DownloadUrlPlan>, original: &str) -> String {
    map.get(original)
        .and_then(|plan| plan.attempts.first())
        .map(|attempt| attempt.url.clone())
        .unwrap_or_else(|| original.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    static SESSION_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn session_choice_is_memoized_for_same_prefix_and_invalidated_by_prefix_change() {
        let _guard = SESSION_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_session_choice();
        remember_choice(
            "https://mirror-a.example/https://github.com",
            MirrorChoice::Mirror,
        );
        assert_eq!(
            cached_choice("https://mirror-a.example/https://github.com"),
            Some(MirrorChoice::Mirror)
        );
        assert_eq!(
            cached_choice("https://mirror-b.example/https://github.com"),
            None
        );
        reset_session_choice();
        assert_eq!(
            cached_choice("https://mirror-a.example/https://github.com"),
            None
        );
    }

    #[test]
    fn cancel_remembers_direct_for_following_operations() {
        let _guard = SESSION_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_session_choice();
        assert_eq!(
            choice_to_remember(MirrorChoice::Cancel),
            MirrorChoice::Direct
        );
        assert_eq!(
            choice_to_remember(MirrorChoice::Mirror),
            MirrorChoice::Mirror
        );
        assert_eq!(
            choice_to_remember(MirrorChoice::Direct),
            MirrorChoice::Direct
        );
    }

    #[test]
    fn direct_choice_only_has_direct_attempt() {
        let plans = build_plans(
            &["https://github.com/a/b".to_string()],
            MirrorChoice::Direct,
        )
        .unwrap();
        assert_eq!(
            plans[0].attempts,
            vec![DownloadAttempt {
                url: "https://github.com/a/b".to_string(),
                via_mirror: false
            }]
        );
    }

    #[test]
    fn cancel_choice_returns_none() {
        assert!(
            build_plans(
                &["https://github.com/a/b".to_string()],
                MirrorChoice::Cancel
            )
            .is_none()
        );
    }

    #[test]
    fn mirror_choice_prefers_mirror_then_falls_back_to_direct() {
        crate::utils::github::set_mirror_prefix(
            "https://mirror.example/https://github.com".to_string(),
        );
        let plans = build_plans(
            &["https://github.com/a/b".to_string()],
            MirrorChoice::Mirror,
        )
        .unwrap();
        crate::utils::github::set_mirror_prefix(String::new());
        assert_eq!(
            plans[0].attempts,
            vec![
                DownloadAttempt {
                    url: "https://mirror.example/https://github.com/a/b".to_string(),
                    via_mirror: true
                },
                DownloadAttempt {
                    url: "https://github.com/a/b".to_string(),
                    via_mirror: false
                },
            ]
        );
    }
}
