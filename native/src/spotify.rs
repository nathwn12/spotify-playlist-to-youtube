//! Spotify public playlist read: embed metadata + anonymous pathfinder.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT_LANGUAGE, AUTHORIZATION, USER_AGENT};
use serde_json::{json, Value};
use sha1::Sha1;

use crate::model::{AppError, Playlist, Result, Track};

type HmacSha1 = Hmac<Sha1>;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120 Safari/537.36";
const DEFAULT_QHASH: &str = "21ea11a6ac75a5f3e01fd365d29c18e0a4a8b7dc09f89bbb5d73910190c6acaf";
const HTTP_TIMEOUT: Duration = Duration::from_secs(25);
const BUNDLE_TIMEOUT: Duration = Duration::from_secs(60);
const PAGE_SPACING: Duration = Duration::from_millis(200);
const BACKOFF: Duration = Duration::from_secs(1);
const BUNDLE_TTL: Duration = Duration::from_secs(600);
const TOKEN_EARLY_MS: i64 = 120_000;
const PLAYLIST_ID_LEN: usize = 22;
const PLAYLIST_ID_ERROR: &str =
    "not a spotify playlist url — a playlist id is 22 letters or digits";

struct CachedToken {
    value: String,
    exp_ms: i64,
}

struct CachedBundle {
    secrets: HashMap<u32, String>,
    qhash: String,
    at: Instant,
}

pub struct SpotifyClient {
    http: reqwest::Client,
    token: tokio::sync::Mutex<Option<CachedToken>>,
    bundle: tokio::sync::Mutex<Option<CachedBundle>>,
}

impl Default for SpotifyClient {
    fn default() -> Self {
        Self::new()
    }
}

