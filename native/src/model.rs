//! Shared contract for every module. Types here are the wire between the UI,
//! the transfer engine, the network clients and the store. Changing one is a
//! cross-seam decision: extend here first, then implement.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// One source row: a Spotify track or episode.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
}

/// A read of a public Spotify playlist.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub cover: Option<String>,
    /// Spotify's own declared count; a read that ends below it is refused.
    pub total: usize,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExplicitEvidence {
    #[default]
    Unknown,
    Explicit,
    Clean,
}

/// One YouTube Music search result.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_s: Option<u32>,
    #[serde(default)]
    pub explicit: ExplicitEvidence,
}

/// A read-back of a YouTube Music playlist.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlaylistRead {
    pub playlist_id: String,
    pub title: String,
    /// Every entry in page order; repeats are distinct entries.
    pub entries: Vec<String>,
    /// True only when the last page was reached.
    pub complete: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Privacy {
    Private,
    Unlisted,
    Public,
}

impl Privacy {
    pub fn as_yt(self) -> &'static str {
        match self {
            Privacy::Private => "PRIVATE",
            Privacy::Unlisted => "UNLISTED",
            Privacy::Public => "PUBLIC",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Privacy::Private => "Private",
            Privacy::Unlisted => "Unlisted",
            Privacy::Public => "Public",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub privacy: Privacy,
    pub watch_folder: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            privacy: Privacy::Private,
            watch_folder: None,
        }
    }
}

/// What happened to one source row. Names match docs/PROTOCOL.md.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Pending,
    Searching,
    Matched,
    Skipped,
    Added,
    Duplicate,
    Refused,
    NotSent,
    Unverified,
}

