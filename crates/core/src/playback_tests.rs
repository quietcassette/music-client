//! Offline tests for Milestone 3: queue, expiry, format selection, recovery, pre-resolution, tokens.

use crate::client_policy::*;
use crate::clock::*;
use crate::db::Db;
use crate::domain::TrackMeta;
use crate::models::{QualityPreset as Q, QueueEntryId, RepeatMode};
use crate::potoken::*;
use crate::queue::*;
use crate::recovery::*;
use crate::resolver::*;
use crate::service::Session;
use crate::stream::*;
use std::sync::{Arc, Mutex};

fn tr(id: &str) -> TrackMeta {
    TrackMeta { id: id.into(), title: id.into(), duration_s: Some(200), artist_name: "A".into(), artist_id: None,
        album_id: None, album_title: None, cover_url: None }
}
fn tracks(ids: &[&str]) -> Vec<TrackMeta> { ids.iter().map(|i| tr(i)).collect() }
fn q(ids: &[&str]) -> Queue {
    let mut q = Queue::new(Rng::new(42));
    q.load_context(tracks(ids), 0, PlaybackContext::Playlist("PL".into())).unwrap();
    q
}
fn cur(q: &Queue) -> String { q.current_entry().unwrap().track.id.clone() }
fn order(q: &Queue) -> Vec<String> { q.active_entries().iter().map(|e| e.track.id.clone()).collect() }
fn orig(q: &Queue) -> Vec<String> { q.original_entries().iter().map(|e| e.track.id.clone()).collect() }

// ---- queue ----------------------------------------------------------------------

#[test]
fn empty_queue_is_safe() {
    let mut q = Queue::new(Rng::new(1));
    assert_eq!(q.next(), Advance::Empty);
    assert_eq!(q.on_track_ended(), Advance::Empty);
    assert_eq!(q.previous(0), PreviousAction::Nothing);
    assert_eq!(q.peek_next(), None);
    q.set_shuffle(true);
    q.set_repeat(RepeatMode::All);
    assert_eq!(q.on_track_ended(), Advance::Empty);
}

#[test]
fn single_entry_modes() {
    let mut s = q(&["a"]);
    assert_eq!(s.on_track_ended(), Advance::Ended);
    assert!(s.ended());
    assert_eq!(cur(&s), "a", "metadata preserved at end");
    let mut s = q(&["a"]);
    s.set_repeat(RepeatMode::All);
    assert!(matches!(s.on_track_ended(), Advance::Play(_)));
    assert_eq!(cur(&s), "a");
    assert_eq!(s.previous(0), PreviousAction::SeekToStart);
}

#[test]
fn repeat_off_stops_at_end_and_all_wraps() {
    let mut s = q(&["a", "b"]);
    assert!(matches!(s.on_track_ended(), Advance::Play(_)));
    assert_eq!(s.on_track_ended(), Advance::Ended);
    s.set_repeat(RepeatMode::All);
    s.select(s.active_ids()[1]);
    assert!(matches!(s.on_track_ended(), Advance::Play(_)));
    assert_eq!(cur(&s), "a");
}

#[test]
fn repeat_one_natural_vs_manual() {
    let mut s = q(&["a", "b"]);
    s.set_repeat(RepeatMode::One);
    let id = s.current_id().unwrap();
    assert_eq!(s.on_track_ended(), Advance::Play(id));
    assert_eq!(s.peek_next(), Some(id));
    assert!(matches!(s.next(), Advance::Play(n) if n != id));
    assert_eq!(cur(&s), "b");
}

#[test]
fn duplicate_tracks_are_distinct_entries() {
    let mut s = q(&["a", "a", "a"]);
    let ids = s.active_ids();
    assert_eq!(ids.len(), 3);
    assert!(ids[0] != ids[1] && ids[1] != ids[2]);
    s.next();
    assert_eq!(s.current_id(), Some(ids[1]));
    s.remove(ids[0]);
    assert_eq!(s.len(), 2);
    assert_eq!(s.current_id(), Some(ids[1]));
}

#[test]
fn context_starts_at_selected_track_and_standalone_is_single() {
    let mut s = Queue::new(Rng::new(1));
    s.load_context(tracks(&["a", "b", "c"]), 1, PlaybackContext::Album("X".into())).unwrap();
    assert_eq!(cur(&s), "b");
    assert_eq!(s.len(), 3);
    assert!(s.load_context(tracks(&["a"]), 5, PlaybackContext::LikedSongs).is_err());
    s.play_single(tr("z"));
    assert_eq!(s.len(), 1);
    assert_eq!(s.context(), Some(&PlaybackContext::Standalone));
    assert_eq!(s.peek_next(), None, "no autoplay/radio");
    s.append_page(tracks(&["p1", "p2"]));
    assert_eq!(s.len(), 3);
}

#[test]
fn play_next_and_add_to_queue() {
    let mut s = q(&["a", "b"]);
    s.add_to_queue(tr("end"));
    s.play_next(tr("n1"));
    s.play_next(tr("n2"));
    assert_eq!(order(&s), ["a", "n2", "n1", "b", "end"]);
    assert_eq!(orig(&s), ["a", "n2", "n1", "b", "end"]);
}

#[test]
fn remove_current_cases() {
    let mut s = q(&["a", "b", "c"]);
    let g = s.playback_generation();
    let a = s.current_id().unwrap();
    assert!(matches!(s.remove(a), RemoveOutcome::CurrentRemoved(Advance::Play(_))));
    assert_eq!(cur(&s), "b");
    assert!(s.playback_generation() > g, "pending work for removed entry is invalidated");
    let c = s.active_ids()[1];
    s.select(c);
    assert!(matches!(s.remove(c), RemoveOutcome::CurrentRemoved(Advance::Ended)));
    assert_eq!(s.current_id(), None);
    let mut s = q(&["a", "b"]);
    s.set_repeat(RepeatMode::All);
    let b = s.active_ids()[1];
    s.select(b);
    assert!(matches!(s.remove(b), RemoveOutcome::CurrentRemoved(Advance::Play(_))));
    assert_eq!(cur(&s), "a");
    assert_eq!(s.remove(QueueEntryId(999)), RemoveOutcome::NotFound);
}