impl SpotifyClient {
    pub fn new() -> Self {
        let mut headers = HeaderMap::new();
        headers.insert(USER_AGENT, HeaderValue::from_static(UA));
        headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("en-US,en;q=0.9"));
        let http = reqwest::Client::builder()
            .default_headers(headers)
            .timeout(HTTP_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            http,
            token: tokio::sync::Mutex::new(None),
            bundle: tokio::sync::Mutex::new(None),
        }
    }

    fn extract_playlist_id(url: &str) -> Result<String> {
        let marker = "playlist/";
        let start = match url.find(marker) {
            Some(pos) => pos + marker.len(),
            None => return Err(AppError::user(PLAYLIST_ID_ERROR)),
        };
        let id: String = url[start..]
            .chars()
            .take(PLAYLIST_ID_LEN + 1)
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if id.len() != PLAYLIST_ID_LEN {
            return Err(AppError::user(PLAYLIST_ID_ERROR));
        }
        Ok(id)
    }

    fn now_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    fn url_encode(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for &b in s.as_bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                    out.push(b as char)
                }
                _ => out.push_str(&format!("%{:02X}", b)),
            }
        }
        out
    }

    fn sp_totp(key: &str, ts_ms: i64) -> Result<String> {
        let ctr = ts_ms.div_euclid(1000).div_euclid(30) as u64;
        let mut mac = HmacSha1::new_from_slice(key.as_bytes())
            .map_err(|e| AppError::parse(format!("spotify totp key unusable: {}", e)))?;
        mac.update(&ctr.to_be_bytes());
        let d = mac.finalize().into_bytes();
        let o = (d[19] & 0x0f) as usize;
        let n = u32::from_be_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]) & 0x7fff_ffff;
        Ok(format!("{:06}", n % 1_000_000))
    }

    fn hex_val(chars: &[char], start: usize, n: usize) -> Option<u32> {
        if start + n > chars.len() {
            return None;
        }
        let mut v = 0u32;
        for &c in &chars[start..start + n] {
            v = v.checked_mul(16)?.checked_add(c.to_digit(16)?)?;
        }
        Some(v)
    }

    // The bundle stores the TOTP secret as an escaped JavaScript string literal;
    // Python reproduces `unicode_escape` before XOR-obfuscation.
    fn decode_unicode_escape(raw: &str) -> String {
        let chars: Vec<char> = raw.chars().collect();
        let mut out = String::with_capacity(raw.len());
        let mut i = 0;
        while i < chars.len() {
            if chars[i] != '\\' {
                out.push(chars[i]);
                i += 1;
                continue;
            }
            if i + 1 >= chars.len() {
                out.push('\\');
                break;
            }
            let c = chars[i + 1];
            let simple = match c {
                'n' => Some('\n'),
                'r' => Some('\r'),
                't' => Some('\t'),
                'b' => Some('\u{8}'),
                'f' => Some('\u{c}'),
                'v' => Some('\u{b}'),
                'a' => Some('\u{7}'),
                '\\' => Some('\\'),
                '\'' => Some('\''),
                '"' => Some('"'),
                _ => None,
            };
            if let Some(ch) = simple {
                out.push(ch);
                i += 2;
                continue;
            }
            if c == 'x' || c == 'u' || c == 'U' {
                let n = match c {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                if let Some(v) = Self::hex_val(&chars, i + 2, n) {
                    if let Some(ch) = char::from_u32(v) {
                        out.push(ch);
                        i += 2 + n;
                        continue;
                    }
                }
            }
            if ('0'..='7').contains(&c) {
                let mut v = c.to_digit(8).unwrap_or(0);
                let mut used = 1;
                while used < 3 && i + 1 + used < chars.len() {
                    match chars[i + 1 + used].to_digit(8) {
                        Some(d) => {
                            v = v.saturating_mul(8).saturating_add(d);
                            used += 1;
                        }
                        None => break,
                    }
                }
                if let Some(ch) = char::from_u32(v) {
                    out.push(ch);
                }
                i += 1 + used;
                continue;
            }
            out.push('\\');
            out.push(c);
            i += 2;
        }
        out
    }

    fn derive_key(secret: &str) -> String {
        let raw = Self::decode_unicode_escape(secret);
        let mut key = String::with_capacity(raw.len() * 3);
        for (i, c) in raw.chars().enumerate() {
            key.push_str(&((c as u32) ^ ((i % 33) + 9) as u32).to_string());
        }
        key
    }

    fn parse_js_string(s: &str, start: usize) -> Option<(String, usize)> {
        let quote = s[start..].chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let mut out = String::new();
        let mut i = start + quote.len_utf8();
        while i < s.len() {
            let ch = s[i..].chars().next()?;
            if ch == quote {
                return Some((out, i + ch.len_utf8()));
            }
            if ch == '\\' {
                out.push('\\');
                i += 1;
                let next = s[i..].chars().next()?;
                out.push(next);
                i += next.len_utf8();
            } else {
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        None
    }

    fn find_bundle_url(home: &str) -> Option<String> {
        let marker = "open.spotifycdn.com/cdn/build/web-player/web-player.";
        let mut from = 0usize;
        while let Some(rel) = home[from..].find(marker) {
            let pos = from + rel;
            from = pos + marker.len();
            let hash_at = pos + marker.len();
            let hash: String = home[hash_at..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            if hash.is_empty() || !home[hash_at + hash.len()..].starts_with(".js") {
                continue;
            }
            let prefix = &home[..pos];
            let scheme = if prefix.ends_with("https://") {
                "https://"
            } else if prefix.ends_with("http://") {
                "http://"
            } else {
                continue;
            };
            return Some(format!("{}{}{}.js", scheme, marker, hash));
        }
        None
    }

    fn find_secrets(js: &str) -> HashMap<u32, String> {
        let mut out = HashMap::new();
        let mut from = 0usize;
        while let Some(rel) = js[from..].find("secret:") {
            let pos = from + rel + "secret:".len();
            from = pos;
            let mut i = pos;
            while js.as_bytes().get(i).is_some_and(u8::is_ascii_whitespace) {
                i += 1;
            }
            let (value, after) = match Self::parse_js_string(js, i) {
                Some(v) => v,
                None => continue,
            };
            let mut j = after;
            while js.as_bytes().get(j).is_some_and(u8::is_ascii_whitespace) {
                j += 1;
            }
            if js.as_bytes().get(j) != Some(&b',') {
                continue;
            }
            j += 1;
            while js.as_bytes().get(j).is_some_and(u8::is_ascii_whitespace) {
                j += 1;
            }
            if !js[j..].starts_with("version:") {
                continue;
            }
            j += "version:".len();
            let digits: String = js[j..].chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(ver) = digits.parse::<u32>() {
                out.entry(ver).or_insert(value);
            }
        }
        out
    }

    fn find_query_hash(js: &str) -> Option<String> {
        let marker = "\"fetchPlaylist\",\"query\",\"";
        let pos = js.find(marker)?;
        let tail = &js[pos + marker.len()..];
        let hash: String = tail.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        if hash.len() == 64 {
            Some(hash)
        } else {
            None
        }
    }

    fn parse_next_data(html: &str) -> Option<(String, Option<String>)> {
        let pos = html.find("__NEXT_DATA__")?;
        let gt = html[pos..].find('>')? + pos + 1;
        let end = html[gt..].find("</script>")? + gt;
        let v: Value = serde_json::from_str(html[gt..end].trim()).ok()?;
        let entity = v
            .get("props")?
            .get("pageProps")?
            .get("state")?
            .get("data")?
            .get("entity")?;
        let name = entity
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let cover = Self::cover_url(entity.get("coverArt"));
        Some((name, cover))
    }

    fn cover_url(node: Option<&Value>) -> Option<String> {
        let sources = match node? {
            Value::Array(a) => Some(a.as_slice()),
            Value::Object(_) => node?
                .get("sources")
                .and_then(Value::as_array)
                .map(|v| v.as_slice()),
            _ => None,
        }?;
        sources
            .iter()
            .filter_map(|s| s.get("url").and_then(Value::as_str))
            .find(|s| !s.is_empty())
            .map(str::to_string)
    }

    fn missing_variables(msg: &str) -> Vec<(String, String)> {
        let marker = "missing variable `";
        let type_marker = "`: for required GraphQL type `";
        let mut out = Vec::new();
        let mut rest = msg;
        while let Some(pos) = rest.find(marker) {
            rest = &rest[pos + marker.len()..];
            if !rest.starts_with('$') {
                break;
            }
            let name: String = rest[1..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            let after = &rest[1 + name.len()..];
            let tp = match after.find(type_marker) {
                Some(p) => p + type_marker.len(),
                None => break,
            };
            let typ: String = after[tp..]
                .chars()
                .take_while(|c| !c.is_whitespace() && *c != '`')
                .collect();
            if !name.is_empty() && !typ.is_empty() {
                out.push((name, typ));
            }
            rest = &after[tp..];
        }
        out
    }

    fn enforce_total(declared: usize, fetched: usize) -> Result<()> {
        if fetched < declared {
            Err(AppError::source(format!(
                "Spotify reports {} tracks, fetched {} — refusing to transfer a partial playlist",
                declared, fetched
            )))
        } else {
            Ok(())
        }
    }

    fn take_items(tracks: &mut Vec<Track>, items: Option<&Value>) {
        let Some(items) = items.and_then(Value::as_array) else {
            return;
        };
        for item in items {
            let data = item.get("itemV2").and_then(|x| x.get("data"));
            let kind = data
                .and_then(|d| d.get("__typename"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if kind != "Track" && kind != "Episode" {
                tracks.push(Track::default());
                continue;
            }
            let Some(d) = data else {
                tracks.push(Track::default());
                continue;
            };
            let title = d
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let artist = d
                .get("artists")
                .and_then(|a| a.get("items"))
                .and_then(Value::as_array)
                .map(|xs| {
                    xs.iter()
                        .filter_map(|a| {
                            a.get("profile")
                                .and_then(|p| p.get("name"))
                                .and_then(Value::as_str)
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            let album = d
                .get("albumOfTrack")
                .and_then(|a| a.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let duration_ms = d
                .get("trackDuration")
                .and_then(|t| t.get("totalMilliseconds"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            tracks.push(Track {
                title,
                artist,
                album,
                duration_ms,
            });
        }
    }

    async fn http_get(
        &self,
        url: &str,
        timeout: Duration,
        bearer: Option<&str>,
    ) -> Result<(u16, String)> {
        let mut retried_429 = false;
        let mut retried_5xx = false;
        loop {
            let mut req = self.http.get(url).timeout(timeout);
            if let Some(token) = bearer {
                req = req.header(AUTHORIZATION, format!("Bearer {}", token));
            }
            let resp = req.send().await.map_err(|e| {
                if e.is_timeout() {
                    AppError::transient("spotify network timeout")
                } else {
                    AppError::transient(format!("spotify network error: {}", e))
                }
            })?;
            let status = resp.status().as_u16();
            let body = resp
                .text()
                .await
                .map_err(|e| AppError::transient(format!("spotify network read error: {}", e)))?;
            if status == 429 && !retried_429 {
                retried_429 = true;
                tokio::time::sleep(BACKOFF).await;
                continue;
            }
            if status == 429 {
                return Err(AppError::throttle("spotify rate limited (HTTP 429)"));
            }
            if (500..=599).contains(&status) && !retried_5xx {
                retried_5xx = true;
                tokio::time::sleep(BACKOFF).await;
                continue;
            }
            if (500..=599).contains(&status) {
                return Err(AppError::transient(format!(
                    "spotify server error (HTTP {})",
                    status
                )));
            }
            return Ok((status, body));
        }
    }

    async fn bundle(&self) -> Result<(HashMap<u32, String>, String)> {
        {
            let guard = self.bundle.lock().await;
            if let Some(b) = guard.as_ref() {
                if b.at.elapsed() < BUNDLE_TTL {
                    return Ok((b.secrets.clone(), b.qhash.clone()));
                }
            }
        }
        let (status, home) = self
            .http_get("https://open.spotify.com/", HTTP_TIMEOUT, None)
            .await?;
        if status != 200 {
            return Err(AppError::source(format!(
                "spotify home refused (HTTP {})",
                status
            )));
        }
        let url = Self::find_bundle_url(&home).ok_or_else(|| {
            AppError::parse("spotify player bundle not found (open.spotify.com layout changed?)")
        })?;
        let (status, js) = self.http_get(&url, BUNDLE_TIMEOUT, None).await?;
        if status != 200 {
            return Err(AppError::source(format!(
                "spotify player bundle refused (HTTP {})",
                status
            )));
        }
        let secrets = Self::find_secrets(&js);
        if secrets.is_empty() {
            return Err(AppError::parse(
                "spotify totp secrets not found (player bundle changed?)",
            ));
        }
        // The persisted hash is a fallback for a bundle that omits the query hash.
        let qhash = Self::find_query_hash(&js).unwrap_or_else(|| DEFAULT_QHASH.to_string());
        let mut guard = self.bundle.lock().await;
        *guard = Some(CachedBundle {
            secrets: secrets.clone(),
            qhash: qhash.clone(),
            at: Instant::now(),
        });
        Ok((secrets, qhash))
    }

    async fn anon_token(&self) -> Result<String> {
        let now = Self::now_ms();
        {
            let guard = self.token.lock().await;
            if let Some(t) = guard.as_ref() {
                if now < t.exp_ms.saturating_sub(TOKEN_EARLY_MS) {
                    return Ok(t.value.clone());
                }
            }
        }
        let (secrets, _) = self.bundle().await?;
        let version = *secrets.keys().max().ok_or_else(|| {
            AppError::parse("spotify totp secrets not found (player bundle changed?)")
        })?;
        let secret = secrets.get(&version).ok_or_else(|| {
            AppError::parse("spotify totp secrets not found (player bundle changed?)")
        })?;
        let key = Self::derive_key(secret);
        let server_ms = match self
            .http_get(
                "https://open.spotify.com/api/server-time",
                HTTP_TIMEOUT,
                None,
            )
            .await
        {
            Ok((200, body)) => serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v.get("serverTime").and_then(Value::as_i64))
                .map(|s| s.saturating_mul(1000))
                .unwrap_or(0),
            _ => 0,
        };
        let totp = Self::sp_totp(&key, now)?;
        let totp_server = if server_ms == 0 {
            "unavailable".to_string()
        } else {
            Self::sp_totp(&key, server_ms)?
        };
        let ts = now.div_euclid(1000).to_string();
        let qs = format!(
            "reason=transport&productType=web-player&totp={}&totpVer={}&ts={}&totpServer={}",
            Self::url_encode(&totp),
            version,
            Self::url_encode(&ts),
            Self::url_encode(&totp_server)
        );
        let (status, body) = self
            .http_get(
                &format!("https://open.spotify.com/api/token?{}", qs),
                HTTP_TIMEOUT,
                None,
            )
            .await?;
        if status != 200 {
            return Err(AppError::source(format!(
                "spotify keyless token refused (HTTP {})",
                status
            )));
        }
        let v: Value = serde_json::from_str(&body).map_err(|_| {
            AppError::parse("spotify keyless token unreadable (player api changed?)")
        })?;
        let token = v
            .get("accessToken")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if token.is_empty() {
            return Err(AppError::parse(
                "spotify keyless token empty (player api changed?)",
            ));
        }
        let exp = v
            .get("accessTokenExpirationTimestampMs")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let exp_ms = if exp > 0 {
            exp
        } else {
            now.saturating_add(3_600_000)
        };
        let mut guard = self.token.lock().await;
        *guard = Some(CachedToken {
            value: token.clone(),
            exp_ms,
        });
        Ok(token)
    }

    async fn playlist_page(
        &self,
        pid: &str,
        offset: usize,
        limit: usize,
        token: &str,
        qhash: &str,
    ) -> Result<Value> {
        let mut variables = json!({
            "uri": format!("spotify:playlist:{}", pid),
            "offset": offset,
            "limit": limit,
            "enableWatchFeedEntrypoint": false,
            "includeEpisodeContentRatingsV2": false,
        });
        let extensions = json!({"persistedQuery": {"version": 1, "sha256Hash": qhash}});
        for attempt in 0..6 {
            let url = format!(
                "https://api-partner.spotify.com/pathfinder/v1/query?operationName=fetchPlaylist&variables={}&extensions={}",
                Self::url_encode(&variables.to_string()),
                Self::url_encode(&extensions.to_string())
            );
            let (status, body) = self.http_get(&url, HTTP_TIMEOUT, Some(token)).await?;
            if status == 401 || status == 403 {
                let mut guard = self.token.lock().await;
                *guard = None;
            }
            if status != 200 {
                return Err(AppError::source(format!(
                    "spotify full-list refused (HTTP {})",
                    status
                )));
            }
            let v: Value = serde_json::from_str(&body).map_err(|_| {
                AppError::parse("spotify full-list unreadable (partner response not json)")
            })?;
            let mut missing = Vec::new();
            if let Some(errs) = v.get("errors").and_then(Value::as_array) {
                for e in errs {
                    let msg = e.get("message").and_then(Value::as_str).unwrap_or("");
                    missing.extend(Self::missing_variables(msg));
                }
                if missing.is_empty() {
                    let first = errs
                        .first()
                        .and_then(|e| e.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error");
                    let short: String = first.chars().take(120).collect();
                    return Err(AppError::source(format!(
                        "spotify full-list refused ({})",
                        short
                    )));
                }
            }
            if !missing.is_empty() {
                if let Some(obj) = variables.as_object_mut() {
                    for (name, typ) in missing {
                        let val = if typ.contains("Boolean") {
                            json!(false)
                        } else if typ.contains("Int") || typ.contains("Float") {
                            json!(0)
                        } else {
                            json!("")
                        };
                        obj.insert(name, val);
                    }
                }
                if attempt + 1 < 6 {
                    continue;
                }
                return Err(AppError::parse(
                    "spotify full-list refused (unresolved missing variables)",
                ));
            }
            return v
                .get("data")
                .and_then(|d| d.get("playlistV2"))
                .cloned()
                .ok_or_else(|| {
                    AppError::parse("spotify full-list unreadable (partner shape changed?)")
                });
        }
        Err(AppError::source("spotify full-list refused"))
    }
}

#[async_trait::async_trait]
impl crate::model::SpotifyApi for SpotifyClient {
    async fn fetch_playlist(&self, url: &str) -> Result<Playlist> {
        let pid = Self::extract_playlist_id(url)?;
        let mut name = String::new();
        let mut cover: Option<String> = None;
        if let Ok((status, html)) = self
            .http_get(
                &format!("https://open.spotify.com/embed/playlist/{}", pid),
                HTTP_TIMEOUT,
                None,
            )
            .await
        {
            if status == 200 {
                if let Some((n, c)) = Self::parse_next_data(&html) {
                    name = n;
                    cover = c;
                }
            }
        }
        let token = self.anon_token().await?;
        let (_secrets, qhash) = self.bundle().await?;
        let first = self.playlist_page(&pid, 0, 100, &token, &qhash).await?;
        let typename = first
            .get("__typename")
            .and_then(Value::as_str)
            .unwrap_or("no playlist");
        if typename != "Playlist" {
            return Err(AppError::source(format!(
                "spotify full-list refused ({} — private/deleted link?)",
                typename
            )));
        }
        if let Some(n) = first.get("name").and_then(Value::as_str) {
            if !n.is_empty() {
                name = n.to_string();
            }
        }
        cover = Self::cover_url(first.get("images"))
            .or_else(|| Self::cover_url(first.get("coverArt")))
            .or(cover);
        let content = first.get("content");
        let declared = content
            .and_then(|c| c.get("totalCount"))
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
            })
            .unwrap_or(0) as usize;
        if declared == 0 {
            return Err(AppError::source(
                "Spotify did not report a declared total — refusing to transfer a possibly partial playlist",
            ));
        }
        let mut tracks = Vec::with_capacity(declared.min(10_000));
        Self::take_items(&mut tracks, content.and_then(|c| c.get("items")));
        tracks.truncate(declared);
        let mut offset = tracks.len();
        while offset < declared {
            tokio::time::sleep(PAGE_SPACING).await;
            let page = self
                .playlist_page(&pid, offset, 100, &token, &qhash)
                .await?;
            let items = page.get("content").and_then(|c| c.get("items"));
            let count = items.and_then(Value::as_array).map_or(0, Vec::len);
            if count == 0 {
                break;
            }
            Self::take_items(&mut tracks, items);
            tracks.truncate(declared);
            if tracks.len() >= declared {
                break;
            }
            offset = offset.saturating_add(count);
        }
        Self::enforce_total(declared, tracks.len())?;
        if tracks.is_empty() {
            return Err(AppError::source("empty playlist (no tracks in spotify)"));
        }
        Ok(Playlist {
            id: pid,
            name,
            cover,
            total: declared,
            tracks,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ErrKind, SpotifyApi};

    const EMBED_FIXTURE: &str = r#"<html><head><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{"title":"Fixture Playlist","coverArt":{"sources":[{"url":"https://i.scdn.co/image/fixture"}]}}}}}}}</script></head></html>"#;

    #[test]
    fn playlist_id_extraction_table() {
        let cases = [
            (
                "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc",
                "37i9dQZF1DXcBWIGoYBM5M",
            ),
            (
                "open.spotify.com/embed/playlist/37i9dQZF1DXcBWIGoYBM5N?utm=1",
                "37i9dQZF1DXcBWIGoYBM5N",
            ),
            (
                "junk playlist/37i9dQZF1DXcBWIGoYBM5P embedded",
                "37i9dQZF1DXcBWIGoYBM5P",
            ),
            (
                "playlist/37i9dQZF1DXcBWIGoYBM5Q-def",
                "37i9dQZF1DXcBWIGoYBM5Q",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(
                SpotifyClient::extract_playlist_id(input).map_err(|e| e.kind),
                Ok(expected.to_string())
            );
        }
        for input in [
            "",
            "https://open.spotify.com/track/123",
            "playlist/",
            "spotify:playlist:abc123",
        ] {
            assert_eq!(
                SpotifyClient::extract_playlist_id(input)
                    .err()
                    .map(|e| e.kind),
                Some(ErrKind::User)
            );
        }
    }

    #[test]
    fn an_id_longer_than_22_chars_is_refused() {
        let input = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5Mhttps";
        let error = SpotifyClient::extract_playlist_id(input).expect_err("27 chars is not an id");
        assert_eq!(error.kind, ErrKind::User);
        assert!(
            error.msg.contains("22"),
            "the error must name the required length: {}",
            error.msg
        );
    }

    #[test]
    fn next_data_fixture_parse() {
        let (name, cover) = SpotifyClient::parse_next_data(EMBED_FIXTURE).expect("fixture parses");
        assert_eq!(name, "Fixture Playlist");
        assert_eq!(cover.as_deref(), Some("https://i.scdn.co/image/fixture"));
        assert!(SpotifyClient::parse_next_data("<html>no data</html>").is_none());
    }

    #[test]
    fn short_read_refused() {
        assert_eq!(
            SpotifyClient::enforce_total(5, 4).err().map(|e| e.kind),
            Some(ErrKind::Source)
        );
        assert!(SpotifyClient::enforce_total(5, 5).is_ok());
    }

    #[test]
    fn totp_rfc6238_sha1_vectors() {
        let key = "12345678901234567890";
        assert_eq!(SpotifyClient::sp_totp(key, 0).expect("totp"), "755224");
        assert_eq!(SpotifyClient::sp_totp(key, 59_000).expect("totp"), "287082");
        assert_eq!(
            SpotifyClient::sp_totp(key, 1_111_111_109_000).expect("totp"),
            "081804"
        );
    }

    #[test]
    fn bundle_secret_and_query_hash_parse() {
        let js = r#"var a={secret:"test-secret",version:5};var b=["fetchPlaylist","query","21ea11a6ac75a5f3e01fd365d29c18e0a4a8b7dc09f89bbb5d73910190c6acaf"];"#;
        let secrets = SpotifyClient::find_secrets(js);
        assert_eq!(secrets.get(&5).map(String::as_str), Some("test-secret"));
        assert_eq!(
            SpotifyClient::find_query_hash(js).as_deref(),
            Some(DEFAULT_QHASH)
        );
        assert_eq!(
            SpotifyClient::derive_key("test-secret"),
            "1251111201203212510611599119103"
        );
        assert_eq!(SpotifyClient::decode_unicode_escape("\\x41\\n"), "A\n");
        assert_eq!(SpotifyClient::decode_unicode_escape("\\\\"), "\\");
    }

    #[test]
    fn bundle_url_skips_css_match() {
        let home = r#"<html><link rel="stylesheet" href="https://open.spotifycdn.com/cdn/build/web-player/web-player.6bc15714.css"/><script src="https://open.spotifycdn.com/cdn/build/web-player/web-player.122bee53.js"></script></html>"#;
        assert_eq!(
            SpotifyClient::find_bundle_url(home).as_deref(),
            Some("https://open.spotifycdn.com/cdn/build/web-player/web-player.122bee53.js")
        );
    }

    #[tokio::test]
    #[ignore]
    async fn live_today_top_hits() {
        let client = SpotifyClient::new();
        let pl = client
            .fetch_playlist("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M")
            .await
            .expect("live fetch failed");
        println!("name={} total={} id={}", pl.name, pl.total, pl.id);
        for (i, t) in pl.tracks.iter().take(3).enumerate() {
            println!(
                "{}: {} — {} ({} ms)",
                i + 1,
                t.title,
                t.artist,
                t.duration_ms
            );
        }
        assert!(pl.total > 0);
        assert_eq!(pl.tracks.len(), pl.total);
    }
}
