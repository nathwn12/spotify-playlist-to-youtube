#[cfg_attr(test, path = "../src/ui/backends.rs")]
mod backends;
#[cfg_attr(test, path = "../src/ui/covers.rs")]
mod covers;
#[cfg_attr(test, path = "../src/ui/logic.rs")]
pub(crate) mod logic;
#[cfg_attr(test, path = "../src/ui/theme.rs")]
mod theme;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{
    self, Align, Align2, Button, Color32, CornerRadius, Event, FontId, Key, Layout, Rect, RichText,
    Sense, Stroke, StrokeKind, ViewportCommand,
};

use backends::{Detected, Detection};
use logic::{
    ClipboardOffer, ConnectionTone, CookieSummary, Persisted, QueueItem, QueueStatus,
    PERSIST_VERSION,
};

use crate::model::{
    Outcome, Playlist, Privacy, Row, RunView, Settings, SharedSpotify, SharedStore, SharedYt,
    TransferControl, APP_VERSION,
};

const SITE: &str = "yt";
pub const DEFAULT_SIZE: (u32, u32) = (1024, 720);
pub const MIN_SIZE: (u32, u32) = (860, 520);
pub const MAX_VISIBLE_ROWS: usize = 40;
const DESIGN_SIZE: (u32, u32) = DEFAULT_SIZE;
const DEMO_URL: &str = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M";

struct Reply {
    generation: u64,
    kind: ReplyKind,
}

enum ReplyKind {
    Cookie(std::result::Result<(), String>),
    Preview {
        id: String,
        result: std::result::Result<Playlist, String>,
    },
    Detected(Detection),
}

struct UndoState {
    previous_raw: String,
    previous_source: String,
}

#[derive(Clone)]
struct ItemResults {
    rows: Vec<Row>,
    elapsed: Duration,
}

#[derive(Clone, Copy, Default)]
struct RetainedTally {
    landed: usize,
    added: usize,
    skipped: usize,
    attention: usize,
}

fn tally_of(rows: &[Row]) -> RetainedTally {
    let mut tally = RetainedTally::default();
    for row in rows {
        match row.outcome {
            Outcome::Added => {
                tally.added += 1;
                tally.landed += 1;
            }
            Outcome::Matched | Outcome::Duplicate => tally.landed += 1,
            Outcome::Skipped => tally.skipped += 1,
            Outcome::Refused | Outcome::NotSent | Outcome::Unverified => tally.attention += 1,
            Outcome::Pending | Outcome::Searching => {}
        }
    }
    tally
}

#[derive(Clone, Debug, PartialEq)]
enum CookieStatus {
    Empty,
    Checking,
    Verified(String),
    Failed(String),
}

#[derive(Default)]
struct LinkOutcome {
    added: usize,
    skipped: usize,
    other: usize,
    track: usize,
    album: usize,
    done: bool,
}

pub struct ErrorApp {
    message: String,
    #[cfg(test)]
    buttons: Vec<String>,
}

impl ErrorApp {
    fn new(message: String) -> Self {
        Self {
            message,
            #[cfg(test)]
            buttons: Vec::new(),
        }
    }

    fn show(&mut self, ui: &mut egui::Ui) -> (bool, bool) {
        ui.colored_label(theme::FAILED, "Startup failed");
        ui.label(&self.message);
        let quit = ui
            .add_sized([140.0, theme::HIT], Button::new("Quit"))
            .clicked();
        #[cfg(test)]
        self.buttons.push("quit".to_owned());
        let retry = ui
            .add_sized([140.0, theme::HIT], Button::new("Retry"))
            .clicked();
        #[cfg(test)]
        self.buttons.push("retry".to_owned());
        (quit, retry)
    }

    fn restart() -> bool {
        match std::env::current_exe() {
            Ok(exe) => std::process::Command::new(exe).spawn().is_ok(),
            Err(_) => false,
        }
    }

    #[cfg(test)]
    pub fn test_draw(&mut self, ctx: &egui::Context) {
        self.buttons.clear();
        egui::CentralPanel::default().show(ctx, |ui| {
            self.show(ui);
        });
    }

    #[cfg(test)]
    pub fn test_message(&self) -> String {
        self.message.clone()
    }

    #[cfg(test)]
    pub fn test_buttons(&self) -> Vec<String> {
        self.buttons.clone()
    }
}

impl eframe::App for ErrorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let (quit, retry) = egui::CentralPanel::default()
            .show(ctx, |ui| self.show(ui))
            .inner;
        let restarted = retry && Self::restart();
        if quit || restarted {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

fn store_error_app(error: crate::model::AppError) -> ErrorApp {
    let lower = error.msg.to_ascii_lowercase();
    let corrupt = lower.contains("could not be read");
    let permission = lower.contains("denied")
        || lower.contains("unable to open database file")
        || lower.contains("store directory");
    let message = if corrupt {
        format!(
            "{} Back up or rename native.db in {}, then press Retry to open sp2yt again.",
            error.msg,
            backends::store_paths_text()
        )
    } else if permission {
        format!(
            "Could not open the store at {}: {}. Check that %APPDATA% is writable, then press Retry.",
            backends::store_paths_text(),
            error.msg
        )
    } else {
        format!(
            "Could not open the store at {}: {}. Press Retry to try again.",
            backends::store_paths_text(),
            error.msg
        )
    };
    ErrorApp::new(message)
}

#[cfg(test)]
pub fn test_store_error(error: crate::model::AppError) -> ErrorApp {
    store_error_app(error)
}

pub struct App {
    started: Instant,
    ready: Duration,
    first_frame: bool,
    store: SharedStore,
    rt: Arc<tokio::runtime::Runtime>,
    yt: SharedYt,
    spotify: SharedSpotify,
    engine: Arc<dyn TransferControl>,
    replies: Receiver<Reply>,
    reply_tx: Sender<Reply>,
    covers: covers::Covers,

    cookie: String,
    cookie_source: String,
    cookie_status: CookieStatus,
    cookie_generation: u64,
    detected: Option<Detected>,
    pending_offer: Option<ClipboardOffer>,
    handled_hash: Option<String>,
    clipboard_last_poll: Option<Instant>,
    detection_report: Option<String>,
    cookie_summary: Option<CookieSummary>,
    cookie_path: Option<PathBuf>,
    checked_at: Option<String>,
    last_detection: Option<Instant>,
    last_candidates: Vec<logic::CookieCandidate>,
    success_banner: Option<(String, Instant)>,
    cookie_expired: bool,
    saved_expires_at: i64,
    undo: Option<UndoState>,

    settings: Settings,
    notice: Option<String>,
    notice_failed: bool,
    reset_confirm: bool,
    clear_confirm: bool,

    queue: Vec<QueueItem>,
    selected: Option<usize>,
    add_text: String,
    add_error: Option<String>,
    focus_add: bool,
    preview_generation: u64,
    queue_running: bool,
    active_index: Option<usize>,
    run_id: u64,
    queue_started: Option<Instant>,
    run_started: Option<Instant>,
    view: RunView,
    sheet_open: bool,
    fresh_start: bool,
    forced_sheet_open: bool,
    #[cfg(test)]
    test_image_clipboard: bool,
    window_size: (u32, u32),
    requested_size: (u32, u32),
    user_resized: bool,
    last_size_change: Option<Instant>,
    #[cfg(test)]
    drawn_cards: usize,
    #[cfg(test)]
    cover_requests: usize,
    #[cfg(test)]
    rendered_totals: Vec<usize>,
    #[cfg(test)]
    primary_ready: bool,

    accent_from: [u8; 3],
    accent_target: [u8; 3],
    accent: [u8; 3],
    accent_since: Instant,
    last_accent: Option<[u8; 3]>,
    pulse_since: Option<Instant>,
    landings: HashMap<usize, Instant>,

    outcomes: Vec<Outcome>,
    outcome_version: u64,
    outcome_rows: usize,
    outcome_dirty: bool,
    last_outcome_rebuild: Option<Instant>,
    filtered: Vec<usize>,
    filtered_source: Option<String>,
    chip_counts: [usize; 6],
    retained_tally: Option<RetainedTally>,
    results: HashMap<String, ItemResults>,
    filter: usize,
    scroll_offset: f32,
    scroll_to: Option<f32>,
    copied_note: Option<String>,
    last_title: String,
    pub regions: HashMap<String, egui::Rect>,
}

pub fn initial_sheet_open(saved: &Persisted, settings: &Settings) -> bool {
    logic::opens_settings_on_start(saved, settings)
}

fn viewport_icon() -> Option<egui::IconData> {
    let mut paths = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join("assets").join("icon.png"));
        }
    }
    paths.push(Path::new("assets").join("icon.png"));
    let bytes = paths
        .into_iter()
        .find_map(|path| std::fs::read(path).ok())?;
    let decoded = image::load_from_memory(&bytes).ok()?.to_rgba8();
    let (width, height) = decoded.dimensions();
    Some(egui::IconData {
        rgba: decoded.into_raw(),
        width,
        height,
    })
}

pub fn run() -> eframe::Result<()> {
    let started = Instant::now();
    let saved = backends::load_persisted();
    let restore_size = logic::window_size_for(saved.width, saved.height, saved.window_custom, None);
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([restore_size.0 as f32, restore_size.1 as f32])
        .with_min_inner_size([MIN_SIZE.0 as f32, MIN_SIZE.1 as f32])
        .with_title("sp2yt");
    if let Some(icon) = viewport_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "sp2yt",
        options,
        Box::new(move |cc| {
            let window = Instant::now();
            crate::log_line(&format!(
                "startup: window created in {} ms",
                window.duration_since(started).as_millis()
            ));
            cc.egui_ctx.set_fonts(theme::system_fonts());
            theme::apply(&cc.egui_ctx);
            let store = match backends::open_store() {
                Ok(store) => store,
                Err(error) => return Ok(Box::new(store_error_app(error))),
            };
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(runtime) => Arc::new(runtime),
                Err(error) => {
                    let message = format!(
                        "Could not start the async runtime: {}. Try restarting sp2yt.",
                        error
                    );
                    return Ok(Box::new(ErrorApp::new(message)));
                }
            };
            let ready = window.elapsed();
            crate::log_line(&format!(
                "startup: store and tokio runtime ready in {} ms",
                ready.as_millis()
            ));
            let covers = covers::Covers::new(rt.clone());
            let yt = backends::make_yt(store.clone());
            let spotify = backends::make_spotify();
            let engine = backends::make_engine(store.clone(), yt.clone(), spotify.clone());
            engine.set_runtime(rt.handle().clone());
            let settings = store.settings();
            let sheet_open = initial_sheet_open(&saved, &settings);
            let cookie = store.vault_get(SITE).unwrap_or_default();
            let cookie_summary = Some(logic::cookie_summary(cookie.as_str()));
            let (reply_tx, replies) = mpsc::channel();
            let mut app = App {
                started,
                ready,
                first_frame: false,
                store,
                rt,
                yt,
                spotify,
                engine,
                reply_tx: reply_tx.clone(),
                replies,
                covers,
                cookie,
                cookie_source: "vault".to_owned(),
                cookie_status: CookieStatus::Empty,
                cookie_generation: 0,
                detected: None,
                pending_offer: None,
                handled_hash: None,
                clipboard_last_poll: None,
                detection_report: None,
                cookie_summary,
                cookie_path: None,
                checked_at: None,
                last_detection: None,
                last_candidates: Vec::new(),
                success_banner: None,
                cookie_expired: false,
                saved_expires_at: 0,
                undo: None,
                settings: settings.clone(),
                notice: None,
                notice_failed: false,
                reset_confirm: false,
                clear_confirm: false,
                queue: saved.queue,
                selected: None,
                add_text: String::new(),
                add_error: None,
                focus_add: false,
                preview_generation: 0,
                queue_running: false,
                active_index: None,
                run_id: 0,
                queue_started: None,
                run_started: None,
                view: RunView::default(),
                sheet_open,
                #[cfg(test)]
                test_image_clipboard: false,
                window_size: restore_size,
                requested_size: restore_size,
                user_resized: false,
                last_size_change: None,
                fresh_start: !saved.seen,
                forced_sheet_open: sheet_open && !saved.seen,
                #[cfg(test)]
                drawn_cards: 0,
                #[cfg(test)]
                cover_requests: 0,
                #[cfg(test)]
                rendered_totals: Vec::new(),
                #[cfg(test)]
                primary_ready: false,
                accent_from: theme::FALLBACK_ACCENT,
                accent_target: theme::FALLBACK_ACCENT,
                accent: theme::FALLBACK_ACCENT,
                accent_since: Instant::now(),
                last_accent: None,
                pulse_since: None,
                landings: HashMap::new(),
                outcomes: Vec::new(),
                outcome_version: u64::MAX,
                outcome_rows: usize::MAX,
                outcome_dirty: true,
                last_outcome_rebuild: None,
                filtered: Vec::new(),
                filtered_source: None,
                chip_counts: [0; 6],
                retained_tally: None,
                results: HashMap::new(),
                filter: 0,
                scroll_offset: 0.0,
                scroll_to: None,
                copied_note: None,
                last_title: String::new(),
                regions: HashMap::new(),
            };
            let cover_urls: Vec<String> = app
                .queue
                .iter()
                .filter_map(|item| item.cover.clone())
                .take(24)
                .collect();
            for url in cover_urls {
                app.covers.preload(&cc.egui_ctx, &url);
            }
            if !app.cookie.is_empty() {
                let cookie = app.cookie.clone();
                app.check_cookie(cookie, "vault".to_owned());
            }
            let preview_indices: Vec<usize> = app
                .queue
                .iter()
                .enumerate()
                .filter(|(_, item)| item.preview_tracks.is_empty())
                .take(2)
                .map(|(index, _)| index)
                .collect();
            for index in preview_indices {
                app.fetch_preview(index);
            }
            if crate::demo_mode() {
                app.seed_demo(DEMO_URL);
            }
            app.request_detection();
            Ok(Box::new(app))
        }),
    )
}