#[test]
fn clear_upcoming_keeps_current_and_history() {
    let mut s = q(&["a", "b", "c", "d", "c"]);
    let b = s.active_ids()[1];
    s.select(b);
    let g = s.playback_generation();
    assert_eq!(s.clear_upcoming(), 3);
    assert_eq!(order(&s), ["a", "b"]);
    assert_eq!(orig(&s), ["a", "b"]);
    assert_eq!(cur(&s), "b");
    assert_eq!(s.playback_generation(), g, "current playback is not restarted");
    assert_eq!(s.clear_upcoming(), 0);
    // shuffled: upcoming is relative to the shuffled order, history kept
    let mut s = q(&["a", "b", "c", "d"]);
    s.set_shuffle(true);
    assert_eq!(s.clear_upcoming(), 3);
    assert_eq!(s.len(), 1);
    // no current entry: behaves like clear
    let mut s = q(&["a", "b"]);
    s.clear();
    assert_eq!(s.clear_upcoming(), 0);
}

#[test]
fn clear_and_reorder() {
    let mut s = q(&["a", "b", "c", "d"]);
    let d = s.active_ids()[3];
    assert!(s.move_entry(d, 0));
    assert_eq!(order(&s), ["d", "a", "b", "c"]);
    assert_eq!(cur(&s), "a", "current follows identity");
    assert_eq!(orig(&s), order(&s));
    s.move_entry(d, 99);
    assert_eq!(order(&s), ["a", "b", "c", "d"]);
    s.clear();
    assert!(s.is_empty());
    assert_eq!(s.current_id(), None);
}

#[test]
fn previous_rule_boundaries() {
    let mut s = q(&["a", "b"]);
    s.next();
    assert_eq!(s.previous(3001), PreviousAction::SeekToStart);
    assert_eq!(cur(&s), "b");
    assert!(matches!(s.previous(3000), PreviousAction::Play(_)));
    assert_eq!(cur(&s), "a");
    assert_eq!(s.previous(100), PreviousAction::SeekToStart, "first entry: no wrap");
    assert_eq!(cur(&s), "a");
    s.set_repeat(RepeatMode::All);
    assert!(matches!(s.previous(100), PreviousAction::Play(_)));
    assert_eq!(cur(&s), "b");
    let mut s = q(&["a", "b"]);
    s.next();
    assert!(matches!(s.previous(0), PreviousAction::Play(_)));
}

#[test]
fn shuffle_pins_current_keeps_original_and_restores() {
    let ids: Vec<String> = (0..30).map(|i| format!("t{i}")).collect();
    let refs: Vec<&str> = ids.iter().map(|s| s.as_str()).collect();
    let mut s = Queue::new(Rng::new(7));
    s.load_context(tracks(&refs), 5, PlaybackContext::Playlist("p".into())).unwrap();
    let before = orig(&s);
    let cur_id = s.current_id().unwrap();
    s.set_shuffle(true);
    assert_eq!(s.active_ids()[0], cur_id, "current pinned at 0");
    assert_eq!(s.current_index(), Some(0));
    assert_eq!(orig(&s), before);
    assert_ne!(order(&s), before);
    let mut sorted = order(&s);
    sorted.sort();
    let mut b2 = before.clone();
    b2.sort();
    assert_eq!(sorted, b2, "permutation");
    let gen = s.playback_generation();
    s.set_shuffle(false);
    assert_eq!(order(&s), before);
    assert_eq!(s.current_id(), Some(cur_id));
    assert_eq!(s.playback_generation(), gen, "no playback restart");
}

#[test]
fn shuffle_is_deterministic_per_seed() {
    let run = |seed| {
        let mut s = Queue::new(Rng::new(seed));
        s.load_context(tracks(&["a", "b", "c", "d", "e", "f"]), 0, PlaybackContext::LikedSongs).unwrap();
        s.set_shuffle(true);
        order(&s)
    };
    assert_eq!(run(5), run(5));
    assert!((1..20).any(|k| run(k) != run(5)));
}

#[test]
fn shuffle_avoids_immediate_repeat_of_same_track_but_keeps_duplicates() {
    for seed in 0..50 {
        let mut s = Queue::new(Rng::new(seed));
        s.load_context(tracks(&["a", "a", "b", "c"]), 0, PlaybackContext::LikedSongs).unwrap();
        s.set_shuffle(true);
        assert_eq!(order(&s).iter().filter(|t| *t == "a").count(), 2, "duplicate kept");
        assert_ne!(order(&s)[1], "a", "seed {seed}: seam repeat");
    }
}

#[test]
fn edits_while_shuffled_survive_unshuffle() {
    let mut s = q(&["a", "b", "c", "d"]);
    s.set_shuffle(true);
    let removed = s.active_ids().into_iter().find(|i| Some(*i) != s.current_id()).unwrap();
    let removed_track = s.entry(removed).unwrap().track.id.clone();
    s.remove(removed);
    s.add_to_queue(tr("new"));
    s.play_next(tr("pn"));
    assert_eq!(order(&s)[1], "pn");
    s.set_shuffle(false);
    let o = order(&s);
    assert!(!o.contains(&removed_track), "removed entry not resurrected");
    assert!(o.contains(&"new".to_string()) && o.contains(&"pn".to_string()));
    assert_eq!(o.len(), 5);
}

#[test]
fn queue_generation_and_peek_next() {
    let mut s = q(&["a", "b"]);
    let g = s.queue_generation();
    s.add_to_queue(tr("c"));
    assert!(s.queue_generation() > g);
    let b = s.active_ids()[1];
    assert_eq!(s.peek_next(), Some(b));
}

// ---- persistence -------------------------------------------------------------------

#[test]
fn session_roundtrip_keeps_shuffled_order_and_starts_paused() {
    let db = Db::open_in_memory().unwrap();
    let mut s = q(&["a", "b", "c", "d", "e"]);
    s.set_shuffle(true);
    s.set_repeat(RepeatMode::All);
    s.next();
    s.set_position_ms(12_345);
    s.set_volume(40);
    save_session(&db, &s).unwrap();
    let r = load_session(&db, Rng::new(999)).unwrap().unwrap();
    assert!(r.start_paused);
    let mut r = r.queue;
    assert_eq!(order(&r), order(&s), "no silent reshuffle");
    assert_eq!(orig(&r), orig(&s));
    assert_eq!(r.current_id(), s.current_id());
    assert_eq!(r.position_ms(), 12_345);
    assert_eq!(r.volume(), 40);
    assert!(r.shuffle());
    assert_eq!(r.repeat(), RepeatMode::All);
    assert_eq!(r.context(), s.context());
    let new = r.add_to_queue(tr("x"));
    assert!(s.original_entries().iter().all(|e| e.id != new.0), "ids stay unique after restore");
}

