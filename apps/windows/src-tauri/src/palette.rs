//! Artwork accent colour (UI_SPEC 2.3). Bytes are fetched and decoded in the backend so the webview
//! never needs CORS/canvas workarounds. Bounded cache (128), small downsample, no per-frame work.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

const CACHE_CAP: usize = 128;
const MAX_BYTES: usize = 3 * 1024 * 1024;
const HOSTS: [&str; 4] = [".googleusercontent.com", ".ggpht.com", ".ytimg.com", ".gstatic.com"];

#[derive(Default)]
pub struct PaletteCache {
    map: Mutex<(HashMap<String, Option<[u8; 3]>>, VecDeque<String>)>,
    client: std::sync::OnceLock<reqwest::Client>,
}

/// Same allow-list as the CSP `img-src`: https only, known artwork hosts.
pub fn allowed(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    u.scheme() == "https" && u.host_str().is_some_and(|h| HOSTS.iter().any(|s| h.ends_with(s)))
}

/// Pick a representative non-neutral colour from RGB pixels: hue histogram weighted by saturation
/// and mid lightness, then the mean of the winning bucket. `None` when the image is neutral.
pub fn pick_color(px: &[[u8; 3]]) -> Option<[u8; 3]> {
    let mut w = [0f32; 12];
    let mut sum = [[0f32; 3]; 12];
    for p in px {
        let (h, s, l) = rgb_to_hsl(*p);
        if s < 0.18 || l < 0.12 || l > 0.9 {
            continue;
        }
        let weight = s * (1.0 - (l - 0.5).abs() * 1.4).max(0.05);
        let b = ((h / 30.0) as usize).min(11);
        w[b] += weight;
        for (i, c) in p.iter().enumerate() {
            sum[b][i] += *c as f32 * weight;
        }
    }
    let (best, total) = w.iter().enumerate().fold((0, 0f32), |a, (i, v)| if *v > a.1 { (i, *v) } else { a });
    // Require a minimal amount of coloured area (about 2 % of pixels at average weight 0.3).
    if total < px.len() as f32 * 0.006 {
        return None;
    }
    Some([0, 1, 2].map(|i| (sum[best][i] / total).round().clamp(0.0, 255.0) as u8))
}

fn rgb_to_hsl(p: [u8; 3]) -> (f32, f32, f32) {
    let [r, g, b] = p.map(|c| c as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r { ((g - b) / d).rem_euclid(6.0) } else if max == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
    (h * 60.0, s, l)
}

fn decode(bytes: &[u8]) -> Option<Option<[u8; 3]>> {
    let img = image::load_from_memory(bytes).ok()?.thumbnail(32, 32).to_rgb8();
    let px: Vec<[u8; 3]> = img.pixels().map(|p| p.0).collect();
    Some(pick_color(&px))
}

impl PaletteCache {
    fn get(&self, k: &str) -> Option<Option<[u8; 3]>> {
        self.map.lock().ok()?.0.get(k).copied()
    }
    fn put(&self, k: String, v: Option<[u8; 3]>) {
        if let Ok(mut g) = self.map.lock() {
            if g.0.insert(k.clone(), v).is_none() {
                g.1.push_back(k);
                if g.1.len() > CACHE_CAP {
                    if let Some(old) = g.1.pop_front() {
                        g.0.remove(&old);
                    }
                }
            }
        }
    }

    pub async fn color(&self, url: &str) -> Option<[u8; 3]> {
        let own = music_core::local::is_local(url) || music_core::books::is_book(url);
        if !own && !allowed(url) {
            return None;
        }
        if let Some(v) = self.get(url) {
            return v;
        }
        if own {
            let u = url.to_string();
            let v = tokio::task::spawn_blocking(move || decode(&crate::local_files::cover(&u)?)).await.ok()??;
            self.put(url.to_string(), v);
            return v;
        }
        let client = self.client.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(6)).build().unwrap_or_default());
        let resp = client.get(url).send().await.ok()?.error_for_status().ok()?;
        if resp.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
            return None;
        }
        let bytes = resp.bytes().await.ok()?;
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let v = tokio::task::spawn_blocking(move || decode(&bytes)).await.ok()??;
        self.put(url.to_string(), v);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_allowlist() {
        assert!(allowed("https://lh3.googleusercontent.com/abc=w60-h60"));
        assert!(allowed("https://i.ytimg.com/vi/x/hq.jpg"));
        assert!(!allowed("http://lh3.googleusercontent.com/a"));
        assert!(!allowed("https://evil.com/lh3.googleusercontent.com"));
        assert!(!allowed("https://googleusercontent.com.evil.com/a"));
        assert!(!allowed("file:///c:/x.png"));
    }
    #[test]
    fn neutral_image_has_no_accent() {
        let grey = vec![[120u8, 120, 120]; 1024];
        assert_eq!(pick_color(&grey), None);
        assert_eq!(pick_color(&vec![[0u8, 0, 0]; 1024]), None);
        assert_eq!(pick_color(&vec![[255u8, 255, 255]; 1024]), None);
    }
    #[test]
    fn dominant_hue_wins() {
        let mut px = vec![[200u8, 60, 40]; 700];
        px.extend(vec![[40u8, 60, 200]; 100]);
        px.extend(vec![[20u8, 20, 20]; 224]);
        let c = pick_color(&px).unwrap();
        assert!(c[0] > c[2], "red-ish expected, got {c:?}");
    }
    #[test]
    fn decodes_png_bytes() {
        let mut img = image::RgbImage::new(8, 8);
        for p in img.pixels_mut() {
            *p = image::Rgb([30, 160, 90]);
        }
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut buf, image::ImageFormat::Png).unwrap();
        let c = decode(buf.get_ref()).unwrap().unwrap();
        assert!(c[1] > c[0] && c[1] > c[2]);
    }
}