impl App {
    #[cfg(test)]
    pub fn test_app(
        store: SharedStore,
        yt: SharedYt,
        spotify: SharedSpotify,
        engine: Arc<dyn TransferControl>,
        rt: Arc<tokio::runtime::Runtime>,
    ) -> Self {
        let (reply_tx, replies) = mpsc::channel();
        Self {
            started: Instant::now(),
            ready: Duration::ZERO,
            first_frame: false,
            store,
            rt: rt.clone(),
            yt,
            spotify,
            engine,
            replies,
            reply_tx,
            covers: covers::Covers::new(rt),
            cookie: String::new(),
            cookie_source: "test".to_owned(),
            cookie_status: CookieStatus::Empty,
            cookie_generation: 0,
            detected: None,
            pending_offer: None,
            handled_hash: None,
            clipboard_last_poll: None,
            detection_report: None,
            cookie_summary: None,
            cookie_path: None,
            checked_at: None,
            last_detection: None,
            last_candidates: Vec::new(),
            success_banner: None,
            cookie_expired: false,
            saved_expires_at: 0,
            undo: None,
            settings: Settings::default(),
            notice: None,
            notice_failed: false,
            reset_confirm: false,
            clear_confirm: false,
            queue: Vec::new(),
            selected: None,
            add_text: String::new(),
            add_error: None,
            focus_add: false,
            preview_generation: 0,
            queue_running: false,
            active_index: None,
            run_id: 0,
            queue_started: None,
            run_started: None,
            view: RunView::default(),
            sheet_open: false,
            #[cfg(test)]
            test_image_clipboard: false,
            window_size: DESIGN_SIZE,
            requested_size: DESIGN_SIZE,
            user_resized: false,
            last_size_change: None,
            fresh_start: false,
            forced_sheet_open: false,
            #[cfg(test)]
            drawn_cards: 0,
            #[cfg(test)]
            cover_requests: 0,
            #[cfg(test)]
            rendered_totals: Vec::new(),
            #[cfg(test)]
            primary_ready: false,
            accent_from: theme::FALLBACK_ACCENT,
            accent_target: theme::FALLBACK_ACCENT,
            accent: theme::FALLBACK_ACCENT,
            accent_since: Instant::now(),
            last_accent: None,
            pulse_since: None,
            landings: HashMap::new(),
            outcomes: Vec::new(),
            outcome_version: 0,
            outcome_rows: 0,
            outcome_dirty: false,
            last_outcome_rebuild: None,
            filtered: Vec::new(),
            filtered_source: None,
            chip_counts: [0; 6],
            retained_tally: None,
            results: HashMap::new(),
            filter: 0,
            scroll_offset: 0.0,
            scroll_to: None,
            copied_note: None,
            last_title: String::new(),
            regions: HashMap::new(),
        }
    }

    fn region(&mut self, name: &str, rect: egui::Rect) {
        self.regions.insert(name.to_owned(), rect);
    }

    fn state(&self) -> Persisted {
        Persisted {
            version: PERSIST_VERSION,
            queue: self.queue.clone(),
            advanced: if self.forced_sheet_open {
                false
            } else {
                self.sheet_open
            },
            width: self.window_size.0,
            height: self.window_size.1,
            window_custom: self.user_resized,
            seen: true,
        }
    }

    fn footer_counts(&self) -> (usize, usize) {
        if self.run_id != 0 || self.view.run_id != 0 || self.view.total > 0 {
            (self.view.done, self.view.total)
        } else {
            let done = self
                .queue
                .iter()
                .filter(|item| item.status == QueueStatus::Done)
                .count();
            (done, self.queue.len())
        }
    }

    fn save_state(&self) {
        backends::save_persisted(&self.state());
    }

    fn set_sheet(&mut self, open: bool) {
        self.sheet_open = open;
        self.forced_sheet_open = false;
        self.save_state();
    }

    fn check_cookie(&mut self, cookie: String, _source: String) {
        let payload = logic::cookie_payload(&cookie).to_owned();
        if payload.is_empty() {
            self.cookie_status = CookieStatus::Empty;
            return;
        }
        self.cookie_generation += 1;
        self.cookie_status = CookieStatus::Checking;
        self.checked_at = Some(logic::clock_label());
        let generation = self.cookie_generation;
        let tx = self.reply_tx.clone();
        let yt = self.yt.clone();
        let rt = self.rt.clone();
        rt.spawn(async move {
            let result = yt.check_cookie(&payload).await.map_err(|e| e.msg);
            let _ = tx.send(Reply {
                generation,
                kind: ReplyKind::Cookie(result),
            });
        });
    }

    fn adopt_export(&mut self, raw: &str, source: &str, path: Option<PathBuf>, line: &str) {
        let payload = logic::cookie_payload(raw).to_owned();
        if payload.is_empty() {
            self.set_notice(logic::MSG_CLIPBOARD_NO_TEXT, false);
            return;
        }
        let previous = (!self.cookie.is_empty()).then(|| UndoState {
            previous_raw: self.cookie.clone(),
            previous_source: self.cookie_source.clone(),
        });
        if let Err(error) = self.store.vault_set(SITE, &payload, source) {
            self.cookie_status =
                CookieStatus::Failed(logic::error_sentence(error.kind, &error.msg));
            self.set_notice(logic::MSG_COOKIE_REFUSED, true);
            return;
        }
        let summary = logic::cookie_summary(raw);
        self.undo = previous;
        self.cookie = payload.clone();
        self.cookie_source = source.to_owned();
        self.cookie_path = path;
        self.cookie_summary = Some(summary.clone());
        self.cookie_expired = false;
        self.saved_expires_at = logic::export_expiry(raw);
        self.handled_hash = Some(logic::cookie_fingerprint(raw));
        self.pending_offer = None;
        self.success_banner = Some((logic::connection_banner(&summary), Instant::now()));
        self.set_notice(line, false);
        self.check_cookie(payload, source.to_owned());
    }

    fn connect(&mut self, text: String, source: &str) {
        self.adopt_export(&text, source, None, &format!("adopted from {source}"));
    }