#[test]
fn snapshot_has_no_urls_and_corrupt_blob_is_ignored() {
    let db = Db::open_in_memory().unwrap();
    save_session(&db, &q(&["a"])).unwrap();
    let raw = db.load_playback_session(SESSION_SLOT).unwrap().unwrap();
    assert!(!raw.contains("googlevideo") && !raw.contains("http"));
    db.save_playback_session(SESSION_SLOT, "{not json").unwrap();
    assert!(load_session(&db, Rng::new(1)).unwrap().is_none());
    assert!(load_session(&Db::open_in_memory().unwrap(), Rng::new(1)).unwrap().is_none());
}

#[test]
fn restore_repairs_inconsistent_snapshot() {
    let mut snap = q(&["a", "b", "c"]).snapshot();
    snap.active = vec![3, 3, 99, 1];
    snap.current = Some(77);
    let r = Queue::from_snapshot(snap, Rng::new(1));
    let a = r.active_ids().iter().map(|i| i.0).collect::<Vec<_>>();
    assert_eq!(a, vec![3, 1, 2]);
    assert_eq!(r.current_id(), None);
}

#[test]
fn checkpoint_throttle() {
    let clock = ManualClock::new(1_000_000);
    let mut c = Checkpointer::new(15_000);
    assert!(c.should_write(PersistEvent::PositionTick, &clock));
    clock.advance_ms(1000);
    assert!(!c.should_write(PersistEvent::PositionTick, &clock));
    assert!(c.should_write(PersistEvent::Pause, &clock), "important events always write");
    clock.advance_ms(14_000);
    assert!(!c.should_write(PersistEvent::PositionTick, &clock));
    clock.advance_ms(1_000);
    assert!(c.should_write(PersistEvent::PositionTick, &clock));
}

// ---- expiry -----------------------------------------------------------------------

const BASE: &str = "https://rr1---sn-abc.googlevideo.com/videoplayback?id=1&itag=251";

#[test]
fn expiry_parsing() {
    assert_eq!(parse_expiry(&format!("{BASE}&expire=1800000000&x=1")), Expiry::At(1_800_000_000));
    assert_eq!(parse_expiry(BASE), Expiry::Missing);
    assert_eq!(parse_expiry(&format!("{BASE}&expire=abc")), Expiry::Malformed);
    assert_eq!(parse_expiry(&format!("{BASE}&expire=")), Expiry::Malformed);
    assert_eq!(parse_expiry(&format!("{BASE}&expire=-5")), Expiry::Malformed);
    assert_eq!(parse_expiry(&format!("{BASE}&expire=1800000000000")), Expiry::Malformed, "ms rejected");
    assert_eq!(parse_expiry(&format!("{BASE}&expire=5")), Expiry::Malformed);
    assert_eq!(parse_expiry("https://example.com/v?expire=1800000000"), Expiry::UnexpectedHost);
    assert_eq!(parse_expiry("https://evilgooglevideo.com/v?expire=1800000000"), Expiry::UnexpectedHost);
    assert_eq!(parse_expiry("not a url"), Expiry::InvalidUrl);
    assert_eq!(parse_expiry(""), Expiry::InvalidUrl);
    assert_eq!(parse_expiry("ftp://a.googlevideo.com/x?expire=1800000000"), Expiry::InvalidUrl);
    assert_eq!(parse_expiry(&format!("{BASE}&notexpire=1800000000")), Expiry::Missing, "no substring matching");
}

#[test]
fn freshness_with_margin() {
    assert_eq!(freshness(Some(10_000), 1_000, 120), Freshness::Fresh);
    assert_eq!(freshness(Some(1_100), 1_000, 120), Freshness::Stale, "nearly expired");
    assert_eq!(freshness(Some(900), 1_000, 120), Freshness::Stale, "expired");
    assert_eq!(freshness(None, 1_000, 120), Freshness::Unknown);
}

fn raw(itag: u32, codec: Option<AudioCodecKind>, kbps: u32, url_suffix: &str) -> RawAudioStream {
    RawAudioStream {
        url: format!("{BASE}&itag_x={itag}{url_suffix}"), itag, bitrate_bps: kbps * 1000, average_bitrate_bps: kbps * 1000,
        content_length: Some(1_000_000), duration_ms: Some(200_000),
        mime: "audio/x".into(),
        container: if codec == Some(AudioCodecKind::Opus) { Container::WebM } else { Container::M4a },
        codec, loudness_db: None, is_original: true, drm: false,
    }
}
use AudioCodecKind::{Aac, Opus};
fn set() -> Vec<RawAudioStream> {
    vec![raw(139, Some(Aac), 48, ""), raw(249, Some(Opus), 50, ""), raw(250, Some(Opus), 70, ""),
         raw(140, Some(Aac), 129, ""), raw(251, Some(Opus), 135, ""), raw(141, Some(Aac), 256, ""), raw(774, Some(Opus), 256, "")]
}
fn pick(s: &[RawAudioStream], p: Q, sup: CodecSupport) -> u32 { select_format(s, p, sup, None).unwrap().itag }

#[test]
fn descriptor_expiry_uses_earliest_and_refresh_rules() {
    let clock = ManualClock::new(1_000_000 * 1000);
    let s = raw(251, Some(Opus), 130, "&expire=1000500");
    let src = build_source("vid", &s, PlayerClient::Tv, Some(1_000_400), &clock).unwrap();
    assert_eq!(src.descriptor().expires_at, Some(1_000_400));
    assert!(!src.needs_refresh(&clock));
    clock.advance_ms(300_000);
    assert!(src.needs_refresh(&clock), "within margin of expiry");
    let u = raw(251, Some(Opus), 130, "");
    let src = build_source("vid", &u, PlayerClient::Tv, None, &clock).unwrap();
    assert_eq!(src.descriptor().expires_at, None);
    assert!(!src.needs_refresh(&clock));
    clock.advance_ms(31 * 60 * 1000);
    assert!(src.needs_refresh(&clock));
    assert_eq!(src.descriptor().cache_key, "vid:251:WebM:Opus");
    assert!(!format!("{src:?}").contains("googlevideo"), "url redacted in Debug");
}

// ---- formats ----------------------------------------------------------------------

