# Marlow

A light, native music player for YouTube Music on Windows and Android. One shared core in Rust, no Electron.

> Not made by, connected with or endorsed by Google or YouTube. It plays through your own account, and YouTube can change things that stop it working at any time. Use it at your own risk and within the terms that apply to you.

Up to version 0.3.6 this app was called "Music". Installed copies update to the new name by themselves; the files beginning with `Music_` in a release are the same ones, for those copies only.

## What it does

- Search, Home with recommendations, library, playlists, albums, artists, liked songs, moods
- Similar songs follow what you play
- Synced lyrics, in a side panel or beside the artwork in Theater
- Audiobooks from your own [Audiobookshelf](https://www.audiobookshelf.org) server: chapters, downloads, speed, sleep timer, and the same place on every device. Your music waits where it was while a book plays
- Your own music files: albums, artists, folders and playlists, sorted by their tags or folders (MP3, FLAC, M4A, AAC, Ogg, Opus, WAV)
- Music videos inside the app, in step with sound and lyrics
- Equalizer, loudness, speed and pitch, gapless playback, output device
- Listening statistics and a yearly recap, kept on your PC only
- Media keys, tray, mini player, keyboard shortcuts, Discord Rich Presence
- No telemetry, no ads SDK, no server of its own

## Install (Windows 10 and 11, 64-bit)

1. Download `Marlow_<version>_x64-setup.exe` from the latest release.
2. Run it. It installs for your user only and needs no administrator rights. The installer is not signed, so SmartScreen may warn. To check the file, compare it with the `.sha256` beside it:
   ```powershell
   (Get-FileHash .\Marlow_<version>_x64-setup.exe -Algorithm SHA256).Hash.ToLower()
   ```
3. Open **Settings > Account** and sign in with Google.

Most official songs need a signed-in account with YouTube Premium. Without one, only part of the catalogue plays.

**Updates.** The app asks GitHub for the latest release once a day (Settings > Updates, can be switched off) and shows a line when there is one. It downloads and installs only when you click, and checks the file against its published SHA-256 first.

## Install (Android 9 or later, 64-bit ARM)

1. Download `Marlow_<version>_android.apk` from the latest release on the phone and open it. Android asks once whether this source may install apps.
2. Open **Settings** in the app and sign in with Google.

After that the app looks for new versions itself, once a day when you open it (Settings > Updates, can be switched off). It downloads and installs only when you tap, checks the SHA-256 of the file, and Android asks you before it installs.

## Audiobooks

Open **Audiobooks** (**Books** on Android) and sign in with the address of your Audiobookshelf server, your name and your password. Without `http://` or `https://` in front, an unencrypted connection is only used by itself inside your own network. A server on the internet without encryption is named as such, and used only if you say so.

## Your data

Sign-in happens on Google's own page in a temporary window. Only the YouTube Music session is kept, encrypted for your Windows user (DPAPI; Android Keystore on Android). It is sent to YouTube and nowhere else. History, statistics and settings are in a local database. For audiobooks the app talks to the server you name and to nobody else about them; the password is used once and not kept, the keys the server gives out are encrypted like the session. Lyrics come from LRCLIB when YouTube has none in time with the song (can be switched off); that request contains the song's title, artist, album and length. To play songs, the app also reads two public lists on GitHub. Discord gets the song you play only while Rich Presence is on.

## Build

Needed: Rust (stable, MSVC), Node.js, `cargo install tauri-cli --locked`, and libmpv, which is not in the repository:

1. Take an `mpv-dev-x86_64-*.7z` from the [mpv-winbuild-cmake releases](https://github.com/shinchiro/mpv-winbuild-cmake/releases) and put `libmpv-2.dll` into `apps/windows/vendor/libmpv/`.
2. Make the import library there: write `mpv.def` with the line `LIBRARY libmpv-2.dll`, the line `EXPORTS` and the exported names (`dumpbin /exports libmpv-2.dll`), then run `lib /def:mpv.def /machine:x64 /out:mpv.lib`.

```powershell
cd apps/windows
npm ci
cargo tauri build --bundles nsis
```

The installer is written to `target/release/bundle/nsis/`. Tests: after `npm run build`, `cargo test` with `apps/windows/vendor/libmpv` on `PATH`; they do not use the network.

**If you publish your own version:** set your repository in `DEFAULT_REPO` (`apps/windows/src-tauri/src/update_cmds.rs`) and `REPO` (`apps/android/app/src/main/kotlin/dev/music/client/Updates.kt`) and your own Discord application in `APP_ID` (`apps/windows/src-tauri/src/discord.rs`).

## Android

`apps/android` has the same look and most of the features of the Windows app: search, Home, library, similar songs, synced lyrics, music videos, your own files, audiobooks and Android Auto. Covers and lyrics of own files are read from inside the files there; pictures and `.lrc` files beside them are not visible to the app. It lacks the statistics, equalizer and mini player. It is new and has been checked on a PC only, not on a phone yet. Android 9 or later, 64-bit ARM.

### Android Auto

Home, Library, Audiobooks and Local files, search and voice. Android Auto hides apps that do not come from the Play Store until you allow them, once:

1. On the phone open the settings of Android Auto and tap **Version** at the bottom, then tap the version text about ten times until it offers the developer settings.
2. Three dots at the top right, **Developer settings**, turn on **Unknown sources**. This is not the same as Android's permission to install unknown apps.
3. Disconnect the phone from the car and connect it again. If Marlow is still missing, look under **Customize launcher** in the settings of Android Auto.

On GrapheneOS, Android Auto comes from its own App Store and needs the permissions described in the [GrapheneOS usage guide](https://grapheneos.org/usage#android-auto).

It has been opened on a real phone with the car screen for PCs, not in a real car yet.

Needed: Android SDK with NDK 27, JDK 21 or later, `rustup target add aarch64-linux-android`, `cargo install cargo-ndk`, and `libclang` (`LIBCLANG_PATH`). With `ANDROID_NDK_HOME` and `JAVA_HOME` set:

```bash
bash apps/android/scripts/build-rust.sh release
cd apps/android && ./gradlew :app:assembleRelease
```

## Layout

| Folder | |
|---|---|
| `crates/core` | Shared core: YouTube Music, account, database, queue, search, recommendations |
| `apps/windows` | Svelte interface, and the Rust backend in `src-tauri` |
| `apps/android`, `crates/android-ffi` | Kotlin app and its bridge to the core |
| `third_party/rustypipe` | RustyPipe with changes |

Some comments point to development notes that are not part of this repository.

## License

GPL-3.0, see [LICENSE](LICENSE). Parts of the interface come from [Limusic](https://github.com/SimoHypers/limusic); the core builds on [RustyPipe](https://codeberg.org/ThetaDev/rustypipe). Everything used is listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