    fn connect_file(&mut self, path: &Path) {
        match crate::read_text_file(path) {
            Ok(text) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file")
                    .to_owned();
                let line = logic::newest_cookie_line(&name, &logic::clock_label());
                self.adopt_export(&text, &name, Some(path.to_path_buf()), &line);
            }
            Err(error) => {
                let detail = format!("Could not read cookie file: {}", error);
                self.set_notice(
                    logic::error_sentence(crate::model::ErrKind::Auth, &detail),
                    true,
                );
            }
        }
    }

    fn disconnect(&mut self) {
        let _ = self.store.vault_remove(SITE);
        self.cookie.clear();
        self.cookie_status = CookieStatus::Empty;
        self.cookie_generation += 1;
        self.cookie_summary = None;
        self.success_banner = None;
        self.cookie_expired = false;
        self.undo = None;
        self.set_notice("Cookie removed", false);
    }

    fn connected(&self) -> bool {
        self.cookie_status == CookieStatus::Verified(self.cookie_source.clone())
    }

    fn seed_demo(&mut self, url: &str) {
        if let Some(id) = logic::parse_spotify_id(url) {
            if let Some(index) = self.queue.iter().position(|item| item.id == id) {
                self.selected = Some(index);
                if self.queue[index].preview_tracks.is_empty() {
                    self.fetch_preview(index);
                }
                return;
            }
        }
        if let Ok(index) = logic::enqueue(&mut self.queue, url, "Reading playlist", 0) {
            self.selected = Some(index);
            self.fetch_preview(index);
        }
        // A demo seed is deliberately not persisted: a fresh process starts empty.
    }

    fn fetch_preview(&mut self, index: usize) {
        let id = self.queue[index].id.clone();
        let url = self.queue[index].url.clone();
        let generation = self.preview_generation;
        self.preview_generation += 1;
        let tx = self.reply_tx.clone();
        let spotify = self.spotify.clone();
        let rt = self.rt.clone();
        rt.spawn(async move {
            let result = spotify.fetch_playlist(&url).await.map_err(|e| e.msg);
            let _ = tx.send(Reply {
                generation,
                kind: ReplyKind::Preview { id, result },
            });
        });
    }

    fn set_notice(&mut self, text: impl Into<String>, failed: bool) {
        self.notice = Some(text.into());
        self.notice_failed = failed;
    }

    fn set_line(&mut self, text: String, failed: bool) {
        if self.notice.is_none() {
            self.set_notice(text, failed);
        } else {
            self.add_error = Some(text);
        }
    }

    fn enqueue_links(&mut self, text: &str) -> LinkOutcome {
        let mut outcome = LinkOutcome::default();
        for token in logic::paste_tokens(text) {
            match logic::classify_spotify(&token) {
                logic::SpotifyLink::Playlist(id) => {
                    if let Some(index) = self.queue.iter().position(|item| item.id == id) {
                        outcome.skipped += 1;
                        if self.queue[index].status == QueueStatus::Done {
                            outcome.done = true;
                        }
                    } else if let Ok(index) =
                        logic::enqueue(&mut self.queue, &token, "Reading playlist", 0)
                    {
                        outcome.added += 1;
                        self.selected = Some(index);
                        self.fetch_preview(index);
                    } else {
                        outcome.other += 1;
                    }
                }
                logic::SpotifyLink::Album => outcome.album += 1,
                logic::SpotifyLink::Track => outcome.track += 1,
                logic::SpotifyLink::Other => outcome.other += 1,
            }
        }
        if outcome.added > 0 {
            self.save_state();
        }
        outcome
    }

    fn apply_paste(&mut self, text: &str, link_focused: bool) {
        self.notice = None;
        self.notice_failed = false;
        self.add_error = None;
        if text.trim().is_empty() {
            self.set_notice(logic::MSG_CLIPBOARD_EMPTY, false);
            return;
        }
        let (cookie, rest) = logic::split_cookie_and_text(text);
        if let Some(raw) = &cookie {
            let state = match &self.cookie_status {
                CookieStatus::Empty => logic::CookieState::Empty,
                CookieStatus::Checking => logic::CookieState::Checking,
                CookieStatus::Verified(_) => logic::CookieState::Working,
                CookieStatus::Failed(_) => logic::CookieState::Stale,
            };
            let decision = logic::decide_cookie_paste(
                state,
                &self.cookie,
                self.saved_expires_at,
                raw,
                logic::now_secs(),
            );
            match decision {
                logic::CookiePasteDecision::Adopt(line) => {
                    self.adopt_export(raw, "clipboard", None, &line)
                }
                logic::CookiePasteDecision::Keep(line) => self.set_notice(line, false),
            }
        }
        let links = rest.trim();
        if !links.is_empty() {
            let outcome = self.enqueue_links(links);
            if outcome.added == 0
                && outcome.skipped == 0
                && outcome.track == 0
                && outcome.album == 0
                && cookie.is_none()
                && link_focused
            {
                self.add_text.push_str(&text.replace(['\r', '\n'], " "));
                return;
            }
            if outcome.skipped > 0 {
                let line = if outcome.done {
                    logic::MSG_ALREADY_DONE.to_owned()
                } else {
                    logic::already_queued_line(outcome.skipped)
                };
                self.set_line(line, false);
            }
            if outcome.added > 0 {
                self.add_text.clear();
                self.set_line(logic::queued_line(outcome.added), false);
            }
            if outcome.track > 0 {
                self.set_line(logic::MSG_TRACK_LINK.to_owned(), false);
            }
            if outcome.album > 0 {
                self.set_line(logic::MSG_ALBUM_LINK.to_owned(), false);
            }
            if outcome.other > 0 && outcome.added == 0 && cookie.is_none() {
                self.set_line(logic::MSG_NOT_SPOTIFY.to_owned(), false);
            }
            return;
        }
        if cookie.is_none() {
            if link_focused {
                self.add_text.push_str(&text.replace(['\r', '\n'], " "));
            } else {
                self.set_notice(logic::MSG_NOT_SPOTIFY, false);
            }
        }
    }

    fn handle_paste(&mut self, ctx: &egui::Context) {
        let mut texts = Vec::new();
        let mut ctrl_v = false;
        ctx.input_mut(|input| {
            input.events.retain(|event| match event {
                Event::Paste(text) => {
                    texts.push(text.clone());
                    false
                }
                Event::Key {
                    key: Key::V,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.ctrl || modifiers.command || modifiers.mac_cmd => {
                    ctrl_v = true;
                    false
                }
                _ => true,
            });
        });
        let focused = ctx.memory(|memory| memory.focused());
        let link_focused = focused == Some(egui::Id::new("add-link"));
        let field_focused = link_focused;
        #[cfg(test)]
        let image_clipboard = self.test_image_clipboard;
        #[cfg(not(test))]
        let image_clipboard = false;
        if texts.is_empty() && ctrl_v {
            match backends::clipboard_text() {
                Some(text) if !text.is_empty() => texts.push(text),
                None if image_clipboard => {
                    self.set_notice(logic::MSG_CLIPBOARD_NO_TEXT, false);
                }
                _ => self.set_notice(logic::MSG_CLIPBOARD_EMPTY, false),
            }
        }
        for text in texts {
            if field_focused && !logic::is_actionable_paste(&text) {
                ctx.input_mut(|input| input.events.push(Event::Text(text)));
                continue;
            }
            self.apply_paste(&text, link_focused);
        }
    }

    fn add_link(&mut self, text: &str) {
        self.apply_paste(text, false);
        self.add_text.clear();
    }

    fn resume_item(&mut self, index: usize) {
        if self.queue_running {
            self.set_notice("Cancel the current transfer first", false);
            return;
        }
        let Some(item) = self.queue.get(index).cloned() else {
            return;
        };
        let title = if item.name == "Reading playlist" {
            None
        } else {
            Some(item.name.clone())
        };
        match self.engine.start(item.url, title, self.settings.privacy) {
            Ok(run_id) => {
                self.run_id = run_id;
                self.active_index = Some(index);
                self.queue_running = true;
                self.queue_started = Some(Instant::now());
                self.run_started = Some(Instant::now());
            }
            Err(error) => {
                self.set_notice(error.msg, true);
                return;
            }
        }
        self.queue[index].status = QueueStatus::Queued;
        self.queue[index].resumable = false;
        self.save_state();
    }

    fn delete_selected(&mut self) {
        let Some(selected) = self.selected else {
            return;
        };
        if self.active_index == Some(selected) {
            self.set_notice("Cannot remove a running playlist", false);
            return;
        }
        self.drop_results(selected);
        logic::remove_at(&mut self.queue, selected);
        self.selected = logic::move_selection(self.selected, self.queue.len(), 0);
        self.save_state();
    }

    fn freeze_results(&mut self, index: usize) {
        let Some(item) = self.queue.get(index) else {
            return;
        };
        let key = item.id.clone();
        let total = self.view.total.max(self.engine.row_count());
        let mut rows = Vec::new();
        let mut start = 0;
        while start < total {
            let page = self.engine.rows_page(start, 256);
            if page.is_empty() {
                break;
            }
            start += page.len();
            rows.extend(page);
        }
        let elapsed = self
            .run_started
            .or(self.queue_started)
            .map(|then| then.elapsed())
            .unwrap_or_default();
        self.results.insert(key, ItemResults { rows, elapsed });
        self.filtered_source = None;
        self.retained_tally = None;
    }

    fn drop_results(&mut self, index: usize) {
        let Some(item) = self.queue.get(index) else {
            return;
        };
        let key = item.id.clone();
        if self.filtered_source.as_deref() == Some(key.as_str()) {
            self.filtered_source = None;
            self.retained_tally = None;
            self.filtered.clear();
        }
        self.results.remove(&key);
    }

    fn start_queue(&mut self) {
        if self.queue_running || self.active_index.is_some() {
            return;
        }
        if !self.connected() {
            self.set_notice("Connect YouTube Music first", false);
            return;
        }
        if logic::next_queued(&self.queue).is_none() {
            self.set_notice("Add a playlist first", false);
            return;
        }
        self.queue_running = true;
        self.queue_started = Some(Instant::now());
        self.notice = None;
    }

    fn cancel_queue(&mut self) {
        self.queue_running = false;
        if let Some(index) = self.active_index {
            self.freeze_results(index);
            if index < self.queue.len() {
                self.queue[index].status = QueueStatus::Cancelled;
                self.queue[index].resumable = true;
            }
        }
        self.engine.cancel(self.run_id);
        self.active_index = None;
        self.run_started = None;
        self.queue_started = None;
        self.set_notice("Transfer cancelled, resumable", false);
        self.save_state();
    }

    /// A "Finished" claim needs terminal rows and proof that every created run is complete.
    fn finish_proof(&self) -> Option<logic::FinishHint> {
        if self.queue_running || self.view.live || self.queue.is_empty() {
            return None;
        }
        if !self
            .queue
            .iter()
            .all(|item| logic::terminal_status(item.status))
        {
            return None;
        }
        let proofs: Vec<logic::RunProof> = self
            .queue
            .iter()
            .filter_map(|item| {
                let record = self.store.created_load(&item.id)?;
                let needs: usize = record.unknown.iter().map(|(_, need)| *need as usize).sum();
                Some(logic::RunProof {
                    complete: record.complete,
                    matched: record.floor.saturating_sub(needs),
                    needs,
                })
            })
            .collect();
        logic::finish_hint(
            proofs.len() == self.queue.len(),
            &proofs,
            self.view.done,
            self.view.total,
            self.view.error.is_some(),
        )
    }

    /// Cancels any active engine run, drops the whole queue including the active row, and saves.
    fn clear_queue(&mut self) {
        if self.queue_running || self.active_index.is_some() {
            self.engine.cancel(self.run_id);
        }
        self.queue_running = false;
        self.active_index = None;
        self.run_started = None;
        self.queue.clear();
        self.selected = None;
        self.outcomes.clear();
        self.filtered.clear();
        self.filtered_source = None;
        self.retained_tally = None;
        self.results.clear();
        self.queue_started = None;
        self.view = RunView::default();
        self.run_id = 0;
        self.chip_counts = [0; 6];
        self.clear_confirm = false;
        self.set_notice("Queue cleared", false);
        self.save_state();
    }

    fn drive_queue(&mut self, ctx: &egui::Context) {
        let view = self.engine.snapshot();
        self.view = view.clone();
        if let Some(message) = &view.error {
            if self.notice.is_none() {
                self.set_notice(
                    logic::error_sentence(crate::model::ErrKind::Unknown, message),
                    true,
                );
            }
        }
        let proof_incomplete = self
            .active_index
            .and_then(|index| self.queue.get(index))
            .and_then(|item| self.store.created_load(&item.id))
            .is_some_and(|record| !record.complete);
        if let Some(index) = self.active_index {
            if let Some(item) = self.queue.get_mut(index) {
                if view.run_id == self.run_id {
                    item.status = logic::status_from_view(&view);
                    if !view.live && item.status == QueueStatus::Done && proof_incomplete {
                        item.status = QueueStatus::Attention;
                    }
                    item.attention = logic::live_counts(&view).2;
                    if !view.live {
                        item.summary = if view.summary.is_empty() {
                            view.error.clone().unwrap_or_default()
                        } else {
                            view.summary.clone()
                        };
                    }
                }
            }
            if !view.live
                && self
                    .run_started
                    .map(|then| then.elapsed() >= Duration::from_millis(250))
                    .unwrap_or(true)
            {
                if let Some(index) = self.active_index.take() {
                    self.freeze_results(index);
                }
                self.run_started = None;
                ctx.request_repaint();
            }
        }
        if self.queue_running && self.active_index.is_none() && self.connected() {
            if let Some(index) = logic::next_queued(&self.queue) {
                let url = self.queue[index].url.clone();
                let title = if self.queue[index].name == "Reading playlist" {
                    None
                } else {
                    Some(self.queue[index].name.clone())
                };
                match self.engine.start(url, title, self.settings.privacy) {
                    Ok(id) => {
                        self.run_id = id;
                        self.active_index = Some(index);
                        self.run_started = Some(Instant::now());
                        self.queue[index].status = QueueStatus::Reading;
                        if let Some(next) = logic::prefetch_target(&self.queue, Some(index)) {
                            self.fetch_preview(next);
                        }
                        ctx.request_repaint_after(Duration::from_millis(80));
                    }
                    Err(error) => {
                        self.queue_running = false;
                        self.set_notice(error.msg, true);
                    }
                }
            } else {
                self.queue_running = false;
                self.save_state();
            }
        }
    }

    fn request_detection(&self) {
        let tx = self.reply_tx.clone();
        self.rt.spawn(async move {
            let _ = tx.send(Reply {
                generation: 0,
                kind: ReplyKind::Detected(backends::detect_cookie()),
            });
        });
    }

    fn poll_replies(&mut self) {
        while let Ok(reply) = self.replies.try_recv() {
            match reply.kind {
                ReplyKind::Detected(detection) => self.handle_detection(detection),
                ReplyKind::Cookie(result) if reply.generation == self.cookie_generation => {
                    match result {
                        Ok(()) => {
                            self.cookie_status = CookieStatus::Verified(self.cookie_source.clone());
                            self.cookie_expired = false;
                            if self.success_banner.is_none() {
                                if let Some(summary) = &self.cookie_summary {
                                    self.success_banner =
                                        Some((logic::connection_banner(summary), Instant::now()));
                                }
                            }
                        }
                        Err(msg) => {
                            self.success_banner = None;
                            self.cookie_status = CookieStatus::Failed(msg.clone());
                            let expired = msg.to_ascii_lowercase().contains("expired");
                            self.cookie_expired = expired;
                            let reason = if expired {
                                logic::MSG_COOKIE_EXPIRED
                            } else {
                                logic::MSG_COOKIE_REFUSED
                            };
                            self.add_error = Some(reason.to_owned());
                            if let Some(winner) =
                                logic::newest_cookie(&self.last_candidates).cloned()
                            {
                                let line = logic::newest_cookie_line(
                                    &winner.source,
                                    &logic::clock_label(),
                                );
                                let path = (winner.source != "clipboard")
                                    .then(|| PathBuf::from(&winner.source));
                                self.adopt_export(&winner.raw, &winner.source, path, &line);
                                self.cookie_status = CookieStatus::Failed(msg);
                                self.cookie_expired = expired;
                            } else {
                                self.set_notice(reason, false);
                            }
                        }
                    }
                }
                ReplyKind::Preview { id, result } => {
                    let mut changed = false;
                    if let Some(item) = self.queue.iter_mut().find(|item| item.id == id) {
                        match result {
                            Ok(playlist) => {
                                item.preview_tracks = playlist
                                    .tracks
                                    .iter()
                                    .map(|track| (track.title.clone(), track.artist.clone()))
                                    .collect();
                                item.name = playlist.name;
                                item.cover = playlist.cover;
                                item.total = playlist.total;
                                item.ready = true;
                            }
                            Err(_) => {
                                item.summary = logic::MSG_SPOTIFY_OFFLINE.to_owned();
                                item.ready = false;
                                item.preview_tracks.clear();
                            }
                        }
                        if item.ready || !item.summary.is_empty() {
                            changed = true;
                        }
                    }
                    if changed {
                        self.save_state();
                    }
                }
                _ => {}
            }
        }
    }

    fn demote_gone(&mut self) {
        let _ = self.store.vault_remove(SITE);
        self.cookie.clear();
        self.cookie_source.clear();
        self.cookie_path = None;
        self.cookie_summary = None;
        self.cookie_status = CookieStatus::Empty;
        self.cookie_generation += 1;
        self.success_banner = None;
        self.set_notice(logic::MSG_COOKIE_GONE, false);
    }

    fn handle_candidates(&mut self, mut candidates: Vec<logic::CookieCandidate>) {
        if let Some(text) = backends::clipboard_text() {
            if logic::is_cookie_export(&text)
                && !candidates.iter().any(|item| item.source == "clipboard")
            {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                candidates.push(logic::CookieCandidate {
                    source: "clipboard".to_owned(),
                    raw: text,
                    mtime: now,
                    expires_at: 0,
                });
            }
        }
        self.last_candidates = candidates.clone();
        let stale = matches!(self.cookie_status, CookieStatus::Failed(_));
        if let Some(winner) = logic::newest_cookie(&candidates).cloned() {
            if self.cookie.is_empty() || stale {
                let line = logic::newest_cookie_line(&winner.source, &logic::clock_label());
                let path = (winner.source != "clipboard").then(|| PathBuf::from(&winner.source));
                self.adopt_export(&winner.raw, &winner.source, path, &line);
            } else {
                self.set_notice(logic::MSG_ALREADY_SAVED, false);
            }
        } else if self
            .cookie_path
            .as_ref()
            .map(|path| !path.exists())
            .unwrap_or(false)
        {
            self.demote_gone();
        }
    }

    fn handle_detection(&mut self, detection: Detection) {
        self.detection_report = Some(detection.searched.clone());
        let mut candidates = Vec::new();
        if let Some(found) = detection.found {
            let expired = found.expires_at > 0 && found.expires_at <= logic::now_secs();
            self.cookie_expired = expired;
            if expired {
                self.set_notice(logic::MSG_COOKIE_EXPIRED, false);
                self.detected = Some(found);
            } else {
                candidates.push(logic::CookieCandidate {
                    source: found.source.clone(),
                    raw: found.raw.clone(),
                    mtime: found.mtime,
                    expires_at: found.expires_at,
                });
                self.detected = Some(found);
            }
        } else {
            self.detected = None;
        }
        self.handle_candidates(candidates);
    }

    fn apply_offer(&mut self, offer: &ClipboardOffer) {
        let line = if offer.source == "clipboard" {
            logic::adopted_clipboard_line(&logic::clock_label())
        } else {
            format!("adopted from {}", offer.source)
        };
        self.adopt_export(&offer.raw, &offer.source, None, &line);
    }

    fn dismiss_offer(&mut self) {
        if let Some(offer) = self.pending_offer.take() {
            self.handled_hash = Some(offer.hash);
        }
    }

    fn undo_adopt(&mut self) {
        let Some(undo) = self.undo.take() else {
            return;
        };
        self.success_banner = None;
        self.handled_hash = None;
        if undo.previous_raw.is_empty() {
            let _ = self.store.vault_remove(SITE);
            self.cookie.clear();
            self.cookie_source.clear();
            self.cookie_summary = None;
            self.cookie_status = CookieStatus::Empty;
            self.cookie_generation += 1;
        } else {
            if let Err(e) = self
                .store
                .vault_set(SITE, &undo.previous_raw, &undo.previous_source)
            {
                self.set_notice(logic::error_sentence(e.kind, &e.msg), true);
                return;
            }
            self.cookie = logic::cookie_payload(&undo.previous_raw).to_owned();
            self.cookie_source = undo.previous_source;
            self.cookie_summary = Some(logic::cookie_summary(&undo.previous_raw));
            self.check_cookie(self.cookie.clone(), self.cookie_source.clone());
        }
        self.set_notice("Adopt undone", false);
    }

    /// At most one clipboard read every 700ms while the sheet is open.
    /// The force path is the headless test entry point.
    fn poll_clipboard(&mut self, ctx: Option<&egui::Context>, force: bool) {
        if !self.sheet_open {
            self.clipboard_last_poll = None;
            return;
        }
        let now = Instant::now();
        if !force
            && self
                .clipboard_last_poll
                .map(|then| then.elapsed() < Duration::from_millis(700))
                .unwrap_or(false)
        {
            return;
        }
        self.clipboard_last_poll = Some(now);
        let text = backends::clipboard_text();
        if let Some(offer) =
            logic::make_offer(self.handled_hash.as_deref(), text.as_deref(), "clipboard")
        {
            self.handled_hash = Some(offer.hash.clone());
            if self.cookie.is_empty() {
                self.apply_offer(&offer);
            } else {
                self.pending_offer = Some(offer);
            }
        }
        if let Some(ctx) = ctx {
            ctx.request_repaint_after(Duration::from_millis(700));
        }
    }

    fn request_cover(&mut self, url: &str) {
        #[cfg(test)]
        {
            self.cover_requests += 1;
        }
        self.covers.request(url);
    }

    fn update_accent(&mut self) {
        let url = self
            .active_index
            .and_then(|index| self.queue.get(index))
            .or_else(|| self.queue.iter().find(|item| item.cover.is_some()))
            .and_then(|item| item.cover.clone());
        let target = url
            .as_deref()
            .and_then(|url| self.covers.accent(url))
            .or(self.last_accent)
            .unwrap_or(theme::FALLBACK_ACCENT);
        if target != self.accent_target {
            self.accent_from = self.accent;
            self.accent_target = target;
            self.accent_since = Instant::now();
            self.last_accent = Some(target);
            crate::log_line(&format!(
                "accent: {} {} {}",
                target[0], target[1], target[2]
            ));
        }
        let t = logic::lerp_t(self.accent_since.elapsed().as_millis(), 300);
        self.accent = logic::lerp_rgb(self.accent_from, self.accent_target, t);
    }

    fn poll_engine(&mut self, ctx: &egui::Context) {
        let version = self.engine.rows_version();
        let rows = self.engine.row_count();
        if version != self.outcome_version {
            if self.view.live {
                self.pulse_since = Some(Instant::now());
            }
            self.outcome_version = version;
            self.outcome_dirty = true;
            ctx.request_repaint_after(Duration::from_millis(80));
        }
        if rows != self.outcome_rows {
            self.outcome_rows = rows;
            self.outcome_dirty = true;
        }
        let due = self
            .last_outcome_rebuild
            .map(|then| then.elapsed() >= Duration::from_millis(120))
            .unwrap_or(true);
        if self.outcome_dirty && due {
            let previous = self.outcomes.clone();
            self.outcomes = collect_outcomes(&*self.engine, rows);
            for (index, outcome) in self.outcomes.iter().enumerate() {
                if matches!(outcome, Outcome::Added | Outcome::Duplicate)
                    && previous.get(index) != Some(outcome)
                {
                    self.landings.insert(index, Instant::now());
                }
            }
            self.rebuild_filtered();
            self.filtered_source = None;
            self.retained_tally = None;
            self.outcome_dirty = false;
            self.last_outcome_rebuild = Some(Instant::now());
            ctx.request_repaint();
        }
        if self.view.live {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    fn rebuild_filtered(&mut self) {
        let filter = logic::Filter(self.filter);
        let outcomes: Vec<Outcome> = if self.active_index.is_some() {
            self.outcomes.clone()
        } else {
            self.selected
                .and_then(|index| self.queue.get(index))
                .and_then(|item| self.results.get(&item.id))
                .map(|result| result.rows.iter().map(|row| row.outcome.clone()).collect())
                .unwrap_or_default()
        };
        let mut counts = [0usize; 6];
        for outcome in &outcomes {
            for index in 0..6 {
                if logic::Filter(index).matches(outcome) {
                    counts[index] += 1;
                }
            }
        }
        self.chip_counts = counts;
        self.filtered = outcomes
            .iter()
            .enumerate()
            .filter(|(_, outcome)| filter.matches(outcome))
            .map(|(index, _)| index)
            .collect();
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let link_focused = ctx.memory(|memory| memory.has_focus(egui::Id::new("add-link")));
        let commit = ctx.input(|input| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        modifiers,
                        ..
                    } if !modifiers.ctrl
                        && !modifiers.command
                        && !modifiers.mac_cmd
                        && !modifiers.alt
                )
            })
        });
        if commit && link_focused {
            let text = self.add_text.clone();
            self.add_link(&text);
            ctx.input_mut(|input| {
                input.events.retain(|event| {
                    !matches!(
                        event,
                        Event::Key {
                            key: Key::Enter,
                            pressed: true,
                            ..
                        }
                    )
                })
            });
        }
        let typing = ctx.memory(|m| m.focused().is_some());
        let mut actions = Vec::new();
        ctx.input(|input| {
            for event in &input.events {
                if let Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                {
                    if let Some(action) = logic::map_key(*key, *modifiers, typing) {
                        actions.push(action);
                    }
                }
            }
        });
        for action in actions {
            match action {
                logic::KeyAction::ScrollDown => {
                    self.scroll_to = Some(self.scroll_offset + (theme::ROW_HEIGHT + 8.0) * 3.0)
                }
                logic::KeyAction::ScrollUp => {
                    self.scroll_to =
                        Some((self.scroll_offset - (theme::ROW_HEIGHT + 8.0) * 3.0).max(0.0))
                }
                logic::KeyAction::SelectUp => {
                    self.selected = logic::move_selection(self.selected, self.queue.len(), -1)
                }
                logic::KeyAction::SelectDown => {
                    self.selected = logic::move_selection(self.selected, self.queue.len(), 1)
                }
                logic::KeyAction::Delete => self.delete_selected(),
                logic::KeyAction::Filter(index) => {
                    self.filter = index;
                    self.rebuild_filtered();
                }
                logic::KeyAction::FocusLink => self.focus_add = true,
                logic::KeyAction::Start => self.start_queue(),
                logic::KeyAction::Cancel => {
                    if self.sheet_open {
                        self.set_sheet(false);
                    } else if self.queue_running {
                        self.cancel_queue();
                    } else {
                        ctx.memory_mut(|m| m.request_focus(egui::Id::NULL));
                    }
                }
            }
        }
    }

    fn copy_failures(&self, ctx: &egui::Context) {
        let mut lines = Vec::new();
        let mut start = 0;
        while start < self.outcomes.len() {
            let len = 256.min(self.outcomes.len() - start);
            let page = self.engine.rows_page(start, len);
            for row in page.iter().filter(|row| is_failure(&row.outcome)) {
                lines.push(logic::format_failure_row(row));
            }
            if page.is_empty() {
                break;
            }
            start += page.len();
        }
        ctx.copy_text(lines.join("\n"));
    }

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top")
            .exact_height(44.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let brand = brand_mark(ui, self.accent);
                    self.region("brand", brand);
                    ui.add_space(6.0);
                    ui.colored_label(theme::INK, RichText::new("sp2yt").size(19.0));
                    ui.add_space(12.0);
                    let queued = self
                        .queue
                        .iter()
                        .filter(|item| item.status == QueueStatus::Queued)
                        .count();
                    let state = if self.queue_running {
                        format!("{}, 1 transferring", queued)
                    } else {
                        format!("{} queued", queued)
                    };
                    let state_response = ui.colored_label(theme::MUTED, state);
                    self.region("state", state_response.rect);
                    ui.add_space(10.0);
                    let (chip_label, chip_tone) = logic::connection_chip(
                        self.connected(),
                        self.cookie_status == CookieStatus::Checking,
                        self.cookie_expired,
                        matches!(self.cookie_status, CookieStatus::Failed(_)),
                    );
                    let (chip_bg, chip_ink) = match chip_tone {
                        ConnectionTone::Accent => (theme::accent_color(self.accent), theme::INK),
                        ConnectionTone::Muted => (theme::RAISED, theme::MUTED),
                        ConnectionTone::Warn => (theme::ATTENTION, theme::CANVAS),
                    };
                    let (chip_rect, _) =
                        ui.allocate_exact_size(egui::vec2(96.0, 22.0), Sense::hover());
                    self.region("chip", chip_rect);
                    ui.painter().rect_filled(
                        chip_rect,
                        CornerRadius::same(theme::CHIP_RADIUS),
                        chip_bg,
                    );
                    ui.painter().text(
                        chip_rect.center(),
                        Align2::CENTER_CENTER,
                        chip_label,
                        FontId::proportional(11.0),
                        chip_ink,
                    );
                    ui.add_space(8.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_sized([theme::HIT, theme::HIT], Button::new("⚙").frame(false))
                            .clicked()
                        {
                            self.set_sheet(!self.sheet_open);
                        }
                    });
                });
            });
    }

    fn queue_column(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("queue")
            .exact_width(236.0)
            .resizable(false)
            .show(ctx, |ui| {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let response = ui.add_sized(
                        [150.0, 32.0],
                        egui::TextEdit::singleline(&mut self.add_text)
                            .id(egui::Id::new("add-link"))
                            .hint_text(logic::MSG_LINK_HINT)
                            .margin(egui::Margin::symmetric(10, 0))
                            .vertical_align(Align::Center),
                    );
                    if self.focus_add {
                        response.request_focus();
                        self.focus_add = false;
                    }
                    self.region("add_field", response.rect);
                    if response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))
                    {
                        let text = self.add_text.clone();
                        self.add_link(&text);
                    }
                    let add = ui.add_sized(
                        [62.0, 32.0],
                        Button::new(RichText::new("Add").color(theme::INK)),
                    );
                    self.region("add_button", add.rect);
                    if add.clicked() {
                        let text = self.add_text.clone();
                        self.add_link(&text);
                    }
                });
                if let Some(error) = &self.add_error {
                    ui.colored_label(theme::FAINT, logic::truncate(error, 100));
                }
                ui.add_space(8.0);
                if self.queue.is_empty() {
                    ui.colored_label(theme::MUTED, logic::MSG_QUEUE_HINT);
                    return;
                }
                egui::ScrollArea::vertical().id_salt("queue").show_rows(
                    ui,
                    60.0,
                    self.queue.len(),
                    |ui, range| {
                        let Some(bounds) =
                            logic::capped_window_bounds(&range, self.queue.len(), MAX_VISIBLE_ROWS)
                        else {
                            return;
                        };
                        for index in bounds {
                            let Some(item) = self.queue.get(index).cloned() else {
                                continue;
                            };
                            let shown_total = item.total;
                            #[cfg(test)]
                            {
                                self.rendered_totals.push(shown_total);
                            }
                            if let Some(url) = item.cover.as_deref() {
                                self.request_cover(url);
                            }
                            let texture = item
                                .cover
                                .as_ref()
                                .and_then(|url| self.covers.texture(url))
                                .cloned();
                            let (rect, response) =
                                ui.allocate_exact_size(egui::vec2(220.0, 56.0), Sense::click());
                            self.region("card", rect);
                            #[cfg(test)]
                            {
                                self.drawn_cards += 1;
                            }
                            ui.painter()
                                .rect_filled(rect, CornerRadius::same(6), theme::SURFACE);
                            let ring = if self.selected == Some(index) {
                                theme::accent_color(self.accent)
                            } else {
                                theme::LINE
                            };
                            ui.painter().rect_stroke(
                                rect,
                                CornerRadius::same(6),
                                Stroke::new(
                                    if self.selected == Some(index) {
                                        2.0_f32
                                    } else {
                                        1.0_f32
                                    },
                                    ring,
                                ),
                                StrokeKind::Inside,
                            );
                            if self.active_index == Some(index) {
                                let edge = egui::Rect::from_min_max(
                                    rect.left_top(),
                                    egui::pos2(rect.left() + 3.0, rect.bottom()),
                                );
                                ui.painter().rect_filled(
                                    edge,
                                    0.0,
                                    theme::accent_color(self.accent),
                                );
                            }
                            if response.clicked() {
                                self.selected = Some(index);
                            }
                            let inner = rect.shrink(10.0);
                            ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.horizontal(|ui| {
                                    let usable = logic::cover_is_ready(
                                        item.cover.as_deref(),
                                        texture.is_some(),
                                    );
                                    if let Some(texture) = texture.filter(|_| usable) {
                                        ui.add(
                                            egui::Image::from_texture(&texture)
                                                .fit_to_exact_size(egui::vec2(32.0, 32.0))
                                                .corner_radius(4),
                                        );
                                    } else {
                                        let tile = small_cover(
                                            ui,
                                            logic::cover_initial(&item.name),
                                            self.accent,
                                        );
                                        self.region("sidebar_cover_tile", tile);
                                    }
                                    ui.add_space(6.0);
                                    let text_width =
                                        (inner.width() - 32.0 - 6.0 - 24.0 - 6.0).max(40.0);
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(text_width, 36.0),
                                        Layout::top_down(Align::Min),
                                        |ui| {
                                            ui.add_space(3.0);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(logic::truncate(&item.name, 22))
                                                        .color(theme::INK),
                                                )
                                                .truncate(),
                                            );
                                            if item.resumable && self.active_index != Some(index) {
                                                if ui
                                                    .add_sized(
                                                        [52.0, 18.0],
                                                        Button::new("Resume").frame(false),
                                                    )
                                                    .clicked()
                                                {
                                                    self.resume_item(index);
                                                }
                                            } else {
                                                ui.colored_label(
                                                    theme::FAINT,
                                                    format!(
                                                        "{} tracks",
                                                        logic::group_digits(shown_total)
                                                    ),
                                                );
                                            }
                                        },
                                    );
                                    ui.add_space(6.0);
                                    if self.selected == Some(index) || response.hovered() {
                                        let size = egui::vec2(32.0, 32.0);
                                        let origin = egui::pos2(
                                            inner.right() - 32.0,
                                            inner.center().y - 16.0,
                                        );
                                        let remove_rect = egui::Rect::from_min_size(origin, size);
                                        if self.active_index == Some(index) {
                                            ui.add_enabled_ui(false, |ui| {
                                                ui.put(remove_rect, Button::new("×").frame(false))
                                                    .on_hover_text("Running - cannot remove");
                                            });
                                        } else if ui
                                            .put(remove_rect, Button::new("×").frame(false))
                                            .clicked()
                                        {
                                            self.drop_results(index);
                                            logic::remove_at(&mut self.queue, index);
                                            self.selected = logic::move_selection(
                                                self.selected,
                                                self.queue.len(),
                                                0,
                                            );
                                            self.save_state();
                                        }
                                    }
                                });
                            });
                            ui.add_space(4.0);
                        }
                    },
                );
                let attention = logic::live_counts(&self.view).2;
                let resumed = self
                    .queue
                    .iter()
                    .any(|item| item.resumable)
                    .then_some((self.view.done, self.view.total));
                let finish = self.finish_proof();
                if let Some(hint) = logic::hint_for(
                    self.connected(),
                    self.queue.is_empty(),
                    attention,
                    resumed,
                    finish.clone(),
                ) {
                    ui.add_space(4.0);
                    let tone = match logic::hint_tone(finish.as_ref(), attention) {
                        logic::HintTone::Done => theme::DONE,
                        logic::HintTone::Attention => theme::ATTENTION,
                        logic::HintTone::Muted => theme::MUTED,
                    };
                    ui.colored_label(tone, hint);
                }
            });
    }

    fn live_panel(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            self.region("central_rect", ui.available_rect_before_wrap());
            ui.spacing_mut().item_spacing.y = 0.0;
            let destination = logic::destination(&self.view);
            if !destination.label.is_empty() {
                let line = format!("Destination: {}", destination.label);
                let response = if destination.link.is_empty() {
                    ui.colored_label(theme::MUTED, line)
                } else {
                    ui.hyperlink_to(line, &destination.link)
                };
                self.region("destination", response.rect);
                ui.add_space(4.0);
            }
            let retained_selected = self.active_index.is_none()
                && self
                    .selected
                    .and_then(|index| self.queue.get(index))
                    .and_then(|item| self.results.get(&item.id))
                    .is_some();
            if !self.view.live && !self.view.summary.is_empty() && !retained_selected {
                ui.colored_label(theme::DONE, &self.view.summary);
                ui.add_space(4.0);
            }
            let Some(index) = self.active_index.or(self.selected).or_else(|| {
                self.queue
                    .iter()
                    .position(|item| !item.preview_tracks.is_empty())
            }) else {
                ui.add_space(12.0);
                ui.colored_label(theme::MUTED, logic::MSG_QUEUE_HINT);
                return;
            };
            let item = self.queue[index].clone();
            let retained_id = if self.active_index.is_none() && self.results.contains_key(&item.id)
            {
                Some(item.id.clone())
            } else {
                None
            };
            let source = if self.active_index.is_some() {
                None
            } else {
                Some(item.id.clone())
            };
            if self.filtered_source != source {
                self.filtered_source = source.clone();
                self.rebuild_filtered();
                self.retained_tally = source
                    .as_deref()
                    .and_then(|id| self.results.get(id))
                    .map(|result| tally_of(&result.rows));
            }
            ui.add_space(8.0);
            if self.active_index.is_none()
                && retained_id.is_none()
                && item.preview_tracks.is_empty()
            {
                ui.add_space(6.0);
                ui.colored_label(theme::FAINT, "Reading playlist");
                return;
            }
            if self.active_index.is_none() && retained_id.is_none() {
                ui.add_space(6.0);
                {
                    let width = ui.available_width();
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(width, 22.0), Sense::hover());
                    response.on_hover_text(&item.name);
                    let name_width = (width - 90.0).max(60.0);
                    ui.painter().text(
                        rect.left_center(),
                        Align2::LEFT_CENTER,
                        logic::truncate(&item.name, (name_width / 7.0) as usize),
                        FontId::proportional(13.5),
                        theme::INK,
                    );
                    ui.painter().text(
                        rect.right_center() - egui::vec2(6.0, 0.0),
                        Align2::RIGHT_CENTER,
                        format!("{} tracks", logic::group_digits(item.total)),
                        FontId::monospace(12.0),
                        theme::MUTED,
                    );
                }
                ui.add_space(4.0);
                manifest_header(ui);
                let preview = item.preview_tracks.clone();
                let mut area = egui::ScrollArea::vertical()
                    .id_salt("preview")
                    .auto_shrink([false, false]);
                let step = theme::ROW_HEIGHT - ui.spacing().item_spacing.y;
                area.show_rows(ui, step, preview.len(), |ui, range| {
                    let Some(bounds) =
                        logic::capped_window_bounds(&range, preview.len(), MAX_VISIBLE_ROWS)
                    else {
                        return;
                    };
                    for slot in bounds {
                        let (title, artist) = &preview[slot];
                        preview_row(ui, slot, title, artist);
                    }
                });
                return;
            }
            ui.horizontal(|ui| {
                let texture = item
                    .cover
                    .as_deref()
                    .and_then(|url| self.covers.texture(url))
                    .cloned();
                let usable = logic::cover_is_ready(item.cover.as_deref(), texture.is_some());
                if let Some(texture) = texture.filter(|_| usable) {
                    ui.add(
                        egui::Image::from_texture(&texture)
                            .fit_to_exact_size(egui::vec2(56.0, 56.0))
                            .corner_radius(6),
                    );
                } else {
                    let tile = large_cover(ui, logic::cover_initial(&item.name), self.accent);
                    self.region("live_cover_tile", tile);
                }
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.colored_label(
                        theme::INK,
                        RichText::new(logic::truncate(&item.name, 48)).strong(),
                    );
                    let (done, total) = match &retained_id {
                        Some(id) => {
                            let total = self.results.get(id).map_or(0, |result| result.rows.len());
                            (self.retained_tally.map_or(0, |tally| tally.landed), total)
                        }
                        None => (self.view.done, self.view.total),
                    };
                    theme::mono(ui, &logic::format_progress(done, total), theme::MUTED);
                    let (added, skipped, attention) = match &retained_id {
                        Some(_) => {
                            let tally = self.retained_tally.unwrap_or_default();
                            (tally.added, tally.skipped, tally.attention)
                        }
                        None => logic::live_counts(&self.view),
                    };
                    theme::mono(
                        ui,
                        &format!("{added} added · {skipped} skipped · {attention} need a look"),
                        theme::FAINT,
                    );
                    let elapsed = retained_id
                        .as_deref()
                        .and_then(|id| self.results.get(id))
                        .map(|result| result.elapsed)
                        .or_else(|| {
                            self.run_started
                                .or(self.queue_started)
                                .map(|then| then.elapsed())
                        });
                    if let Some(elapsed) = elapsed {
                        theme::mono(
                            ui,
                            &format!("Elapsed {}", logic::elapsed_label(elapsed)),
                            theme::FAINT,
                        );
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let phase = if retained_id.is_some() {
                        logic::retained_status_label(
                            self.queue
                                .get(index)
                                .map(|item| item.status)
                                .unwrap_or(QueueStatus::Queued),
                        )
                        .to_owned()
                    } else {
                        logic::live_phase(&self.view)
                    };
                    ui.colored_label(theme::MUTED, phase);
                });
            });
            ui.add_space(6.0);
            let (rule, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 3.0), Sense::hover());
            let pulsing = retained_id.is_none()
                && self
                    .pulse_since
                    .map(|then| then.elapsed() < Duration::from_millis(180))
                    .unwrap_or(false);
            let ink = if pulsing {
                mix_white(self.accent, 0.35)
            } else {
                theme::accent_color(self.accent)
            };
            ui.painter().rect_filled(rule, 1.0, ink);
            ui.add_space(8.0);
            let total = retained_id
                .as_deref()
                .and_then(|id| self.results.get(id))
                .map_or(self.outcomes.len(), |result| result.rows.len());
            ui.colored_label(
                theme::FAINT,
                format!(
                    "showing {} of {} · {}",
                    self.filtered.len(),
                    total,
                    logic::Filter(self.filter).label()
                ),
            );
            if self.filtered.is_empty() {
                let empty = if retained_id.is_some() {
                    format!(
                        "No rows match {} — choose All or Alt+1",
                        logic::Filter(self.filter).label()
                    )
                } else {
                    "Waiting for the first result".to_owned()
                };
                ui.colored_label(theme::FAINT, empty);
                return;
            }
            manifest_header(ui);
            let mut area = egui::ScrollArea::vertical()
                .id_salt("manifest")
                .auto_shrink([false, false]);
            if let Some(offset) = self.scroll_to.take() {
                area = area.scroll_offset(egui::vec2(0.0, offset.max(0.0)));
            }
            let step = theme::ROW_HEIGHT - ui.spacing().item_spacing.y;
            let output = area.show_rows(ui, step, self.filtered.len(), |ui, range| {
                let Some(bounds) =
                    logic::capped_window_bounds(&range, self.filtered.len(), MAX_VISIBLE_ROWS)
                else {
                    return;
                };
                for slot in bounds {
                    let row_index = self.filtered[slot];
                    let row = retained_id
                        .as_deref()
                        .and_then(|id| self.results.get(id))
                        .and_then(|result| result.rows.get(row_index))
                        .cloned()
                        .unwrap_or_else(|| {
                            self.engine
                                .rows_page(row_index, 1)
                                .into_iter()
                                .next()
                                .unwrap_or_default()
                        });
                    let landing = self.landings.get(&row_index).copied();
                    manifest_row(ui, &row, self.accent, landing);
                }
            });
            self.scroll_offset = output.state.offset.y;
        });
    }

    fn sheet(&mut self, ctx: &egui::Context) {
        if !self.sheet_open {
            return;
        }
        egui::SidePanel::right("sheet")
            .exact_width(320.0)
            .resizable(false)
            .show(ctx, |ui| {
                self.region("sheet", ui.available_rect_before_wrap());
                let title_text = logic::sheet_title(self.connected());
                ui.horizontal(|ui| {
                    let title = ui.colored_label(theme::INK, RichText::new(title_text).strong());
                    self.region("sheet_title", title.rect);
                    if ui
                        .add_sized([theme::HIT, theme::HIT], Button::new("×").frame(false))
                        .clicked()
                    {
                        self.set_sheet(false);
                    }
                });
                if self.connected() {
                    let source = self.cookie_source.clone();
                    let checked = self.checked_at.clone().unwrap_or_default();
                    ui.colored_label(theme::FAINT, format!("from {source} · checked {checked}"));
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let verified = self.connected();
                    let checking = self.cookie_status == CookieStatus::Checking;
                    let failed = matches!(self.cookie_status, CookieStatus::Failed(_));
                    let (status_label, tone) =
                        logic::connection_chip(verified, checking, self.cookie_expired, failed);
                    let status_color = match tone {
                        ConnectionTone::Accent => theme::DONE,
                        ConnectionTone::Muted => theme::MUTED,
                        ConnectionTone::Warn => theme::ATTENTION,
                    };
                    ui.colored_label(status_color, status_label);
                    let banner = self.success_banner.clone();
                    if let Some((text, at)) = banner {
                        if at.elapsed() < Duration::from_secs(6) {
                            ui.add(egui::Label::new(RichText::new(text).color(theme::DONE)).wrap());
                        }
                    }
                    if let CookieStatus::Failed(msg) = &self.cookie_status {
                        ui.add(
                            egui::Label::new(RichText::new(msg.clone()).color(theme::FAILED))
                                .wrap(),
                        );
                    }
                    let offer = self.pending_offer.clone();
                    if let Some(offer) = offer {
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(RichText::new(logic::offer_line(&offer.summary)))
                                .truncate(),
                        );
                        ui.horizontal(|ui| {
                            if ui.add_sized([72.0, 36.0], Button::new("Use")).clicked() {
                                self.apply_offer(&offer);
                            }
                            if ui.add_sized([72.0, 36.0], Button::new("Dismiss")).clicked() {
                                self.dismiss_offer();
                            }
                        });
                    }
                    let has_cookie = !self.cookie.is_empty();
                    let file_label = if has_cookie {
                        "Replace cookie file"
                    } else {
                        "Choose cookie file"
                    };
                    if ui
                        .add_sized(
                            [296.0, theme::HIT],
                            Button::new(file_label).fill(theme::RAISED),
                        )
                        .clicked()
                    {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Cookie export", &["txt"])
                            .pick_file()
                        {
                            self.connect_file(&path);
                        }
                    }
                    if has_cookie
                        && ui
                            .add_sized([296.0, 36.0], Button::new("Remove").frame(false))
                            .clicked()
                    {
                        self.disconnect();
                    }
                    if self.undo.is_some()
                        && ui
                            .add_sized([296.0, 36.0], Button::new("Undo adoption").frame(false))
                            .clicked()
                    {
                        self.undo_adopt();
                    }
                    ui.add_space(12.0);
                    if self.cookie.is_empty() {
                        if let Some(report) = &self.detection_report {
                            ui.colored_label(theme::FAINT, logic::truncate(report, 64));
                        }
                    }
                    ui.colored_label(theme::MUTED, "Who can listen");
                    ui.horizontal(|ui| {
                        let width = 92.0;
                        for privacy in [Privacy::Private, Privacy::Unlisted, Privacy::Public] {
                            let choice = logic::privacy_choice(
                                self.settings.privacy == privacy,
                                privacy,
                                self.accent,
                            );
                            let response = ui.add_sized(
                                [width, theme::HIT],
                                Button::new(RichText::new(choice.label).color(choice.ink))
                                    .fill(choice.fill),
                            );
                            self.region("privacy", response.rect);
                            if response.clicked() {
                                self.settings.privacy = privacy;
                                let _ = self.store.save_settings(&self.settings);
                            }
                        }
                    });
                    ui.add_space(12.0);
                    ui.colored_label(theme::MUTED, "Filters");
                    let chip_width = ((ui.available_width() - 16.0) / 3.0).max(64.0);
                    for row in [0..3, 3..6] {
                        ui.horizontal(|ui| {
                            let chips_rect = ui.available_rect_before_wrap();
                            let mut recorded = false;
                            for index in row {
                                if !recorded {
                                    self.region("chips", chips_rect);
                                    recorded = true;
                                }
                                if ui
                                    .add_sized(
                                        [chip_width, 36.0],
                                        Button::new(format!(
                                            "{} {}",
                                            logic::Filter(index).label(),
                                            self.chip_counts[index]
                                        ))
                                        .selected(index == self.filter),
                                    )
                                    .clicked()
                                {
                                    self.filter = index;
                                    self.rebuild_filtered();
                                }
                            }
                        });
                    }
                    ui.add_space(12.0);
                    let store = &self.store;
                    ui.collapsing("Audit tail", |ui| {
                        let tail = store.log_tail(12);
                        if tail.is_empty() {
                            ui.colored_label(theme::FAINT, "no entries yet");
                        } else {
                            for line in tail {
                                ui.colored_label(theme::FAINT, logic::truncate(&line, 44));
                            }
                        }
                    });
                    if !self.reset_confirm {
                        if ui
                            .add_sized([296.0, 36.0], Button::new("Reset transfer").frame(false))
                            .clicked()
                        {
                            self.reset_confirm = true;
                        }
                    } else {
                        let response = ui.add_sized(
                            [296.0, 36.0],
                            Button::new("Confirm: delete queue and stop transfer").frame(false),
                        );
                        self.region("reset", response.rect);
                        if response.clicked() {
                            match self.engine.discard_run() {
                                Ok(()) => {
                                    self.queue_running = false;
                                    self.active_index = None;
                                    self.queue.clear();
                                    self.selected = None;
                                    self.outcomes.clear();
                                    self.filtered.clear();
                                    self.filtered_source = None;
                                    self.retained_tally = None;
                                    self.results.clear();
                                    self.queue_started = None;
                                    self.view = RunView::default();
                                    self.run_id = 0;
                                    self.chip_counts = [0; 6];
                                    self.reset_confirm = false;
                                    self.set_notice("Queue and transfer reset", false);
                                    self.save_state();
                                }
                                Err(err) => {
                                    self.set_notice(err.msg, true);
                                    return;
                                }
                            }
                        }
                    }
                });
            });
    }

    fn footer(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("footer")
            .exact_height(66.0)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 3)))
            .show(ctx, |ui| {
                self.region("footer_rect", ui.available_rect_before_wrap());
                let width = ui.available_width();
                let mut reason: Option<String> = None;
                let mut open_sheet = false;
                let mut focus_add = false;
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.horizontal(|ui| {
                        if self.queue_running {
                            let response = ui.add_sized(
                                [180.0, 36.0],
                                Button::new("Cancel").fill(theme::FAILED),
                            );
                            self.region("cancel", response.rect);
                            if response.clicked() {
                                self.cancel_queue();
                            }
                        } else {
                            let count = self
                                .queue
                                .iter()
                                .filter(|item| item.status == QueueStatus::Queued)
                                .count()
                                + if self.active_index.is_some() { 1 } else { 0 };
                            let label = format!(
                                "Transfer {} playlist{}",
                                count,
                                if count == 1 { "" } else { "s" }
                            );
                            let ready = count > 0 && self.connected();
                            #[cfg(test)]
                            {
                                self.primary_ready = ready;
                            }
                            let response = if ready {
                                ui.add_sized(
                                    [180.0, 36.0],
                                    Button::new(RichText::new(label).strong().color(theme::INK))
                                        .fill(theme::accent_color(self.accent)),
                                )
                            } else {
                                reason = Some(if self.connected() {
                                    "Add a playlist to the queue".to_owned()
                                } else {
                                    "Connect YouTube Music to transfer".to_owned()
                                });
                                ui.add_sized(
                                    [180.0, 36.0],
                                    Button::new(RichText::new(label).color(theme::INK)).stroke(
                                        Stroke::new(1.5_f32, theme::accent_color(self.accent)),
                                    ),
                                )
                            };
                            self.region("primary", response.rect);
                            if response.clicked() {
                                self.start_queue();
                            }
                        }
                        let decision = logic::clear_queue_decision(
                            self.queue.is_empty(),
                            self.queue_running,
                            self.clear_confirm,
                        );
                        let label = match decision {
                            logic::ClearQueue::Disabled | logic::ClearQueue::Clear => "Clear queue",
                            logic::ClearQueue::Confirm => "Confirm clear queue",
                        };
                        let hover = match decision {
                            logic::ClearQueue::Disabled => "Queue is empty",
                            logic::ClearQueue::Confirm => {
                                "Click again to stop the transfer and clear every row"
                            }
                            logic::ClearQueue::Clear => "Remove every playlist from the queue",
                        };
                        let mut clear_clicked = false;
                        ui.add_enabled_ui(decision != logic::ClearQueue::Disabled, |ui| {
                            let response = ui
                                .add_sized([120.0, 36.0], Button::new(label).frame(false))
                                .on_hover_text(hover);
                            self.region("clear", response.rect);
                            clear_clicked = response.clicked();
                        });
                        if clear_clicked {
                            match decision {
                                logic::ClearQueue::Confirm => self.clear_confirm = true,
                                logic::ClearQueue::Clear => self.clear_queue(),
                                logic::ClearQueue::Disabled => {}
                            }
                        }
                        ui.add_space(8.0);
                        if width >= 280.0 {
                            let (done, total) = self.footer_counts();
                            let counter = ui.add(egui::Label::new(
                                RichText::new(format!("{} of {} rows", done, total))
                                    .monospace()
                                    .color(theme::MUTED),
                            ));
                            self.region("counter", counter.rect);
                        }
                        if width >= 520.0 {
                            ui.add_space(12.0);
                            ui.colored_label(theme::MUTED, logic::MSG_FOOTER_LEGEND);
                        }
                    });
                    if let Some(reason) = reason {
                        ui.add_space(2.0);
                        let response = ui.add_sized(
                            [width.max(80.0), 18.0],
                            Button::new(RichText::new(reason.clone()).color(theme::MUTED))
                                .wrap_mode(eframe::egui::TextWrapMode::Wrap)
                                .frame(false),
                        );
                        self.region("reason", response.rect);
                        let response = response.on_hover_text(reason);
                        if response.clicked() {
                            if self.connected() {
                                focus_add = true;
                            } else {
                                open_sheet = true;
                            }
                        }
                    }
                });
                if open_sheet {
                    self.set_sheet(true);
                }
                if focus_add {
                    self.focus_add = true;
                }
            });
    }
}

