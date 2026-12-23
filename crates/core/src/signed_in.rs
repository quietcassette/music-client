//! Signed-in playback: reads the player reply YouTube Music gives an account, whose stream links are scrambled (see
//! `resolver::LinkSolver`). Pure parsing, no I/O. Links are signed: never log or persist them.

use crate::resolver::FailureKind;
use crate::stream::{AudioCodecKind, Container, RawAudioStream};
use crate::video::{RawVideoStream, VideoCodecKind};
use serde_json::Value;
use url::Url;

/// One stream of the reply with its link still scrambled.
pub struct Scrambled {
    base: Url,
    sig_key: String,
    /// `(signature, n)` as the reply states them.
    pub pair: (String, String),
    format: Value,
}

fn num(f: &Value, k: &str) -> u64 {
    f[k].as_u64().or_else(|| f[k].as_str().and_then(|s| s.parse().ok())).unwrap_or(0)
}
fn mime(f: &Value) -> &str {
    f["mimeType"].as_str().unwrap_or("")
}

/// Streams of one kind ("audio" or "video"), or why there are none. The caller tries other clients after `ClientRejected`.
pub fn streams(reply: &Value, kind: &str) -> Result<Vec<Scrambled>, FailureKind> {
    match reply["playabilityStatus"]["status"].as_str() {
        Some("OK") => {}
        Some("ERROR") => return Err(FailureKind::Unavailable),
        _ => return Err(FailureKind::ClientRejected),
    }
    let all = reply["streamingData"]["adaptiveFormats"].as_array().map(Vec::as_slice).unwrap_or_default();
    let out: Vec<Scrambled> = all
        .iter()
        .filter(|f| mime(f).starts_with(kind) && f["drmFamilies"].is_null())
        .filter_map(|f| {
            let plain = f["url"].as_str().map(str::to_owned);
            let parts: Vec<(String, String)> = f["signatureCipher"].as_str().map(|c| url::form_urlencoded::parse(c.as_bytes()).into_owned().collect()).unwrap_or_default();
            let part = |k: &str| parts.iter().find(|p| p.0 == k).map(|p| p.1.clone());
            let base = Url::parse(&plain.or_else(|| part("url"))?).ok()?;
            // Only YouTube's own media servers may be named here.
            if base.scheme() != "https" || !base.host_str().is_some_and(|h| h.ends_with(".googlevideo.com")) {
                return None;
            }
            let n = base.query_pairs().find(|q| q.0 == "n").map(|q| q.1.into_owned()).unwrap_or_default();
            Some(Scrambled { base, sig_key: part("sp").unwrap_or_else(|| "signature".into()), pair: (part("s").unwrap_or_default(), n), format: f.clone() })
        })
        .collect();
    if out.is_empty() { Err(FailureKind::ClientRejected) } else { Ok(out) }
}

/// Unix seconds at which the links stop working.
pub fn valid_until(reply: &Value, now_ms: u64) -> Option<u64> {
    let s = num(&reply["streamingData"], "expiresInSeconds");
    (s > 0).then_some(now_ms / 1000 + s)
}

pub fn duration_ms(reply: &Value) -> Option<u64> {
    let s = num(&reply["videoDetails"], "lengthSeconds");
    (s > 0).then_some(s * 1000)
}

impl Scrambled {
    pub fn content_length(&self) -> Option<u64> {
        Some(num(&self.format, "contentLength")).filter(|n| *n > 0)
    }

    fn link(&self, solved: &(String, String)) -> String {
        let rest: Vec<(String, String)> = self.base.query_pairs().filter(|q| q.0 != "n").map(|q| (q.0.into_owned(), q.1.into_owned())).collect();
        let mut u = self.base.clone();
        {
            let mut q = u.query_pairs_mut();
            q.clear().extend_pairs(rest);
            if !solved.1.is_empty() {
                q.append_pair("n", &solved.1);
            }
            if !solved.0.is_empty() {
                q.append_pair(&self.sig_key, &solved.0);
            }
        }
        u.into()
    }

    pub fn audio(&self, solved: &(String, String)) -> RawAudioStream {
        let f = &self.format;
        let m = mime(f);
        RawAudioStream {
            url: self.link(solved),
            itag: num(f, "itag") as u32,
            bitrate_bps: num(f, "bitrate") as u32,
            average_bitrate_bps: num(f, "averageBitrate") as u32,
            content_length: self.content_length(),
            duration_ms: Some(num(f, "approxDurationMs")).filter(|d| *d > 0),
            mime: m.to_owned(),
            container: if m.contains("webm") { Container::WebM } else { Container::M4a },
            codec: if m.contains("opus") { Some(AudioCodecKind::Opus) } else if m.contains("mp4a.40") { Some(AudioCodecKind::Aac) } else { None },
            loudness_db: f["loudnessDb"].as_f64().map(|d| d as f32),
            is_original: f["audioTrack"].is_null() || f["audioTrack"]["audioIsDefault"].as_bool().unwrap_or(false),
            drm: false,
        }
    }

