//! Tauri commands: thin async wrappers over `core::Core`. Blocking work runs
//! on the blocking thread pool so the window never freezes, and long jobs
//! report through events.

use std::{
    path::PathBuf,
    sync::{atomic::{AtomicBool, Ordering}, Arc},
};

use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

use crate::{core::Core, dto::*, settings::Settings};

struct App {
    core: Arc<Core>,
    ask_cancel: Arc<AtomicBool>,
    work_cancel: Arc<AtomicBool>,
    download_cancel: Arc<AtomicBool>,
}

/// Files handed to the app by the system (Open With, the Dock icon, the command
/// line) that the page has not taken yet. A process-wide queue rather than app
/// state: macOS can deliver the "opened" event before the app has finished starting.
static PENDING_OPEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn queue_open(paths: Vec<String>) {
    PENDING_OPEN.lock().unwrap().extend(paths);
}

/// Paths from command-line arguments: only ones that exist, never options.
pub(crate) fn existing_paths(args: impl IntoIterator<Item = String>) -> Vec<String> {
    args.into_iter().filter(|a| !a.starts_with('-') && std::path::Path::new(a).exists()).collect()
}

fn hand_over(app: &AppHandle, paths: Vec<String>) {
    if paths.is_empty() {
        return;
    }
    queue_open(paths);
    let _ = app.emit("open-paths", ());
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

#[tauri::command]
fn take_pending_open() -> Vec<String> {
    std::mem::take(&mut *PENDING_OPEN.lock().unwrap())
}

type R<T> = Result<T, String>;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> R<T> + Send + 'static) -> R<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

// ----------------------------------------------------------------- dialogs

async fn pick(app: AppHandle, f: impl FnOnce(&AppHandle) -> Option<PathBuf> + Send + 'static) -> R<Option<String>> {
    blocking(move || Ok(f(&app).map(|p| p.to_string_lossy().into_owned()))).await
}

#[tauri::command]
async fn pick_zip(app: AppHandle) -> R<Option<String>> {
    pick(app, |a| a.dialog().file().set_title("Open a ZIP file").add_filter("ZIP archives", &["zip"]).blocking_pick_file().and_then(|p| p.into_path().ok())).await
}

#[tauri::command]
async fn pick_folder(app: AppHandle, title: String) -> R<Option<String>> {
    pick(app, move |a| a.dialog().file().set_title(title).blocking_pick_folder().and_then(|p| p.into_path().ok())).await
}

#[tauri::command]
async fn pick_files(app: AppHandle) -> R<Vec<String>> {
    blocking(move || {
        let picked = app.dialog().file().set_title("Choose files to include").blocking_pick_files().unwrap_or_default();
        Ok(picked.into_iter().filter_map(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned()).collect())
    })
    .await
}

#[tauri::command]
async fn pick_folders(app: AppHandle) -> R<Vec<String>> {
    blocking(move || {
        let picked = app.dialog().file().set_title("Choose folders to include").blocking_pick_folders().unwrap_or_default();
        Ok(picked.into_iter().filter_map(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned()).collect())
    })
    .await
}

#[tauri::command]
async fn pick_gguf(app: AppHandle) -> R<Option<String>> {
    pick(app, |a| a.dialog().file().set_title("Choose a GGUF model file").add_filter("GGUF models", &["gguf"]).blocking_pick_file().and_then(|p| p.into_path().ok())).await
}

#[tauri::command]
async fn pick_save(app: AppHandle, default_name: String) -> R<Option<String>> {
    pick(app, move |a| a.dialog().file().set_title("Save the new ZIP as").set_file_name(default_name).add_filter("ZIP archives", &["zip"]).blocking_save_file().and_then(|p| p.into_path().ok())).await
}

// ---------------------------------------------------------------- archives

#[tauri::command]
async fn open_archive(app: State<'_, App>, path: String) -> R<ArchiveDto> {
    let core = app.core.clone();
    blocking(move || core.open_archive(PathBuf::from(path).as_path())).await
}

#[tauri::command]
async fn close_archive(app: State<'_, App>) -> R<()> {
    app.core.close_archive();
    Ok(())
}

#[tauri::command]
async fn preview(app: State<'_, App>, entry: String) -> R<PreviewDto> {
    let core = app.core.clone();
    blocking(move || core.preview(&entry)).await
}

#[tauri::command]
async fn search(app: State<'_, App>, query: String, mode: String) -> R<Vec<HitDto>> {
    let core = app.core.clone();
    blocking(move || core.search(&query, &mode, 20)).await
}

#[tauri::command]
async fn build_index(app: State<'_, App>, window: AppHandle, source: String, target: String, embed: bool) -> R<ArchiveDto> {
    let (core, cancel) = (app.core.clone(), app.work_cancel.clone());
    cancel.store(false, Ordering::Relaxed);
    blocking(move || {
        core.index_archive(PathBuf::from(source).as_path(), PathBuf::from(target).as_path(), embed, &mut |p| { let _ = window.emit("index-progress", p); }, &cancel)
    })
    .await
}

#[tauri::command]
async fn create_archive(app: State<'_, App>, window: AppHandle, sources: Vec<String>, target: String, embed: bool) -> R<ArchiveDto> {
    let (core, cancel) = (app.core.clone(), app.work_cancel.clone());
    cancel.store(false, Ordering::Relaxed);
    blocking(move || {
        let sources: Vec<PathBuf> = sources.into_iter().map(PathBuf::from).collect();
        core.create_archive(&sources, PathBuf::from(target).as_path(), embed, &mut |p| { let _ = window.emit("index-progress", p); }, &cancel)
    })
    .await
}

#[tauri::command]
async fn suggest_target(app: State<'_, App>, sources: Vec<String>, existing_zip: bool) -> R<String> {
    let core = app.core.clone();
    blocking(move || core.suggest_target(&sources.into_iter().map(PathBuf::from).collect::<Vec<_>>(), existing_zip)).await
}

#[tauri::command]
async fn plan_selection(app: State<'_, App>, sources: Vec<String>, target: Option<String>) -> R<SelectionPlanDto> {
    let core = app.core.clone();
    blocking(move || {
        let sources: Vec<PathBuf> = sources.into_iter().map(PathBuf::from).collect();
        core.plan_selection(&sources, target.as_deref().map(std::path::Path::new))
    })
    .await
}

#[tauri::command]
async fn build_index_in_place(app: State<'_, App>, window: AppHandle, source: String, embed: bool) -> R<ArchiveDto> {
    let (core, cancel) = (app.core.clone(), app.work_cancel.clone());
    cancel.store(false, Ordering::Relaxed);
    blocking(move || core.index_archive_in_place(PathBuf::from(source).as_path(), embed, &mut |p| { let _ = window.emit("index-progress", p); }, &cancel)).await
}

#[tauri::command]
async fn estimate_build(app: State<'_, App>, sources: Vec<String>, embed: bool, in_place: bool, target: Option<String>) -> R<EstimateDto> {
    let core = app.core.clone();
    blocking(move || {
        let sources: Vec<PathBuf> = sources.into_iter().map(PathBuf::from).collect();
        core.estimate(&sources, embed, in_place, target.as_deref().map(std::path::Path::new))
    })
    .await
}

#[tauri::command]
async fn recover_archive(app: State<'_, App>, path: String) -> R<String> {
    let core = app.core.clone();
    blocking(move || core.recover_archive(PathBuf::from(path).as_path())).await
}

#[tauri::command]
async fn resources(app: State<'_, App>) -> R<ResourcesDto> {
    let core = app.core.clone();
    blocking(move || Ok(core.resources())).await
}

#[tauri::command]
async fn file_limit_info(app: State<'_, App>) -> R<FileLimitDto> {
    let core = app.core.clone();
    blocking(move || Ok(core.file_limit_info())).await
}

fn finder_state() -> FinderActionDto {
    let services = crate::finder_action::services_dir().filter(|_| cfg!(target_os = "macos"));
    FinderActionDto {
        supported: services.is_some(),
        installed: services.as_deref().is_some_and(crate::finder_action::is_installed),
        menu_title: crate::finder_action::MENU_TITLE.into(),
    }
}

#[tauri::command]
async fn finder_action_status() -> R<FinderActionDto> {
    blocking(|| Ok(finder_state())).await
}

#[tauri::command]
async fn finder_action_set(enabled: bool) -> R<FinderActionDto> {
    blocking(move || {
        let services = crate::finder_action::services_dir().filter(|_| cfg!(target_os = "macos")).ok_or("Finder menu items are only available on a Mac")?;
        if enabled { crate::finder_action::install(&services).map(|_| ()) } else { crate::finder_action::remove(&services) }.map_err(|e| e.to_string())?;
        if enabled {
            crate::finder_action::enable_in_finder_menu();
        }
        crate::finder_action::refresh_system_services();
        Ok(finder_state())
    })
    .await
}

fn cli_state() -> CliToolDto {
    use crate::cli_install as ci;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let dirs = ci::candidate_dirs(home.as_deref());
    let found = std::env::current_exe().ok().and_then(|exe| ci::find(&dirs, &exe));
    CliToolDto {
        supported: cfg!(unix),
        installed: found.is_some(),
        stale: found.as_ref().is_some_and(|f| !f.current),
        path_hint: found.as_ref().and_then(|f| ci::path_hint(&f.link)),
        link: found.map(|f| f.link.to_string_lossy().into_owned()),
    }
}

#[tauri::command]
async fn cli_tool_status() -> R<CliToolDto> {
    blocking(|| Ok(cli_state())).await
}

#[tauri::command]
async fn cli_tool_set(enabled: bool) -> R<CliToolDto> {
    blocking(move || {
        use crate::cli_install as ci;
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let dirs = ci::candidate_dirs(home.as_deref());
        if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            ci::install(&dirs, &exe).map_err(|e| e.to_string())?;
        } else {
            ci::remove(&dirs).map_err(|e| e.to_string())?;
        }
        Ok(cli_state())
    })
    .await
}

