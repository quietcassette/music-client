//! PO-token provider abstraction (REQUIREMENTS.md 9).
//!
//! rustypipe 0.11.4 has NO public hook to inject an external token: its only supported
//! integration is the `rustypipe-botguard` binary (see `remote::build_client_with_botguard`).
//! This module is the modular provider layer: RAM-only cache, request coalescing,
//! 5 s timeout, and an optional loopback-only bgutil-compatible HTTP client. Tokens it
//! produces are for consumers that accept an external token (e.g. a future transport);
//! the default Tv/iOS/Android clients need none. Session cookies are never passed.

use crate::client_policy::PlayerClient;
use crate::clock::Clock;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::OnceCell;

pub const TOKEN_TIMEOUT: Duration = Duration::from_secs(5);
/// Used when the provider gives no usable expiry.
const DEFAULT_TTL_MS: u64 = 30 * 60 * 1000;
const MAX_RESPONSE_BYTES: usize = 64 * 1024;

/// Binding context: tokens are never reused across clients or bindings.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TokenContext {
    pub client: PlayerClient,
    /// Visitor data or other content binding. Never a session cookie.
    pub binding: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PoToken {
    pub token: String,
    pub valid_until_ms: u64,
}

impl std::fmt::Debug for PoToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PoToken").field("token", &"<redacted>").field("valid_until_ms", &self.valid_until_ms).finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    #[error("token provider not configured")]
    NotConfigured,
    #[error("token request timed out")]
    Timeout,
    #[error("token provider unreachable")]
    Unreachable,
    #[error("token provider returned an invalid response")]
    BadResponse,
    #[error("provider endpoint must be loopback http")]
    NotLoopback,
}

#[allow(async_fn_in_trait)]
pub trait PoTokenProvider: Send + Sync {
    async fn fetch(&self, ctx: &TokenContext) -> Result<PoToken, TokenError>;
}

/// Provider used when none is configured.
pub struct NoProvider;
impl PoTokenProvider for NoProvider {
    async fn fetch(&self, _: &TokenContext) -> Result<PoToken, TokenError> {
        Err(TokenError::NotConfigured)
    }
}

/// RAM-only cache + coalescing + timeout around any provider.
pub struct PoTokenManager<P: PoTokenProvider> {
    provider: P,
    clock: Arc<dyn Clock>,
    timeout: Duration,
    cache: Mutex<HashMap<TokenContext, PoToken>>,
    inflight: Mutex<HashMap<TokenContext, Arc<OnceCell<Result<PoToken, TokenError>>>>>,
}

/// Refetch this long before expiry.
const REFRESH_MARGIN_MS: u64 = 60_000;

impl<P: PoTokenProvider> PoTokenManager<P> {
    pub fn new(provider: P, clock: Arc<dyn Clock>) -> Self {
        Self::with_timeout(provider, clock, TOKEN_TIMEOUT)
    }
    pub fn with_timeout(provider: P, clock: Arc<dyn Clock>, timeout: Duration) -> Self {
        Self { provider, clock, timeout, cache: Mutex::default(), inflight: Mutex::default() }
    }

    pub async fn get(&self, ctx: &TokenContext) -> Result<PoToken, TokenError> {
        let now = self.clock.now_ms();
        if let Some(t) = self.cache.lock().unwrap().get(ctx) {
            if t.valid_until_ms > now + REFRESH_MARGIN_MS {
                return Ok(t.clone());
            }
        }
        let cell = self.inflight.lock().unwrap().entry(ctx.clone()).or_insert_with(|| Arc::new(OnceCell::new())).clone();
        let res = cell
            .get_or_init(|| async {
                match tokio::time::timeout(self.timeout, self.provider.fetch(ctx)).await {
                    Ok(r) => r,
                    Err(_) => Err(TokenError::Timeout),
                }
            })
            .await
            .clone();
        {
            let mut m = self.inflight.lock().unwrap();
            if m.get(ctx).is_some_and(|c| Arc::ptr_eq(c, &cell)) {
                m.remove(ctx);
            }
        }
        if let Ok(t) = &res {
            self.cache.lock().unwrap().insert(ctx.clone(), t.clone());
        }
        res
    }

    /// Drop cached tokens for one client (recovery attempt 1, 9.4).
    pub fn invalidate_client(&self, c: PlayerClient) {
        self.cache.lock().unwrap().retain(|k, _| k.client != c);
    }
    pub fn invalidate_all(&self) {
        self.cache.lock().unwrap().clear();
    }
}

// ---- loopback bgutil-compatible client ----------------------------------------------------

/// Validated `http://127.0.0.1|localhost|[::1]:port`. No userinfo, no path tricks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopbackEndpoint {
    pub addr: std::net::SocketAddr,
}