    pub fn video(&self, solved: &(String, String)) -> Option<RawVideoStream> {
        let f = &self.format;
        let m = mime(f);
        let codec = if m.contains("avc1") { VideoCodecKind::H264 } else if m.contains("vp9") || m.contains("vp09") { VideoCodecKind::Vp9 } else if m.contains("av01") { VideoCodecKind::Av1 } else { return None };
        Some(RawVideoStream {
            url: self.link(solved),
            itag: num(f, "itag") as u32,
            width: num(f, "width") as u32,
            height: num(f, "height") as u32,
            fps: num(f, "fps").min(255) as u8,
            codec,
            hdr: f["colorInfo"]["transferCharacteristics"].as_str().is_some_and(|t| t.contains("SMPTEST2084") || t.contains("ARIB_STD_B67")),
            bitrate_bps: num(f, "bitrate") as u32,
            content_length: self.content_length(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reply() -> Value {
        let link = |id: u32| format!("s=SCR%3DAMBLED{id}&sp=sig&url=https%3A%2F%2Frr1.googlevideo.com%2Fvideoplayback%3Fitag%3D{id}%26n%3Dabc%26expire%3D9");
        json!({"playabilityStatus": {"status": "OK"}, "videoDetails": {"lengthSeconds": "81"}, "streamingData": {"expiresInSeconds": "21540", "adaptiveFormats": [
            {"itag": 251, "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 150000, "averageBitrate": 138000, "contentLength": "1407099", "approxDurationMs": "81481", "loudnessDb": -2.5, "signatureCipher": link(251)},
            {"itag": 141, "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 260000, "signatureCipher": link(141)},
            {"itag": 249, "mimeType": "audio/webm; codecs=\"opus\"", "signatureCipher": "s=x&sp=sig&url=https%3A%2F%2Fevil.example%2Fa"},
            {"itag": 250, "mimeType": "audio/webm; codecs=\"opus\"", "drmFamilies": ["WIDEVINE"], "signatureCipher": link(250)},
            {"itag": 136, "mimeType": "video/mp4; codecs=\"avc1.4d401f\"", "width": 1280, "height": 720, "fps": 25, "bitrate": 900000, "signatureCipher": link(136)}
        ]}})
    }

    #[test]
    fn audio_links_are_rebuilt_with_the_solved_values() {
        let r = reply();
        let s = streams(&r, "audio").unwrap();
        assert_eq!(s.len(), 2, "other hosts and protected streams are left out");
        assert_eq!(s[0].pair, ("SCR=AMBLED251".to_string(), "abc".to_string()));
        let a = s[0].audio(&("GOOD=".into(), "xyz".into()));
        assert_eq!(a.url, "https://rr1.googlevideo.com/videoplayback?itag=251&expire=9&n=xyz&sig=GOOD%3D");
        assert_eq!((a.itag, a.codec, a.container, a.content_length, a.duration_ms), (251, Some(AudioCodecKind::Opus), Container::WebM, Some(1407099), Some(81481)));
        assert_eq!(s[1].audio(&("".into(), "".into())).codec, Some(AudioCodecKind::Aac));
        assert_eq!((duration_ms(&r), valid_until(&r, 1_000_000)), (Some(81_000), Some(22_540)));
    }

    #[test]
    fn video_streams_and_refusals() {
        let r = reply();
        let v = streams(&r, "video").unwrap();
        let v = v[0].video(&("S".into(), "N".into())).unwrap();
        assert_eq!((v.itag, v.width, v.height, v.fps, v.codec), (136, 1280, 720, 25, VideoCodecKind::H264));
        for (status, kind) in [("ERROR", FailureKind::Unavailable), ("LOGIN_REQUIRED", FailureKind::ClientRejected), ("UNPLAYABLE", FailureKind::ClientRejected)] {
            assert_eq!(streams(&json!({"playabilityStatus": {"status": status}}), "audio").err(), Some(kind));
        }
        assert_eq!(streams(&json!({"playabilityStatus": {"status": "OK"}}), "audio").err(), Some(FailureKind::ClientRejected));
    }
}
