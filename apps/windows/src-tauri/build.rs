use std::path::{Path, PathBuf};

fn main() {
    // libmpv location: MPV_LIB_DIR, else the gitignored provisioning folder.
    let dir = std::env::var("MPV_LIB_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../vendor/libmpv"));
    println!("cargo:rerun-if-env-changed=MPV_LIB_DIR");
    println!("cargo:rerun-if-changed={}", dir.display());
    println!("cargo:rustc-link-search=native={}", dir.display());

    // Put libmpv-2.dll next to the produced exe (OUT_DIR = target/<profile>/build/<pkg>/out).
    let dll = dir.join("libmpv-2.dll");
    if let Ok(out) = std::env::var("OUT_DIR") {
        if let Some(profile_dir) = Path::new(&out).ancestors().find(|a| a.file_name().is_some_and(|n| n == "build")).and_then(|b| b.parent()) {
            if dll.exists() {
                for sub in ["", "deps"] {
                    let _ = std::fs::copy(&dll, profile_dir.join(sub).join("libmpv-2.dll"));
                }
            } else {
                println!("cargo:warning=libmpv-2.dll not found in {}; see docs/decisions.md", dir.display());
            }
        }
    }
    // Every app command is denied to every window unless the capability grants `allow-<name>`
    // (capabilities/default.json). Keep this list equal to `generate_handler!` (a unit test checks it).
    const COMMANDS: &[&str] = &[
            "player_state",
            "player_queue",
            "play_tracks",
            "play_single",
            "transport",
            "seek",
            "set_volume",
            "set_shuffle",
            "set_repeat",
            "queue_select",
            "queue_remove",
            "queue_play_next",
            "queue_add",
            "queue_clear",
            "library_liked",
            "library_playlists",
            "library_playlist",
            "library_history",
            "auth_state",
            "import_cookies",
            "sign_in_google",
            "sign_out",
            "cache_info",
            "set_cache_cap_mb",
            "clear_cache",
            "ui_state_get",
            "ui_state_set",
            "search_local",
            "search_remote",
            "search_suggest",
            "search_commit",
            "search_history",
            "home_recommendations", "home_feed", "account_channels", "account_choose", "books_status", "books_sign_in", "books_sign_out", "books_refresh", "books_all", "book_view", "book_play", "book_go", "back_to_music", "book_speed", "book_set_speed", "book_sleep", "book_sleeping", "book_finished", "book_download", "book_remove", "local_status", "local_scan", "local_add_folder", "local_remove_folder", "local_suggestion", "local_albums", "local_artists", "local_tracks", "local_liked", "local_folder", "local_below", "local_search", "local_lists", "local_list_create", "local_reveal", "video_colors",
            "track_lyrics",
            "track_lyrics_timed",
            "video_probe",
            "prepare_track",
            "video_open",
            "video_quality",
            "video_rect",
            "video_close",
            "video_status",
            "mini_open",
            "mini_close",
            "mini_expand",
            "audio_fx_get",
            "audio_fx_set",
            "audio_devices",
            "mood_list",
            "mood_page",
            "saved_artists_list",
            "artist_is_saved",
            "artist_set_saved",
            "playlist_description",
            "playlist_prepare",
            "search_history_remove",
            "search_history_clear",
            "library_albums",
            "liked_ids",
            "set_liked",
            "set_album_saved",
            "album_view",
            "track_meta",
            "artist_view",
            "playlist_create",
            "playlist_rename",
            "playlist_delete",
            "playlist_add",
            "playlist_remove",
            "playlist_move",
            "queue_move",
            "home_recent",
            "settings_get",
            "settings_set",
            "stats_query",
            "stats_clear",
            "stats_export",
            "on_repeat_tracks",
            "discord_status",
            "link_parse",
            "link_public",
            "take_pending_link",
            "art_palette",
            "update_state",
            "update_check",
            "update_download",
            "update_cancel",
            "update_install",
            "update_token_set",
            "update_token_clear",
            "update_settings_get",
            "update_settings_set",
            "queue_clear_upcoming",
    ];
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)))
        .expect("tauri build");
}