#[tauri::command]
async fn extract_archive(app: State<'_, App>, window: AppHandle, parent: String, only: Option<Vec<String>>) -> R<ExtractDto> {
    let (core, cancel) = (app.core.clone(), app.work_cancel.clone());
    cancel.store(false, Ordering::Relaxed);
    blocking(move || core.extract(PathBuf::from(parent).as_path(), only.as_deref(), &mut |done, total| { let _ = window.emit("extract-progress", (done, total)); }, &cancel)).await
}

/// Show a file or folder in the system file manager.
#[tauri::command]
async fn reveal_path(path: String) -> R<()> {
    blocking(move || {
        let p = PathBuf::from(&path);
        if !p.exists() {
            return Err("that location no longer exists".to_string());
        }
        let status = if cfg!(target_os = "macos") {
            std::process::Command::new("/usr/bin/open").arg("-R").arg(&p).status()
        } else if cfg!(target_os = "windows") {
            std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).status()
        } else {
            std::process::Command::new("xdg-open").arg(p.parent().unwrap_or(&p)).status()
        };
        status.map(|_| ()).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn acceleration(app: State<'_, App>) -> R<AccelerationDto> {
    let core = app.core.clone();
    blocking(move || Ok(core.acceleration())).await
}

#[tauri::command]
async fn unload_models(app: State<'_, App>) -> R<bool> {
    let core = app.core.clone();
    blocking(move || Ok(core.unload_models())).await
}

#[tauri::command]
fn cancel_work(app: State<'_, App>) {
    app.work_cancel.store(true, Ordering::Relaxed);
}

// --------------------------------------------------------------------- Q&A

#[tauri::command]
async fn ask(app: State<'_, App>, window: AppHandle, question: String, previous: Option<String>) -> R<AnswerDto> {
    let (core, cancel) = (app.core.clone(), app.ask_cancel.clone());
    cancel.store(false, Ordering::Relaxed);
    blocking(move || {
        let status_window = window.clone();
        core.ask(
            &question,
            previous,
            &mut |s| { let _ = status_window.emit("ask-status", s); },
            &mut |t| {
                let _ = window.emit("ask-token", t);
                !cancel.load(Ordering::Relaxed)
            },
        )
    })
    .await
}

#[tauri::command]
fn cancel_ask(app: State<'_, App>) {
    app.ask_cancel.store(true, Ordering::Relaxed);
}

// ------------------------------------------------------------------ models

#[tauri::command]
async fn models(app: State<'_, App>) -> R<ModelsDto> {
    let core = app.core.clone();
    blocking(move || Ok(core.models())).await
}

#[tauri::command]
async fn download_plan(app: State<'_, App>, ids: Vec<String>) -> R<PlanDto> {
    let core = app.core.clone();
    blocking(move || core.download_plan(&ids)).await
}

#[tauri::command]
async fn download(app: State<'_, App>, window: AppHandle, ids: Vec<String>, confirmed_bytes: u64) -> R<()> {
    let (core, cancel) = (app.core.clone(), app.download_cancel.clone());
    cancel.store(false, Ordering::Relaxed);
    blocking(move || core.download(&ids, confirmed_bytes, &mut |p| { let _ = window.emit("download-progress", p); }, &cancel)).await
}

#[tauri::command]
fn cancel_download(app: State<'_, App>) {
    app.download_cancel.store(true, Ordering::Relaxed);
}

#[tauri::command]
async fn verify_model(app: State<'_, App>, id: String) -> R<Vec<String>> {
    let core = app.core.clone();
    blocking(move || core.verify_model(&id)).await
}

#[tauri::command]
async fn use_model(app: State<'_, App>, id: String) -> R<()> {
    let core = app.core.clone();
    blocking(move || core.use_model(&id)).await
}

#[tauri::command]
async fn remove_model(app: State<'_, App>, id: String) -> R<u64> {
    let core = app.core.clone();
    blocking(move || core.remove_model(&id)).await
}

#[tauri::command]
async fn import_gguf(app: State<'_, App>, file: String, name: String) -> R<String> {
    let core = app.core.clone();
    blocking(move || core.import_gguf(PathBuf::from(file).as_path(), &name)).await
}

// ---------------------------------------------------------------- settings

#[tauri::command]
fn get_settings(app: State<'_, App>) -> Settings {
    app.core.settings()
}

#[tauri::command]
fn set_settings(app: State<'_, App>, settings: Settings) -> R<Settings> {
    app.core.update_settings(settings)
}

#[tauri::command]
async fn cache_info(app: State<'_, App>) -> R<CacheDto> {
    let core = app.core.clone();
    blocking(move || Ok(core.cache_info())).await
}

#[tauri::command]
async fn clear_cache(app: State<'_, App>) -> R<CacheDto> {
    let core = app.core.clone();
    blocking(move || core.clear_cache()).await
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        // A second launch (for example "Open With" on Windows or Linux) hands its files to the running window.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| hand_over(app, existing_paths(args.into_iter().skip(1)))))
        .setup(|app| {
            let dir = app.path().app_config_dir().expect("a config directory");
            let core = Arc::new(Core::new(dir));
            Core::spawn_idle_sweeper(&core);
            app.manage(App {
                core,
                ask_cancel: Arc::new(AtomicBool::new(false)),
                work_cancel: Arc::new(AtomicBool::new(false)),
                download_cancel: Arc::new(AtomicBool::new(false)),
            });
            queue_open(existing_paths(std::env::args().skip(1)));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            pick_zip, pick_folder, pick_files, pick_folders, pick_gguf, pick_save, open_archive, close_archive, preview, search, build_index,
            create_archive, plan_selection, suggest_target, cancel_work, build_index_in_place, estimate_build, recover_archive, resources, acceleration, extract_archive, reveal_path, unload_models, finder_action_status, finder_action_set, cli_tool_status, cli_tool_set, take_pending_open, ask, cancel_ask, models, download_plan, download, cancel_download,
            verify_model, use_model, remove_model, import_gguf, get_settings, set_settings, file_limit_info, cache_info, clear_cache
        ])
        .build(tauri::generate_context!())
        .expect("error while building KnowZIP");
    app.run(|handle, event| {
        // macOS delivers "Open With", Dock-icon drops and `open -a` as an Opened event.
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if let tauri::RunEvent::Opened { urls } = &event {
            let paths = urls.iter().filter_map(|u| u.to_file_path().ok()).map(|p| p.to_string_lossy().into_owned()).collect();
            hand_over(handle, paths);
        }
        let _ = (handle, event);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_existing_non_option_arguments_are_treated_as_files() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.txt");
        std::fs::write(&f, "x").unwrap();
        let args = vec![f.to_string_lossy().into_owned(), "--verbose".into(), "/nope/missing".into(), d.path().to_string_lossy().into_owned()];
        assert_eq!(existing_paths(args), vec![f.to_string_lossy().into_owned(), d.path().to_string_lossy().into_owned()]);
    }

    #[test]
    fn early_opened_files_are_kept_until_the_page_takes_them() {
        queue_open(vec!["/a".into()]);
        queue_open(vec!["/b".into()]);
        assert_eq!(take_pending_open(), vec!["/a".to_string(), "/b".to_string()]);
        assert!(take_pending_open().is_empty());
    }
}
