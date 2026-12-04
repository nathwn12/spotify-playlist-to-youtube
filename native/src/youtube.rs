//! YouTube Music: cookie check, InnerTube search, create, add, read, cover.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use reqwest::header::{HeaderMap, HeaderValue, CONTENT_TYPE};
use reqwest::{Body, StatusCode};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};

use crate::model::{
    AddReply, AppError, Candidate, CreateReply, ErrKind, ExplicitEvidence, PlaylistRead, Privacy,
    Result, SharedStore, Store, YtApi,
};

const YT_KEY: &str = "AIzaSyC9XL3ZjWddXya6X74dJoCTL-WEYFDNX30";
const YT_ORIGIN: &str = "https://music.youtube.com";
const CLIENT_NAME: &str = "WEB_REMIX";
const CLIENT_VERSION: &str = "1.20251027.01.00";
const HL: &str = "en";
const GL: &str = "US";
const SEARCH_PARAMS: &str = "EgWKAQIIAWoQEAMQBBAJEAkQBRAK";
const TIMEOUT_SECS: u64 = 25;
const PROBE_TIMEOUT_SECS: u64 = 20;
const COVER_TIMEOUT_SECS: u64 = 10;
const SEARCH_BATCH_MAX: usize = 25;
const WORKERS_MAX: usize = 10;
const CREATE_INLINE_MAX: usize = 50;
const PLAYLIST_PAGE_MAX: usize = 200;
const PLAYLIST_PAGE_TRIES: usize = 2;
const COVER_MAX: usize = 2 * 1024 * 1024;
const COVER_CONFLICT_WAIT_MS: [u64; 3] = [200, 400, 800];
const COVER_DOWNLOAD_REFUSED: &str = "cover download was refused";
const COVER_TOO_LARGE: &str = "cover image is too large";
const DUPLICATE_TOAST: &str = "already in the playlist";

#[derive(Clone, Debug)]
pub struct HttpReply {
    pub status: StatusCode,
    pub text: String,
    pub retry_after: Option<u64>,
}

/// Upload target from the start reply: x-goog-upload-url wins; an upload id
/// alone reuses the start path with a resumable query.
pub fn cover_upload_target(start_url: &str, headers: &HeaderMap) -> Option<String> {
    fn value(h: &HeaderMap, name: &str) -> Option<String> {
        h.get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }
    if let Some(url) = value(headers, "x-goog-upload-url") {
        return Some(url);
    }
    let id =
        value(headers, "x-guploader-uploadid").or_else(|| value(headers, "X-Goog-Upload-Id"))?;
    fn escape(value: &str) -> String {
        let mut out = String::with_capacity(value.len());
        for b in value.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                out.push(char::from(b));
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    }
    let id = escape(&id);
    let sep = if start_url.contains('?') { '&' } else { '?' };
    Some(format!(
        "{start_url}{sep}upload_id={id}&upload_protocol=resumable"
    ))
}

/// Commit verdict: one exact STATUS_SUCCEEDED counts; STATUS_FAILED or a
/// top-level error object vetoes it.
pub fn cover_commit_ok(reply: &str) -> bool {
    let v = match serde_json::from_str::<Value>(reply) {
        Ok(v) if v.is_object() => v,
        _ => return false,
    };
    if v.get("error").is_some_and(Value::is_object) {
        return false;
    }
    let statuses = [
        v.get("status"),
        v.get("actionResult").and_then(|a| a.get("status")),
        v.get("actionResults")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|a| a.get("status")),
    ];
    let mut succeeded = false;
    for status in statuses.into_iter().flatten().filter_map(Value::as_str) {
        if status == "STATUS_FAILED" {
            return false;
        }
        succeeded |= status == "STATUS_SUCCEEDED";
    }
    succeeded
}

/// Usable image content type from the download reply, or its exact refusal.
pub fn cover_image_type(
    status: StatusCode,
    ctype: Option<&str>,
    len: usize,
) -> Result<&'static str> {
    if status != StatusCode::OK {
        return Err(AppError::transient(COVER_DOWNLOAD_REFUSED));
    }
    let ctype = ctype
        .and_then(|s| s.split(';').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let ctype = match ctype.as_deref() {
        Some("image/jpeg") => "image/jpeg",
        Some("image/png") => "image/png",
        _ => return Err(AppError::parse("cover download was not a JPEG or PNG")),
    };
    if len == 0 {
        return Err(AppError::transient("cover download was empty"));
    }
    if len > COVER_MAX {
        return Err(AppError::transient(COVER_TOO_LARGE));
    }
    Ok(ctype)
}

/// Only HTTP 409 is re-sent: at most four attempts, 200/400/800 ms apart.
pub async fn cover_commit_with_retry<F, Fut, S, Sus>(mut send: F, mut wait: S) -> Result<HttpReply>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<HttpReply>>,
    S: FnMut(Duration) -> Sus,
    Sus: Future<Output = ()>,
{
    let mut attempt = 0usize;
    loop {
        let reply = send().await?;
        if reply.status != StatusCode::CONFLICT || attempt == COVER_CONFLICT_WAIT_MS.len() {
            return Ok(reply);
        }
        wait(Duration::from_millis(COVER_CONFLICT_WAIT_MS[attempt])).await;
        attempt += 1;
    }
}

#[derive(Clone)]
pub struct Client {
    store: SharedStore,
    http: reqwest::Client,
}