fn is_failure(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::Skipped | Outcome::Refused | Outcome::NotSent | Outcome::Unverified
    )
}

fn mix_white(rgb: [u8; 3], amount: f32) -> Color32 {
    let mix = |value: u8| -> u8 {
        (value as f32 + (255.0 - value as f32) * amount)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(mix(rgb[0]), mix(rgb[1]), mix(rgb[2]))
}

fn collect_outcomes(engine: &dyn TransferControl, total: usize) -> Vec<Outcome> {
    let mut outcomes = Vec::with_capacity(total);
    let mut start = 0;
    while start < total {
        let len = 256.min(total - start);
        let page = engine.rows_page(start, len);
        if page.is_empty() {
            outcomes.resize(total, Outcome::Pending);
            break;
        }
        outcomes.extend(page.iter().map(|row| row.outcome.clone()));
        start += page.len();
    }
    outcomes
}

fn gear_button(ui: &mut egui::Ui) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), Sense::click());
    let center = rect.center();
    ui.painter()
        .circle_stroke(center, 7.0, Stroke::new(1.5_f32, theme::MUTED));
    for index in 0..8 {
        let angle = index as f32 * std::f32::consts::FRAC_PI_4;
        let inner = egui::vec2(angle.cos() * 8.5, angle.sin() * 8.5);
        let outer = egui::vec2(angle.cos() * 11.0, angle.sin() * 11.0);
        ui.painter().line_segment(
            [center + inner, center + outer],
            Stroke::new(1.5_f32, theme::MUTED),
        );
    }
    response.clicked()
}

