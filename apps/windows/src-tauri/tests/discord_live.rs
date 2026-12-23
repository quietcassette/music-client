//! Live Discord IPC check (spec 32.8: needs a running Discord desktop client). Ignored by default.
//! `MUSIC_DISCORD_APP_ID=<your application id> cargo test -p music-windows --test discord_live -- --ignored --nocapture`
//! Watch your Discord profile while it runs: Listening activity -> cleared as soon as it is paused.

use music_windows::discord::{spawn, Input, Play, RpcStatus, TrackInfo};
use std::time::{Duration, Instant};

fn input(seq: u64, play: Play, pos: u64) -> Option<Input> {
    Some(Input {
        seq,
        entry_id: 1,
        track: TrackInfo {
            video_id: "dQw4w9WgXcQ".into(),
            title: "Live test track".into(),
            artist: "Test Artist".into(),
            album: Some("Test Album".into()),
            cover_url: Some("https://lh3.googleusercontent.com/placeholder=w120-h120".into()),
            duration_ms: Some(200_000),
        },
        play,
        position_ms: pos,
    })
}

fn wait(h: &music_windows::discord::DiscordHandle, want: RpcStatus, secs: u64) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if h.status() == want {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[test]
#[ignore]
fn publish_pause_clear_against_real_discord() {
    let id = std::env::var("MUSIC_DISCORD_APP_ID").expect("set MUSIC_DISCORD_APP_ID");
    let h = spawn(id, true, |s| println!("status -> {}", s.label()));
    assert!(wait(&h, RpcStatus::Connected, 15), "did not connect to Discord (is it running?)");
    h.state(1, input(1, Play::Playing, 30_000));
    std::thread::sleep(Duration::from_secs(6));
    h.state(2, input(2, Play::Paused, 45_000));
    std::thread::sleep(Duration::from_secs(6));
    h.state(3, None);
    std::thread::sleep(Duration::from_secs(3));
    h.set_enabled(false);
    assert!(wait(&h, RpcStatus::Disabled, 5));
    h.shutdown();
}
