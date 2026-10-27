//! TXT dialogs never accept arbitrary filesystem paths from the webview.
use super::*;
#[path = "vocabulary_txt_io.rs"]
mod txt_io;
use tauri_plugin_dialog::DialogExt;

#[tauri::command]
pub async fn choose_vocab_txt(app: AppHandle) -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || {
        let Some(file) = app
            .dialog()
            .file()
            .add_filter("UTF-8 TXT", &["txt"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = file
            .into_path()
            .map_err(|_| "无法读取所选文件".to_string())?;
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
        {
            return Err("请选择 UTF-8 TXT 文件".into());
        }
        let file = std::fs::File::open(path).map_err(|_| "无法读取所选文件".to_string())?;
        if !file
            .metadata()
            .map_err(|_| "无法读取文件大小".to_string())?
            .is_file()
        {
            return Err("请选择普通 TXT 文件".into());
        }
        // The bounded reader also handles a file growing after the dialog closes.
        txt_io::read_utf8_txt(file, openless_core::vocabulary::VOCABULARY_MAX_BYTES).map(Some)
    })
    .await
    .map_err(|_| "文件选择失败".to_string())?
}

#[tauri::command]
pub fn import_vocab_txt(
    core: CoreState<'_>,
    text: String,
) -> Result<openless_core::vocabulary::VocabularyImportResult, String> {
    core.merge_vocabulary_txt(&text)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn export_vocab_txt(app: AppHandle, core: CoreState<'_>) -> Result<bool, String> {
    let entries = core.list_vocabulary().map_err(|error| error.to_string())?;
    let text = openless_core::vocabulary::encode_vocabulary_txt(&entries);
    tokio::task::spawn_blocking(move || {
        let Some(file) = app
            .dialog()
            .file()
            .add_filter("UTF-8 TXT", &["txt"])
            .set_file_name("Speak-More-词典.txt")
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = file
            .into_path()
            .map_err(|_| "无法保存至所选位置".to_string())?;
        std::fs::write(path, text.as_bytes()).map_err(|_| "下载词典失败".to_string())?;
        Ok(true)
    })
    .await
    .map_err(|_| "下载词典失败".to_string())?
}

#[tauri::command]
pub async fn export_vocab_template(app: AppHandle) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        let Some(file) = app.dialog().file().add_filter("UTF-8 TXT", &["txt"])
            .set_file_name("Speak-More-词典模板.txt").blocking_save_file() else { return Ok(false); };
        let path = file.into_path().map_err(|_| "无法保存至所选位置".to_string())?;
        std::fs::write(path, include_bytes!("../../../public/templates/词典模板.txt"))
            .map_err(|_| "下载模板失败".to_string())?;
        Ok(true)
    }).await.map_err(|_| "下载模板失败".to_string())?
}