#[test]
fn format_ranking_presets() {
    let all = CodecSupport::default();
    let s = set();
    assert_eq!(pick(&s, Q::Maximum, all), 774);
    let no774: Vec<_> = s.iter().filter(|x| x.itag != 774).cloned().collect();
    assert_eq!(pick(&no774, Q::Maximum, all), 251);
    let no251: Vec<_> = no774.iter().filter(|x| x.itag != 251).cloned().collect();
    assert_eq!(pick(&no251, Q::Maximum, all), 141, "missing preferred itag -> next");
    assert_eq!(pick(&s, Q::High, all), 251, "<=160k ceiling");
    assert_eq!(pick(&s, Q::Normal, all), 140, "<=128k + slack");
    assert_eq!(pick(&s, Q::DataSaver, all), 249, "<=64k, Opus over AAC at similar rate");
}

#[test]
fn format_codec_fallbacks_and_unavailable() {
    let s = set();
    let aac_only = CodecSupport { opus: false, aac: true };
    assert_eq!(pick(&s, Q::Maximum, aac_only), 141);
    assert_eq!(pick(&s, Q::DataSaver, aac_only), 139);
    let none = CodecSupport { opus: false, aac: false };
    assert!(select_format(&s, Q::Maximum, none, None).is_err());
    let unsupported = vec![raw(380, None, 384, "")];
    assert!(select_format(&unsupported, Q::Maximum, CodecSupport::default(), None).is_err());
    let high_only = vec![raw(141, Some(Aac), 256, ""), raw(774, Some(Opus), 256, "")];
    assert_eq!(pick(&high_only, Q::DataSaver, CodecSupport::default()), 774, "lowest available, nothing manufactured");
    let mut d = set();
    d.iter_mut().find(|x| x.itag == 774).unwrap().drm = true;
    assert_eq!(pick(&d, Q::Maximum, CodecSupport::default()), 251);
    let mut dub = set();
    dub.iter_mut().find(|x| x.itag == 774).unwrap().is_original = false;
    assert_eq!(pick(&dub, Q::Maximum, CodecSupport::default()), 251);
}

#[test]
fn format_selection_is_deterministic_and_preference_retained() {
    let s = set();
    let mut r = s.clone();
    r.reverse();
    for p in [Q::DataSaver, Q::Normal, Q::High, Q::Maximum] {
        assert_eq!(pick(&s, p, CodecSupport::default()), pick(&r, p, CodecSupport::default()));
    }
    assert_eq!(select_format(&s, Q::Maximum, CodecSupport::default(), Some(140)).unwrap().itag, 140);
    assert_eq!(select_format(&s, Q::DataSaver, CodecSupport::default(), Some(774)).unwrap().itag, 249, "preferred itag above ceiling ignored");
}

#[test]
fn quality_defaults_by_platform_and_network() {
    let w = QualityPrefs::defaults(Platform::Windows);
    assert_eq!(w.for_network(NetworkClass::Wifi), Q::Maximum);
    let a = QualityPrefs::defaults(Platform::Android);
    assert_eq!(a.for_network(NetworkClass::Wifi), Q::Maximum);
    assert_eq!(a.for_network(NetworkClass::Cellular), Q::High);
    let db = Db::open_in_memory().unwrap();
    assert_eq!(QualityPrefs::load(&db, Platform::Android).unwrap(), a);
    QualityPrefs { wifi: Q::Normal, cellular: Q::Maximum }.save(&db).unwrap();
    let l = QualityPrefs::load(&db, Platform::Android).unwrap();
    assert_eq!((l.wifi, l.cellular), (Q::Normal, Q::Maximum));
}

// ---- resolver / health -----------------------------------------------------------------

type Script = Box<dyn FnMut(&str, PlayerClient) -> Result<RawPlayer, FailureKind> + Send>;
struct Mock { f: Mutex<Script>, calls: Arc<Mutex<Vec<PlayerClient>>> }
impl PlayerSource for Mock {
    async fn fetch(&self, id: &str, c: PlayerClient, _a: bool) -> Result<RawPlayer, FailureKind> {
        self.calls.lock().unwrap().push(c);
        (self.f.lock().unwrap())(id, c)
    }
}
fn ok_player(c: PlayerClient) -> RawPlayer {
    RawPlayer { client: c, streams: set(), duration_ms: Some(200_000), valid_until: None }
}
type Calls = Arc<Mutex<Vec<PlayerClient>>>;
fn resolver(f: impl FnMut(&str, PlayerClient) -> Result<RawPlayer, FailureKind> + Send + 'static) -> (Arc<Resolver<Mock>>, Calls, ManualClock) {
    let clock = ManualClock::new(1_000_000_000);
    let calls: Calls = Arc::new(Mutex::new(vec![]));
    let m = Mock { f: Mutex::new(Box::new(f)), calls: calls.clone() };
    (Arc::new(Resolver::new(m, ClientPolicy { botguard_available: false }, Arc::new(clock.clone()))), calls, clock)
}
fn req() -> ResolveRequest { ResolveRequest::new("vid", false, Q::Maximum) }

#[test]
fn client_order_policy() {
    assert_eq!(ClientPolicy { botguard_available: false }.order(), [PlayerClient::Android, PlayerClient::Tv, PlayerClient::Ios]);
    assert_eq!(ClientPolicy { botguard_available: true }.order().last(), Some(&PlayerClient::Desktop));
    assert!(PlayerClient::Android.muxed_audio() && !PlayerClient::Ios.muxed_audio() && !PlayerClient::Tv.muxed_audio());
}

#[tokio::test]
async fn resolve_uses_first_client_and_builds_direct_source() {
    let (r, calls, _) = resolver(|_, c| Ok(ok_player(c)));
    let src = r.resolve(&req()).await.unwrap();
    assert_eq!(*calls.lock().unwrap(), [PlayerClient::Android]);
    assert!(matches!(src, ResolvedAudioSource::DirectUrl { .. }));
    assert_eq!(src.descriptor().itag, 774);
    assert_eq!(src.descriptor().client, PlayerClient::Android);
}