impl LoopbackEndpoint {
    pub fn parse(s: &str) -> Result<Self, TokenError> {
        use std::net::{IpAddr, Ipv4Addr, SocketAddr};
        let u = url::Url::parse(s).map_err(|_| TokenError::NotLoopback)?;
        if u.scheme() != "http" || !u.username().is_empty() || u.password().is_some() {
            return Err(TokenError::NotLoopback);
        }
        let ip = match u.host() {
            Some(url::Host::Ipv4(a)) if a.is_loopback() => IpAddr::V4(a),
            Some(url::Host::Ipv6(a)) if a.is_loopback() => IpAddr::V6(a),
            // Never resolve names: "localhost" maps straight to 127.0.0.1.
            Some(url::Host::Domain(d)) if d.eq_ignore_ascii_case("localhost") => IpAddr::V4(Ipv4Addr::LOCALHOST),
            _ => return Err(TokenError::NotLoopback),
        };
        Ok(Self { addr: SocketAddr::new(ip, u.port().unwrap_or(4416)) })
    }
}

/// bgutil-ytdlp-pot-provider style server: `POST /get_pot {"content_binding": ...}`.
/// Response field spellings (`poToken`/`po_token`, `expiresAt`/`expires_at`) are accepted
/// both ways. Redirects are never followed. NOT verified against a live bgutil server.
pub struct BgutilProvider {
    endpoint: LoopbackEndpoint,
    clock: Arc<dyn Clock>,
}

impl BgutilProvider {
    pub fn new(endpoint: LoopbackEndpoint, clock: Arc<dyn Clock>) -> Self {
        Self { endpoint, clock }
    }
}

impl PoTokenProvider for BgutilProvider {
    async fn fetch(&self, ctx: &TokenContext) -> Result<PoToken, TokenError> {
        let body = serde_json::json!({ "content_binding": ctx.binding }).to_string();
        let req = format!(
            "POST /get_pot HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.endpoint.addr,
            body.len(),
            body
        );
        let mut s = tokio::net::TcpStream::connect(self.endpoint.addr).await.map_err(|_| TokenError::Unreachable)?;
        s.write_all(req.as_bytes()).await.map_err(|_| TokenError::Unreachable)?;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = s.read(&mut chunk).await.map_err(|_| TokenError::Unreachable)?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() > MAX_RESPONSE_BYTES {
                return Err(TokenError::BadResponse);
            }
        }
        parse_response(&buf, self.clock.now_ms())
    }
}

pub fn parse_response(raw: &[u8], now_ms: u64) -> Result<PoToken, TokenError> {
    let text = std::str::from_utf8(raw).map_err(|_| TokenError::BadResponse)?;
    let (head, body) = text.split_once("\r\n\r\n").ok_or(TokenError::BadResponse)?;
    let status_line = head.lines().next().ok_or(TokenError::BadResponse)?;
    let status: u16 = status_line.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or(TokenError::BadResponse)?;
    if status != 200 {
        // Includes 3xx: redirects are not followed.
        return Err(TokenError::BadResponse);
    }
    let chunked = head.lines().any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"));
    let body = if chunked { dechunk(body).ok_or(TokenError::BadResponse)? } else { body.to_string() };
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|_| TokenError::BadResponse)?;
    let token = ["poToken", "po_token"].iter().find_map(|k| v.get(*k)).and_then(|t| t.as_str()).filter(|t| !t.is_empty()).ok_or(TokenError::BadResponse)?;
    let exp = ["expiresAt", "expires_at"].iter().find_map(|k| v.get(*k)).and_then(|e| match e {
        serde_json::Value::String(s) => parse_iso8601_ms(s),
        serde_json::Value::Number(n) => n.as_u64().map(|n| if n < 100_000_000_000 { n * 1000 } else { n }),
        _ => None,
    });
    let valid_until_ms = exp.filter(|e| *e > now_ms).unwrap_or(now_ms + DEFAULT_TTL_MS);
    Ok(PoToken { token: token.to_string(), valid_until_ms })
}

fn dechunk(body: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = body;
    loop {
        let (size_line, after) = rest.split_once("\r\n")?;
        let size = usize::from_str_radix(size_line.split(';').next()?.trim(), 16).ok()?;
        if size == 0 {
            return Some(out);
        }
        out.push_str(after.get(..size)?);
        rest = after.get(size..)?.strip_prefix("\r\n")?;
    }
}

/// `YYYY-MM-DDTHH:MM:SS[.fff]Z` -> unix ms. Other forms -> None.
pub fn parse_iso8601_ms(s: &str) -> Option<u64> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let (y, m, day): (i64, i64, i64) = (d.next()?.parse().ok()?, d.next()?.parse().ok()?, d.next()?.parse().ok()?);
    let (hms, frac) = time.split_once('.').unwrap_or((time, "0"));
    let mut t = hms.split(':');
    let (h, mi, sec): (i64, i64, i64) = (t.next()?.parse().ok()?, t.next()?.parse().ok()?, t.next()?.parse().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) || h > 23 || mi > 59 || sec > 60 || y < 1970 {
        return None;
    }
    // days from civil (Howard Hinnant)
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let ms: u64 = frac.chars().take(3).collect::<String>().parse::<u64>().ok().map(|v| v * 10u64.pow(3 - frac.chars().take(3).count() as u32)).unwrap_or(0);
    let secs = days * 86_400 + h * 3600 + mi * 60 + sec;
    u64::try_from(secs).ok().map(|s| s * 1000 + ms)
}