fn brand_mark(ui: &mut egui::Ui, accent: [u8; 3]) -> egui::Rect {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(6), theme::RAISED);
    let left = rect.left() + 4.0;
    for (index, y) in [6.0_f32, 12.0, 18.0].iter().enumerate() {
        let length = 9.0 - index as f32 * 1.6;
        ui.painter().line_segment(
            [
                egui::pos2(left, rect.top() + y),
                egui::pos2(left + length, rect.top() + y),
            ],
            Stroke::new(2.0_f32, theme::INK),
        );
    }
    let tip = egui::pos2(rect.right() - 4.0, rect.center().y);
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(rect.left() + 12.0, rect.top() + 5.0),
            egui::pos2(rect.left() + 12.0, rect.bottom() - 5.0),
            tip,
        ],
        theme::accent_color(accent),
        Stroke::NONE,
    ));
    rect
}

fn small_cover(ui: &mut egui::Ui, initial: char, accent: [u8; 3]) -> egui::Rect {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(4), theme::RAISED);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        initial.to_string(),
        FontId::proportional(13.0),
        theme::accent_color(accent),
    );
    rect
}

fn large_cover(ui: &mut egui::Ui, initial: char, accent: [u8; 3]) -> egui::Rect {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(56.0, 56.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(6), theme::RAISED);
    let mut top = rect;
    top.set_bottom(rect.center().y);
    ui.painter()
        .rect_filled(top, CornerRadius::same(6), theme::SURFACE);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        initial.to_string(),
        FontId::proportional(20.0),
        theme::accent_color(accent),
    );
    rect
}

