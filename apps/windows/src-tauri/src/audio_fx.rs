//! Audio effects settings and the mpv filter chain they map to (Phase 6). Pure logic: no libmpv calls here, so it is
//! unit-testable offline. The engine applies the result with `af add @label:...` (labelled, so the visualizer tap
//! `@viz` is never clobbered) and removes every label again when the effect is off, so a default profile runs with
//! no extra filters. Persisted as JSON in the existing `settings` table under `audio.fx` (no schema change).

use serde::{Deserialize, Serialize};

/// Centre frequencies (Hz) of the 10 EQ bands.
pub const BANDS: [u32; 10] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
pub const GAIN_LIMIT_DB: f64 = 12.0;
pub const SETTING_KEY: &str = "audio.fx";
/// Every labelled filter this module owns; removed before a rebuild.
pub const LABELS: [&str; 3] = ["@pitch", "@eq", "@norm"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioFx {
    pub eq_enabled: bool,
    pub eq_preset: String,
    pub eq_gains: [f64; 10],
    pub normalize: bool,
    pub speed: f64,
    pub pitch: i32,
    pub gapless: bool,
    pub device: String,
}

impl Default for AudioFx {
    fn default() -> Self {
        Self {
            eq_enabled: true,
            eq_preset: "flat".into(),
            eq_gains: [0.0; 10],
            normalize: false,
            speed: 1.0,
            pitch: 0,
            gapless: true,
            device: "auto".into(),
        }
    }
}

/// Built-in presets: (id, label, gains in dB for [`BANDS`]).
pub const PRESETS: [(&str, &str, [f64; 10]); 9] = [
    ("flat", "Flat", [0.0; 10]),
    ("bass", "Bass boost", [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("treble", "Treble boost", [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 4.0, 5.0, 6.0]),
    ("vocal", "Vocal", [-2.0, -2.0, -1.0, 1.0, 3.0, 4.0, 3.0, 1.0, 0.0, -1.0]),
    ("rock", "Rock", [4.0, 3.0, 2.0, 0.0, -1.0, -1.0, 1.0, 3.0, 4.0, 4.0]),
    ("pop", "Pop", [-1.0, 1.0, 3.0, 4.0, 3.0, 0.0, -1.0, -1.0, 1.0, 2.0]),
    ("classical", "Classical", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -2.0, -2.0, -2.0, -4.0]),
    ("electronic", "Electronic", [5.0, 4.0, 1.0, 0.0, -2.0, 2.0, 1.0, 1.0, 4.0, 5.0]),
    ("acoustic", "Acoustic", [3.0, 3.0, 2.0, 1.0, 1.0, 1.0, 2.0, 3.0, 3.0, 2.0]),
];

impl AudioFx {
    /// Clamp everything to its supported range. Always call on untrusted input (IPC, stored JSON).
    pub fn sanitized(mut self) -> Self {
        for g in self.eq_gains.iter_mut() {
            *g = if g.is_finite() { (g.clamp(-GAIN_LIMIT_DB, GAIN_LIMIT_DB) * 2.0).round() / 2.0 } else { 0.0 };
        }
        self.speed = if self.speed.is_finite() { (self.speed.clamp(0.5, 2.0) * 20.0).round() / 20.0 } else { 1.0 };
        self.pitch = self.pitch.clamp(-12, 12);
        let dev: String = self.device.chars().filter(|c| !c.is_control()).take(200).collect();
        self.device = if dev.trim().is_empty() { "auto".into() } else { dev };
        if self.eq_preset.len() > 32 || !self.eq_preset.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            self.eq_preset = "custom".into();
        }
        self
    }

    pub fn eq_is_flat(&self) -> bool {
        self.eq_gains.iter().all(|g| g.abs() < 0.01)
    }

    /// Anti-clipping preamp (dB, <= 0): the loudest boost is taken off before the bands so the sum cannot clip.
    pub fn preamp_db(&self) -> f64 {
        -self.eq_gains.iter().cloned().fold(0.0_f64, f64::max)
    }

    pub fn eq_active(&self) -> bool {
        self.eq_enabled && !self.eq_is_flat()
    }
}

pub fn preset_gains(id: &str) -> Option<[f64; 10]> {
    PRESETS.iter().find(|p| p.0 == id).map(|p| p.2)
}

/// The labelled `af add` arguments for this profile, in signal order (pitch, EQ, normalisation). Empty vec = no filters at all.
pub fn chain(fx: &AudioFx) -> Vec<String> {
    let mut v = Vec::new();
    if fx.pitch != 0 {
        let scale = 2f64.powf(fx.pitch as f64 / 12.0);
        v.push(format!("@pitch:lavfi=[rubberband=pitch={scale:.6}]"));
    }
    if fx.eq_active() {
        let mut g = format!("volume={:.1}dB", fx.preamp_db());
        for (f, gain) in BANDS.iter().zip(fx.eq_gains.iter()) {
            if gain.abs() >= 0.01 {
                g.push_str(&format!(",equalizer=f={f}:t=o:w=1:g={gain:.1}"));
            }
        }
        v.push(format!("@eq:lavfi=[{g}]"));
    }
    if fx.normalize {
        v.push("@norm:lavfi=[dynaudnorm=f=400:g=15:p=0.9:m=6:s=8]".into());
    }
    v
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct FxReport {
    pub eq: bool,
    pub normalize: bool,
    pub pitch: bool,
    /// Human-readable problems (a filter this libmpv build refused, an unknown device...). Empty = all applied.
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AudioDevice {
    pub name: String,
    pub description: String,
}

/// Parse mpv's `audio-device-list` (JSON text of `[{name, description}]`). Always puts `auto` first.
pub fn parse_devices(json: &str) -> Vec<AudioDevice> {
    let mut out = vec![AudioDevice { name: "auto".into(), description: "System default".into() }];
    if let Ok(serde_json::Value::Array(a)) = serde_json::from_str::<serde_json::Value>(json) {
        for d in a {
            let name = d.get("name").and_then(|x| x.as_str()).unwrap_or("");
            if name.is_empty() || name == "auto" {
                continue;
            }
            let desc = d.get("description").and_then(|x| x.as_str()).unwrap_or(name);
            out.push(AudioDevice { name: name.to_string(), description: desc.to_string() });
        }
    }
    out
}

/// A saved device that is no longer present falls back to `auto` (unplugged USB/Bluetooth device).
pub fn resolve_device<'a>(wanted: &'a str, list: &[AudioDevice]) -> &'a str {
    if list.iter().any(|d| d.name == wanted) { wanted } else { "auto" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profile_has_no_filters() {
        assert!(chain(&AudioFx::default()).is_empty());
        let mut fx = AudioFx::default();
        fx.eq_enabled = true;
        assert!(chain(&fx).is_empty(), "flat EQ adds nothing");
    }

    #[test]
    fn eq_chain_has_preamp_guard_and_only_changed_bands() {
        let mut fx = AudioFx::default();
        fx.eq_gains[1] = 6.0;
        fx.eq_gains[9] = -3.0;
        let c = chain(&fx);
        assert_eq!(c.len(), 1);
        assert!(c[0].starts_with("@eq:lavfi=[volume=-6.0dB,equalizer=f=62:t=o:w=1:g=6.0,equalizer=f=16000:t=o:w=1:g=-3.0]"));
        // Pure cut needs no preamp.
        let mut cut = AudioFx::default();
        cut.eq_gains[0] = -4.0;
        assert!(chain(&cut)[0].contains("volume=0.0dB") || chain(&cut)[0].contains("volume=-0.0dB"));
        // Bypass removes it entirely.
        fx.eq_enabled = false;
        assert!(chain(&fx).is_empty());
    }

    #[test]
    fn order_is_pitch_eq_norm_and_labels_are_stable() {
        let mut fx = AudioFx::default();
        fx.pitch = 3;
        fx.eq_gains[3] = 2.0;
        fx.normalize = true;
        let c = chain(&fx);
        let labels: Vec<&str> = c.iter().map(|s| s.split(':').next().unwrap()).collect();
        assert_eq!(labels, ["@pitch", "@eq", "@norm"]);
        assert!(c[0].contains("pitch=1.189207"));
        for l in labels {
            assert!(LABELS.contains(&l));
        }
    }

    #[test]
    fn sanitize_clamps_everything() {
        let fx = AudioFx { eq_gains: [99.0, -99.0, f64::NAN, 0.3, 1.26, 0.0, 0.0, 0.0, 0.0, 0.0], speed: 9.0, pitch: 40, device: "\u{0}\n ".into(), eq_preset: "bad preset!".into(), ..Default::default() }.sanitized();
        assert_eq!(fx.eq_gains[0], 12.0);
        assert_eq!(fx.eq_gains[1], -12.0);
        assert_eq!(fx.eq_gains[2], 0.0);
        assert_eq!(fx.eq_gains[3], 0.5);
        assert_eq!(fx.eq_gains[4], 1.5);
        assert_eq!(fx.speed, 2.0);
        assert_eq!(fx.pitch, 12);
        assert_eq!(fx.device, "auto");
        assert_eq!(fx.eq_preset, "custom");
        let slow = AudioFx { speed: 0.01, ..Default::default() }.sanitized();
        assert_eq!(slow.speed, 0.5);
    }

    #[test]
    fn stored_json_round_trips_and_tolerates_missing_fields() {
        let fx: AudioFx = serde_json::from_str(r#"{"normalize":true,"speed":1.25}"#).unwrap();
        assert!(fx.normalize && fx.eq_enabled && fx.gapless);
        assert_eq!(fx.speed, 1.25);
        let again: AudioFx = serde_json::from_str(&serde_json::to_string(&fx).unwrap()).unwrap();
        assert_eq!(fx, again);
    }

    #[test]
    fn presets_are_within_limits_and_flat_is_flat() {
        assert!(preset_gains("flat").unwrap().iter().all(|g| *g == 0.0));
        for (_, _, g) in PRESETS {
            assert!(g.iter().all(|x| x.abs() <= GAIN_LIMIT_DB));
        }
        assert!(preset_gains("nope").is_none());
    }

    #[test]
    fn devices_parse_and_missing_device_falls_back_to_auto() {
        let l = parse_devices(r#"[{"name":"auto","description":"Autoselect device"},{"name":"wasapi/{abc}","description":"Speakers"}]"#);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].name, "auto");
        assert_eq!(resolve_device("wasapi/{abc}", &l), "wasapi/{abc}");
        assert_eq!(resolve_device("wasapi/{gone}", &l), "auto");
        assert_eq!(parse_devices("garbage").len(), 1);
    }
}