#[tokio::test]
async fn client_cooldown_activates_and_expires() {
    let (r, calls, clock) = resolver(|_, c| if c == PlayerClient::Android { Err(FailureKind::Http403) } else { Ok(ok_player(c)) });
    r.resolve(&req()).await.unwrap();
    assert!(r.health().is_available(PlayerClient::Android));
    r.resolve(&req()).await.unwrap();
    assert!(!r.health().is_available(PlayerClient::Android));
    calls.lock().unwrap().clear();
    r.resolve(&req()).await.unwrap();
    assert_eq!(*calls.lock().unwrap(), [PlayerClient::Tv], "Android skipped during cooldown");
    clock.advance_ms(15 * 60 * 1000 - 1);
    assert!(!r.health().is_available(PlayerClient::Android));
    clock.advance_ms(1);
    assert!(r.health().is_available(PlayerClient::Android));
}

#[tokio::test]
async fn network_failure_is_not_a_client_failure_and_stops_rotation() {
    let (r, calls, _) = resolver(|_, _| Err(FailureKind::Network));
    for _ in 0..5 {
        assert_eq!(r.resolve(&req()).await.unwrap_err().kind, FailureKind::Network);
    }
    assert_eq!(calls.lock().unwrap().len(), 5, "one call per resolve, no rotation");
    assert!(r.health().is_available(PlayerClient::Android));
}

#[tokio::test]
async fn access_restriction_does_not_rotate_clients() {
    let (r, calls, _) = resolver(|_, _| Err(FailureKind::AccessRestricted));
    assert_eq!(r.resolve(&req()).await.unwrap_err().kind, FailureKind::AccessRestricted);
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn verified_playback_resets_consecutive_failures() {
    let (r, _, _) = resolver(|_, c| if c == PlayerClient::Android { Err(FailureKind::Http403) } else { Ok(ok_player(c)) });
    r.resolve(&req()).await.unwrap();
    r.health().record_success(PlayerClient::Android);
    r.resolve(&req()).await.unwrap();
    assert!(r.health().is_available(PlayerClient::Android), "streak reset by confirmed playback");
    r.resolve(&req()).await.unwrap();
    assert!(!r.health().is_available(PlayerClient::Android));
}

// ---- pre-resolution -----------------------------------------------------------------------

#[test]
fn preresolve_trigger_rule() {
    assert!(!should_preresolve(0, None));
    assert!(!should_preresolve(100_000, Some(200_000)));
    assert!(should_preresolve(160_000, Some(200_000)), "80% = 160s, 180s left-20 mark");
    assert!(!should_preresolve(300_000, Some(600_000)));
    assert!(should_preresolve(480_000, Some(600_000)), "80% earlier than 20 s left for long tracks");
    assert!(should_preresolve(10_000, Some(30_000)), "short track: 20 s left (10 s) before 80% (24 s)");
    assert!(!should_preresolve(9_999, Some(30_000)));
}

fn key(e: u64, p: Q) -> PrefetchKey {
    PrefetchKey { entry: QueueEntryId(e), track_id: "vid".into(), preset: p, session: Session::GUEST }
}

#[tokio::test]
async fn prefetch_once_validate_and_invalidate() {
    let (r, calls, clock) = resolver(|_, c| Ok(ok_player(c)));
    let slot = PrefetchSlot::default();
    let k = key(2, Q::Maximum);
    assert!(r.prefetch(&slot, k.clone(), &req(), || Some(k.clone())).await);
    assert!(!r.prefetch(&slot, k.clone(), &req(), || Some(k.clone())).await, "not repeated");
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert!(slot.take(&key(3, Q::Maximum), &clock).is_none(), "wrong entry");
    assert!(slot.is_ready_for(&k));
    assert!(slot.take(&key(2, Q::High), &clock).is_none(), "quality changed");
    assert!(slot.take(&k, &clock).is_some(), "mismatches leave the slot untouched");
}

#[tokio::test]
async fn prefetch_take_hit_then_invalidate_and_stale_completion() {
    let (r, _, clock) = resolver(|_, c| Ok(ok_player(c)));
    let slot = PrefetchSlot::default();
    let k = key(2, Q::Maximum);
    assert!(r.prefetch(&slot, k.clone(), &req(), || Some(k.clone())).await);
    assert!(slot.take(&k, &clock).is_some());
    assert!(slot.take(&k, &clock).is_none(), "single use");
    assert!(r.prefetch(&slot, k.clone(), &req(), || Some(k.clone())).await);
    slot.invalidate();
    assert!(slot.take(&k, &clock).is_none());
    assert!(!r.prefetch(&slot, k.clone(), &req(), || Some(key(9, Q::Maximum))).await, "queue changed mid-resolve");
    assert!(!slot.is_ready_for(&k));
}

#[tokio::test]
async fn prefetched_source_rejected_when_expired_or_other_account() {
    let (r, _, clock) = resolver(|_, c| {
        let mut p = ok_player(c);
        p.valid_until = Some(1_000_000_000 / 1000 * 1000 / 1000 + 600);
        Ok(p)
    });
    let slot = PrefetchSlot::default();
    let k = key(2, Q::Maximum);
    r.prefetch(&slot, k.clone(), &req(), || Some(k.clone())).await;
    let mut other = k.clone();
    other.session = Session { account: 5, authenticated: true };
    assert!(slot.take(&other, &clock).is_none());
    assert!(slot.is_ready_for(&k));
    clock.advance_ms(600 * 1000);
    assert!(slot.take(&k, &clock).is_none(), "expired");
}

#[tokio::test]
async fn failed_prefetch_is_not_retried() {
    let (r, calls, _) = resolver(|_, _| Err(FailureKind::Network));
    let slot = PrefetchSlot::default();
    let k = key(2, Q::Maximum);
    assert!(!r.prefetch(&slot, k.clone(), &req(), || Some(k.clone())).await);
    assert!(!r.prefetch(&slot, k.clone(), &req(), || Some(k.clone())).await);
    assert_eq!(calls.lock().unwrap().len(), 1);
}

// ---- recovery -----------------------------------------------------------------------------

fn report(gen: &GenerationHandle, kind: FailureKind, client: PlayerClient) -> FailureReport {
    FailureReport { entry: QueueEntryId(1), track_id: "vid".into(), generation: gen.current(), position_ms: 42_000, kind,
        failed_client: Some(client), itag: Some(251), session: Session::GUEST, preset: Q::Maximum, support: CodecSupport::default() }
}

#[tokio::test]
async fn first_recovery_succeeds_with_position_and_intent() {
    let (r, _, _) = resolver(|_, c| Ok(ok_player(c)));
    let gen = GenerationHandle::default();
    let rc = RecoveryController::new(r, gen.clone());
    match rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await {
        RecoveryOutcome::Reload { seek_ms, resume, attempt, source } => {
            assert_eq!((seek_ms, resume, attempt), (42_000, true, 1));
            assert_eq!(source.descriptor().itag, 251, "previous format retained");
        }
        o => panic!("{o:?}"),
    }
}

#[tokio::test]
async fn second_attempt_uses_fallback_client_and_third_failure_exhausts() {
    let (r, calls, _) = resolver(|_, c| Ok(ok_player(c)));
    let gen = GenerationHandle::default();
    let rc = RecoveryController::new(r, gen.clone());
    let a1 = rc.recover(report(&gen, FailureKind::ExpiredUrl, PlayerClient::Android)).await;
    assert!(matches!(a1, RecoveryOutcome::Reload { attempt: 1, .. }));
    let a2 = rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await;
    assert!(matches!(a2, RecoveryOutcome::Reload { attempt: 2, .. }));
    assert_eq!(calls.lock().unwrap().last(), Some(&PlayerClient::Tv), "fallback client");
    let n = calls.lock().unwrap().len();
    let a3 = rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Tv)).await;
    assert!(matches!(a3, RecoveryOutcome::Exhausted { after: AfterFailure::Advance, .. }));
    assert_eq!(calls.lock().unwrap().len(), n, "no further resolves: budget enforced");
    for _ in 0..5 {
        assert!(matches!(rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Tv)).await, RecoveryOutcome::Exhausted { .. }));
    }
    assert_eq!(calls.lock().unwrap().len(), n, "repeated failure reports never reset the budget");
}