pub struct TableColumns {
    pub number: f32,
    pub track: f32,
    pub artist: f32,
    pub glyph: f32,
    pub padding: f32,
}

pub fn table_columns(width: f32) -> TableColumns {
    let (padding, number, glyph, artist_floor, track_floor) = if width < 360.0 {
        (8.0, 32.0, 14.0, 64.0, 64.0)
    } else {
        (12.0, 44.0, 20.0, 120.0, 80.0)
    };
    let available = (width - padding * 2.0 - number - glyph).max(artist_floor + track_floor);
    let artist = (available * 0.38).max(artist_floor);
    let track = (available - artist).max(track_floor);
    TableColumns {
        number,
        track,
        artist,
        glyph,
        padding,
    }
}

impl TableColumns {
    pub fn widths(&self) -> [f32; 4] {
        [self.number, self.track, self.artist, self.glyph]
    }

    pub fn total(&self) -> f32 {
        self.number + self.track + self.artist + self.glyph + self.padding * 2.0
    }
}

fn elide_cell(ui: &egui::Ui, text: &str, width: f32, color: Color32) -> String {
    let font = FontId::proportional(13.5);
    let measure = |piece: &str| {
        ui.painter()
            .layout_no_wrap(piece.to_owned(), font.clone(), color)
            .size()
            .x
    };
    logic::elide_to_width(text, width.max(1.0), "…", measure)
}

