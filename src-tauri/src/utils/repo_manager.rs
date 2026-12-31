use crate::utils::LinkedHashMap;
use crate::utils::db_manager::{
    create_manifest, create_repository, delete_manifest_by_id, get_manifest_info_by_filename,
    get_manifests_by_repository_id, get_repositories, get_repository_info_by_github_id,
    update_manifest_enabled_by_id,
};
use crate::utils::download_policy::{self, DownloadError};
use crate::utils::git_helpers::{do_fetch, do_merge};
use crate::utils::github;
use crate::utils::mirror_prompt;
use crate::utils::models::{GameManifest, RepositoryManifest, RunnerManifest};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use tauri::{AppHandle, Manager, Runtime};

#[cfg(target_os = "linux")]
use crate::utils::db_manager::{
    create_installed_runner, get_installed_runner_info_by_version, get_installs,
    update_install_runner_location_by_id, update_install_runner_version_by_id,
    update_installed_runner_is_installed_by_version,
};
#[cfg(target_os = "linux")]
use crate::utils::runner_from_runner_version;

fn manifest_branch() -> &'static str {
    if cfg!(debug_assertions) {
        "next"
    } else {
        "main"
    }
}

pub const CN_MANIFESTS_GITHUB_ID: &str = "local/game-manifests-cn";
pub const CN_MANIFESTS_BRANCH: &str = "cn";

/// 兼容旧接口：仅检查环境变量和旧版外部目录；含 repository.json 才可用。
#[allow(dead_code)]
pub fn cn_manifests_path() -> Option<PathBuf> {
    let raw = std::env::var_os("TTL_CN_MANIFESTS_PATH")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(default_cn_manifests_path)?;
    is_cn_manifests_dir(&raw).then_some(raw)
}

/// 国服清单源解析：显式环境变量 TTL_CN_MANIFESTS_PATH > 随应用打包的
/// `resources/game-manifests-cn` > 旧版外部目录
/// `$HOME/.local/twintaillauncher-cn/game-manifests-cn`。
pub fn cn_manifests_source<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
    let bundled = crate::utils::resources_dir(app).map(|dir| dir.join("game-manifests-cn"));
    cn_manifests_source_from(
        std::env::var_os("TTL_CN_MANIFESTS_PATH")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from),
        bundled,
        default_cn_manifests_path(),
    )
}

fn cn_manifests_source_from(
    explicit: Option<PathBuf>,
    bundled: Option<PathBuf>,
    legacy: Option<PathBuf>,
) -> Option<PathBuf> {
    [explicit, bundled, legacy]
        .into_iter()
        .flatten()
        .find(|path| is_cn_manifests_dir(path))
}

fn is_cn_manifests_dir(path: &Path) -> bool {
    path.join("repository.json").is_file()
}

fn default_cn_manifests_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(default_cn_manifests_path_from(PathBuf::from(home)))
}

fn default_cn_manifests_path_from(home: PathBuf) -> PathBuf {
    home.join(".local")
        .join("twintaillauncher-cn")
        .join("game-manifests-cn")
}

/// Copy a static CN manifests directory into the user data directory. It never
/// requires `.git` or an `origin` remote; files are written atomically so a
/// running reader cannot observe a half-written manifest.
fn sync_static_cn_manifests(src: &Path, dst: &Path) -> Result<(), DownloadError> {
    let repo_manifest_file = src.join("repository.json");
    let file = fs::File::open(&repo_manifest_file).map_err(|e| {
        DownloadError::new(
            "读取国服清单仓库",
            repo_manifest_file.display().to_string(),
            e.to_string(),
        )
    })?;
    let rma: RepositoryManifest = serde_json::from_reader(BufReader::new(file)).map_err(|e| {
        DownloadError::new(
            "解析国服清单仓库",
            repo_manifest_file.display().to_string(),
            e.to_string(),
        )
    })?;
    fs::create_dir_all(dst).map_err(|e| {
        DownloadError::new("创建国服清单目录", dst.display().to_string(), e.to_string())
    })?;
    copy_file_atomic(&repo_manifest_file, &dst.join("repository.json"))?;
    for name in &rma.manifests {
        // Only plain filenames from repository.json are allowed.
        if Path::new(name).file_name().and_then(|s| s.to_str()) != Some(name.as_str()) {
            log::warn!("Skip unsafe CN manifest filename: {}", name);
            continue;
        }
        let from = src.join(name);
        if !from.is_file() {
            log::error!("CN manifest {} is missing in {}", name, src.display());
            continue;
        }
        if let Err(e) = copy_file_atomic(&from, &dst.join(name)) {
            log::error!("Failed to sync CN manifest {}: {}", name, e);
        }
    }
    Ok(())
}

