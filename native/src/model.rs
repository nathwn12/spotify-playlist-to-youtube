
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub cover: Option<String>,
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

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlaylistRead {
    pub playlist_id: String,
    pub title: String,
    pub entries: Vec<String>,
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
    Auth,
    Throttle,
    Transient,
    Parse,
    Source,
    User,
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

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Created {
    pub spotify_id: String,
    pub playlist_id: String,
    pub url: String,
    pub title: String,
    pub plan: Vec<String>,
    pub unknown: Vec<(String, u32)>,
    pub floor: usize,
    pub complete: bool,
    pub created_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddReply {
    Added,
    Duplicate,
    Unsure(String),
}

#[derive(Clone, Debug, Default)]
pub struct CreateReply {
    pub playlist_id: String,
    pub url: String,
    pub title: String,
}

#[async_trait]
pub trait YtApi: Send + Sync {
    async fn search(&self, query: &str) -> Result<Vec<Candidate>>;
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
    async fn add_batch(&self, playlist_id: &str, video_ids: &[String]) -> Result<Vec<AddReply>> {
        let mut out = Vec::with_capacity(video_ids.len());
        for id in video_ids {
            out.push(self.add_one(playlist_id, id).await?);
        }
        Ok(out)
    }
    async fn read_playlist(&self, playlist_id: &str) -> Result<PlaylistRead>;
    async fn set_cover(&self, playlist_id: &str, cover_url: &str) -> Result<()>;
    async fn check_cookie(&self, cookie: &str) -> Result<()>;
}

#[async_trait]
pub trait SpotifyApi: Send + Sync {
    async fn fetch_playlist(&self, url: &str) -> Result<Playlist>;
}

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

pub trait TransferControl: Send + Sync {
    fn set_runtime(&self, _handle: tokio::runtime::Handle) {}
    fn start(&self, url: String, title: Option<String>, privacy: Privacy) -> Result<u64>;
    fn cancel(&self, run_id: u64);
    fn retry_now(&self, run_id: u64);
    fn snapshot(&self) -> RunView;
    fn rows_page(&self, start: usize, len: usize) -> Vec<Row>;
    fn row_count(&self) -> usize;
    fn rows_version(&self) -> u64;
    fn reset(&self) -> Result<()>;
    fn discard_run(&self) -> Result<()> {
        self.reset()
    }
}