fn number_cell(ui: &mut egui::Ui, width: f32, height: f32, text: String, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
    ui.painter().text(
        rect.right_center(),
        Align2::RIGHT_CENTER,
        text,
        FontId::monospace(12.0),
        color,
    );
}

fn draw_row_cells(
    ui: &mut egui::Ui,
    number: String,
    title: String,
    artist: String,
    glyph: &str,
    glyph_color: Color32,
    height: f32,
) {
    let id_number = number.clone();
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover());
    let cols = table_columns(rect.width()).widths();
    let y = rect.center().y;
    let x0 = rect.left();
    ui.painter().text(
        egui::pos2(x0 + cols[0] - 4.0, y),
        Align2::RIGHT_CENTER,
        number,
        FontId::monospace(12.0),
        theme::FAINT,
    );
    let title_rect = egui::Rect::from_min_max(
        egui::pos2(x0 + cols[0] + 4.0, rect.top()),
        egui::pos2(x0 + cols[0] + cols[1] - 4.0, rect.bottom()),
    );
    let title_text = elide_cell(ui, &title, title_rect.width(), theme::INK);
    ui.painter().with_clip_rect(title_rect).text(
        title_rect.left_center(),
        Align2::LEFT_CENTER,
        title_text,
        FontId::proportional(13.5),
        theme::INK,
    );
    let artist_x = x0 + cols[0] + cols[1] + 10.0;
    let artist_rect = egui::Rect::from_min_max(
        egui::pos2(artist_x, rect.top()),
        egui::pos2(artist_x + cols[2] - 10.0, rect.bottom()),
    );
    ui.interact(
        artist_rect,
        egui::Id::new(("artist", id_number)),
        Sense::hover(),
    )
    .on_hover_text(&artist);
    let artist_text = elide_cell(ui, &artist, artist_rect.width(), theme::MUTED);
    ui.painter().with_clip_rect(artist_rect).text(
        artist_rect.left_center(),
        Align2::LEFT_CENTER,
        artist_text,
        FontId::proportional(13.5),
        theme::MUTED,
    );
    ui.painter().text(
        egui::pos2(rect.right() - 8.0, y),
        Align2::RIGHT_CENTER,
        glyph,
        FontId::proportional(13.5),
        glyph_color,
    );
}

fn preview_row(ui: &mut egui::Ui, index: usize, title: &str, artist: &str) {
    draw_row_cells(
        ui,
        format!("{}", index + 1),
        title.to_owned(),
        artist.to_owned(),
        "·",
        theme::FAINT,
        theme::ROW_HEIGHT,
    );
}

fn manifest_header(ui: &mut egui::Ui) {
    let header_width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(header_width, 20.0), Sense::hover());
    let cols = table_columns(rect.width()).widths();
    let y = rect.center().y;
    let x0 = rect.left();
    ui.painter().text(
        egui::pos2(x0 + cols[0] - 4.0, y),
        Align2::RIGHT_CENTER,
        "#",
        FontId::proportional(11.0),
        theme::MUTED,
    );
    ui.painter().text(
        egui::pos2(x0 + cols[0] + 4.0, y),
        Align2::LEFT_CENTER,
        "Track",
        FontId::proportional(11.0),
        theme::MUTED,
    );
    ui.painter().text(
        egui::pos2(x0 + cols[0] + cols[1] + 10.0, y),
        Align2::LEFT_CENTER,
        "Artist",
        FontId::proportional(11.0),
        theme::MUTED,
    );
}

fn manifest_row(ui: &mut egui::Ui, row: &Row, accent: [u8; 3], landing: Option<Instant>) {
    let ink = match row.outcome {
        Outcome::Added | Outcome::Matched | Outcome::Duplicate => theme::DONE,
        Outcome::Refused | Outcome::NotSent | Outcome::Unverified => theme::FAILED,
        Outcome::Skipped => theme::ATTENTION,
        Outcome::Pending | Outcome::Searching => theme::FAINT,
    };
    draw_row_cells(
        ui,
        format!("{}", row.index + 1),
        row.track.title.clone(),
        row.track.artist.clone(),
        logic::outcome_glyph(&row.outcome),
        ink,
        theme::ROW_HEIGHT,
    );
    if let Some(landed) = landing {
        let elapsed = landed.elapsed().as_millis() as f32 / 120.0;
        if elapsed < 1.0 {
            let alpha = 1.0 - elapsed;
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 2.0), Sense::hover());
            let base = theme::accent_color(accent);
            let color = Color32::from_rgba_unmultiplied(
                base.r(),
                base.g(),
                base.b(),
                (alpha * 255.0) as u8,
            );
            ui.painter().rect_filled(rect, 0.0, color);
        }
    }
}

impl App {
    #[cfg(test)]
    pub fn test_app_with_start(
        store: SharedStore,
        yt: SharedYt,
        spotify: SharedSpotify,
        engine: Arc<dyn TransferControl>,
        rt: Arc<tokio::runtime::Runtime>,
        saved: Persisted,
        settings: Settings,
    ) -> Self {
        let mut app = Self::test_app(store, yt, spotify, engine, rt);
        app.settings = settings.clone();
        app.queue = saved.queue.clone();
        app.sheet_open = initial_sheet_open(&saved, &settings);
        app.fresh_start = !saved.seen;
        app.forced_sheet_open = app.sheet_open && !saved.seen;
        app
    }

    #[cfg(test)]
    pub fn test_state(&self) -> Persisted {
        self.state()
    }

    #[cfg(test)]
    pub fn test_seed_queue(&mut self, count: usize) {
        for index in 0..count {
            self.queue.push(logic::QueueItem {
                url: format!("https://open.spotify.com/playlist/{index}"),
                id: format!("fixture-{index}"),
                name: format!("Playlist {index}"),
                cover: None,
                total: 12,
                status: logic::QueueStatus::Queued,
                summary: String::new(),
                attention: 0,
                ready: false,
                resumable: false,
                preview_tracks: Vec::new(),
            });
        }
    }