impl Client {
    pub fn new(store: SharedStore) -> Self {
        crate::engine::enable_network_pacing();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(TIMEOUT_SECS))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { store, http }
    }

    fn cookie(&self) -> Result<String> {
        let raw = self.store.vault_get("yt").unwrap_or_default();
        let c = crate::store::normalize_cookie(&raw);
        if c.is_empty() {
            Err(AppError::auth(
                "no YouTube Music cookie saved — upload a full Cookie from music.youtube.com",
            ))
        } else {
            Ok(c)
        }
    }

    fn headers(&self) -> Result<HeaderMap> {
        Self::headers_for(&self.cookie()?)
    }

    fn search_headers() -> Result<HeaderMap> {
        // InnerTube search is anonymous: sending a cookie changes neither the reply nor its shape.
        let mut h = HeaderMap::new();
        put_header(&mut h, "content-type", "application/json")?;
        put_header(&mut h, "user-agent", "Mozilla/5.0")?;
        put_header(&mut h, "origin", YT_ORIGIN)?;
        put_header(&mut h, "referer", &format!("{}/", YT_ORIGIN))?;
        Ok(h)
    }

    fn headers_for(cookie: &str) -> Result<HeaderMap> {
        let auth = sapisid_hash(cookie)?;
        let mut h = HeaderMap::new();
        put_header(&mut h, "content-type", "application/json")?;
        put_header(&mut h, "user-agent", "Mozilla/5.0")?;
        put_header(&mut h, "origin", YT_ORIGIN)?;
        put_header(&mut h, "referer", &format!("{}/", YT_ORIGIN))?;
        put_header(&mut h, "cookie", cookie)?;
        put_header(&mut h, "authorization", &auth)?;
        put_header(&mut h, "x-origin", YT_ORIGIN)?;
        Ok(h)
    }

    async fn send_body(
        &self,
        url: &str,
        headers: HeaderMap,
        body: Body,
        timeout: Duration,
    ) -> Result<HttpReply> {
        let resp = self
            .http
            .post(url)
            .headers(headers)
            .body(body)
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| transport_error(&e))?;
        let status = resp.status();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());
        let text = resp.text().await.map_err(|e| transport_error(&e))?;
        Ok(HttpReply {
            status,
            text,
            retry_after,
        })
    }

    async fn post(
        &self,
        url: &str,
        headers: HeaderMap,
        body: &Value,
        timeout: Duration,
    ) -> Result<HttpReply> {
        let data = serde_json::to_vec(body)
            .map_err(|e| AppError::parse(format!("request encoding failed: {}", e)))?;
        self.send_body(url, headers, Body::from(data), timeout)
            .await
    }

    async fn search_once(&self, query: &str) -> Result<Vec<Candidate>> {
        let key = search_key(query);
        if let Some(hit) = search_cached(&*self.store, query) {
            return Ok(hit);
        }
        let body = json!({
            "context": {"client": client()},
            "query": query,
            "params": SEARCH_PARAMS,
        });
        let reply = self
            .post(
                &endpoint("search"),
                Self::search_headers()?,
                &body,
                Duration::from_secs(TIMEOUT_SECS),
            )
            .await?;
        if !reply.status.is_success() {
            crate::engine::Engine::note_retry_after(reply.retry_after.unwrap_or(0));
            return Err(with_retry(
                status_error(reply.status.as_u16(), false),
                reply.retry_after,
            ));
        }
        let j: Value = serde_json::from_str(&reply.text)
            .map_err(|_| AppError::parse("search reply was not JSON"))?;
        let cands = candidates_from_search_json(&j);
        let _ = self.store.search_cache_put(&key, &cands);
        Ok(cands)
    }

    async fn cover_start(&self, headers: HeaderMap) -> Result<String> {
        let url = format!("{YT_ORIGIN}/playlist_image_upload/playlist_custom_thumbnail");
        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .body(Body::from(Vec::new()))
            .timeout(Duration::from_secs(TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| transport_error(&e))?;
        if !resp.status().is_success() {
            return Err(AppError::transient("cover upload start was refused"));
        }
        cover_upload_target(&url, resp.headers())
            .ok_or_else(|| AppError::parse("cover upload start carried no upload URL"))
    }

    async fn fetch_image(&self, url: &str) -> Result<(Vec<u8>, &'static str)> {
        let mut resp = self
            .http
            .get(url)
            .header("user-agent", "Mozilla/5.0")
            .timeout(Duration::from_secs(COVER_TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| transport_error(&e))?;
        let status = resp.status();
        if status != StatusCode::OK {
            return Err(AppError::transient(COVER_DOWNLOAD_REFUSED));
        }
        let header_ctype = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let mut img = Vec::new();
        loop {
            let chunk = resp.chunk().await.map_err(|e| transport_error(&e))?;
            match chunk {
                None => break,
                Some(b) => {
                    img.extend_from_slice(&b);
                    if img.len() > COVER_MAX {
                        return Err(AppError::transient(COVER_TOO_LARGE));
                    }
                }
            }
        }
        let ctype = cover_image_type(status, header_ctype.as_deref(), img.len())?;
        Ok((img, ctype))
    }
}

/// Provider behaviour unverified — community/history evidence only: the evidenced
/// empty-create form omits `videoIds` rather than sending an empty array.
pub fn create_request_body(title: &str, privacy: Privacy, video_ids: &[String]) -> Value {
    let mut body = json!({
        "context": {"client": client()},
        "title": title,
        "description": "",
        "privacyStatus": privacy.as_yt(),
    });
    if !video_ids.is_empty() {
        body["videoIds"] = json!(video_ids);
    }
    body
}

#[async_trait]
impl YtApi for Client {
    async fn search(&self, query: &str) -> Result<Vec<Candidate>> {
        self.search_once(query).await
    }

    async fn search_batch(
        &self,
        queries: Vec<String>,
        workers: usize,
    ) -> Vec<Result<Vec<Candidate>>> {
        let client = self.clone();
        batch_with(queries, workers, SEARCH_BATCH_MAX, move |q| {
            let c = client.clone();
            async move { c.search_once(&q).await }
        })
        .await
    }

    async fn create_playlist(
        &self,
        title: &str,
        privacy: Privacy,
        video_ids: &[String],
    ) -> Result<CreateReply> {
        let inline: Vec<String> = video_ids
            .iter()
            .filter(|s| !s.is_empty())
            .take(CREATE_INLINE_MAX)
            .cloned()
            .collect();
        let body = create_request_body(title, privacy, &inline);
        let reply = match self
            .post(
                &endpoint("playlist/create"),
                self.headers()?,
                &body,
                Duration::from_secs(TIMEOUT_SECS),
            )
            .await
        {
            Ok(x) => x,
            Err(e) => return Err(AppError::write(format!(
                "the playlist create's reply was lost ({}), so the app cannot tell whether a playlist with this title was made. Nothing else was sent. Check your YouTube Music library: if that playlist is there, keep it — its link is in the address bar, and adding what is missing by hand finishes the transfer; if it is not there, nothing was created. This app will not create a second playlist while it cannot tell which happened",
                e.msg
            ))),
        };
        let status = reply.status;
        let text = reply.text;
        let code = status.as_u16();
        if code == 429 || code >= 500 {
            crate::engine::Engine::note_retry_after(reply.retry_after.unwrap_or(0));
            return Err(AppError::write(
                "the playlist create's reply was lost, so the app cannot tell whether a playlist with this title was made. Nothing else was sent. Check your YouTube Music library before creating another",
            ));
        }
        if !status.is_success() {
            return Err(with_retry(status_error(code, true), reply.retry_after));
        }
        let plid = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| {
                v.get("playlistId")
                    .or_else(|| v.get("playlistID"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::write(
                    "the playlist create's reply carried no id, so the app cannot tell whether a playlist with this title was made. Nothing else was sent. Check your YouTube Music library before creating another",
                )
            })?;
        Ok(CreateReply {
            playlist_id: plid.clone(),
            url: format!("{}/playlist?list={}", YT_ORIGIN, plid),
            title: title.to_string(),
        })
    }

    async fn add_one(&self, playlist_id: &str, video_id: &str) -> Result<AddReply> {
        let body = json!({
            "context": {"client": client()},
            "playlistId": playlist_id,
            "actions": [{
                "action": "ACTION_ADD_VIDEO",
                "addedVideoId": video_id,
                "dedupeOption": "DEDUPE_OPTION_SKIP",
            }],
        });
        let reply = match self
            .post(
                &endpoint("browse/edit_playlist"),
                self.headers()?,
                &body,
                Duration::from_secs(TIMEOUT_SECS),
            )
            .await
        {
            Ok(x) => x,
            Err(e) => {
                if e.kind == ErrKind::Transient || e.kind == ErrKind::Throttle {
                    return Ok(AddReply::Unsure(format!(
                        "add reply lost ({}) — not resending",
                        e.msg
                    )));
                }
                return Err(e);
            }
        };
        add_reply_from(&reply)
    }

    /// One request carries every ACTION_ADD_VIDEO in input order. The endpoint
    /// answers one global status, so that status is surfaced to every item; an
    /// ambiguous reply makes every item Unsure and nothing is replayed.
    async fn add_batch(&self, playlist_id: &str, video_ids: &[String]) -> Result<Vec<AddReply>> {
        if video_ids.is_empty() {
            return Ok(Vec::new());
        }
        let body = add_batch_body(playlist_id, video_ids);
        let reply = match self
            .post(
                &endpoint("browse/edit_playlist"),
                self.headers()?,
                &body,
                Duration::from_secs(TIMEOUT_SECS),
            )
            .await
        {
            Ok(x) => x,
            Err(e) => {
                if e.kind == ErrKind::Transient || e.kind == ErrKind::Throttle {
                    let msg = format!("add batch reply lost ({}) — not resending", e.msg);
                    return Ok(vec![AddReply::Unsure(msg); video_ids.len()]);
                }
                return Err(e);
            }
        };
        batch_add_replies(&reply, video_ids.len())
    }

    async fn read_playlist(&self, playlist_id: &str) -> Result<PlaylistRead> {
        let yt = self.clone();
        let id = playlist_id.to_string();
        collect_paced_pages(playlist_id, |token| {
            let yt = yt.clone();
            let id = id.clone();
            async move {
                let mut body = json!({"context": {"client": client()}});
                match token {
                    Some(value) => {
                        body["continuation"] = json!(value);
                    }
                    None => {
                        body["browseId"] = json!(vl_id(&id));
                    }
                }
                yt.post(
                    &endpoint("browse"),
                    yt.headers()?,
                    &body,
                    Duration::from_secs(TIMEOUT_SECS),
                )
                .await
            }
        })
        .await
    }
    async fn set_cover(&self, playlist_id: &str, cover_url: &str) -> Result<()> {
        if cover_url.trim().is_empty() {
            return Err(AppError::user("no cover"));
        }
        let (img, ctype) = self.fetch_image(cover_url).await?;
        let mut hs = self.headers()?;
        put_header(&mut hs, "x-goog-upload-command", "start")?;
        put_header(
            &mut hs,
            "x-goog-upload-header-content-length",
            &img.len().to_string(),
        )?;
        put_header(&mut hs, "x-goog-upload-protocol", "resumable")?;
        let up_url = self.cover_start(hs).await?;
        let mut uh = self.headers()?;
        put_header(&mut uh, "content-type", ctype)?;
        put_header(&mut uh, "x-goog-upload-command", "upload, finalize")?;
        put_header(&mut uh, "x-goog-upload-offset", "0")?;
        let reply = self
            .send_body(
                &up_url,
                uh,
                Body::from(img),
                Duration::from_secs(TIMEOUT_SECS),
            )
            .await?;
        if !reply.status.is_success() {
            return Err(AppError::transient("cover upload was refused"));
        }
        let blob = serde_json::from_str::<Value>(&reply.text)
            .ok()
            .and_then(|v| {
                v.get("encryptedBlobId")
                    .or_else(|| v.get("playlistScottyEncryptedBlobId"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::parse("cover upload carried no blob id"))?;
        let body = json!({
            "context": {"client": client()},
            "playlistId": playlist_id,
            "actions": [{
                "action": "ACTION_SET_CUSTOM_THUMBNAIL",
                "addedCustomThumbnail": {
                    "imageKey": {
                        "type": "PLAYLIST_IMAGE_TYPE_CUSTOM_THUMBNAIL",
                        "name": "studio_square_thumbnail",
                    },
                    "playlistScottyEncryptedBlobId": blob,
                },
            }],
        });
        let eh = self.headers()?;
        let commit_url = endpoint("browse/edit_playlist");
        let commit_body = body.clone();
        let reply = cover_commit_with_retry(
            move || {
                let h = eh.clone();
                let b = commit_body.clone();
                let u = commit_url.clone();
                async move {
                    self.post(&u, h, &b, Duration::from_secs(TIMEOUT_SECS))
                        .await
                }
            },
            tokio::time::sleep,
        )
        .await?;
        if !reply.status.is_success() {
            return Err(AppError::write(format!(
                "cover attach was refused HTTP {}",
                reply.status.as_u16()
            )));
        }
        if !cover_commit_ok(&reply.text) {
            return Err(AppError::write("cover attach was refused"));
        }
        Ok(())
    }

    async fn check_cookie(&self, cookie: &str) -> Result<()> {
        let c = checked_cookie(cookie)?;
        let body = json!({
            "context": {"client": client()},
            "browseId": "FEmusic_library_landing",
        });
        let reply = match self
            .post(
                &endpoint("browse"),
                Self::headers_for(&c)?,
                &body,
                Duration::from_secs(PROBE_TIMEOUT_SECS),
            )
            .await
        {
            Ok(x) => x,
            Err(e) if e.kind == ErrKind::Transient || e.kind == ErrKind::Throttle => {
                return Err(AppError::transient(
                    "could not reach music.youtube.com — the cookie is not the problem",
                ));
            }
            Err(e) => return Err(e),
        };
        let status = reply.status;
        let text = reply.text;
        let code = status.as_u16();
        if code == 401 || code == 403 {
            return Err(AppError::auth(format!(
                "cookie refused (HTTP {}) — export a fresh cookie file from music.youtube.com and re-upload",
                code
            )));
        }
        if code == 429 {
            return Err(AppError::throttle(
                "music.youtube.com rate-limited the cookie probe — retry shortly",
            ));
        }
        if code >= 500 {
            return Err(AppError::transient(
                "music.youtube.com is unavailable — the cookie is not the problem",
            ));
        }
        if !status.is_success() {
            return Err(AppError::auth(format!(
                "cookie rejected (HTTP {}) — export a fresh cookie file from music.youtube.com and re-upload",
                code
            )));
        }
        if text.contains("\"logged_in\",\"value\":\"1\"") {
            Ok(())
        } else {
            Err(AppError::auth(
                "cookie expired — export a fresh cookie file from music.youtube.com and re-upload",
            ))
        }
    }
}

fn checked_cookie(cookie: &str) -> Result<String> {
    let c = crate::store::normalize_cookie(cookie);
    if c.is_empty() {
        return Err(AppError::auth(
            "cookie missing — upload your music.youtube.com cookie file",
        ));
    }
    if find_sapisid(&c).is_none() {
        return Err(AppError::auth(
            "no SAPISID in file — re-export the full Cookie from music.youtube.com",
        ));
    }
    Ok(c)
}

/// Local half of check_cookie: shape and SAPISID checks, no network call.
pub fn check_cookie_local(cookie: &str) -> Result<()> {
    checked_cookie(cookie).map(|_| ())
}

fn endpoint(path: &str) -> String {
    format!(
        "{}/youtubei/v1/{}?key={}&prettyPrint=false",
        YT_ORIGIN, path, YT_KEY
    )
}

fn client() -> Value {
    json!({
        "clientName": CLIENT_NAME,
        "clientVersion": CLIENT_VERSION,
        "hl": HL,
        "gl": GL,
    })
}

fn put_header(h: &mut HeaderMap, name: &'static str, value: &str) -> Result<()> {
    let v = HeaderValue::from_str(value)
        .map_err(|_| AppError::auth("a request header value was not sendable"))?;
    h.insert(name, v);
    Ok(())
}

fn transport_error(e: &reqwest::Error) -> AppError {
    let t = e.to_string().to_lowercase();
    if e.is_timeout() || t.contains("timed out") || t.contains("timeout") {
        AppError::transient("timed out talking to YouTube Music")
    } else if e.is_connect()
        || t.contains("connection")
        || t.contains("dns")
        || t.contains("unreachable")
        || t.contains("reset by peer")
    {
        AppError::transient("connection to YouTube Music failed")
    } else if let Some(s) = e.status() {
        status_error(s.as_u16(), false)
    } else {
        AppError::transient("network error talking to YouTube Music")
    }
}

/// Paginates a playlist read. Every page request waits out the app-wide
/// cooldown and takes one pacing gap, so N pages cost N pacings.
pub async fn collect_paced_pages<F, Fut>(playlist_id: &str, mut fetch: F) -> Result<PlaylistRead>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: Future<Output = Result<HttpReply>>,
{
    let mut entries: Vec<String> = Vec::new();
    let mut seen_tokens: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for _page in 0..PLAYLIST_PAGE_MAX {
        let tries = if token.is_none() {
            1
        } else {
            PLAYLIST_PAGE_TRIES
        };
        let mut page: Option<Value> = None;
        let mut last: Option<AppError> = None;
        for attempt in 0..tries {
            crate::engine::Engine::pace_page_request().await;
            match fetch(token.clone()).await {
                Ok(reply) => {
                    if let Some(secs) = reply.retry_after {
                        crate::engine::Engine::note_retry_after(secs);
                    }
                    if reply.status.is_success() {
                        match serde_json::from_str::<Value>(&reply.text) {
                            Ok(value) => {
                                page = Some(value);
                                break;
                            }
                            Err(_) => last = Some(AppError::parse("playlist page was not JSON")),
                        }
                    } else {
                        last = Some(with_retry(
                            status_error(reply.status.as_u16(), false),
                            reply.retry_after,
                        ));
                    }
                }
                Err(e) => last = Some(e),
            }
            if attempt + 1 < tries {
                continue;
            }
        }
        let page = match page {
            Some(value) => value,
            None => {
                if token.is_none() {
                    return Err(
                        last.unwrap_or_else(|| AppError::parse("playlist read produced no page"))
                    );
                }
                return Ok(partial(playlist_id, &entries));
            }
        };
        let (items, conts) = match playlist_page(&page) {
            Some(pair) => pair,
            None => {
                if token.is_none() {
                    return Err(AppError::parse("no playlist rows in reply"));
                }
                return Ok(partial(playlist_id, &entries));
            }
        };
        let mut ids = match entry_ids(&items) {
            Ok(found) => found,
            Err(e) => {
                if token.is_none() {
                    return Err(e);
                }
                return Ok(partial(playlist_id, &entries));
            }
        };
        entries.append(&mut ids);
        let next = match next_page_token(&conts, &items) {
            Some(value) => value,
            None => {
                if !conts.is_empty()
                    || items
                        .iter()
                        .any(|item| item.get("continuationItemRenderer").is_some())
                {
                    if token.is_none() {
                        return Err(AppError::parse("unrecognised continuation shape"));
                    }
                    return Ok(partial(playlist_id, &entries));
                }
                return Ok(PlaylistRead {
                    playlist_id: playlist_id.to_string(),
                    title: String::new(),
                    entries,
                    complete: true,
                });
            }
        };
        if seen_tokens.contains(&next) {
            if token.is_none() {
                return Err(AppError::parse("continuation token repeated"));
            }
            return Ok(partial(playlist_id, &entries));
        }
        seen_tokens.push(next.clone());
        token = Some(next);
    }
    Ok(partial(playlist_id, &entries))
}

fn with_retry(err: AppError, retry_after: Option<u64>) -> AppError {
    match retry_after {
        Some(secs) => AppError::new(err.kind, format!("{} Retry-After: {}s", err.msg, secs)),
        None => err,
    }
}

fn status_error(status: u16, write: bool) -> AppError {
    match status {
        401 | 403 => AppError::auth(format!(
            "YouTube Music answered HTTP {} — cookie expired or wrong site; re-export a fresh full Cookie from music.youtube.com",
            status
        )),
        429 => AppError::throttle("rate-limited by YouTube Music — retry with fewer workers"),
        s if s >= 500 => AppError::transient(format!("YouTube Music answered HTTP {}", s)),
        400 | 404 if write => AppError::write(format!(
            "YouTube Music answered the write with HTTP {} — the call was refused as sent; keep the record and the playlist as they are",
            status
        )),
        400 | 404 => AppError::parse(format!(
            "YouTube Music answered HTTP {} for the read — upstream shape may have changed",
            status
        )),
        _ => AppError::unknown(format!("YouTube Music answered HTTP {}", status)),
    }
}

fn find_sapisid(cookie: &str) -> Option<String> {
    for pair in cookie.split(';') {
        let pair = pair.trim();
        if let Some((k, v)) = pair.split_once('=') {
            if k == "__Secure-3PAPISID" || k == "SAPISID" || k.ends_with("SAPISID") {
                let sid = v.trim();
                if !sid.is_empty() {
                    return Some(sid.to_string());
                }
            }
        }
    }
    None
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

fn sapisid_hash_at(cookie: &str, origin: &str, ts: u64) -> Result<String> {
    // SAPISIDHASH goes stale in minutes: it is re-derived from the live cookie on every call.
    let sid = find_sapisid(cookie).ok_or_else(|| {
        AppError::auth(
            "yt cookie missing SAPISID (paste full Cookie from music.youtube.com DevTools)",
        )
    })?;
    let mut h = Sha1::new();
    h.update(format!("{} {} {}", ts, sid, origin).as_bytes());
    Ok(format!("SAPISIDHASH {}_{}", ts, hex(&h.finalize())))
}

fn sapisid_hash(cookie: &str) -> Result<String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    sapisid_hash_at(cookie, YT_ORIGIN, ts)
}

fn search_key(query: &str) -> String {
    format!("yt:search:{}", query.trim())
}

static SEARCH_CACHE_HITS: AtomicU64 = AtomicU64::new(0);

/// Hits recorded by the single lookup `search_once` already performs.
pub fn search_cache_hits() -> u64 {
    SEARCH_CACHE_HITS.load(Ordering::Relaxed)
}

/// The one cache lookup on the search path; reports hits without a second read.
pub fn search_cached(store: &dyn Store, query: &str) -> Option<Vec<Candidate>> {
    let hit = store.search_cache_get(&search_key(query));
    if hit.is_some() {
        SEARCH_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
    }
    hit
}

async fn batch_with<F, Fut>(
    queries: Vec<String>,
    workers: usize,
    chunk: usize,
    f: F,
) -> Vec<Result<Vec<Candidate>>>
where
    F: Fn(String) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Result<Vec<Candidate>>> + Send + 'static,
{
    let workers = workers.clamp(1, WORKERS_MAX);
    let chunk = chunk.max(1);
    let mut out = Vec::with_capacity(queries.len());
    for part in queries.chunks(chunk) {
        let sem = Arc::new(tokio::sync::Semaphore::new(workers));
        let mut handles = Vec::with_capacity(part.len());
        for (i, q) in part.iter().enumerate() {
            let f = f.clone();
            let sem = Arc::clone(&sem);
            let q = q.clone();
            handles.push(tokio::spawn(async move {
                match sem.acquire().await {
                    Ok(_permit) => (i, f(q).await),
                    Err(_) => (i, Err(AppError::transient("search worker unavailable"))),
                }
            }));
        }
        let mut slots: Vec<Option<Result<Vec<Candidate>>>> =
            (0..part.len()).map(|_| None).collect();
        for h in handles {
            if let Ok((i, r)) = h.await {
                slots[i] = Some(r);
            }
        }
        for (i, slot) in slots.into_iter().enumerate() {
            out.push(slot.unwrap_or_else(|| {
                Err(AppError::transient(format!(
                    "search task {} did not report a result",
                    i
                )))
            }));
        }
    }
    out
}

fn add_batch_body(playlist_id: &str, video_ids: &[String]) -> Value {
    let actions: Vec<Value> = video_ids
        .iter()
        .map(|id| {
            json!({
                "action": "ACTION_ADD_VIDEO",
                "addedVideoId": id,
                "dedupeOption": "DEDUPE_OPTION_SKIP",
            })
        })
        .collect();
    json!({
        "context": {"client": client()},
        "playlistId": playlist_id,
        "actions": actions,
    })
}

fn batch_add_replies(reply: &HttpReply, count: usize) -> Result<Vec<AddReply>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if let Ok(value) = serde_json::from_str::<Value>(&reply.text) {
        if let Some(items) = value.get("actionResults").and_then(Value::as_array) {
            if items.len() == count {
                return items
                    .iter()
                    .map(|item| {
                        add_reply_from(&HttpReply {
                            status: reply.status,
                            text: item.to_string(),
                            retry_after: reply.retry_after,
                        })
                    })
                    .collect();
            }
        }
    }
    let one = add_reply_from(reply)?;
    Ok(match one {
        AddReply::Duplicate => vec![
            AddReply::Unsure(format!(
            "one global duplicate answer for {count} ids - none was treated as skipped or replayed"
        ));
            count
        ],
        other => vec![other; count],
    })
}

fn add_reply_from(reply: &HttpReply) -> Result<AddReply> {
    let status = reply.status;
    let text = &reply.text;
    let code = status.as_u16();
    if code == 429 || code >= 500 {
        let hint = match reply.retry_after {
            Some(secs) => format!("Retry-After: {}s", secs),
            None => format!("HTTP {}", code),
        };
        return Ok(AddReply::Unsure(format!(
            "add answered {} — not resending ({})",
            hint,
            text.trim()
        )));
    }
    if !status.is_success() {
        return Err(with_retry(status_error(code, true), reply.retry_after));
    }
    let st = reply_status(text);
    if st.contains("RATE_LIMIT_EXCEEDED") || st.contains("RESOURCE_EXHAUSTED") {
        return Ok(AddReply::Unsure(format!(
            "YouTube asked us to slow down — not resending ({})",
            st
        )));
    }
    if text.contains("unusual traffic") || text.contains("bot wall") {
        return Ok(AddReply::Unsure(
            "YouTube asked us to slow down — not resending (bot wall)".into(),
        ));
    }
    if st.starts_with("STATUS_DUPLICATE") || is_duplicate_reply(text, &st) {
        return Ok(AddReply::Duplicate);
    }
    if st.starts_with("STATUS_UNSURE") {
        return Ok(AddReply::Unsure(
            format!("add answered {} — not resending", st)
                .trim()
                .to_string(),
        ));
    }
    if st.to_uppercase().contains("FAILED") {
        return Err(AppError::write(format!(
            "YouTube Music refused the add: {}",
            st
        )));
    }
    Ok(AddReply::Added)
}

fn reply_status(text: &str) -> String {
    match serde_json::from_str::<Value>(text) {
        Ok(v) => v
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        Err(_) => text.chars().take(120).collect(),
    }
}

fn is_duplicate_reply(body: &str, status: &str) -> bool {
    status.to_uppercase().contains("FAILED") && body.to_lowercase().contains(DUPLICATE_TOAST)
}

fn vl_id(plid: &str) -> String {
    let p = plid.trim();
    if p.is_empty() {
        String::new()
    } else if p.starts_with("VL") {
        p.to_string()
    } else {
        format!("VL{}", p)
    }
}

fn partial(playlist_id: &str, entries: &[String]) -> PlaylistRead {
    PlaylistRead {
        playlist_id: playlist_id.to_string(),
        title: String::new(),
        entries: entries.to_vec(),
        complete: false,
    }
}

fn find_by_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => {
            if m.contains_key(key) {
                return Some(v);
            }
            for val in m.values() {
                if let Some(x) = find_by_key(val, key) {
                    return Some(x);
                }
            }
            None
        }
        Value::Array(a) => {
            for val in a {
                if let Some(x) = find_by_key(val, key) {
                    return Some(x);
                }
            }
            None
        }
        _ => None,
    }
}

fn playlist_page<'a>(j: &'a Value) -> Option<(Vec<&'a Value>, Vec<&'a Value>)> {
    if let Some(shelf) = find_by_key(j, "musicPlaylistShelfRenderer")
        .or_else(|| find_by_key(j, "musicPlaylistShelfContinuation"))
    {
        let node = shelf
            .get("musicPlaylistShelfRenderer")
            .or_else(|| shelf.get("musicPlaylistShelfContinuation"))?;
        let items = node
            .get("contents")
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        let conts = node
            .get("continuations")
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        return Some((items, conts));
    }
    let act = find_by_key(j, "appendContinuationItemsAction")?;
    let items = act
        .get("appendContinuationItemsAction")
        .and_then(|a| a.get("continuationItems"))
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    Some((items, Vec::new()))
}

fn continuation_command_token(v: &Value) -> Option<String> {
    match v {
        Value::Object(m) => {
            if let Some(cmd) = m.get("continuationCommand") {
                if let Some(t) = cmd.get("token").and_then(Value::as_str) {
                    if !t.is_empty() {
                        return Some(t.to_string());
                    }
                }
            }
            for val in m.values() {
                if let Some(t) = continuation_command_token(val) {
                    return Some(t);
                }
            }
            None
        }
        Value::Array(a) => {
            for val in a {
                if let Some(t) = continuation_command_token(val) {
                    return Some(t);
                }
            }
            None
        }
        _ => None,
    }
}

fn next_page_token(conts: &[&Value], items: &[&Value]) -> Option<String> {
    for c in conts {
        if let Some(t) = c
            .get("nextContinuationData")
            .and_then(|d| d.get("continuation"))
            .and_then(Value::as_str)
        {
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    for item in items {
        if let Some(r) = item.get("continuationItemRenderer") {
            if let Some(t) = continuation_command_token(r) {
                return Some(t);
            }
        }
    }
    for item in items {
        if let Some(t) = continuation_command_token(item) {
            return Some(t);
        }
    }
    None
}

fn entry_ids(items: &[&Value]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for item in items {
        if !item.is_object() {
            return Err(AppError::parse("item that is not an object"));
        }
        if item.get("continuationItemRenderer").is_some() {
            continue;
        }
        let mrl = match item.get("musicResponsiveListItemRenderer") {
            Some(m) if m.is_object() => m,
            _ => return Err(AppError::parse("unrecognised row renderer")),
        };
        let v =
            mrl_video_id(mrl).ok_or_else(|| AppError::parse("row without a parsable videoId"))?;
        out.push(v);
    }
    Ok(out)
}

fn is_id_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

fn find_video_id_in_json(s: &str) -> Option<String> {
    const KEY: &str = "\"videoId\"";
    let b = s.as_bytes();
    let mut i = 0;
    while i + KEY.len() <= b.len() {
        if &b[i..i + KEY.len()] == KEY.as_bytes() {
            let mut j = i + KEY.len();
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < b.len() && b[j] == b':' {
                j += 1;
                while j < b.len() && b[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < b.len() && b[j] == b'"' {
                    j += 1;
                    let start = j;
                    while j < b.len() && j - start < 11 && is_id_byte(b[j]) {
                        j += 1;
                    }
                    if j - start == 11 && j < b.len() && b[j] == b'"' {
                        return Some(s[start..j].to_string());
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn mrl_video_id(mrl: &Value) -> Option<String> {
    if let Some(v) = mrl
        .get("playlistItemData")
        .and_then(|d| d.get("videoId"))
        .and_then(Value::as_str)
    {
        if !v.is_empty() {
            return Some(v.to_string());
        }
    }
    let nested = mrl
        .get("overlay")
        .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
        .and_then(|o| o.get("content"))
        .and_then(|o| o.get("musicPlayButtonRenderer"))
        .and_then(|o| o.get("playNavigationEndpoint"))
        .and_then(|o| o.get("watchEndpoint"))
        .and_then(|o| o.get("videoId"))
        .and_then(Value::as_str);
    if let Some(v) = nested {
        if !v.is_empty() {
            return Some(v.to_string());
        }
    }
    let nav = mrl
        .get("navigationEndpoint")
        .and_then(|n| n.get("watchEndpoint"))
        .and_then(|w| w.get("videoId"))
        .and_then(Value::as_str);
    if let Some(v) = nav {
        if !v.is_empty() {
            return Some(v.to_string());
        }
    }
    find_video_id_in_json(&mrl.to_string())
}

fn flex_text(mrl: &Value, idx: usize) -> String {
    mrl.get("flexColumns")
        .and_then(Value::as_array)
        .and_then(|a| a.get(idx))
        .and_then(|fc| fc.get("musicResponsiveListItemFlexColumnRenderer"))
        .and_then(|fc| fc.get("text"))
        .and_then(|t| t.get("runs"))
        .and_then(Value::as_array)
        .map(|runs| {
            runs.iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn fixed_text(mrl: &Value) -> String {
    mrl.get("fixedColumns")
        .and_then(Value::as_array)
        .map(|cols| {
            cols.iter()
                .filter_map(|fc| {
                    fc.get("musicResponsiveListItemFixedColumnRenderer")
                        .and_then(|c| c.get("text"))
                        .and_then(|t| t.get("runs"))
                        .and_then(Value::as_array)
                        .map(|runs| {
                            runs.iter()
                                .filter_map(|r| r.get("text").and_then(Value::as_str))
                                .collect::<String>()
                        })
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn find_duration(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        if i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && (b[i].is_ascii_digit() || b[i] == b':') {
            i += 1;
        }
        let parts: Vec<&str> = s[start..i].split(':').collect();
        let nums: Vec<u32> = parts
            .iter()
            .map(|p| p.parse::<u32>().ok())
            .collect::<Option<Vec<_>>>()?;
        let secs = match nums.as_slice() {
            [m, sec] if parts[0].len() <= 2 && parts[1].len() == 2 => m * 60 + sec,
            [h, m, sec] if parts[1].len() <= 2 && parts[2].len() == 2 => h * 3600 + m * 60 + sec,
            _ => {
                continue;
            }
        };
        return Some(secs);
    }
    None
}

fn badge_explicit(renderer: &Value) -> ExplicitEvidence {
    let Some(badges) = renderer.get("badges").and_then(Value::as_array) else {
        return ExplicitEvidence::Unknown;
    };
    for badge in badges {
        let icon = badge
            .get("musicInlineBadgeRenderer")
            .and_then(|b| b.get("icon"))
            .and_then(|i| i.get("iconType"))
            .and_then(Value::as_str);
        if icon == Some("MUSIC_EXPLICIT_BADGE") {
            return ExplicitEvidence::Explicit;
        }
    }
    ExplicitEvidence::Unknown
}

fn card_candidate(sec: &Value) -> Option<Candidate> {
    let card = sec.get("musicCardShelfRenderer")?;
    let runs = card
        .get("title")
        .and_then(|t| t.get("runs"))
        .and_then(Value::as_array)?;
    let first = runs.first()?;
    let title = first.get("text")?.as_str()?.trim().to_string();
    if title.is_empty() {
        return None;
    }
    let pid = first
        .get("navigationEndpoint")
        .and_then(|n| n.get("watchEndpoint"))
        .and_then(|w| w.get("videoId"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| find_video_id_in_json(&card.to_string()))?;
    if pid.is_empty() {
        return None;
    }
    let sub: String = card
        .get("subtitle")
        .and_then(|s| s.get("runs"))
        .and_then(Value::as_array)
        .map(|runs| {
            runs.iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    Some(Candidate {
        video_id: pid,
        title,
        artist: sub.trim().to_string(),
        album: String::new(),
        duration_s: find_duration(&sub),
        explicit: badge_explicit(card),
    })
}

fn candidates_from_search_json(j: &Value) -> Vec<Candidate> {
    let sections = match j
        .get("contents")
        .and_then(|c| c.get("tabbedSearchResultsRenderer"))
        .and_then(|t| t.get("tabs"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|t| t.get("tabRenderer"))
        .and_then(|t| t.get("content"))
        .and_then(|c| c.get("sectionListRenderer"))
        .and_then(|s| s.get("contents"))
        .and_then(Value::as_array)
    {
        Some(s) => s,
        None => return Vec::new(),
    };
    let mut out = Vec::new();
    for sec in sections {
        if let Some(c) = card_candidate(sec) {
            out.push(c);
        }
        let items = sec
            .get("musicShelfRenderer")
            .and_then(|s| s.get("contents"))
            .and_then(Value::as_array)
            .or_else(|| {
                sec.get("itemSectionRenderer")
                    .and_then(|s| s.get("contents"))
                    .and_then(Value::as_array)
            });
        if let Some(items) = items {
            for item in items {
                if let Some(mrl) = item.get("musicResponsiveListItemRenderer") {
                    if let Some(vid) = mrl_video_id(mrl) {
                        let title = flex_text(mrl, 0);
                        let sub = flex_text(mrl, 1);
                        let mut extra = String::new();
                        if let Some(cols) = mrl.get("flexColumns").and_then(Value::as_array) {
                            for i in 2..cols.len() {
                                if !extra.is_empty() {
                                    extra.push(' ');
                                }
                                extra.push_str(&flex_text(mrl, i));
                            }
                        }
                        let hay = format!("{} {} {}", fixed_text(mrl), sub, extra);
                        out.push(Candidate {
                            video_id: vid,
                            title,
                            artist: sub,
                            album: String::new(),
                            duration_s: find_duration(&hay),
                            explicit: badge_explicit(mrl),
                        });
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_headers_are_anonymous() {
        let h = Client::search_headers().unwrap();
        assert!(h.get("cookie").is_none());
        assert!(h.get("authorization").is_none());
        assert!(h.get("origin").is_some());
        assert!(h.get("referer").is_some());
    }

    #[test]
    fn sapisid_hash_vector() {
        let got = sapisid_hash_at("SAPISID=ABC123", YT_ORIGIN, 1_700_000_000).unwrap();
        assert_eq!(
            got,
            "SAPISIDHASH 1700000000_140ae8acb03af0c5759adfcca786de9ab339fa31"
        );
    }

    #[test]
    fn sapisid_hash_reads_secure_cookie() {
        let c = "SID=x; __Secure-3PAPISID=SECURE; SAPISID=PLAIN";
        assert_eq!(find_sapisid(c).as_deref(), Some("SECURE"));
        assert_eq!(
            sapisid_hash_at(c, "https://example.test", 1).unwrap(),
            format!(
                "SAPISIDHASH 1_{}",
                hex(&Sha1::digest(b"1 SECURE https://example.test"))
            )
        );
    }

    #[test]
    fn duplicate_reply_detection() {
        let failed = "{\"status\":\"STATUS_FAILED\",\"toast\":\"Song already in the playlist\"}";
        assert!(is_duplicate_reply(failed, "STATUS_FAILED"));
        assert!(!is_duplicate_reply(failed, "STATUS_SUCCEEDED"));
        assert!(!is_duplicate_reply(
            "{\"status\":\"STATUS_FAILED\",\"toast\":\"quota exceeded\"}",
            "STATUS_FAILED"
        ));
    }

    #[test]
    fn continuation_from_first_page_fixture() {
        let j: Value =
            serde_json::from_str(include_str!("../tests/fixtures/playlist_page.json")).unwrap();
        let (items, conts) = playlist_page(&j).expect("shelf");
        assert_eq!(
            entry_ids(&items).unwrap(),
            vec!["aaaaaaaaaaa", "bbbbbbbbbbb"]
        );
        assert_eq!(
            next_page_token(&conts, &items).as_deref(),
            Some("PAGE2TOKEN")
        );
    }

    #[test]
    fn continuation_from_continuation_fixture() {
        let j: Value =
            serde_json::from_str(include_str!("../tests/fixtures/continuation_page.json")).unwrap();
        let (items, conts) = playlist_page(&j).expect("append action");
        assert!(conts.is_empty());
        assert_eq!(entry_ids(&items).unwrap(), vec!["ccccccccccc"]);
        assert_eq!(
            next_page_token(&conts, &items).as_deref(),
            Some("PAGE3TOKEN")
        );
    }

    #[test]
    fn normalize_netscape_rows() {
        let c =
            crate::store::normalize_cookie(include_str!("../tests/fixtures/cookie_netscape.txt"));
        assert_eq!(
            c,
            "SAPISID=final_sid; __Secure-3PAPISID=new_sid; SID=session_value"
        );
        assert_eq!(find_sapisid(&c).as_deref(), Some("final_sid"));
    }

    #[test]
    fn normalize_plain_cookie_passthrough() {
        assert_eq!(
            crate::store::normalize_cookie("  \"SAPISID=abc; SID=x\"  "),
            "SAPISID=abc; SID=x"
        );
        assert_eq!(
            crate::store::normalize_cookie("Cookie: SAPISID=abc"),
            "SAPISID=abc"
        );
    }

    #[tokio::test]
    async fn batch_preserves_order_and_shapes_failures() {
        let queries: Vec<String> = (0..30).map(|i| format!("q{}", i)).collect();
        let res = batch_with(queries.clone(), 3, 25, |q: String| async move {
            let n: usize = q[1..].parse().unwrap_or(0);
            if n % 7 == 0 {
                Err(AppError::throttle("rate limited"))
            } else {
                Ok(vec![Candidate {
                    video_id: format!("v{}", n),
                    ..Default::default()
                }])
            }
        })
        .await;
        assert_eq!(res.len(), queries.len());
        for (i, r) in res.iter().enumerate() {
            if i % 7 == 0 {
                assert_eq!(r.as_ref().err().map(|e| e.kind), Some(ErrKind::Throttle));
            } else {
                assert_eq!(
                    r.as_ref()
                        .ok()
                        .and_then(|c| c.first())
                        .map(|c| c.video_id.as_str()),
                    Some(format!("v{}", i).as_str())
                );
            }
        }
    }

    #[tokio::test]
    async fn batch_caps_workers() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let peak_guard = Arc::clone(&peak);
        let queries: Vec<String> = (0..40).map(|i| i.to_string()).collect();
        let res = batch_with(queries, 3, 25, move |q: String| {
            let active = Arc::clone(&active);
            let peak = Arc::clone(&peak_guard);
            async move {
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                tokio::task::yield_now().await;
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(vec![Candidate {
                    video_id: q,
                    ..Default::default()
                }])
            }
        })
        .await;
        assert!(res.iter().all(|r| r.is_ok()));
        assert!(peak.load(Ordering::SeqCst) <= 3);
    }
    #[test]
    fn create_body_omits_video_ids_only_when_empty() {
        let empty = create_request_body("t", Privacy::Private, &[]);
        assert!(empty.get("videoIds").is_none());
        assert_eq!(empty["privacyStatus"], "PRIVATE");
        let ids = vec!["a".to_string(), "a".to_string(), "b".to_string()];
        let full = create_request_body("t", Privacy::Public, &ids);
        assert_eq!(
            full["videoIds"],
            serde_json::json!(ids),
            "order and repeats kept"
        );
    }

    #[test]
    fn add_batch_body_keeps_action_order_and_dedupe() {
        let ids = vec!["v1".to_string(), "v2".to_string(), "v1".to_string()];
        let body = add_batch_body("PL", &ids);
        let actions = body["actions"].as_array().unwrap();
        assert_eq!(actions.len(), 3);
        for (action, id) in actions.iter().zip(ids.iter()) {
            assert_eq!(action["action"], "ACTION_ADD_VIDEO");
            assert_eq!(action["addedVideoId"], serde_json::json!(id));
            assert_eq!(action["dedupeOption"], "DEDUPE_OPTION_SKIP");
        }
        assert_eq!(body["playlistId"], "PL");
    }

    #[test]
    fn batch_reply_surfaces_ambiguous_and_duplicate_statuses() {
        let unsure = HttpReply {
            status: StatusCode::TOO_MANY_REQUESTS,
            text: String::new(),
            retry_after: Some(9),
        };
        assert!(matches!(add_reply_from(&unsure), Ok(AddReply::Unsure(_))));
        let dup = HttpReply {
            status: StatusCode::OK,
            text: r#"{"status":"STATUS_FAILED","toast":"Song already in the playlist"}"#.into(),
            retry_after: None,
        };
        assert_eq!(add_reply_from(&dup).unwrap(), AddReply::Duplicate);
    }

    #[test]
    fn global_duplicate_batch_reply_is_unsure_not_skipped() {
        let reply = HttpReply {
            status: StatusCode::OK,
            text: r#"{"status":"STATUS_FAILED","toast":"Song already in the playlist"}"#.into(),
            retry_after: None,
        };
        let out = batch_add_replies(&reply, 100).unwrap();
        assert_eq!(out.len(), 100);
        assert!(
            out.iter().all(|r| matches!(r, AddReply::Unsure(_))),
            "one global duplicate cannot attribute 100 ids: {out:?}"
        );
    }

    #[test]
    fn per_id_batch_statuses_keep_input_order() {
        let reply = HttpReply {
            status: StatusCode::OK,
            text: r#"{"status":"STATUS_SUCCEEDED","actionResults":[{"status":"STATUS_SUCCEEDED"},{"status":"STATUS_FAILED","toast":"Song already in the playlist"},{"status":"STATUS_SUCCEEDED"}]}"#.into(),
            retry_after: None,
        };
        assert_eq!(
            batch_add_replies(&reply, 3).unwrap(),
            vec![AddReply::Added, AddReply::Duplicate, AddReply::Added]
        );
    }

    fn search_reply(items: Vec<Value>) -> Value {
        json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{ "musicShelfRenderer": { "contents": items } }]
                                }
                            }
                        }
                    }]
                }
            }
        })
    }

    fn explicit_badge() -> Value {
        json!({ "musicInlineBadgeRenderer": { "icon": { "iconType": "MUSIC_EXPLICIT_BADGE" } } })
    }

    fn song_row(id: &str, badges: Value) -> Value {
        json!({
            "musicResponsiveListItemRenderer": {
                "playlistItemData": { "videoId": id },
                "flexColumns": [
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                        { "text": "Neon", "navigationEndpoint": { "watchEndpoint": { "videoId": id } } }
                    ] } } },
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                        { "text": "Artist • 3:00" }
                    ] } } }
                ],
                "badges": badges
            }
        })
    }

    #[test]
    fn explicit_icon_parser_reads_exact_badge_from_any_position() {
        let other =
            json!({ "musicInlineBadgeRenderer": { "icon": { "iconType": "MUSIC_4K_BADGE" } } });
        let rows = vec![
            song_row("explicit00001", json!([explicit_badge()])),
            song_row("laterbadge001", json!([other.clone(), explicit_badge()])),
            song_row("nonexplicit01", json!([other])),
            song_row("nobadges0001", json!([])),
        ];
        let cands = candidates_from_search_json(&search_reply(rows));
        let got: Vec<_> = cands
            .iter()
            .map(|c| (c.video_id.as_str(), c.explicit))
            .collect();
        assert_eq!(
            got,
            vec![
                ("explicit00001", ExplicitEvidence::Explicit),
                ("laterbadge001", ExplicitEvidence::Explicit),
                ("nonexplicit01", ExplicitEvidence::Unknown),
                ("nobadges0001", ExplicitEvidence::Unknown),
            ],
            "shape adapted from NewPipeExtractor dev mock 0; no live validation"
        );
    }

    #[test]
    fn explicit_icon_parser_ignores_malformed_badges() {
        let rows = vec![
            song_row("badarray0001", json!("not-an-array")),
            song_row(
                "badtype00001",
                json!([{ "musicInlineBadgeRenderer": { "icon": { "iconType": 7 } } }]),
            ),
            song_row(
                "badthing0001",
                json!([{ "icon": { "iconType": "MUSIC_EXPLICIT_BADGE" } }]),
            ),
        ];
        let cands = candidates_from_search_json(&search_reply(rows));
        assert!(
            cands
                .iter()
                .all(|c| c.explicit == ExplicitEvidence::Unknown),
            "{cands:?}"
        );
    }

    #[test]
    fn explicit_icon_parser_reads_card_shelf_renderer() {
        let reply = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicCardShelfRenderer": {
                                            "title": { "runs": [{ "text": "Neon",
                                                "navigationEndpoint": { "watchEndpoint": { "videoId": "cardexpl0001" } }
                                            }] },
                                            "subtitle": { "runs": [{ "text": "Artist • 3:00" }] },
                                            "badges": [explicit_badge()]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });
        let cands = candidates_from_search_json(&reply);
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].explicit, ExplicitEvidence::Explicit);
    }

    #[test]
    fn cached_candidate_without_explicit_deserializes_as_unknown() {
        let old =
            r#"[{"video_id":"v1","title":"Neon","artist":"Artist","album":"","duration_s":180}]"#;
        let cands: Vec<Candidate> = serde_json::from_str(old).unwrap();
        assert_eq!(cands[0].explicit, ExplicitEvidence::Unknown);
        let written = serde_json::to_string(&cands[0]).unwrap();
        assert!(written.contains("\"explicit\":\"unknown\""), "{written}");
    }
}