#[tokio::test]
async fn failed_first_resolve_then_second_succeeds_in_one_call() {
    let n = Arc::new(Mutex::new(0));
    let n2 = n.clone();
    let (r, _, _) = resolver(move |_, c| {
        let mut n = n2.lock().unwrap();
        *n += 1;
        if *n <= 3 { Err(FailureKind::ClientRejected) } else { Ok(ok_player(c)) }
    });
    let gen = GenerationHandle::default();
    let rc = RecoveryController::new(r, gen.clone());
    assert!(matches!(rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await, RecoveryOutcome::Reload { attempt: 2, .. }));
}

#[tokio::test]
async fn two_failed_attempts_exhaust() {
    let (r, _, _) = resolver(|_, _| Err(FailureKind::ClientRejected));
    let gen = GenerationHandle::default();
    let rc = RecoveryController::new(r, gen.clone());
    assert!(matches!(rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await,
        RecoveryOutcome::Exhausted { last: FailureKind::ClientRejected, after: AfterFailure::Advance }));
}

#[tokio::test]
async fn recovery_403_feeds_client_cooldown() {
    let (r, _, _) = resolver(|_, c| Ok(ok_player(c)));
    let gen = GenerationHandle::default();
    let rc = RecoveryController::new(r.clone(), gen.clone());
    rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await;
    rc.reset_episode();
    rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await;
    assert!(!r.health().is_available(PlayerClient::Android));
}

#[tokio::test]
async fn stale_result_after_skip_is_dropped() {
    let gen = GenerationHandle::default();
    let g2 = gen.clone();
    let (r, _, _) = resolver(move |_, c| {
        g2.bump();
        Ok(ok_player(c))
    });
    let rc = RecoveryController::new(r, gen.clone());
    assert!(matches!(rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await, RecoveryOutcome::Stale));
    let (r, calls, _) = resolver(|_, c| Ok(ok_player(c)));
    let rc = RecoveryController::new(r, gen.clone());
    let old = report(&gen, FailureKind::Http403, PlayerClient::Android);
    gen.bump();
    assert!(matches!(rc.recover(old).await, RecoveryOutcome::Stale));
    assert!(calls.lock().unwrap().is_empty());
}

type RcSlot = Arc<Mutex<Option<Arc<RecoveryController<Mock>>>>>;

#[tokio::test]
async fn pause_and_seek_during_recovery_are_respected() {
    let gen = GenerationHandle::default();
    let slot: RcSlot = Arc::default();
    let s2 = slot.clone();
    let (r, _, _) = resolver(move |_, c| {
        if let Some(rc) = s2.lock().unwrap().as_ref() {
            rc.set_playing(false);
            rc.note_seek(99_000);
        }
        Ok(ok_player(c))
    });
    let rc = Arc::new(RecoveryController::new(r, gen.clone()));
    *slot.lock().unwrap() = Some(rc.clone());
    match rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await {
        RecoveryOutcome::Reload { seek_ms, resume, .. } => assert_eq!((seek_ms, resume), (99_000, false)),
        o => panic!("{o:?}"),
    }
}

#[tokio::test]
async fn cancellation_after_stop() {
    let (r, calls, _) = resolver(|_, c| Ok(ok_player(c)));
    let gen = GenerationHandle::default();
    let rc = RecoveryController::new(r, gen.clone());
    let rep = report(&gen, FailureKind::Http403, PlayerClient::Android);
    gen.bump();
    assert!(matches!(rc.recover(rep).await, RecoveryOutcome::Stale));
    assert!(calls.lock().unwrap().is_empty());
    assert!(matches!(rc.recover(report(&gen, FailureKind::UserCancelled, PlayerClient::Android)).await, RecoveryOutcome::Ignored));
}

#[tokio::test]
async fn outage_waits_without_spending_budget_or_penalising_clients() {
    let (r, _, _) = resolver(|_, _| Err(FailureKind::Network));
    let gen = GenerationHandle::default();
    let rc = RecoveryController::new(r.clone(), gen.clone());
    for _ in 0..10 {
        assert!(matches!(rc.recover(report(&gen, FailureKind::Network, PlayerClient::Android)).await, RecoveryOutcome::WaitForConnectivity));
        assert!(matches!(rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await, RecoveryOutcome::WaitForConnectivity));
    }
    // 403 reports during an outage record at most failures for the failing client only when reported as 403;
    // the resolve-phase network error itself must not add penalties beyond that.
    let (r2, _, _) = resolver(|_, _| Err(FailureKind::Network));
    let rc2 = RecoveryController::new(r2.clone(), gen.clone());
    for _ in 0..10 {
        rc2.recover(report(&gen, FailureKind::Timeout, PlayerClient::Android)).await;
    }
    assert!(r2.health().is_available(PlayerClient::Android));
}

