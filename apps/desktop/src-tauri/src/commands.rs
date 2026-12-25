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
async fn create_archive(app: State<'_, App>, window: AppHandle, folder: String, target: String, embed: bool) -> R<ArchiveDto> {
    let (core, cancel) = (app.core.clone(), app.work_cancel.clone());
    cancel.store(false, Ordering::Relaxed);
    blocking(move || {
        core.create_archive(PathBuf::from(folder).as_path(), PathBuf::from(target).as_path(), embed, &mut |p| { let _ = window.emit("index-progress", p); }, &cancel)
    })
    .await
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
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let dir = app.path().app_config_dir().expect("a config directory");
            app.manage(App {
                core: Arc::new(Core::new(dir)),
                ask_cancel: Arc::new(AtomicBool::new(false)),
                work_cancel: Arc::new(AtomicBool::new(false)),
                download_cancel: Arc::new(AtomicBool::new(false)),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            pick_zip, pick_folder, pick_gguf, pick_save, open_archive, close_archive, preview, search, build_index,
            create_archive, cancel_work, ask, cancel_ask, models, download_plan, download, cancel_download,
            verify_model, use_model, remove_model, import_gguf, get_settings, set_settings, cache_info, clear_cache
        ])
        .run(tauri::generate_context!())
        .expect("error while running KnowZIP");
}