    #[cfg(test)]
    pub fn test_drawn_cards(&self) -> usize {
        self.drawn_cards
    }

    #[cfg(test)]
    pub fn test_cover_requests(&self) -> usize {
        self.cover_requests
    }

    #[cfg(test)]
    pub fn test_rendered_card_totals(&self) -> Vec<usize> {
        self.rendered_totals.clone()
    }

    #[cfg(test)]
    pub fn test_footer_counts(&self) -> (usize, usize) {
        self.footer_counts()
    }

    #[cfg(test)]
    pub fn test_set_totals(&mut self, totals: &[usize]) {
        for (index, total) in totals.iter().enumerate() {
            if let Some(item) = self.queue.get_mut(index) {
                item.total = *total;
            }
        }
    }

    #[cfg(test)]
    pub fn test_live_numbers(&self) -> (usize, usize, usize, usize, String) {
        let queued = self
            .queue
            .iter()
            .filter(|item| item.status == logic::QueueStatus::Queued)
            .count();
        let done = self
            .queue
            .iter()
            .filter(|item| item.status == logic::QueueStatus::Done)
            .count();
        let track_total = self
            .active_index
            .and_then(|index| self.queue.get(index))
            .or_else(|| self.queue.first())
            .map(|item| item.total)
            .unwrap_or(0);
        (
            queued,
            done,
            self.queue.len(),
            track_total,
            logic::format_progress(self.view.done, self.view.total),
        )
    }

    #[cfg(test)]
    pub fn test_set_sheet(&mut self, open: bool) {
        self.sheet_open = open;
        self.forced_sheet_open = false;
    }

    #[cfg(test)]
    pub fn test_add(&mut self, url: &str) {
        self.add_link(url);
    }

    #[cfg(test)]
    pub fn test_draw(&mut self, ctx: &egui::Context) {
        self.regions.clear();
        #[cfg(test)]
        {
            self.drawn_cards = 0;
            self.cover_requests = 0;
            self.rendered_totals.clear();
        }
        self.draw(ctx);
    }

    #[cfg(test)]
    pub fn test_set_clipboard(&mut self, text: Option<String>) {
        backends::set_test_clipboard(text);
    }

    #[cfg(test)]
    pub fn test_poll_clipboard(&mut self) {
        self.poll_clipboard(None, true);
    }

    #[cfg(test)]
    pub fn test_set_saved_cookie(&mut self, raw: &str) {
        self.cookie = raw.to_owned();
        self.cookie_source = "vault".to_owned();
        self.cookie_summary = Some(logic::cookie_summary(raw));
        self.saved_expires_at = logic::export_expiry(raw);
    }

    #[cfg(test)]
    pub fn test_seed_demo(&mut self, url: &str) {
        self.seed_demo(url);
    }

    #[cfg(test)]
    pub fn test_add_text(&self) -> &str {
        &self.add_text
    }

    #[cfg(test)]
    pub fn test_connected(&self) -> bool {
        self.connected()
    }

    #[cfg(test)]
    pub fn test_transfer_ready(&self) -> bool {
        self.primary_ready
    }

    #[cfg(test)]
    pub fn test_chip(&self) -> (&'static str, ConnectionTone) {
        logic::connection_chip(
            self.connected(),
            self.cookie_status == CookieStatus::Checking,
            self.cookie_expired,
            matches!(self.cookie_status, CookieStatus::Failed(_)),
        )
    }

    #[cfg(test)]
    pub fn test_notice(&self) -> Option<String> {
        self.notice.clone()
    }

    #[cfg(test)]
    pub fn test_banner(&self) -> Option<String> {
        self.success_banner.as_ref().map(|(text, _)| text.clone())
    }

    #[cfg(test)]
    pub fn test_pending_offer(&self) -> Option<ClipboardOffer> {
        self.pending_offer.clone()
    }

    #[cfg(test)]
    pub fn test_rendered_text(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(note) = &self.notice {
            out.push(note.clone());
        }
        if let Some(error) = &self.add_error {
            out.push(error.clone());
        }
        if let Some((banner, _)) = &self.success_banner {
            out.push(banner.clone());
        }
        if let Some(summary) = &self.cookie_summary {
            out.extend(summary.lines());
        }
        if let Some(offer) = &self.pending_offer {
            out.push(logic::offer_line(&offer.summary));
        }
        if let Some(report) = &self.detection_report {
            out.push(report.clone());
        }
        out.push(logic::sheet_title(self.connected()).to_owned());
        if self.connected() {
            let source = self.cookie_source.clone();
            let checked = self.checked_at.clone().unwrap_or_default();
            out.push(format!("from {source} · checked {checked}"));
        }
        let (chip, _) = logic::connection_chip(
            self.connected(),
            self.cookie_status == CookieStatus::Checking,
            self.cookie_expired,
            matches!(self.cookie_status, CookieStatus::Failed(_)),
        );
        out.push(chip.to_owned());
        if self.sheet_open {
            out.push(logic::privacy_choice(true, self.settings.privacy, self.accent).label);
        }
        if let CookieStatus::Failed(msg) = &self.cookie_status {
            out.push(msg.clone());
        }
        out
    }

    fn draw(&mut self, ctx: &egui::Context) {
        if !self.first_frame {
            self.first_frame = true;
            crate::log_line(&format!(
                "startup: first frame in {} ms (client {}x{}), window/store/runtime {} ms",
                self.started.elapsed().as_millis(),
                self.requested_size.0,
                self.requested_size.1,
                self.ready.as_millis()
            ));
            if self.fresh_start {
                self.save_state();
                self.fresh_start = false;
            }
            if crate::smoke_mode() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
        }
        self.handle_paste(ctx);
        self.handle_keys(ctx);
        if self.queue.is_empty() {
            self.selected = None;
        } else if self.selected.is_none() {
            self.selected = Some(0);
        }
        self.poll_replies();
        self.poll_clipboard(Some(ctx), false);
        if self
            .last_detection
            .map(|then| then.elapsed() >= Duration::from_secs(5))
            .unwrap_or(true)
        {
            self.last_detection = Some(Instant::now());
            self.request_detection();
        }
        if self
            .success_banner
            .as_ref()
            .map(|(_, at)| at.elapsed() >= Duration::from_secs(6))
            .unwrap_or(false)
        {
            self.success_banner = None;
        }
        self.covers.poll(ctx);
        if let Some(url) = self
            .active_index
            .and_then(|index| self.queue.get(index))
            .and_then(|item| item.cover.clone())
        {
            self.request_cover(&url);
        }
        self.drive_queue(ctx);
        self.update_accent();
        self.poll_engine(ctx);

        let size = ctx.screen_rect().size();
        let observed = (
            size.x.max(MIN_SIZE.0 as f32) as u32,
            size.y.max(MIN_SIZE.1 as f32) as u32,
        );
        let delta = |a: u32, b: u32| a.abs_diff(b);
        if delta(observed.0, self.requested_size.0) > 4
            || delta(observed.1, self.requested_size.1) > 4
        {
            self.user_resized = true;
            self.window_size = observed;
            if self
                .last_size_change
                .map(|then| then.elapsed() >= Duration::from_millis(500))
                .unwrap_or(true)
            {
                self.last_size_change = Some(Instant::now());
                self.save_state();
            }
        }
        // egui needs every TopBottomPanel before the CentralPanel or it paints over the centre.
        self.top_bar(ctx);
        if let Some(notice) = &self.notice {
            egui::TopBottomPanel::bottom("notice")
                .exact_height(24.0)
                .show(ctx, |ui| {
                    let tone = if self.notice_failed {
                        theme::FAILED
                    } else {
                        theme::FAINT
                    };
                    ui.colored_label(tone, logic::truncate(notice, 100));
                });
        }
        self.footer(ctx);
        self.sheet(ctx);
        self.queue_column(ctx);
        self.live_panel(ctx);
    }
}

impl App {
    #[cfg(test)]
    pub fn test_hint_colors() -> (Color32, Color32, Color32) {
        (theme::MUTED, theme::DONE, theme::ATTENTION)
    }

    #[cfg(test)]
    pub fn test_queue_len(&self) -> usize {
        self.queue.len()
    }
    #[cfg(test)]
    pub fn test_queue_id(&self, index: usize) -> &str {
        &self.queue[index].id
    }
    #[cfg(test)]
    pub fn test_queue_ids(&self) -> Vec<String> {
        self.queue.iter().map(|item| item.id.clone()).collect()
    }
    #[cfg(test)]
    pub fn test_queue_status(&self, index: usize) -> QueueStatus {
        self.queue[index].status
    }
    #[cfg(test)]
    pub fn test_queue_summary(&self, index: usize) -> &str {
        &self.queue[index].summary
    }
    #[cfg(test)]
    pub fn test_queue_ready(&self, index: usize) -> bool {
        self.queue[index].ready
    }
    #[cfg(test)]
    pub fn test_queue_running(&self) -> bool {
        self.queue_running
    }
    #[cfg(test)]
    pub fn test_active_index(&self) -> Option<usize> {
        self.active_index
    }
    #[cfg(test)]
    pub fn test_sheet_open(&self) -> bool {
        self.sheet_open
    }
    #[cfg(test)]
    pub fn test_focus_add(&mut self) {
        self.focus_add = true;
    }
    #[cfg(test)]
    pub fn test_mark_done(&mut self, index: usize) {
        self.queue[index].status = QueueStatus::Done;
    }
    #[cfg(test)]
    pub fn test_set_running(&mut self, index: usize) {
        self.queue_running = true;
        self.active_index = Some(index);
        self.run_id = 1;
        self.run_started = Some(Instant::now());
        self.queue[index].status = QueueStatus::Reading;
    }
    #[cfg(test)]
    pub fn test_detect_candidates(&mut self, candidates: Vec<logic::CookieCandidate>) {
        self.handle_candidates(candidates);
    }
    #[cfg(test)]
    pub fn test_detect(&mut self, found: Option<backends::Detected>, searched: &str) {
        self.handle_detection(Detection {
            found,
            searched: searched.to_owned(),
        });
    }
    #[cfg(test)]
    pub fn test_cookie_fail(&self, msg: &str) {
        let _ = self.reply_tx.send(Reply {
            generation: self.cookie_generation,
            kind: ReplyKind::Cookie(Err(msg.to_owned())),
        });
    }
    #[cfg(test)]
    pub fn test_set_saved_cookie_file(&mut self, raw: &str, source: &str, path: PathBuf) {
        self.cookie = logic::cookie_payload(raw).to_owned();
        self.cookie_source = source.to_owned();
        self.cookie_summary = Some(logic::cookie_summary(raw));
        self.saved_expires_at = logic::export_expiry(raw);
        self.cookie_status = CookieStatus::Verified(source.to_owned());
        self.checked_at = Some(logic::clock_label());
        self.cookie_path = Some(path);
    }
    #[cfg(test)]
    pub fn test_connect_bad_file(&mut self, path: PathBuf) {
        self.connect_file(&path);
    }
    #[cfg(test)]
    pub fn test_set_clipboard_image(&mut self, on: bool) {
        self.test_image_clipboard = on;
    }
    #[cfg(test)]
    pub fn test_privacy_choice(&self, privacy: Privacy) -> logic::StyleChoice {
        logic::privacy_choice(self.settings.privacy == privacy, privacy, self.accent)
    }
    #[cfg(test)]
    pub fn test_notice_failed(&self) -> bool {
        self.notice_failed
    }
    #[cfg(test)]
    pub fn test_mark_resumable(&mut self, index: usize) {
        if let Some(item) = self.queue.get_mut(index) {
            item.status = logic::QueueStatus::Cancelled;
            item.resumable = true;
        }
    }
    #[cfg(test)]
    pub fn test_resume(&mut self, index: usize) {
        self.resume_item(index);
    }
    #[cfg(test)]
    pub fn test_active_elapsed(&self) -> Option<Duration> {
        self.run_started
            .or(self.queue_started)
            .map(|then| then.elapsed())
    }
    #[cfg(test)]
    pub fn test_result_elapsed(&self, index: usize) -> Option<Duration> {
        self.queue
            .get(index)
            .and_then(|item| self.results.get(&item.id))
            .map(|result| result.elapsed)
    }
    #[cfg(test)]
    pub fn test_result_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.results.keys().cloned().collect();
        keys.sort();
        keys
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.draw(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_state();
    }
}