fn copy_file_atomic(from: &Path, to: &Path) -> Result<(), DownloadError> {
    let tmp = to.with_extension("json.tmp");
    fs::copy(from, &tmp).map_err(|e| {
        DownloadError::new("复制国服清单", from.display().to_string(), e.to_string())
    })?;
    fs::rename(&tmp, to).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        DownloadError::new("更新国服清单", to.display().to_string(), e.to_string())
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoUpdateOutcome {
    Updated,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneRepoOutcome {
    Added(bool),
    Cancelled,
}

fn clone_repo_with_policy<R: Runtime>(
    app: &AppHandle<R>,
    canonical_url: &str,
    repo_path: &PathBuf,
    branch: Option<&str>,
) -> Result<Option<git2::Repository>, DownloadError> {
    let Some(plan) = mirror_prompt::resolve_target(app, canonical_url) else {
        log::info!(
            "Repository clone cancelled at mirror prompt: {}",
            canonical_url
        );
        return Ok(None);
    };
    if let Some(parent) = repo_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let result = download_policy::run_attempts_sync(
        &plan,
        "克隆仓库",
        |attempt| -> Result<git2::Repository, String> {
            if repo_path.exists() {
                let _ = fs::remove_dir_all(repo_path);
            }
            let repo = match branch {
                Some(b) => git2::build::RepoBuilder::new()
                    .branch(b)
                    .clone(&attempt.url, repo_path),
                None if cfg!(debug_assertions) => git2::build::RepoBuilder::new()
                    .branch("next")
                    .clone(&attempt.url, repo_path),
                None => git2::Repository::clone(&attempt.url, repo_path),
            }
            .map_err(|e| e.message().to_string())?;
            // Keep origin canonical so later fetches ask for the mirror choice again instead of persisting it.
            if repo.find_remote("origin").is_ok() {
                let _ = repo.remote_set_url("origin", canonical_url);
            }
            Ok(repo)
        },
    );
    match result {
        Ok(repo) => Ok(Some(repo)),
        Err(e) => {
            if repo_path.exists() {
                let _ = fs::remove_dir_all(repo_path);
            }
            Err(e)
        }
    }
}

fn update_repo_with_policy<R: Runtime>(
    app: &AppHandle<R>,
    repo_path: &PathBuf,
    branch: &str,
) -> Result<RepoUpdateOutcome, DownloadError> {
    let repo = git2::Repository::open(repo_path).map_err(|e| {
        DownloadError::new(
            "打开仓库",
            repo_path.display().to_string(),
            e.message().to_string(),
        )
    })?;
    if !repo_path.exists() {
        return Ok(RepoUpdateOutcome::Updated);
    }
    let origin_url = repo
        .find_remote("origin")
        .ok()
        .and_then(|r| r.url().ok().map(|s| s.to_string()))
        .ok_or_else(|| {
            DownloadError::new(
                "读取仓库远端",
                repo_path.display().to_string(),
                "缺少 origin remote",
            )
        })?;
    let canonical = github::canonicalize_remote_url(&origin_url);
    let Some(plan) = mirror_prompt::resolve_target(app, &canonical) else {
        log::info!(
            "Repository update cancelled at mirror prompt: {}",
            canonical
        );
        return Ok(RepoUpdateOutcome::Cancelled);
    };
    let result = download_policy::run_attempts_sync(
        &plan,
        "拉取仓库更新",
        |attempt| -> Result<(), String> {
            repo.remote_set_url("origin", &attempt.url)
                .map_err(|e| e.message().to_string())?;
            let mut remote = repo
                .find_remote("origin")
                .map_err(|e| e.message().to_string())?;
            let fetch_commit =
                do_fetch(&repo, &[branch], &mut remote).map_err(|e| e.message().to_string())?;
            do_merge(&repo, branch, fetch_commit).map_err(|e| e.message().to_string())?;
            Ok(())
        },
    );
    // Restore canonical origin regardless of success/fallback.
    let _ = repo.remote_set_url("origin", &canonical);
    match result {
        Ok(()) => {
            log::debug!("Successfully updated repositories!");
            #[cfg(debug_assertions)]
            {
                println!("Successfully updated repositories!");
            }
            Ok(RepoUpdateOutcome::Updated)
        }
        Err(e) => {
            log::debug!("Failed to fetch repository updates: {}", e);
            #[cfg(debug_assertions)]
            {
                println!("Failed to fetch repository updates!");
            }
            Err(e)
        }
    }
}

pub fn update_repository_branch<R: Runtime>(
    app: &AppHandle<R>,
    path: &PathBuf,
    branch: &str,
) -> Result<RepoUpdateOutcome, DownloadError> {
    // Bundled/static CN manifest directories are not git repositories. Skip
    // them instead of failing on a missing `.git` or `origin` remote.
    if !path.exists() || !path.join(".git").exists() {
        return Ok(RepoUpdateOutcome::Updated);
    }
    let repo = git2::Repository::open(path).map_err(|e| {
        DownloadError::new("打开仓库", path.display().to_string(), e.message().to_string())
    })?;
    if repo.find_remote("origin").is_err() {
        log::debug!(
            "Skipping repository update for {} (no origin remote)",
            path.display()
        );
        return Ok(RepoUpdateOutcome::Updated);
    }
    update_repo_with_policy(app, path, branch)
}

fn sync_cn_manifests<R: Runtime>(
    app: &AppHandle<R>,
    repo_path: &PathBuf,
    repo_manifest: &PathBuf,
    repo_id: &str,
) {
    let file = match fs::File::open(repo_manifest) {
        Ok(f) => f,
        Err(e) => {
            log::error!("Failed to open CN repository manifest: {}", e);
            return;
        }
    };
    let rma: RepositoryManifest = match serde_json::from_reader(BufReader::new(file)) {
        Ok(r) => r,
        Err(e) => {
            log::error!("Failed to parse CN repository manifest: {}", e);
            return;
        }
    };
    for m in rma.manifests {
        if get_manifest_info_by_filename(app, m.clone()).is_some() {
            continue;
        }
        let file = match fs::File::open(repo_path.join(&m)) {
            Ok(f) => f,
            Err(e) => {
                log::error!("CN manifest {} is listed but unreadable: {}", m, e);
                continue;
            }
        };
        let mi: GameManifest = match serde_json::from_reader(BufReader::new(file)) {
            Ok(v) => v,
            Err(e) => {
                log::error!("Failed to parse CN manifest {}: {}", m, e);
                continue;
            }
        };
        if create_manifest(
            app,
            uuid::Uuid::now_v7().to_string(),
            repo_id.to_string(),
            mi.display_name.as_str(),
            m.as_str(),
            true,
        )
        .unwrap_or(false)
        {
            log::info!("Added CN manifest {}", m);
        } else {
            log::error!("Failed to add CN manifest {}", m);
        }
    }
}

pub fn setup_cn_repository<R: Runtime>(
    app: &AppHandle<R>,
    path: &PathBuf,
) -> Result<(), DownloadError> {
    let Some(src) = cn_manifests_source(app) else {
        log::warn!("CN manifests source not found; skipping China manifests");
        return Ok(());
    };
    let (user, repo_name) = CN_MANIFESTS_GITHUB_ID
        .split_once('/')
        .unwrap_or(("local", "game-manifests-cn"));
    let repo_path = path.join(format!("{user}/{repo_name}"));
    if !path.exists() {
        return Ok(());
    }
    // Legacy clones of the old external CN repository may still have a `.git`
    // directory. Update it best-effort, then overwrite with the bundled static
    // files so the packaged manifests remain authoritative.
    if repo_path.join(".git").exists() {
        match update_repository_branch(app, &repo_path, CN_MANIFESTS_BRANCH) {
            Ok(RepoUpdateOutcome::Cancelled) => {
                log::info!("CN manifests git update cancelled");
            }
            Ok(RepoUpdateOutcome::Updated) => {}
            Err(e) => log::warn!(
                "Skipping legacy CN manifests git update for {}: {}",
                repo_path.display(),
                e
            ),
        }
    }
    sync_static_cn_manifests(&src, &repo_path)?;
    // Migrate legacy clones to a plain static directory so subsequent startups
    // never try to fetch the old local-origin CN repository.
    if repo_path.join(".git").exists() {
        let _ = fs::remove_dir_all(repo_path.join(".git"));
    }
    let repo_id = match get_repository_info_by_github_id(app, CN_MANIFESTS_GITHUB_ID.to_string()) {
        Some(r) => r.id,
        None => {
            let id = uuid::Uuid::now_v7().to_string();
            create_repository(app, id.clone(), CN_MANIFESTS_GITHUB_ID).map_err(|e| {
                DownloadError::new("登记国服清单仓库", CN_MANIFESTS_GITHUB_ID, e.to_string())
            })?;
            id
        }
    };
    sync_cn_manifests(
        app,
        &repo_path,
        &repo_path.join("repository.json"),
        &repo_id,
    );
    Ok(())
}

pub fn setup_official_repository<R: Runtime>(
    app: &AppHandle<R>,
    path: &PathBuf,
) -> Result<(), DownloadError> {
    let url = "https://github.com/TwintailTeam/game-manifests.git";

    let tmp = url.split("/").collect::<Vec<&str>>()[4];
    let user = url.split("/").collect::<Vec<&str>>()[3];
    let repo_name = tmp.split(".").collect::<Vec<&str>>()[0];

    let repo_path = path.join(format!("{}/{}", user, repo_name).as_str());
    let repo_manifest = repo_path.join("repository.json");

    if !path.exists() {
        return Ok(());
    } else if !repo_path.exists() {
        let Some(_repo) = clone_repo_with_policy(app, url, &repo_path, None)? else {
            log::info!("Official repository clone cancelled");
            return Ok(());
        };
        if !repo_manifest.exists() {
            let _ = fs::remove_dir_all(&repo_path);
            return Err(DownloadError::new(
                "克隆官方清单仓库",
                url,
                "克隆成功但缺少 repository.json",
            ));
        }
        let rm = fs::File::open(&repo_manifest).map_err(|e| {
            DownloadError::new(
                "读取清单仓库",
                repo_manifest.display().to_string(),
                e.to_string(),
            )
        })?;
        let rma: RepositoryManifest = serde_json::from_reader(BufReader::new(rm)).map_err(|e| {
            DownloadError::new(
                "解析清单仓库",
                repo_manifest.display().to_string(),
                e.to_string(),
            )
        })?;
        let repo_id = uuid::Uuid::now_v7().to_string();
        create_repository(app, repo_id.clone(), format!("{user}/{repo_name}").as_str()).unwrap();
        for m in rma.manifests {
            let mf = fs::File::open(&repo_path.join(&m.as_str()))
                .map_err(|e| DownloadError::new("读取游戏清单", m.clone(), e.to_string()))?;
            let reader = BufReader::new(mf);
            let mi: GameManifest = serde_json::from_reader(reader)
                .map_err(|e| DownloadError::new("解析游戏清单", m.clone(), e.to_string()))?;
            let cuid = uuid::Uuid::now_v7().to_string();
            create_manifest(
                app,
                cuid.clone(),
                repo_id.clone(),
                mi.display_name.as_str(),
                m.as_str(),
                true,
            )
            .unwrap();
        }
    } else {
        log::debug!("Official game repository is already cloned!");
        #[cfg(debug_assertions)]
        {
            println!("Official game repository is already cloned!");
        }
        match update_repositories(app, &repo_path)? {
            RepoUpdateOutcome::Cancelled => {
                log::info!("Official game repository update cancelled");
            }
            RepoUpdateOutcome::Updated => {}
        }
    }
    Ok(())
}

pub fn repository_id_from_url(url: &str) -> String {
    let parts = url.split("/").collect::<Vec<&str>>();
    let user = parts.get(3).copied().unwrap_or("");
    let repo_name = parts
        .get(4)
        .copied()
        .unwrap_or("")
        .split(".")
        .next()
        .unwrap_or("");
    format!("{user}/{repo_name}")
}

/// Clone using an explicit `user/repo` id so mirror URLs cannot break directory naming.
pub fn clone_repository_with_id<R: Runtime>(
    app: &AppHandle<R>,
    path: &PathBuf,
    url: String,
    github_id: String,
) -> Result<CloneRepoOutcome, DownloadError> {
    let (user, repo_name) = github_id.split_once('/').unwrap_or(("", ""));
    let repo_path = path.join(format!("{}/{}", user, repo_name).as_str());
    let repo_manifest = repo_path.join("repository.json");

    if !path.exists() {
        Ok(CloneRepoOutcome::Added(false))
    } else if !repo_path.exists() {
        let Some(_repo) = clone_repo_with_policy(app, &url, &repo_path, None)? else {
            return Ok(CloneRepoOutcome::Cancelled);
        };
        if !repo_manifest.exists() {
            let _ = fs::remove_dir_all(&repo_path);
            return Err(DownloadError::new(
                "克隆仓库",
                url,
                "克隆成功但缺少 repository.json",
            ));
        }
        let rm = fs::File::open(&repo_manifest).map_err(|e| {
            DownloadError::new(
                "读取清单仓库",
                repo_manifest.display().to_string(),
                e.to_string(),
            )
        })?;
        let reader = BufReader::new(rm);
        let rma: RepositoryManifest = serde_json::from_reader(reader).map_err(|e| {
            DownloadError::new(
                "解析清单仓库",
                repo_manifest.display().to_string(),
                e.to_string(),
            )
        })?;
        let repo_id = uuid::Uuid::now_v7().to_string();
        create_repository(app, repo_id.clone(), github_id.as_str()).unwrap();
        for m in rma.manifests {
            let mf = fs::File::open(&repo_path.join(&m.as_str()))
                .map_err(|e| DownloadError::new("读取游戏清单", m.clone(), e.to_string()))?;
            let reader = BufReader::new(mf);
            let mi: GameManifest = serde_json::from_reader(reader)
                .map_err(|e| DownloadError::new("解析游戏清单", m.clone(), e.to_string()))?;
            let cuid = uuid::Uuid::now_v7().to_string();
            create_manifest(
                app,
                cuid.clone(),
                repo_id.clone(),
                mi.clone().display_name.as_str(),
                m.clone().as_str(),
                true,
            )
            .unwrap();
        }
        Ok(CloneRepoOutcome::Added(true))
    } else {
        #[cfg(debug_assertions)]
        {
            println!("Target repository already exists!");
        }
        match update_repositories(app, &repo_path)? {
            RepoUpdateOutcome::Cancelled => Ok(CloneRepoOutcome::Cancelled),
            RepoUpdateOutcome::Updated => Ok(CloneRepoOutcome::Added(false)),
        }
    }
}

#[allow(dead_code)]
pub fn clone_new_repository<R: Runtime>(
    app: &AppHandle<R>,
    path: &PathBuf,
    url: String,
) -> Result<CloneRepoOutcome, DownloadError> {
    let github_id = repository_id_from_url(&url);
    clone_repository_with_id(app, path, url, github_id)
}

pub fn update_repositories<R: Runtime>(
    app: &AppHandle<R>,
    path: &PathBuf,
) -> Result<RepoUpdateOutcome, DownloadError> {
    update_repo_with_policy(app, path, manifest_branch())
}

#[cfg(target_os = "linux")]
pub fn setup_compatibility_repository<R: Runtime>(
    app: &AppHandle<R>,
    path: &PathBuf,
) -> Result<(), DownloadError> {
    let url = "https://github.com/TwintailTeam/runner-manifests.git";

    let tmp = url.split("/").collect::<Vec<&str>>()[4];
    let user = url.split("/").collect::<Vec<&str>>()[3];
    let repo_name = tmp.split(".").collect::<Vec<&str>>()[0];

    let repo_path = path.join(format!("{}/{}", user, repo_name).as_str());
    let repo_manifest = repo_path.join("repository.json");

    if !path.exists() {
        return Ok(());
    } else if !repo_path.exists() {
        let Some(_repo) = clone_repo_with_policy(app, url, &repo_path, None)? else {
            log::info!("Compatibility repository clone cancelled");
            return Ok(());
        };
        if !repo_manifest.exists() {
            let _ = fs::remove_dir_all(&repo_path);
            return Err(DownloadError::new(
                "克隆兼容性仓库",
                url,
                "克隆成功但缺少 repository.json",
            ));
        }
        let rm = fs::File::open(&repo_manifest).map_err(|e| {
            DownloadError::new(
                "读取兼容性仓库",
                repo_manifest.display().to_string(),
                e.to_string(),
            )
        })?;
        let reader = BufReader::new(rm);
        let rma: RepositoryManifest = serde_json::from_reader(reader).map_err(|e| {
            DownloadError::new(
                "解析兼容性仓库",
                repo_manifest.display().to_string(),
                e.to_string(),
            )
        })?;
        let repo_id = uuid::Uuid::now_v7().to_string();
        create_repository(app, repo_id.clone(), format!("{user}/{repo_name}").as_str()).unwrap();
        for m in rma.manifests {
            let mf = fs::File::open(&repo_path.join(&m.as_str()));
            match mf {
                Ok(mm) => {
                    let reader = BufReader::new(mm);
                    let mi: RunnerManifest = match serde_json::from_reader(reader) {
                        Ok(mi) => mi,
                        Err(e) => {
                            log::error!("Failed to parse runner manifest {}: {}", m, e);
                            continue;
                        }
                    };
                    let cuid = uuid::Uuid::now_v7().to_string();
                    create_manifest(
                        app,
                        cuid.clone(),
                        repo_id.clone(),
                        mi.display_name.as_str(),
                        m.as_str(),
                        true,
                    )
                    .unwrap();
                }
                Err(_) => {}
            }
        }
    } else {
        log::debug!("Official compatibility repository is already cloned!");
        #[cfg(debug_assertions)]
        {
            println!("Official compatibility repository is already cloned!");
        }
        match update_repositories(app, &repo_path)? {
            RepoUpdateOutcome::Cancelled => {
                log::info!("Compatibility repository update cancelled");
            }
            RepoUpdateOutcome::Updated => {}
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn setup_compatibility_repository<R: Runtime>(
    _app: &AppHandle<R>,
    _path: &PathBuf,
) -> Result<(), DownloadError> {
    Ok(())
}

/// Sync the bundled China manifests into the user data directory before the
/// database-backed manifest load. This never touches the network, so China
/// support exists even when GitHub is unreachable and no cache is present.
pub fn ensure_bundled_cn_repository<R: Runtime>(app: &AppHandle<R>, data_path: &PathBuf) {
    let manifests_dir = data_path.join("manifests");
    if let Err(e) = fs::create_dir_all(&manifests_dir) {
        log::warn!(
            "Failed to create manifests directory {}: {}",
            manifests_dir.display(),
            e
        );
        return;
    }
    if let Err(e) = setup_cn_repository(app, &manifests_dir) {
        log::warn!("Failed to sync bundled CN manifests: {}", e);
    }
}

/// Run all startup manifest repository syncs (asking for mirror choice when configured) and reload manifests.
pub fn sync_startup_repositories<R: Runtime>(
    app: &AppHandle<R>,
    data_path: &PathBuf,
) -> Result<(), DownloadError> {
    let manifests_dir = data_path.join("manifests");
    if !manifests_dir.exists() {
        fs::create_dir_all(&manifests_dir).map_err(|e| {
            DownloadError::new(
                "创建清单目录",
                manifests_dir.display().to_string(),
                e.to_string(),
            )
        })?;
    }
    let mut errors = Vec::new();
    // Sync bundled CN manifests first and load them before any network request.
    let cn_ok = match setup_cn_repository(app, &manifests_dir) {
        Ok(()) => true,
        Err(e) => {
            errors.push(format!("国服清单仓库: {e}"));
            false
        }
    };
    load_manifests(app, data_path.clone());
    if let Err(e) = setup_official_repository(app, &manifests_dir) {
        errors.push(format!("游戏清单仓库: {e}"));
    }
    if let Err(e) = setup_compatibility_repository(app, &manifests_dir) {
        errors.push(format!("兼容性仓库: {e}"));
    }
    load_manifests(app, data_path.clone());
    if errors.is_empty() {
        Ok(())
    } else if cn_ok && !get_manifests(app).is_empty() {
        // GitHub/network failures must not prevent launching with the bundled
        // China manifests (or any cached repositories that were loaded).
        log::warn!(
            "Some manifest repositories failed to sync; continuing with local manifests: {}",
            errors.join("; ")
        );
        Ok(())
    } else {
        Err(DownloadError::with_causes(
            "同步清单仓库",
            manifests_dir.display().to_string(),
            errors,
        ))
    }
}

// === MANIFESTS ===

pub fn load_manifests<R: Runtime>(app: &AppHandle<R>, data_path: PathBuf) {
    let manifets_path = data_path.join("manifests");

    if !manifets_path.exists() {
        fs::create_dir_all(&manifets_path).unwrap();
    } else {
        for d in fs::read_dir(&manifets_path).unwrap() {
            let p = d.unwrap().path();

            if p.is_dir() {
                for pp in fs::read_dir(p).unwrap() {
                    let p = pp.unwrap().path();
                    log::debug!("Loading manifests from: {}", p.display());
                    #[cfg(debug_assertions)]
                    {
                        println!("Loading manifests from: {}", p.display());
                    }
                    let repo_manifest = p.join("repository.json");

                    if repo_manifest.exists() {
                        let rm = fs::File::open(&repo_manifest).unwrap();
                        let reader = BufReader::new(rm);
                        let rma: RepositoryManifest = serde_json::from_reader(reader).unwrap();

                        let ml = app.state::<ManifestLoaders>().clone();

                        let mut tmp = ml.game.0.write().unwrap();
                        #[cfg(target_os = "linux")]
                        let mut tmp1 = ml.runner.0.write().unwrap();

                        for m in rma.manifests {
                            let mp = p.join(&m.as_str());
                            if mp.exists() {
                                let file = fs::File::open(&mp).unwrap();
                                let reader = BufReader::new(file);
                                let manifest_data = serde_json::from_reader(reader).unwrap();

                                match manifest_data {
                                    ManifestData::Game(mi) => {
                                        tmp.insert(m.clone(), mi.clone());
                                        update_manifest_table(
                                            &app,
                                            m.clone(),
                                            mi.display_name.clone().as_str(),
                                            p.clone(),
                                        );
                                        log::debug!("Loaded game manifest {}", m.as_str());
                                        #[cfg(debug_assertions)]
                                        {
                                            println!("Loaded game manifest {}", m.as_str());
                                        }
                                    }
                                    #[cfg(target_os = "linux")]
                                    ManifestData::Runner(ri) => {
                                        tmp1.insert(m.clone(), ri.clone());
                                        update_manifest_table(
                                            &app,
                                            m.clone(),
                                            ri.display_name.clone().as_str(),
                                            p.clone(),
                                        );
                                        log::debug!("Loaded compatibility manifest {}", m.as_str());
                                        #[cfg(debug_assertions)]
                                        {
                                            println!(
                                                "Loaded compatibility manifest {}",
                                                m.as_str()
                                            );
                                        }
                                    }
                                    #[cfg(target_os = "windows")]
                                    ManifestData::Runner(_) => {}
                                }
                            } else {
                                // Delete manifests that no longer exist
                                let dbm = get_manifest_info_by_filename(&app, m.clone());
                                if dbm.is_some() {
                                    let ml = dbm.unwrap();
                                    #[cfg(target_os = "linux")]
                                    {
                                        let dbr =
                                            crate::utils::db_manager::get_repository_info_by_id(
                                                &app,
                                                ml.repository_id.clone(),
                                            );
                                        if dbr.is_some() {
                                            let dbrr = dbr.unwrap();
                                            if dbrr.github_id.contains("runner-manifests") {
                                                let installs = get_installs(&app);
                                                if installs.is_some() {
                                                    let install = installs.unwrap();
                                                    // Fallback installs that use deprecated runner
                                                    for i in install {
                                                        let ir = runner_from_runner_version(
                                                            app,
                                                            i.runner_version.clone(),
                                                        )
                                                        .unwrap_or_default();
                                                        if ir == m {
                                                            let file = fs::File::open(
                                                                p.join("proton_cachyos.json"),
                                                            )
                                                            .unwrap();
                                                            let reader = BufReader::new(file);
                                                            let manifest_data =
                                                                serde_json::from_reader(reader)
                                                                    .unwrap();
                                                            match manifest_data {
                                                                ManifestData::Game(_mi) => {}
                                                                #[cfg(target_os = "linux")]
                                                                ManifestData::Runner(ri) => {
                                                                    let first = ri
                                                                        .versions
                                                                        .first()
                                                                        .unwrap();
                                                                    let np = i.runner_path.replace(
                                                                        i.runner_version.as_str(),
                                                                        first.version.as_str(),
                                                                    );
                                                                    let pp = Path::new(&np)
                                                                        .to_path_buf();
                                                                    let installedr = get_installed_runner_info_by_version(&app, first.version.clone());
                                                                    if installedr.is_none() {
                                                                        create_installed_runner(
                                                                            &app,
                                                                            first.version.clone(),
                                                                            true,
                                                                            np.clone(),
                                                                        )
                                                                        .unwrap();
                                                                    } else {
                                                                        update_installed_runner_is_installed_by_version(&app, first.version.clone(), true);
                                                                    }
                                                                    let mut dl_url =
                                                                        first.url.clone();
                                                                    if let Some(ref urls) =
                                                                        first.urls
                                                                    {
                                                                        #[cfg(
                                                                            target_arch = "x86_64"
                                                                        )]
                                                                        {
                                                                            dl_url =
                                                                                urls.x86_64.clone();
                                                                        }
                                                                        #[cfg(
                                                                            target_arch = "aarch64"
                                                                        )]
                                                                        {
                                                                            dl_url = if urls
                                                                                .aarch64
                                                                                .is_empty()
                                                                            {
                                                                                first.url.clone()
                                                                            } else {
                                                                                urls.aarch64.clone()
                                                                            };
                                                                        }
                                                                    }
                                                                    let mut dl_hash =
                                                                        first.hash.clone();
                                                                    if let Some(ref urls) =
                                                                        first.urls
                                                                    {
                                                                        #[cfg(
                                                                            target_arch = "x86_64"
                                                                        )]
                                                                        {
                                                                            dl_hash = urls
                                                                                .x86_64_hash
                                                                                .clone();
                                                                        }
                                                                        #[cfg(
                                                                            target_arch = "aarch64"
                                                                        )]
                                                                        {
                                                                            dl_hash = if urls
                                                                                .aarch64
                                                                                .is_empty()
                                                                            {
                                                                                first.hash.clone()
                                                                            } else {
                                                                                urls.aarch64_hash
                                                                                    .clone()
                                                                            };
                                                                        }
                                                                    }
                                                                    if !pp.exists() {
                                                                        let _ =
                                                                            fs::create_dir_all(&pp);
                                                                    }
                                                                    if crate::utils::mirror_prompt::is_frontend_ready() || !github::mirror_configured() {
                                                                        if let Err(e) = crate::downloading::misc::download_runner_sync_with_policy(app, &dl_url, &pp, &dl_hash) {
                                                                            log::error!("Failed to migrate deprecated runner {}: {}", first.version, e);
                                                                        }
                                                                    } else {
                                                                        log::warn!("Deferring deprecated runner {} migration until frontend ready", first.version);
                                                                    }
                                                                    update_install_runner_location_by_id(&app, i.id.clone(), np.clone());
                                                                    update_install_runner_version_by_id(&app, i.id, first.version.clone());
                                                                }
                                                                #[cfg(target_os = "windows")]
                                                                ManifestData::Runner(_) => {}
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    delete_manifest_by_id(app, ml.id).unwrap();
                                } // cleanup end
                            }
                        }
                        drop(tmp);
                        #[cfg(target_os = "linux")]
                        drop(tmp1);
                    } else {
                        log::debug!(
                            "Failed to load manifests from {}! Not a valid KeqingLauncher repository?",
                            p.display()
                        );
                        #[cfg(debug_assertions)]
                        {
                            println!(
                                "Failed to load manifests from {}! Not a valid KeqingLauncher repository?",
                                p.display()
                            );
                        }
                    }
                }
            }
        }
    }
    cleanup_unloaded_manifests(app);
}

fn cleanup_unloaded_manifests<R: Runtime>(app: &AppHandle<R>) {
    let game_loader = app
        .state::<ManifestLoaders>()
        .game
        .0
        .read()
        .unwrap()
        .clone();
    #[cfg(target_os = "linux")]
    let runner_loader = app
        .state::<ManifestLoaders>()
        .runner
        .0
        .read()
        .unwrap()
        .clone();

    if let Some(repos) = get_repositories(app) {
        for repo in repos {
            if let Some(manifests) = get_manifests_by_repository_id(app, repo.id) {
                for m in manifests {
                    let loaded = game_loader.contains_key(&m.filename);
                    #[cfg(target_os = "linux")]
                    let loaded = loaded || runner_loader.contains_key(&m.filename);
                    if !loaded && m.enabled {
                        update_manifest_enabled_by_id(app, m.id, false);
                    }
                }
            }
        }
    }
}

fn update_manifest_table<R: Runtime>(
    app: &AppHandle<R>,
    filename: String,
    display_name: &str,
    path: PathBuf,
) {
    let dbm = get_manifest_info_by_filename(&app, filename.clone());
    if dbm.is_none() {
        let user = path
            .parent()
            .unwrap()
            .components()
            .last()
            .unwrap()
            .as_os_str()
            .to_str()
            .unwrap();
        let repo_name = path
            .components()
            .last()
            .unwrap()
            .as_os_str()
            .to_str()
            .unwrap();

        let dbr = get_repository_info_by_github_id(&app, format!("{user}/{repo_name}"));
        if dbr.is_some() {
            let dbrr = dbr.unwrap();
            let cuid = uuid::Uuid::now_v7().to_string();
            create_manifest(&app, cuid, dbrr.id, display_name, filename.as_str(), true).unwrap();
        }
    } else if let Some(m) = dbm {
        if !m.enabled {
            update_manifest_enabled_by_id(app, m.id, true);
        }
    }
}

pub fn get_manifests<R: Runtime>(app: &AppHandle<R>) -> LinkedHashMap<String, GameManifest> {
    app.state::<ManifestLoaders>()
        .game
        .0
        .read()
        .unwrap()
        .clone()
}

pub fn get_manifest<R: Runtime>(app: &AppHandle<R>, filename: String) -> Option<GameManifest> {
    let loader = app
        .state::<ManifestLoaders>()
        .game
        .0
        .read()
        .unwrap()
        .clone();

    if loader.contains_key(&filename) {
        let content = loader.get(&filename).unwrap();
        Some(content.clone())
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
pub fn get_compatibilities<R: Runtime>(
    app: &AppHandle<R>,
) -> LinkedHashMap<String, RunnerManifest> {
    app.state::<ManifestLoaders>()
        .runner
        .0
        .read()
        .unwrap()
        .clone()
}

#[cfg(target_os = "linux")]
pub fn get_compatibility<R: Runtime>(
    app: &AppHandle<R>,
    filename: &String,
) -> Option<RunnerManifest> {
    let loader = app
        .state::<ManifestLoaders>()
        .runner
        .0
        .read()
        .unwrap()
        .clone();

    if loader.contains_key(filename) {
        let content = loader.get(filename).unwrap();
        Some(content.clone())
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
#[derive(Default)]
pub struct RunnerLoader(pub RwLock<LinkedHashMap<String, RunnerManifest>>);

#[derive(Default)]
pub struct ManifestLoader(pub RwLock<LinkedHashMap<String, GameManifest>>);

pub struct ManifestLoaders {
    pub game: ManifestLoader,
    #[cfg(target_os = "linux")]
    pub runner: RunnerLoader,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(untagged)]
enum ManifestData {
    Game(GameManifest),
    Runner(RunnerManifest),
}

#[cfg(test)]
mod tests {
    use super::{
        cn_manifests_source_from, default_cn_manifests_path_from, sync_static_cn_manifests,
    };
    use crate::utils::models::{GameManifest, RepositoryManifest};
    use std::fs;
    use std::io::BufReader;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "ttl-cn-manifests-{name}-{}",
            uuid::Uuid::now_v7()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn write_cn_repo(dir: &PathBuf, manifests: &[&str]) {
        fs::create_dir_all(dir).unwrap();
        let list = manifests
            .iter()
            .map(|m| format!("\"{m}\""))
            .collect::<Vec<_>>()
            .join(", ");
        fs::write(
            dir.join("repository.json"),
            format!(
                "{{\"name\":\"CN\",\"description\":\"test\",\"maintainers\":[\"local\"],\"manifests\":[{list}]}}"
            ),
        )
        .unwrap();
        for m in manifests {
            fs::write(dir.join(m), format!("{{\"biz\":\"{m}\"}}")).unwrap();
        }
    }

    #[test]
    fn default_cn_manifests_path_is_under_user_data() {
        let home = PathBuf::from("/home/tester");
        assert_eq!(
            default_cn_manifests_path_from(home.clone()),
            home.join(".local/twintaillauncher-cn/game-manifests-cn")
        );
    }

    #[test]
    fn cn_manifests_source_prefers_explicit_then_bundled_then_legacy() {
        let base = temp_dir("source");
        let explicit = base.join("explicit");
        let bundled = base.join("bundled");
        let legacy = base.join("legacy");
        write_cn_repo(&explicit, &["hk4e_cn.json"]);
        write_cn_repo(&bundled, &["hk4e_cn.json"]);
        write_cn_repo(&legacy, &["hk4e_cn.json"]);

        assert_eq!(
            cn_manifests_source_from(
                Some(explicit.clone()),
                Some(bundled.clone()),
                Some(legacy.clone())
            ),
            Some(explicit)
        );
        assert_eq!(
            cn_manifests_source_from(None, Some(bundled.clone()), Some(legacy.clone())),
            Some(bundled)
        );
        assert_eq!(
            cn_manifests_source_from(None, None, Some(legacy.clone())),
            Some(legacy)
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn cn_manifests_source_skips_directories_without_repository_json() {
        let base = temp_dir("invalid");
        let explicit = base.join("explicit");
        let bundled = base.join("bundled");
        let legacy = base.join("legacy");
        fs::create_dir_all(&explicit).unwrap();
        write_cn_repo(&bundled, &["hk4e_cn.json"]);

        assert_eq!(
            cn_manifests_source_from(Some(explicit), Some(bundled.clone()), Some(legacy.clone())),
            Some(bundled)
        );
        assert_eq!(cn_manifests_source_from(None, None, Some(legacy)), None);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn static_sync_copies_repository_and_manifests_without_git() {
        let base = temp_dir("sync");
        let src = base.join("src");
        let dst = base.join("dst");
        write_cn_repo(&src, &["hk4e_cn.json", "hkrpg_cn.json"]);

        sync_static_cn_manifests(&src, &dst).unwrap();

        assert!(dst.join("repository.json").is_file());
        assert!(dst.join("hk4e_cn.json").is_file());
        assert!(dst.join("hkrpg_cn.json").is_file());
        assert!(!dst.join(".git").exists());

        // Updating the source overwrites the synced copy.
        fs::write(src.join("hk4e_cn.json"), "{\"biz\":\"updated\"}").unwrap();
        sync_static_cn_manifests(&src, &dst).unwrap();
        assert_eq!(
            fs::read_to_string(dst.join("hk4e_cn.json")).unwrap(),
            "{\"biz\":\"updated\"}"
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn static_sync_rejects_unsafe_manifest_paths_and_missing_files() {
        let base = temp_dir("unsafe");
        let src = base.join("src");
        let dst = base.join("dst");
        write_cn_repo(&src, &[]);
        fs::write(
            src.join("repository.json"),
            r#"{"name":"CN","description":"test","maintainers":["local"],"manifests":["../escape.json","missing.json"]}"#,
        )
        .unwrap();

        sync_static_cn_manifests(&src, &dst).unwrap();

        assert!(dst.join("repository.json").is_file());
        assert!(!base.join("escape.json").exists());
        assert!(!dst.join("missing.json").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn bundled_cn_manifests_parse_and_cover_expected_games() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("game-manifests-cn");
        let repo_file = fs::File::open(dir.join("repository.json")).unwrap();
        let rma: RepositoryManifest = serde_json::from_reader(BufReader::new(repo_file)).unwrap();
        let mut bizs = Vec::new();
        for name in &rma.manifests {
            assert_eq!(name, &format!("{}.json", name.trim_end_matches(".json")));
            let file = fs::File::open(dir.join(name)).unwrap();
            let manifest: GameManifest = serde_json::from_reader(BufReader::new(file)).unwrap();
            bizs.push(manifest.biz.clone());
            assert_eq!(
                name,
                &format!("{}.json", manifest.biz),
                "manifest filename must match biz"
            );
            assert!(!manifest.game_versions.is_empty());
            assert!(
                manifest
                    .extra
                    .preload
                    .as_ref()
                    .is_some_and(|p| p.metadata.is_none() && p.game.is_none() && p.audio.is_none()),
                "{} preload must be empty",
                manifest.biz
            );
            let latest = &manifest.game_versions[0];
            let check = |url: &str, hash: &str, compressed: &str, decompressed: &str| {
                assert!(!url.is_empty());
                assert!(!hash.is_empty());
                assert!(compressed.parse::<u64>().unwrap() > 0);
                assert!(decompressed.parse::<u64>().unwrap() > 0);
            };
            for entry in &latest.game.full {
                check(
                    &entry.file_url,
                    &entry.file_hash,
                    &entry.compressed_size,
                    &entry.decompressed_size,
                );
            }
            for entry in &latest.audio.full {
                check(
                    &entry.file_url,
                    &entry.file_hash,
                    &entry.compressed_size,
                    &entry.decompressed_size,
                );
            }
        }
        for expected in ["hyg_cn", "nap_cn", "hkrpg_cn", "hk4e_cn", "bh3_cn"] {
            assert!(bizs.iter().any(|biz| biz == expected), "missing {expected}");
        }
        assert!(!bizs.iter().any(|biz| biz == "abc_cn"));
    }
}
