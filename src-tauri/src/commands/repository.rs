use crate::utils::db_manager::{
    delete_repository_by_id, get_repositories, get_repository_info_by_id,
};
use crate::utils::models::LauncherRepository;
use crate::utils::repo_manager::{
    CloneRepoOutcome, clone_repository_with_id, repository_id_from_url,
};
use crate::utils::show_dialog_with_callback;
use tauri::{AppHandle, Runtime};

#[tauri::command]
pub fn list_repositories<R: Runtime>(app: AppHandle<R>) -> Option<Vec<LauncherRepository>> {
    get_repositories(&app)
}

#[tauri::command]
pub fn get_repository<R: Runtime>(
    app: AppHandle<R>,
    repository_id: String,
) -> Option<LauncherRepository> {
    get_repository_info_by_id(&app, repository_id)
}

// The mirror confirmation blocks while waiting for the dialog response, so keep it off the main thread.
#[tauri::command(async)]
pub fn add_repository<R: Runtime>(app: AppHandle<R>, url: String) -> Option<bool> {
    if url.is_empty() {
        None
    } else {
        log::info!("Adding repository: {}", url);
        let github_id = repository_id_from_url(&url);
        let path = crate::utils::app_data_dir(&app).unwrap().join("manifests");
        match clone_repository_with_id(&app, &path, url.clone(), github_id) {
            Ok(CloneRepoOutcome::Added(added)) => {
                log::info!("Successfully added repository: {}", url);
                Some(added)
            }
            Ok(CloneRepoOutcome::Cancelled) => {
                log::info!("Repository clone cancelled at mirror prompt");
                None
            }
            Err(e) => {
                let err = e.to_string();
                log::warn!("Failed to add repository: {}: {}", url, err);
                show_dialog_with_callback(
                    &app,
                    "error",
                    crate::utils::APP_NAME,
                    "dialogs.repo_clone_failed",
                    Some(vec!["dialogs.buttons.ok"]),
                    None,
                    Some(std::collections::HashMap::from([("error", err.as_str())])),
                );
                Some(false)
            }
        }
    }
}

#[tauri::command]
pub fn remove_repository<R: Runtime>(app: AppHandle<R>, id: String) -> Option<bool> {
    if id.is_empty() {
        None
    } else {
        log::info!("Removing repository {}", id);
        // TODO: Properly delete repository bullshit and disallow if installation with ANY manifest of a repo exists
        let rtn = delete_repository_by_id(&app, id.clone());
        if rtn.is_ok() {
            log::info!("Successfully removed repository {}", id);
            Some(rtn.unwrap())
        } else {
            log::warn!("Failed to remove repository {}", id);
            None
        }
    }
}
