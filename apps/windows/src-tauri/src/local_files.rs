//! The user's own music on this PC (`music_core::local`): choosing folders, scanning in the background, covers for the page. Pages
//! open albums, artists and playlists of own files through the same commands as YouTube Music's; the ID says which is meant.

use crate::commands::St;
use crate::err;
use music_core::domain::{AlbumMeta, ArtistMeta, PlaylistMeta, SearchResults, TrackMeta};
use music_core::local::{FolderView, Local, Status};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

static LIB: OnceLock<Arc<Local>> = OnceLock::new();

pub fn open(dir: &Path) -> Result<Arc<Local>, String> {
    let l = Arc::new(Local::open(&dir.join("local.db")).map_err(err)?);
    Ok(LIB.get_or_init(|| l).clone())
}

/// The picture of an own file, by its cover address.
pub fn cover(id: &str) -> Option<Vec<u8>> {
    if music_core::books::is_book(id) {
        return crate::books::cover(id);
    }
    LIB.get().filter(|_| id.starts_with("local:"))?.cover(id)
}

/// `http://cover.localhost/<id>?s=<pixels>`: a cover for the page, made small. Nothing else can be read through it.
pub fn serve(uri: &str) -> tauri::http::Response<Vec<u8>> {
    let made = url::Url::parse(uri).ok().and_then(|u| {
        let size = u.query_pairs().find(|q| q.0 == "s").and_then(|q| q.1.parse::<u32>().ok()).unwrap_or(240).clamp(32, 1280);
        let img = image::load_from_memory(&cover(u.path().trim_start_matches('/'))?).ok()?;
        let side = img.width().min(img.height());
        let img = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side);
        let img = if side > size { img.resize_exact(size, size, image::imageops::FilterType::Triangle) } else { img };
        let mut out = std::io::Cursor::new(Vec::new());
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88).encode_image(&img.to_rgb8()).ok()?;
        Some(out.into_inner())
    });
    let r = tauri::http::Response::builder();
    match made {
        Some(b) => r.header("content-type", "image/jpeg").header("cache-control", "max-age=600").body(b),
        None => r.status(404).body(vec![]),
    }
    .unwrap_or_default()
}

/// Scan in the background and tell the page how far it is. Quick when nothing changed.
pub fn scan(app: &AppHandle) {
    let (app, l) = (app.clone(), app.state::<crate::AppState>().local.clone());
    if l.roots().map_or(true, |r| r.is_empty()) {
        let _ = app.emit_to(crate::MAIN, "local-changed", l.status());
        return;
    }
    tauri::async_runtime::spawn(async move {
        let work = l.clone();
        let mut job = tauri::async_runtime::spawn_blocking(move || work.scan());
        loop {
            tokio::select! {
                _ = &mut job => break,
                _ = tokio::time::sleep(Duration::from_millis(400)) => { let _ = app.emit_to(crate::MAIN, "local-changed", l.status()); }
            }
        }
        let _ = app.emit_to(crate::MAIN, "local-changed", l.status());
    });
}

/// Windows' own "choose a folder" window.
fn choose(owner: isize) -> Option<PathBuf> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let pick = || -> windows::core::Result<PathBuf> {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            d.SetOptions(d.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
            d.SetTitle(windows::core::w!("Choose a music folder"))?;
            d.Show(Some(HWND(owner as *mut _)))?;
            let name = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = name.to_string().map(PathBuf::from);
            CoTaskMemFree(Some(name.0 as *const _));
            path.map_err(|_| windows::core::Error::empty())
        };
        let r = pick().ok();
        if com.is_ok() {
            CoUninitialize();
        }
        r
    }
}

#[tauri::command]
pub fn local_status(st: St) -> Status {
    st.local.status()
}
#[tauri::command]
pub fn local_scan(app: AppHandle) {
    scan(&app);
}
/// `path`: a suggested folder; without one, ask. False when the user chose nothing.
#[tauri::command]
pub async fn local_add_folder(app: AppHandle, st: St<'_>, path: Option<String>) -> Result<bool, String> {
    let picked = match path {
        Some(p) => Some(PathBuf::from(p)),
        None => {
            let owner = app.get_webview_window(crate::MAIN).and_then(|w| w.hwnd().ok()).map_or(0, |h| h.0 as isize);
            tauri::async_runtime::spawn_blocking(move || choose(owner)).await.map_err(err)?
        }
    };
    let Some(p) = picked else { return Ok(false) };
    st.local.add_root(&p).map_err(|_| "This folder cannot be opened.".to_string())?;
    scan(&app);
    Ok(true)
}
#[tauri::command]
pub fn local_remove_folder(app: AppHandle, st: St, path: String) -> Result<(), String> {
    st.local.remove_root(Path::new(&path)).map_err(err)?;
    let _ = app.emit_to(crate::MAIN, "local-changed", st.local.status());
    Ok(())
}
/// The Windows music folder, when there is something in it to offer.
#[tauri::command]
pub fn local_suggestion() -> Option<String> {
    let p = PathBuf::from(std::env::var_os("USERPROFILE")?).join("Music");
    std::fs::read_dir(&p).ok()?.flatten().any(|e| !e.file_name().to_string_lossy().eq_ignore_ascii_case("desktop.ini")).then(|| p.to_string_lossy().into_owned())
}

#[tauri::command]
pub async fn local_albums(st: St<'_>) -> Result<Vec<AlbumMeta>, String> {
    Ok(st.local.albums())
}
#[tauri::command]
pub async fn local_artists(st: St<'_>) -> Result<Vec<ArtistMeta>, String> {
    Ok(st.local.artists())
}
#[tauri::command]
pub async fn local_tracks(st: St<'_>) -> Result<Vec<TrackMeta>, String> {
    Ok(st.local.tracks())
}
#[tauri::command]
pub async fn local_liked(st: St<'_>) -> Result<Vec<TrackMeta>, String> {
    st.local.liked().map_err(err)
}
#[tauri::command]
pub async fn local_folder(st: St<'_>, path: Option<String>) -> Result<FolderView, String> {
    st.local.folder(path.as_deref()).map_err(err)
}
#[tauri::command]
pub async fn local_below(st: St<'_>, path: String) -> Result<Vec<TrackMeta>, String> {
    Ok(st.local.below(&path))
}
#[tauri::command]
pub async fn local_search(st: St<'_>, query: String) -> Result<SearchResults, String> {
    Ok(st.local.search(&query, 20))
}
#[tauri::command]
pub async fn local_lists(st: St<'_>) -> Result<Vec<PlaylistMeta>, String> {
    st.local.lists().map_err(err)
}
#[tauri::command]
pub async fn local_list_create(st: St<'_>, title: String) -> Result<String, String> {
    if title.trim().is_empty() {
        return Err("Give the playlist a name.".into());
    }
    st.local.create_list(&title).map_err(err)
}
/// Show the file in Explorer.
#[tauri::command]
pub fn local_reveal(st: St, id: String) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let p = st.local.path(&id).filter(|p| p.is_file()).ok_or("This file is not there any more.")?;
    std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", p.display())).spawn().map_err(err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_covers_of_own_files_are_served() {
        for u in ["http://cover.localhost/C:/Windows/win.ini", "http://cover.localhost/../../x", "http://cover.localhost/local:cover:0000000000000000", "nonsense"] {
            assert_eq!(serve(u).status(), 404, "{u}");
        }
    }
}