impl Outcome {
    pub fn label(&self) -> &'static str {
        match self {
            Outcome::Pending => "pending",
            Outcome::Searching => "searching",
            Outcome::Matched => "matched",
            Outcome::Skipped => "skipped",
            Outcome::Added => "added",
            Outcome::Duplicate => "duplicate",
            Outcome::Refused => "refused",
            Outcome::NotSent => "not sent",
            Outcome::Unverified => "unverified",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Row {
    pub index: usize,
    pub track: Track,
    pub outcome: Outcome,
    pub video_id: Option<String>,
    /// Human reason for a skip, refusal or doubt. Never a stack trace.
    pub reason: String,
}

impl Default for Row {
    fn default() -> Self {
        Self {
            index: 0,
            track: Track::default(),
            outcome: Outcome::Pending,
            video_id: None,
            reason: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrKind {
    /// A cookie is missing, expired or refused: the user must act.
    Auth,
    /// 429 or a rate-limit page: wait, then retry.
    Throttle,
    /// A blip on the wire: retry the row, never the run.
    Transient,
    /// Upstream shape changed: report, do not guess.
    Parse,
    /// The source playlist cannot be read (private, gone, page short).
    Source,
    /// The user's input cannot be used (bad link, empty playlist).
    User,
    /// A write was answered with a verdict (400/401/403/404).
    Write,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct AppError {
    pub kind: ErrKind,
    pub msg: String,
}

impl AppError {
    pub fn new(kind: ErrKind, msg: impl Into<String>) -> Self {
        Self {
            kind,
            msg: msg.into(),
        }
    }
    pub fn auth(msg: impl Into<String>) -> Self {
        Self::new(ErrKind::Auth, msg)
    }
    pub fn throttle(msg: impl Into<String>) -> Self {
        Self::new(ErrKind::Throttle, msg)
    }
    pub fn transient(msg: impl Into<String>) -> Self {
        Self::new(ErrKind::Transient, msg)
    }
    pub fn parse(msg: impl Into<String>) -> Self {
        Self::new(ErrKind::Parse, msg)
    }
    pub fn source(msg: impl Into<String>) -> Self {
        Self::new(ErrKind::Source, msg)
    }
    pub fn user(msg: impl Into<String>) -> Self {
        Self::new(ErrKind::User, msg)
    }
    pub fn write(msg: impl Into<String>) -> Self {
        Self::new(ErrKind::Write, msg)
    }
    pub fn unknown(msg: impl Into<String>) -> Self {
        Self::new(ErrKind::Unknown, msg)
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.msg)
    }
}
impl std::error::Error for AppError {}

pub type Result<T> = std::result::Result<T, AppError>;

/// A created playlist, as the app remembers it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Created {
    pub spotify_id: String,
    pub playlist_id: String,
    pub url: String,
    pub title: String,
    /// Plan slots in order; a repeat is a second slot with the same id.
    pub plan: Vec<String>,
    /// Ids whose write outcome is unproven, with the copy multiplicity recorded.
    pub unknown: Vec<(String, u32)>,
    /// Entries proven present by the last complete read.
    pub floor: usize,
    /// True only when a complete read proved every intended copy.
    pub complete: bool,
    pub created_at: u64,
}

/// Reply to one add.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddReply {
    Added,
    /// HTTP 200 with STATUS_FAILED "already in the playlist".
    Duplicate,
    /// A write whose application is unproven: never re-sent automatically.
    Unsure(String),
}

#[derive(Clone, Debug, Default)]
pub struct CreateReply {
    pub playlist_id: String,
    pub url: String,
    pub title: String,
}

/// Every network call the engine makes. Implemented by the network clients and
/// faked in tests; the engine never talks HTTP itself.
#[async_trait]
pub trait YtApi: Send + Sync {
    async fn search(&self, query: &str) -> Result<Vec<Candidate>>;
    /// Runs up to 25 queries as concurrent client calls (1..=10 workers), preserving order.
    /// Each cache-missing query sends its own search request; one failure is one row.
    async fn search_batch(
        &self,
        queries: Vec<String>,
        workers: usize,
    ) -> Vec<Result<Vec<Candidate>>>;
    async fn create_playlist(
        &self,
        title: &str,
        privacy: Privacy,
        video_ids: &[String],
    ) -> Result<CreateReply>;
    async fn add_one(&self, playlist_id: &str, video_id: &str) -> Result<AddReply>;
    /// Appends many videos in one request and returns one status per id, in input
    /// order. A lost or ambiguous batch reply must report Unsure for every id and
    /// must never be replayed. The default keeps existing implementors' semantics.
    async fn add_batch(&self, playlist_id: &str, video_ids: &[String]) -> Result<Vec<AddReply>> {
        let mut out = Vec::with_capacity(video_ids.len());
        for id in video_ids {
            out.push(self.add_one(playlist_id, id).await?);
        }
        Ok(out)
    }
    async fn read_playlist(&self, playlist_id: &str) -> Result<PlaylistRead>;
    /// Best-effort: a failure never fails the run.
    async fn set_cover(&self, playlist_id: &str, cover_url: &str) -> Result<()>;
    /// Cheap liveness probe used by the connect card.
    async fn check_cookie(&self, cookie: &str) -> Result<()>;
}

#[async_trait]
pub trait SpotifyApi: Send + Sync {
    async fn fetch_playlist(&self, url: &str) -> Result<Playlist>;
}

/// Durable state. Implemented by the SQLite store and faked in tests.
pub trait Store: Send + Sync {
    fn settings(&self) -> Settings;
    fn save_settings(&self, s: &Settings) -> Result<()>;
    fn vault_get(&self, site: &str) -> Option<String>;
    fn vault_set(&self, site: &str, cookie: &str, source: &str) -> Result<()>;
    fn vault_remove(&self, site: &str) -> Result<()>;
    fn created_load(&self, spotify_id: &str) -> Option<Created>;
    fn created_save(&self, c: &Created) -> Result<()>;
    fn created_clear(&self, spotify_id: &str) -> Result<()>;
    fn search_cache_get(&self, key: &str) -> Option<Vec<Candidate>>;
    fn search_cache_put(&self, key: &str, cands: &[Candidate]) -> Result<()>;
    fn log(&self, event: &str, detail: &str);
    fn log_tail(&self, n: usize) -> Vec<String>;
}

/// Everything the UI needs from a running transfer, cheap to clone.
#[derive(Clone, Debug, Default)]
pub struct RunView {
    pub run_id: u64,
    pub live: bool,
    pub phase: String,
    pub title: String,
    pub playlist_id: String,
    pub playlist_url: String,
    pub total: usize,
    pub done: usize,
    pub counts: Counts,
    /// Terminal line, e.g. "added 2412 of 2500".
    pub summary: String,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub added: usize,
    pub matched: usize,
    pub skipped: usize,
    pub duplicate: usize,
    pub refused: usize,
    pub not_sent: usize,
    pub unverified: usize,
}

pub type SharedStore = Arc<dyn Store>;
pub type SharedYt = Arc<dyn YtApi>;
pub type SharedSpotify = Arc<dyn SpotifyApi>;

/// The UI window onto one engine instance. Implemented by engine::Engine and
/// faked in UI tests; keeps the UI independent of the transfer internals.
pub trait TransferControl: Send + Sync {
    /// The UI thread carries no tokio context; the app hands the engine its runtime once.
    fn set_runtime(&self, _handle: tokio::runtime::Handle) {}
    fn start(&self, url: String, title: Option<String>, privacy: Privacy) -> Result<u64>;
    fn cancel(&self, run_id: u64);
    fn retry_now(&self, run_id: u64);
    fn snapshot(&self) -> RunView;
    /// A window of rows for virtualization; never the whole ledger.
    fn rows_page(&self, start: usize, len: usize) -> Vec<Row>;
    fn row_count(&self) -> usize;
    fn rows_version(&self) -> u64;
    fn reset(&self) -> Result<()>;
    fn discard_run(&self) -> Result<()> {
        self.reset()
    }
}