#[tokio::test]
async fn queue_not_drained_by_consecutive_failures() {
    let (r, _, _) = resolver(|_, _| Err(FailureKind::AccessRestricted));
    let gen = GenerationHandle::default();
    let rc = RecoveryController::new(r, gen.clone());
    let mut afters = vec![];
    for e in 1..=4u64 {
        let mut rep = report(&gen, FailureKind::Unavailable, PlayerClient::Android);
        rep.entry = QueueEntryId(e);
        if let RecoveryOutcome::NotRecoverable { after, .. } = rc.recover(rep).await {
            afters.push(after);
        }
    }
    assert_eq!(afters, [AfterFailure::Advance, AfterFailure::Advance, AfterFailure::Stop, AfterFailure::Stop]);
}

#[tokio::test]
async fn progress_resets_budget_but_new_failure_alone_does_not() {
    let (r, _, _) = resolver(|_, c| Ok(ok_player(c)));
    let gen = GenerationHandle::default();
    let rc = RecoveryController::new(r, gen.clone());
    rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await;
    rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await;
    rc.note_position(QueueEntryId(1), gen.current(), 42_000 + 1_000, None);
    assert!(matches!(rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await, RecoveryOutcome::Exhausted { .. }));
    rc.note_position(QueueEntryId(1), gen.current(), 42_000 + 5_000, Some(PlayerClient::Android));
    assert!(matches!(rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await, RecoveryOutcome::Reload { attempt: 1, .. }));
}

#[tokio::test]
async fn token_refresh_hook_runs_on_first_attempt() {
    let (r, _, _) = resolver(|_, c| Ok(ok_player(c)));
    let gen = GenerationHandle::default();
    let rc = RecoveryController::new(r, gen.clone());
    let hits = Arc::new(Mutex::new(0));
    let h = hits.clone();
    rc.set_token_refresh(move || *h.lock().unwrap() += 1);
    rc.recover(report(&gen, FailureKind::Http403, PlayerClient::Android)).await;
    assert_eq!(*hits.lock().unwrap(), 1);
}

#[test]
fn local_proxy_variant_is_unconstructible() {
    // `Reserved` is uninhabited: LocalProxyStream cannot be built in v1.
    assert_eq!(std::mem::size_of::<Reserved>(), 0);
}

// ---- tokens --------------------------------------------------------------------------------

struct CountingProvider { calls: Arc<Mutex<u32>>, delay_ms: u64 }
impl PoTokenProvider for CountingProvider {
    async fn fetch(&self, ctx: &TokenContext) -> Result<PoToken, TokenError> {
        *self.calls.lock().unwrap() += 1;
        tokio::time::sleep(std::time::Duration::from_millis(self.delay_ms)).await;
        Ok(PoToken { token: format!("tok-{}", ctx.binding), valid_until_ms: 1_000_000_000 + 3_600_000 })
    }
}
fn ctx(b: &str, c: PlayerClient) -> TokenContext { TokenContext { client: c, binding: b.into() } }

#[tokio::test]
async fn token_cache_coalescing_and_invalidation() {
    let calls = Arc::new(Mutex::new(0));
    let clock = ManualClock::new(1_000_000_000);
    let m = Arc::new(PoTokenManager::new(CountingProvider { calls: calls.clone(), delay_ms: 50 }, Arc::new(clock.clone())));
    let c = ctx("v1", PlayerClient::Desktop);
    let (a, b, d) = tokio::join!(m.get(&c), m.get(&c), m.get(&c));
    assert!(a.is_ok() && b.is_ok() && d.is_ok());
    assert_eq!(*calls.lock().unwrap(), 1, "concurrent requests coalesced");
    m.get(&c).await.unwrap();
    assert_eq!(*calls.lock().unwrap(), 1, "cache hit");
    m.get(&ctx("v2", PlayerClient::Desktop)).await.unwrap();
    assert_eq!(*calls.lock().unwrap(), 2, "binding-scoped");
    m.invalidate_client(PlayerClient::Desktop);
    m.get(&c).await.unwrap();
    assert_eq!(*calls.lock().unwrap(), 3);
    clock.advance_ms(3_600_000);
    m.get(&c).await.unwrap();
    assert_eq!(*calls.lock().unwrap(), 4, "expired -> refetch");
    assert!(!format!("{:?}", m.get(&c).await.unwrap()).contains("tok-"));
}

#[tokio::test]
async fn token_timeout_and_failure_not_cached() {
    let calls = Arc::new(Mutex::new(0));
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let m = PoTokenManager::with_timeout(CountingProvider { calls: calls.clone(), delay_ms: 500 }, clock.clone(), std::time::Duration::from_millis(30));
    assert_eq!(m.get(&ctx("x", PlayerClient::Desktop)).await.unwrap_err(), TokenError::Timeout);
    assert_eq!(m.get(&ctx("x", PlayerClient::Desktop)).await.unwrap_err(), TokenError::Timeout);
    assert_eq!(*calls.lock().unwrap(), 2, "failures retried later, not cached");
    let m = PoTokenManager::new(NoProvider, clock);
    assert_eq!(m.get(&ctx("x", PlayerClient::Desktop)).await.unwrap_err(), TokenError::NotConfigured);
}

#[test]
fn loopback_validation() {
    for ok in ["http://127.0.0.1:4416", "http://localhost:4416", "http://[::1]:4416", "http://127.0.0.2"] {
        assert!(LoopbackEndpoint::parse(ok).is_ok(), "{ok}");
    }
    for bad in ["http://192.168.1.5:4416", "http://0.0.0.0:4416", "https://127.0.0.1:4416", "http://example.com", "http://user:pw@127.0.0.1:4416",
        "http://localhost.evil.com:4416", "ftp://127.0.0.1", "nope", "http://10.0.0.1"] {
        assert_eq!(LoopbackEndpoint::parse(bad), Err(TokenError::NotLoopback), "{bad}");
    }
    assert_eq!(LoopbackEndpoint::parse("http://localhost").unwrap().addr.port(), 4416);
}

#[test]
fn bgutil_response_parsing() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"poToken\":\"abc\",\"expiresAt\":\"2030-01-01T00:00:00.000Z\"}";
    let t = parse_response(ok, 1_000).unwrap();
    assert_eq!(t.token, "abc");
    assert_eq!(t.valid_until_ms, 1_893_456_000_000);
    let snake = b"HTTP/1.1 200 OK\r\n\r\n{\"po_token\":\"abc\",\"expires_at\":1893456000}";
    assert_eq!(parse_response(snake, 1_000).unwrap().valid_until_ms, 1_893_456_000_000);
    let noexp = b"HTTP/1.1 200 OK\r\n\r\n{\"poToken\":\"abc\"}";
    assert_eq!(parse_response(noexp, 5).unwrap().valid_until_ms, 5 + 30 * 60 * 1000);
    let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n10\r\n{\"poToken\":\"abc\"\r\n1\r\n}\r\n0\r\n\r\n";
    assert_eq!(parse_response(chunked, 5).unwrap().token, "abc");
    for bad in [&b"HTTP/1.1 302 Found\r\nLocation: http://evil/\r\n\r\n"[..], b"HTTP/1.1 500 x\r\n\r\n{}", b"garbage",
        b"HTTP/1.1 200 OK\r\n\r\n{\"poToken\":\"\"}", b"HTTP/1.1 200 OK\r\n\r\nnot json"] {
        assert_eq!(parse_response(bad, 0), Err(TokenError::BadResponse));
    }
    assert_eq!(parse_iso8601_ms("1970-01-01T00:00:01Z"), Some(1000));
    assert_eq!(parse_iso8601_ms("2024-02-29T12:00:00.5Z"), Some(1_709_208_000_500));
    assert_eq!(parse_iso8601_ms("garbage"), None);
}

#[tokio::test]
async fn bgutil_client_against_local_mock_server_sends_no_cookies() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(String::new()));
    let s2 = seen.clone();
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let n = s.read(&mut buf).await.unwrap();
        *s2.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
        let body = "{\"poToken\":\"mock-token\",\"expiresAt\":4102444800}";
        let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
        s.write_all(resp.as_bytes()).await.unwrap();
    });
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let p = BgutilProvider::new(LoopbackEndpoint::parse(&format!("http://127.0.0.1:{port}")).unwrap(), clock);
    let t = p.fetch(&ctx("visitor123", PlayerClient::Desktop)).await.unwrap();
    assert_eq!(t.token, "mock-token");
    let req = seen.lock().unwrap().clone();
    assert!(req.starts_with("POST /get_pot HTTP/1.1"));
    assert!(req.contains("visitor123"));
    assert!(!req.to_ascii_lowercase().contains("cookie"));
}

#[tokio::test]
async fn bgutil_unreachable_provider_is_typed_error() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let p = BgutilProvider::new(LoopbackEndpoint::parse(&format!("http://127.0.0.1:{port}")).unwrap(), Arc::new(SystemClock));
    assert_eq!(p.fetch(&ctx("v", PlayerClient::Desktop)).await.unwrap_err(), TokenError::Unreachable);
}

// ---- video resolution (v0.3.0): same client order, same 403 cooldown, no second policy ------------------

struct VMock { calls: Arc<Mutex<Vec<PlayerClient>>>, fail_403: PlayerClient }
impl PlayerSource for VMock {
    async fn fetch(&self, _id: &str, c: PlayerClient, _a: bool) -> Result<RawPlayer, FailureKind> { Ok(ok_player(c)) }
    async fn fetch_video(&self, _id: &str, c: PlayerClient, _a: bool) -> Result<Vec<crate::video::RawVideoStream>, FailureKind> {
        self.calls.lock().unwrap().push(c);
        if c == self.fail_403 { return Err(FailureKind::Http403); }
        Ok(vec![crate::video::RawVideoStream { url: "u".into(), itag: 137, width: 1920, height: 1080, fps: 30, codec: crate::video::VideoCodecKind::H264, hdr: false, bitrate_bps: 1, content_length: None }])
    }
}

#[tokio::test]
async fn video_resolution_rotates_on_403_and_shares_client_cooldown() {
    let calls: Calls = Arc::new(Mutex::new(vec![]));
    let clock = ManualClock::new(1_000_000_000);
    let r = Resolver::new(VMock { calls: calls.clone(), fail_403: PlayerClient::Android }, ClientPolicy { botguard_available: false }, Arc::new(clock.clone()));
    assert_eq!(r.resolve_video("vid", false).await.unwrap()[0].height, 1080);
    assert_eq!(*calls.lock().unwrap(), [PlayerClient::Android, PlayerClient::Tv]);
    // second 403 trips the cooldown the audio path uses too: Android is skipped without a request
    r.resolve_video("vid", false).await.unwrap();
    assert!(r.resolve_video("vid", false).await.is_ok());
    assert_eq!(calls.lock().unwrap().iter().filter(|c| **c == PlayerClient::Android).count(), 2);
}

#[tokio::test]
async fn default_fetch_video_is_unsupported_so_existing_sources_compile_and_fail_cleanly() {
    let (r, _, _) = resolver(|_, c| Ok(ok_player(c)));
    assert!(r.resolve_video("vid", false).await.is_err());
}

// ---- signed-in playback (Windows link solver) ---------------------------------------------

struct SignedMock { web: FailureKind, calls: Calls }
impl PlayerSource for SignedMock {
    async fn fetch(&self, _id: &str, c: PlayerClient, _a: bool) -> Result<RawPlayer, FailureKind> {
        self.calls.lock().unwrap().push(c);
        if c == PlayerClient::Desktop && self.web != FailureKind::UserCancelled { return Err(self.web); }
        Ok(ok_player(c))
    }
    fn plays_signed_in(&self, authed: bool) -> bool { authed }
}

#[tokio::test]
async fn the_account_plays_first_and_other_clients_still_back_it_up() {
    use PlayerClient::*;
    // `UserCancelled` marks "the signed-in route works" in this fake.
    for (web, authed, want) in [
        (FailureKind::UserCancelled, true, vec![Desktop]),
        (FailureKind::ClientRejected, true, vec![Desktop, Android]),
        (FailureKind::Http403, true, vec![Desktop, Android]),
        (FailureKind::UserCancelled, false, vec![Android]),
    ] {
        let calls: Calls = Arc::default();
        let r = Resolver::new(SignedMock { web, calls: calls.clone() }, ClientPolicy { botguard_available: false }, Arc::new(ManualClock::new(1_000_000_000)));
        r.resolve(&ResolveRequest::new("vid", authed, Q::Maximum)).await.unwrap();
        assert_eq!(*calls.lock().unwrap(), want, "{web:?} {authed}");
    }
}
