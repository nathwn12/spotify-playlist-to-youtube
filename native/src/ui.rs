#[cfg_attr(test, path = "../src/ui/backends.rs")]
mod backends;
#[cfg_attr(test, path = "../src/ui/covers.rs")]
mod covers;
#[cfg_attr(test, path = "../src/ui/logic.rs")]
pub(crate) mod logic;
#[cfg_attr(test, path = "../src/ui/theme.rs")]
mod theme;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rune::tok::type_;
use rune::{
    text_input, AppSpec, Color, Cursor, Cx, El, GrowthSpec, KeyEvent, Live, ScrollSpec, SurfaceFit,
    TextEdit, Tx, Waker,
};
use rune::{col, el, row, text};

use backends::{Detected, Detection};
use logic::{
    ClipboardOffer, ConnectionTone, CookieSummary, Persisted, QueueItem, QueueStatus,
    PERSIST_VERSION,
};

use crate::model::{
    Outcome, Playlist, Privacy, Row, RunView, Settings, SharedSpotify, SharedStore, SharedYt,
    TransferControl,
};

const SITE: &str = "yt";
pub const DEFAULT_SIZE: (u32, u32) = (1024, 720);
pub const MIN_SIZE: (u32, u32) = (860, 520);
pub const MAX_VISIBLE_ROWS: usize = 40;
const DESIGN_SIZE: (u32, u32) = DEFAULT_SIZE;

const HEADING: rune::TextStyle = rune::TextStyle::new(19.0, 600.0);
const STRONG: rune::TextStyle = rune::TextStyle::new(13.5, 600.0);
const BODY_T: rune::TextStyle = rune::TextStyle::new(13.5, 400.0);
const SMALL_T: rune::TextStyle = rune::TextStyle::new(12.0, 400.0);
const MONO_T: rune::TextStyle = rune::TextStyle::new(12.0, 400.0);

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

pub struct ErrorState {
    message: String,
    quit_requested: bool,
    retry_requested: bool,
}

impl ErrorState {
    fn new(message: String) -> Self {
        Self {
            message,
            quit_requested: false,
            retry_requested: false,
        }
    }

    fn restart() -> bool {
        match std::env::current_exe() {
            Ok(exe) => std::process::Command::new(exe).spawn().is_ok(),
            Err(_) => false,
        }
    }

    #[cfg(test)]
    pub fn test_message(&self) -> String {
        self.message.clone()
    }

    #[cfg(test)]
    pub fn test_buttons(&self) -> Vec<String> {
        vec!["quit".to_owned(), "retry".to_owned()]
    }

    #[cfg(test)]
    pub fn test_quit_requested(&self) -> bool {
        self.quit_requested
    }
}

fn error_setup(_s: &mut ErrorState, _waker: Waker) {}

fn error_poll(s: &mut ErrorState, _t: f64, tx: &mut Tx) -> bool {
    if s.quit_requested {
        tx.quit();
        return true;
    }
    if s.retry_requested {
        s.retry_requested = false;
        if ErrorState::restart() {
            tx.quit();
            return true;
        }
    }
    false
}

pub(crate) fn error_view(s: &ErrorState, _cx: &mut Cx<ErrorState>) -> El {
    col()
        .key("error-root")
        .w_full()
        .h_full()
        .padding(24.0)
        .gap(12.0)
        .fill(theme::canvas())
        .child(text("Startup failed").font(STRONG).color(theme::failed()))
        .child(text(s.message.clone()).font(BODY_T).color(theme::ink()).wrap())
        .child(
            row()
                .gap(8.0)
                .child(btn("error-quit", "Quit", theme::raised(), theme::ink(), 140.0, 40.0, false, |st: &mut ErrorState| {
                    st.quit_requested = true;
                }))
                .child(btn("error-retry", "Retry", theme::raised(), theme::ink(), 140.0, 40.0, false, |st: &mut ErrorState| {
                    st.retry_requested = true;
                })),
        )
}

fn store_error_message(error: &crate::model::AppError) -> String {
    let lower = error.msg.to_ascii_lowercase();
    let corrupt = lower.contains("could not be read");
    let permission = lower.contains("denied")
        || lower.contains("unable to open database file")
        || lower.contains("store directory");
    if corrupt {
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
    }
}

#[cfg(test)]
pub fn test_store_error(error: crate::model::AppError) -> ErrorState {
    ErrorState::new(store_error_message(&error))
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
    waker: Option<Waker>,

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
    add: TextEdit,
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
    audit_open: bool,
    want_copy: bool,
    #[cfg(test)]
    test_image_clipboard: bool,
    window_size: (u32, u32),
    requested_size: (u32, u32),
    user_resized: bool,
    last_size_change: Option<Instant>,
    size_save_pending: bool,
    viewport_w: Live<f32>,
    viewport_h: Live<f32>,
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
    cleared_view: bool,
}

pub fn initial_sheet_open(saved: &Persisted, settings: &Settings) -> bool {
    logic::opens_settings_on_start(saved, settings)
}

fn new_add_edit() -> TextEdit {
    let mut edit = TextEdit::new("");
    edit.set_single_line(true);
    edit
}

fn run_error(message: String, size: (f32, f32)) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    rune::set_app_icon_resource(1);
    let spec = AppSpec {
        min_size: Some((MIN_SIZE.0 as f32, MIN_SIZE.1 as f32)),
        setup: Some(error_setup),
        poll: Some(error_poll),
        ..AppSpec::without_init("sp2yt", size, error_view)
    };
    spec.with_state(ErrorState::new(message))
        .args(Vec::<String>::new())
        .try_run()
}

pub fn run() -> Result<(), String> {
    let started = Instant::now();
    let saved = backends::load_persisted();
    let restore_size = logic::window_size_for(saved.width, saved.height, saved.window_custom, None);
    let size = (restore_size.0 as f32, restore_size.1 as f32);
    let window = Instant::now();
    crate::log_line(&format!(
        "startup: window created in {} ms",
        window.duration_since(started).as_millis()
    ));
    let store = match backends::open_store() {
        Ok(store) => store,
        Err(error) => return run_error(store_error_message(&error), size),
    };
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => Arc::new(runtime),
        Err(error) => {
            return run_error(
                format!(
                    "Could not start the async runtime: {}. Try restarting sp2yt.",
                    error
                ),
                size,
            );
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
        waker: None,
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
        add: new_add_edit(),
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
        fresh_start: !saved.seen,
        forced_sheet_open: sheet_open && !saved.seen,
        audit_open: false,
        want_copy: false,
        #[cfg(test)]
        test_image_clipboard: false,
        window_size: restore_size,
        requested_size: restore_size,
        user_resized: saved.window_custom,
        last_size_change: None,
        size_save_pending: false,
        viewport_w: Live::new(restore_size.0 as f32),
        viewport_h: Live::new(restore_size.1 as f32),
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
        cleared_view: false,
    };
    let cover_urls: Vec<String> = app
        .queue
        .iter()
        .filter_map(|item| item.cover.clone())
        .take(24)
        .collect();
    for url in cover_urls {
        app.covers.preload(&url);
    }
    // Startup background work (cookie check, previews, detection) spawns
    // in setup(), after the Rune waker is stored in State — replies sent
    // before that can never wake the UI.
    // Rune does not load the exe icon itself; app.rc embeds assets/icon.ico as RT_GROUP_ICON id 1 (build.rs compiles it).
    #[cfg(target_os = "windows")]
    rune::set_app_icon_resource(1);
    let spec = AppSpec {
        min_size: Some((MIN_SIZE.0 as f32, MIN_SIZE.1 as f32)),
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::without_init("sp2yt", size, view)
    };
    spec.with_state(app)
        .args(Vec::<String>::new())
        .try_run()
}

fn setup(s: &mut App, waker: Waker) {
    s.covers.set_waker(waker.clone());
    s.waker = Some(waker);
    if !s.cookie.is_empty() {
        let cookie = s.cookie.clone();
        s.check_cookie(cookie, "vault".to_owned());
    }
    let preview_indices: Vec<usize> = s
        .queue
        .iter()
        .enumerate()
        .filter(|(_, item)| item.preview_tracks.is_empty())
        .take(2)
        .map(|(index, _)| index)
        .collect();
    for index in preview_indices {
        s.fetch_preview(index);
    }
    s.last_detection = Some(Instant::now());
    s.request_detection();
}

fn poll(s: &mut App, _t: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if s.want_copy {
        s.want_copy = false;
        tx.copy(s.copy_failures_text());
        changed = true;
    }
    if s.focus_add {
        s.focus_add = false;
        tx.focus("add-link", false);
        changed = true;
    }
    if !s.first_frame {
        s.first_frame = true;
        crate::log_line(&format!(
            "startup: first frame in {} ms (client {}x{}), window/store/runtime {} ms",
            s.started.elapsed().as_millis(),
            s.requested_size.0,
            s.requested_size.1,
            s.ready.as_millis()
        ));
        if s.fresh_start {
            s.save_state();
            s.fresh_start = false;
        }
        if crate::smoke_mode() {
            tx.quit();
            return true;
        }
        changed = true;
    }
    let before_selected = s.selected;
    if s.queue.is_empty() {
        s.selected = None;
    } else if s.selected.is_none() {
        s.selected = Some(0);
    }
    if s.selected != before_selected {
        changed = true;
    }
    if s.poll_replies() {
        changed = true;
    }
    if s.poll_clipboard() {
        changed = true;
    }
    let observed_size = (
        s.viewport_w.get().max(MIN_SIZE.0 as f32) as u32,
        s.viewport_h.get().max(MIN_SIZE.1 as f32) as u32,
    );
    s.apply_window_observed(observed_size);
    if s.size_save_pending
        && s.last_size_change
            .map(|then| then.elapsed() >= Duration::from_millis(500))
            .unwrap_or(true)
    {
        s.size_save_pending = false;
        s.save_state();
        changed = true;
    }
    if s.size_save_pending {
        tx.wake_after(Duration::from_millis(500));
    }
    if s.sheet_open {
        tx.wake_after(Duration::from_millis(700));
    }
    if s
        .last_detection
        .map(|then| then.elapsed() >= Duration::from_secs(5))
        .unwrap_or(true)
    {
        s.last_detection = Some(Instant::now());
        s.request_detection();
    }
    if s
        .success_banner
        .as_ref()
        .map(|(_, at)| at.elapsed() >= Duration::from_secs(6))
        .unwrap_or(false)
    {
        s.success_banner = None;
        changed = true;
    }
    if s.covers.poll() {
        changed = true;
    }
    let active_cover = s
        .active_index
        .and_then(|index| s.queue.get(index))
        .and_then(|item| item.cover.clone());
    if let Some(url) = active_cover {
        s.request_cover(&url);
    }
    for item in s.queue.iter().take(MAX_VISIBLE_ROWS).cloned().collect::<Vec<_>>() {
        if let Some(url) = item.cover.as_deref() {
            s.request_cover(url);
        }
    }
    if s.drive_queue() {
        changed = true;
    }
    s.update_accent();
    if s.accent != s.accent_target {
        tx.wake_after(Duration::from_millis(50));
    }
    if s.poll_engine() {
        changed = true;
    }
    if s.sync_filtered_source() {
        changed = true;
    }
    if s.view.live {
        tx.wake_after(Duration::from_millis(80));
        changed = true;
    }
    changed
}

fn on_key(s: &mut App, e: &KeyEvent, tx: &mut Tx) -> bool {
    let typing = tx.focused().is_some();
    let Some(action) = logic::map_key(&e.key, e.mods, typing) else {
        return false;
    };
    s.apply_key_action(action, tx);
    if let Some(offset) = s.scroll_to.take() {
        s.scroll_offset = offset.max(0.0);
        tx.scroll_to_y("manifest-scroll", s.scroll_offset);
    }
    true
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
            waker: None,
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
            add: new_add_edit(),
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
            test_image_clipboard: false,
            window_size: DESIGN_SIZE,
            requested_size: DESIGN_SIZE,
            user_resized: false,
            last_size_change: None,
            size_save_pending: false,
            viewport_w: Live::new(DESIGN_SIZE.0 as f32),
            viewport_h: Live::new(DESIGN_SIZE.1 as f32),
            fresh_start: false,
            forced_sheet_open: false,
            audit_open: false,
            want_copy: false,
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
        cleared_view: false,
        }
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
        #[cfg(not(test))]
        if self.waker.is_none() {
            crate::log_line("spawn skipped: check_cookie before setup waker");
            return;
        }
        self.cookie_generation += 1;
        self.cookie_status = CookieStatus::Checking;
        self.checked_at = Some(logic::clock_label());
        let generation = self.cookie_generation;
        let tx = self.reply_tx.clone();
        let yt = self.yt.clone();
        let rt = self.rt.clone();
        let wake = self.waker.clone();
        rt.spawn(async move {
            let result = yt.check_cookie(&payload).await.map_err(|e| e.msg);
            let _ = tx.send(Reply {
                generation,
                kind: ReplyKind::Cookie(result),
            });
            if let Some(w) = wake {
                w();
            }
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

    #[cfg(test)]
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
    }

    fn fetch_preview(&mut self, index: usize) {
        #[cfg(not(test))]
        if self.waker.is_none() {
            crate::log_line("spawn skipped: fetch_preview before setup waker");
            return;
        }
        let id = self.queue[index].id.clone();
        let url = self.queue[index].url.clone();
        let generation = self.preview_generation;
        self.preview_generation += 1;
        let tx = self.reply_tx.clone();
        let spotify = self.spotify.clone();
        let rt = self.rt.clone();
        let wake = self.waker.clone();
        rt.spawn(async move {
            let result = spotify.fetch_playlist(&url).await.map_err(|e| e.msg);
            let _ = tx.send(Reply {
                generation,
                kind: ReplyKind::Preview { id, result },
            });
            if let Some(w) = wake {
                w();
            }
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
            self.cleared_view = false;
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
                self.add.text.push_str(&text.replace(['\r', '\n'], " "));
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
                self.add.text.clear();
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
                self.add.text.push_str(&text.replace(['\r', '\n'], " "));
            } else {
                self.set_notice(logic::MSG_NOT_SPOTIFY, false);
            }
        }
    }

    fn add_link(&mut self, text: &str) {
        self.apply_paste(text, false);
        self.add.text.clear();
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
        self.cleared_view = true;
        self.set_notice("Queue cleared", false);
        self.save_state();
    }

    fn reset_transfer(&mut self) {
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
                self.cleared_view = true;
                self.set_notice("Queue and transfer reset", false);
                self.save_state();
            }
            Err(err) => {
                self.set_notice(err.msg, true);
            }
        }
    }

    fn drive_queue(&mut self) -> bool {
        if self.cleared_view && self.queue.is_empty() && self.active_index.is_none() {
            self.view = RunView::default();
            return false;
        }
        let before = (
            self.view.run_id,
            self.view.live,
            self.view.done,
            self.view.total,
            self.view.phase.clone(),
            self.view.summary.clone(),
            self.view.error.clone(),
            self.active_index,
            self.queue_running,
        );
        let view = self.engine.snapshot();
        self.view = view.clone();
        if let Some(message) = &view.error {
            if self.notice.is_none() {
                self.set_notice(
                    logic::error_sentence(logic::classify_run_error(message), message),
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
        let after = (
            self.view.run_id,
            self.view.live,
            self.view.done,
            self.view.total,
            self.view.phase.clone(),
            self.view.summary.clone(),
            self.view.error.clone(),
            self.active_index,
            self.queue_running,
        );
        before != after
    }

    fn request_detection(&mut self) {
        #[cfg(not(test))]
        if self.waker.is_none() {
            crate::log_line("spawn skipped: request_detection before setup waker");
            return;
        }
        let tx = self.reply_tx.clone();
        let rt = self.rt.clone();
        let wake = self.waker.clone();
        rt.spawn(async move {
            let detection = backends::detect_cookie();
            let _ = tx.send(Reply {
                generation: 0,
                kind: ReplyKind::Detected(detection),
            });
            if let Some(w) = wake {
                w();
            }
        });
    }

    fn apply_window_observed(&mut self, observed: (u32, u32)) {
        let (resized, effective) = logic::track_window_size(
            self.requested_size,
            observed,
            self.user_resized,
            self.window_size,
        );
        if resized == self.user_resized && effective == self.window_size {
            return;
        }
        self.user_resized = resized;
        self.window_size = effective;
        if self
            .last_size_change
            .map(|then| then.elapsed() >= Duration::from_millis(500))
            .unwrap_or(true)
        {
            self.last_size_change = Some(Instant::now());
            self.size_save_pending = false;
            self.save_state();
        } else {
            self.size_save_pending = true;
        }
    }

    fn poll_replies(&mut self) -> bool {
        let mut changed = false;
        while let Ok(reply) = self.replies.try_recv() {
            changed = true;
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
                                self.set_notice(reason, true);
                            }
                        }
                    }
                }
                ReplyKind::Preview { id, result } => {
                    let mut preview_changed = false;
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
                            preview_changed = true;
                        }
                    }
                    if preview_changed {
                        self.save_state();
                    }
                }
                _ => {}
            }
        }
        changed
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

    fn poll_clipboard(&mut self) -> bool {
        if !self.sheet_open {
            self.clipboard_last_poll = None;
            return false;
        }
        let now = Instant::now();
        if self
            .clipboard_last_poll
            .map(|then| then.elapsed() < Duration::from_millis(700))
            .unwrap_or(false)
        {
            return false;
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
            return true;
        }
        false
    }

    fn request_cover(&mut self, url: &str) {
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

    fn poll_engine(&mut self) -> bool {
        let mut changed = false;
        let version = self.engine.rows_version();
        let rows = self.engine.row_count();
        if version != self.outcome_version {
            if self.view.live {
                self.pulse_since = Some(Instant::now());
            }
            self.outcome_version = version;
            self.outcome_dirty = true;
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
            changed = true;
        }
        changed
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

    fn apply_key_action(&mut self, action: logic::KeyAction, tx: &mut Tx) {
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
                    tx.blur();
                }
            }
        }
    }

    fn sync_filtered_source(&mut self) -> bool {
        let source = if self.active_index.is_some() {
            None
        } else {
            self.selected
                .and_then(|index| self.queue.get(index))
                .map(|item| item.id.clone())
        };
        if self.filtered_source == source {
            return false;
        }
        self.filtered_source = source.clone();
        self.rebuild_filtered();
        self.retained_tally = source
            .as_deref()
            .and_then(|id| self.results.get(id))
            .map(|result| tally_of(&result.rows));
        true
    }

    fn copy_failures_text(&self) -> String {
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
        lines.join("\n")
    }
}

fn is_failure(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::Skipped | Outcome::Refused | Outcome::NotSent | Outcome::Unverified
    )
}

fn mix_white(rgb: [u8; 3], amount: f32) -> Color {
    let mix = |value: u8| -> u8 {
        (value as f32 + (255.0 - value as f32) * amount)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color::srgb_u8(mix(rgb[0]), mix(rgb[1]), mix(rgb[2]))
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

fn btn<S: 'static>(
    key: &str,
    label: &str,
    fill: Color,
    fg: Color,
    w: f32,
    h: f32,
    disabled: bool,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    let mut e = el()
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .disabled(disabled)
        .cursor(Cursor::Pointer)
        .w(w)
        .h(h)
        .px(10.0)
        .radius(6.0)
        .fill(fill)
        .center()
        .child(text(label.to_owned()).font(type_::LABEL).color(fg));
    if !disabled {
        e = e.on_press(on_press);
    }
    e
}

fn cover_tile(s: &App, item: &QueueItem, size_f: f32) -> El {
    let texture = item
        .cover
        .as_ref()
        .and_then(|url| s.covers.texture(url))
        .filter(|_| logic::cover_is_ready(item.cover.as_deref(), true));
    if let Some(pixels) = texture {
        el()
            .size(size_f, size_f)
            .radius(4.0)
            .clip_rounded(4.0)
            .fill(theme::raised())
            .child(el().w_full().h_full().pixels_fit(pixels, SurfaceFit::Fill))
    } else {
        let initial = logic::cover_initial(&item.name).to_string();
        el()
            .size(size_f, size_f)
            .radius(4.0)
            .fill(theme::raised())
            .center()
            .child(
                text(initial)
                    .font(if size_f >= 56.0 { HEADING } else { STRONG })
                    .color(theme::accent_color(s.accent)),
            )
    }
}

fn top_bar(s: &App) -> El {
    let queued = s
        .queue
        .iter()
        .filter(|item| item.status == QueueStatus::Queued)
        .count();
    let state_text = if s.queue_running {
        format!("{queued}, 1 transferring")
    } else {
        format!("{queued} queued")
    };
    let (chip_label, chip_tone) = logic::connection_chip(
        s.connected(),
        s.cookie_status == CookieStatus::Checking,
        s.cookie_expired,
        matches!(s.cookie_status, CookieStatus::Failed(_)),
    );
    let (chip_bg, chip_ink) = match chip_tone {
        ConnectionTone::Accent => (theme::accent_color(s.accent), theme::canvas()),
        ConnectionTone::Muted => (theme::raised(), theme::muted()),
        ConnectionTone::Warn => (theme::attention(), theme::canvas()),
    };
    row()
        .key("topbar")
        .w_full()
        .h(44.0)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .fill(theme::surface())
        .child(
            el()
                .key("brand")
                .size(24.0, 24.0)
                .radius(6.0)
                .fill(theme::raised())
                .center()
                .child(
                    text("\u{25B6}")
                        .font(BODY_T)
                        .color(theme::accent_color(s.accent)),
                ),
        )
        .child(text("sp2yt").font(HEADING).color(theme::ink()))
        .child(text(state_text).key("state").font(BODY_T).color(theme::muted()))
        .child(
            el()
                .key("chip")
                .w(96.0)
                .h(22.0)
                .radius(4.0)
                .fill(chip_bg)
                .center()
                .child(text(chip_label.to_owned()).font(SMALL_T).color(chip_ink)),
        )
        .child(el().grow(1.0))
        .child(
            el()
                .key("gear")
                .role("button")
                .label("\u{2699}")
                .cursor(Cursor::Pointer)
                .size(40.0, 40.0)
                .center()
                .child(text("\u{2699}").font(HEADING).color(theme::muted()))
                .on_press(|st: &mut App| {
                    let open = !st.sheet_open;
                    st.set_sheet(open);
                }),
        )
}

fn queue_card(s: &App, index: usize) -> El {
    let item = &s.queue[index];
    let selected = s.selected == Some(index);
    let ring = if selected {
        theme::accent_color(s.accent)
    } else {
        theme::line()
    };
    let active = s.active_index == Some(index);
    let mut second = row().gap(4.0).items_center();
    if item.resumable && !active {
        let resume_index = index;
        second = second.child(
            el()
                .key(format!("resume-{index}"))
                .role("button")
                .label("Resume")
                .cursor(Cursor::Pointer)
                .px(8.0)
                .py(6.0)
                .radius(6.0)
                .child(text("Resume").font(SMALL_T).color(theme::ink()))
                .on_press(move |st: &mut App| st.resume_item(resume_index)),
        );
    } else {
        second = second.child(
            text(format!("{} tracks", logic::group_digits(item.total)))
                .font(SMALL_T)
                .color(theme::muted()),
        );
    }
    let remove_index = index;
    let mut card = row()
        .key(format!("card-{}", item.id))
        .role("button")
        .label(item.name.clone())
        .cursor(Cursor::Pointer)
        .w_full()
        .h(56.0)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .fill(theme::surface())
        .border(if selected { 2.0 } else { 1.0 }, ring)
        .on_press(move |st: &mut App| st.selected = Some(index))
        .child(
            el()
                .w(3.0)
                .h_full()
                .fill(if active {
                    theme::accent_color(s.accent)
                } else {
                    theme::surface()
                }),
        )
        .child(cover_tile(s, item, 32.0))
        .child(
            col()
                .grow(1.0)
                .gap(3.0)
                .child(
                    text(logic::truncate(&item.name, 22))
                        .font(BODY_T)
                        .color(theme::ink()),
                )
                .child(second),
        );
    let mut remove = el()
        .key(format!("remove-{index}"))
        .role("button")
        .label("Remove playlist")
        .cursor(Cursor::Pointer)
        .size(36.0, 36.0)
        .center()
        .disabled(active)
        .child(text("\u{00D7}").font(STRONG).color(theme::muted()));
    if !active {
        remove = remove.on_press(move |st: &mut App| {
            st.drop_results(remove_index);
            logic::remove_at(&mut st.queue, remove_index);
            st.selected = logic::move_selection(st.selected, st.queue.len(), 0);
            st.save_state();
        });
    }
    card = card.child(remove);
    card
}

fn queue_column(s: &App) -> El {
    let field = text_input(&s.add, BODY_T)
        .key("add-link")
        .label(logic::MSG_LINK_HINT)
        .placeholder(logic::MSG_LINK_HINT, theme::muted())
        .color(theme::ink())
        .grow(1.0)
        .h(36.0)
        .px(10.0)
        .radius(6.0)
        .fill(theme::raised())
        .on_edit(|st: &mut App| &mut st.add)
        .on_input_paste(|st: &mut App, content: &rune::ClipboardContent, _tx: &mut Tx| -> bool {
            let text = content.text();
            if logic::is_actionable_paste(text) {
                st.add_link(text);
                true
            } else {
                false
            }
        })
        .on_submit(|st: &mut App, _tx: &mut Tx| {
            let text = st.add.text.clone();
            st.add_link(&text);
        });
    let field = if s.add.focused {
        field.border(1.5, theme::accent_color(s.accent))
    } else {
        field
    };
    let mut column = col()
        .key("queue-column")
        .w(236.0)
        .h_full()
        .px(8.0)
        .pt(8.0)
        .pb(8.0)
        .gap(8.0)
        .fill(theme::surface())
        .child(
            row()
                .key("add-row")
                .w_full()
                .gap(4.0)
                .items_center()
                .child(field)
                .child(btn("add-button", "Add", theme::raised(), theme::ink(), 62.0, 36.0, false, |st: &mut App| {
                    let text = st.add.text.clone();
                    st.add_link(&text);
                })),
        );
    if let Some(error) = &s.add_error {
        column = column.child(
            text(logic::truncate(error, 100))
                .font(SMALL_T)
                .color(theme::failed())
                .wrap(),
        );
    }
    if s.queue.is_empty() {
        column = column.child(
            text(logic::MSG_QUEUE_HINT.to_owned())
                .font(BODY_T)
                .color(theme::muted())
                .wrap(),
        );
        return column;
    }
    let count = s.queue.len();
    column = column.child(
        col()
            .key("queue-scroll")
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(
                el()
                    .key("queue-rows")
                    .growth(GrowthSpec::default())
                    .virtual_rows(
                        count,
                        60.0,
                        |st: &App, i: usize| Cow::Borrowed(&st.queue[i].id),
                        queue_card,
                    ),
            ),
    );
    let attention = logic::live_counts(&s.view).2;
    let resumed = s
        .queue
        .iter()
        .any(|item| item.resumable)
        .then_some((s.view.done, s.view.total));
    let finish = s.finish_proof();
    if let Some(hint) = logic::hint_for(
        s.connected(),
        s.queue.is_empty(),
        attention,
        resumed,
        finish.clone(),
    ) {
        let tone = match logic::hint_tone(finish.as_ref(), attention) {
            logic::HintTone::Done => theme::done(),
            logic::HintTone::Attention => theme::attention(),
            logic::HintTone::Muted => theme::muted(),
        };
        column = column.child(text(hint).font(BODY_T).color(tone).wrap());
    }
    column
}

fn manifest_header() -> El {
    row()
        .key("manifest-header")
        .w_full()
        .h(20.0)
        .items_center()
        .child(
            el()
                .w(44.0)
                .center()
                .child(text("#").font(SMALL_T).color(theme::muted())),
        )
        .child(
            text("Track").font(SMALL_T).color(theme::muted()).grow(1.0),
        )
        .child(
            text("Artist").font(SMALL_T).color(theme::muted()).grow(1.0),
        )
        .child(el().w(20.0))
}

fn row_cells(number: String, title: String, artist: String, glyph: &str, glyph_color: Color) -> El {
    row()
        .w_full()
        .h(theme::ROW_HEIGHT)
        .items_center()
        .child(
            el()
                .w(44.0)
                .center()
                .child(text(number).font(MONO_T).color(theme::muted())),
        )
        .child(
            text(logic::truncate(&title, 48))
                .font(BODY_T)
                .color(theme::ink())
                .grow(1.0),
        )
        .child(
            text(logic::truncate(&artist, 32))
                .font(BODY_T)
                .color(theme::muted())
                .grow(1.0),
        )
        .child(
            el()
                .w(20.0)
                .center()
                .child(text(glyph.to_owned()).font(BODY_T).color(glyph_color)),
        )
}

fn preview_row(s: &App, slot: usize) -> El {
    let index = s
        .active_index
        .or(s.selected)
        .or_else(|| {
            s.queue
                .iter()
                .position(|item| !item.preview_tracks.is_empty())
        })
        .unwrap_or(0);
    let Some(item) = s.queue.get(index) else {
        return el().h(theme::ROW_HEIGHT);
    };
    let Some((title, artist)) = item.preview_tracks.get(slot) else {
        return el().h(theme::ROW_HEIGHT);
    };
    row_cells(
        format!("{}", slot + 1),
        title.clone(),
        artist.clone(),
        "\u{00B7}",
        theme::muted(),
    )
}

fn manifest_row(s: &App, slot: usize) -> El {
    let Some(&row_index) = s.filtered.get(slot) else {
        return el().h(theme::ROW_HEIGHT);
    };
    let retained_id = if s.active_index.is_none() {
        s.selected
            .and_then(|index| s.queue.get(index))
            .and_then(|item| s.results.get(&item.id).map(|_| item.id.clone()))
    } else {
        None
    };
    let row_data = retained_id
        .as_deref()
        .and_then(|id| s.results.get(id))
        .and_then(|result| result.rows.get(row_index))
        .cloned()
        .unwrap_or_else(|| {
            s.engine
                .rows_page(row_index, 1)
                .into_iter()
                .next()
                .unwrap_or_default()
        });
    let ink = match row_data.outcome {
        Outcome::Added | Outcome::Matched | Outcome::Duplicate => theme::done(),
        Outcome::Refused | Outcome::NotSent | Outcome::Unverified => theme::failed(),
        Outcome::Skipped => theme::attention(),
        Outcome::Pending | Outcome::Searching => theme::muted(),
    };
    let mut cells = row_cells(
        format!("{}", row_data.index + 1),
        row_data.track.title.clone(),
        row_data.track.artist.clone(),
        logic::outcome_glyph(&row_data.outcome),
        ink,
    );
    let failure = logic::short_failure_label(&row_data);
    if !failure.is_empty() {
        cells = cells.child(
            el()
                .w(150.0)
                .center()
                .child(text(failure).font(SMALL_T).color(ink)),
        );
    }
    if let Some(landed) = s.landings.get(&row_index) {
        let elapsed = landed.elapsed().as_millis() as f32 / 120.0;
        if elapsed < 1.0 {
            let alpha = 1.0 - elapsed;
            cells = col()
                .w_full()
                .child(cells)
                .child(
                    el()
                        .w_full()
                        .h(2.0)
                        .fill(theme::accent_color(s.accent).alpha(alpha)),
                );
        }
    }
    cells
}

fn live_panel(s: &App) -> El {
    let mut panel = col()
        .key("central")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .padding(12.0)
        .gap(6.0)
        .fill(theme::canvas());
    let destination = logic::destination(&s.view);
    if !destination.label.is_empty() {
        let line = format!(
            "Destination: {}",
            logic::destination_display(&destination.label)
        );
        let mut dest = el()
            .key("destination")
            .role("button")
            .label(line.clone())
            .cursor(Cursor::Pointer)
            .child(
                text(line)
                    .font(BODY_T)
                    .color(if destination.link.is_empty() {
                        theme::muted()
                    } else {
                        theme::accent_color(s.accent)
                    }),
            );
        if !destination.link.is_empty() {
            let link = destination.link.clone();
            dest = dest.on_press(move |_st: &mut App| crate::open_url(&link));
        }
        panel = panel.child(dest);
    }
    let retained_selected = s.active_index.is_none()
        && s.selected
            .and_then(|index| s.queue.get(index))
            .and_then(|item| s.results.get(&item.id))
            .is_some();
    if !s.view.live && !s.view.summary.is_empty() && !retained_selected {
        panel = panel.child(
            text(s.view.summary.clone())
                .font(BODY_T)
                .color(theme::done())
                .wrap(),
        );
    }
    let Some(index) = s.active_index.or(s.selected).or_else(|| {
        s.queue
            .iter()
            .position(|item| !item.preview_tracks.is_empty())
    }) else {
        panel = panel.child(
            text(logic::MSG_QUEUE_HINT.to_owned())
                .font(BODY_T)
                .color(theme::muted()),
        );
        return panel;
    };
    let item = s.queue[index].clone();
    let retained_id = if s.active_index.is_none() && s.results.contains_key(&item.id) {
        Some(item.id.clone())
    } else {
        None
    };
    if s.active_index.is_none() && retained_id.is_none() && item.preview_tracks.is_empty() {
        panel = panel.child(
            text("Reading playlist".to_owned())
                .font(BODY_T)
                .color(theme::muted()),
        );
        return panel;
    }
    if s.active_index.is_none() && retained_id.is_none() {
        panel = panel
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(
                        text(logic::truncate(&item.name, 64))
                            .font(STRONG)
                            .color(theme::ink())
                            .grow(1.0),
                    )
                    .child(
                        text(format!("{} tracks", logic::group_digits(item.total)))
                            .font(MONO_T)
                            .color(theme::muted()),
                    ),
            )
            .child(manifest_header());
        let count = item.preview_tracks.len();
        panel = panel.child(
            col()
                .key("preview-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(
                    el()
                        .key("preview-rows")
                        .growth(GrowthSpec::default())
                        .virtual_rows(
                            count,
                            theme::ROW_HEIGHT,
                            |_st: &App, i: usize| Cow::Owned(format!("{i}")),
                            preview_row,
                        ),
                ),
        );
        return panel;
    }
    let (done_n, total_n) = match &retained_id {
        Some(id) => {
            let total = s.results.get(id).map_or(0, |result| result.rows.len());
            (s.retained_tally.map_or(0, |tally| tally.landed), total)
        }
        None => (s.view.done, s.view.total),
    };
    let (added, skipped, attention) = match &retained_id {
        Some(_) => {
            let tally = s.retained_tally.unwrap_or_default();
            (tally.added, tally.skipped, tally.attention)
        }
        None => logic::live_counts(&s.view),
    };
    let elapsed = retained_id
        .as_deref()
        .and_then(|id| s.results.get(id))
        .map(|result| result.elapsed)
        .or_else(|| s.run_started.or(s.queue_started).map(|then| then.elapsed()));
    let phase = if retained_id.is_some() {
        let mut text = logic::retained_status_label(
            s.queue
                .get(index)
                .map(|item| item.status)
                .unwrap_or(QueueStatus::Queued),
        )
        .to_owned();
        if s.queue.get(index).map(|item| item.resumable).unwrap_or(false) && !text.contains("resumable") {
            text.push_str(" \u{00B7} resumable");
        }
        text
    } else {
        logic::live_phase(&s.view)
    };
    let mut header_col = col()
        .grow(1.0)
        .gap(2.0)
        .child(
            text(logic::truncate(&item.name, 48))
                .font(STRONG)
                .color(theme::ink()),
        )
        .child(
            text(logic::format_progress(done_n, total_n))
                .font(BODY_T.mono())
                .color(theme::muted()),
        )
        .child(
            text(format!("{added} added \u{00B7} {skipped} skipped \u{00B7} {attention} need a look"))
                .font(BODY_T.mono())
                .color(theme::muted()),
        );
    if let Some(elapsed) = elapsed {
        header_col = header_col.child(
            text(format!("Elapsed {}", logic::elapsed_label(elapsed)))
                .font(BODY_T.mono())
                .color(theme::muted()),
        );
    }
    panel = panel.child(
        row()
            .w_full()
            .gap(8.0)
            .items_center()
            .child(cover_tile(s, &item, 56.0))
            .child(header_col)
            .child(text(phase).font(BODY_T).color(theme::muted())),
    );
    let pulsing = retained_id.is_none()
        && s.pulse_since
            .map(|then| then.elapsed() < Duration::from_millis(180))
            .unwrap_or(false);
    let rule_ink = if pulsing {
        mix_white(s.accent, 0.35)
    } else {
        theme::accent_color(s.accent)
    };
    panel = panel.child(el().key("accent-rule").w_full().h(3.0).radius(1.0).fill(rule_ink));
    let total = retained_id
        .as_deref()
        .and_then(|id| s.results.get(id))
        .map_or(s.outcomes.len(), |result| result.rows.len());
    panel = panel.child(
        row()
            .w_full()
            .gap(8.0)
            .items_center()
            .child(
                text(format!(
                    "showing {} of {} \u{00B7} {}",
                    s.filtered.len(),
                    total,
                    logic::Filter(s.filter).label()
                ))
                .font(SMALL_T)
                .color(theme::muted())
                .grow(1.0),
            )
            .child(
                el()
                    .key("copy-failures")
                    .role("button")
                    .label("Copy failures")
                    .cursor(Cursor::Pointer)
                    .px(10.0)
                    .py(10.0)
                    .radius(6.0)
                    .child(text("Copy failures").font(SMALL_T).color(theme::muted()))
                    .on_press(|st: &mut App| st.want_copy = true),
            ),
    );
    if s.filtered.is_empty() {
        let empty = if retained_id.is_some() {
            format!(
                "No rows match {} \u{2014} choose All or Alt+1",
                logic::Filter(s.filter).label()
            )
        } else {
            "Waiting for the first result".to_owned()
        };
        panel = panel.child(text(empty).font(BODY_T).color(theme::muted()));
        return panel;
    }
    panel = panel.child(manifest_header());
    let count = s.filtered.len();
    panel.child(
        col()
            .key("manifest-scroll")
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(
                el()
                    .key("manifest-rows")
                    .growth(GrowthSpec::default())
                    .virtual_rows(
                        count,
                        theme::ROW_HEIGHT,
                        |_st: &App, i: usize| Cow::Owned(format!("{i}")),
                        manifest_row,
                    ),
            ),
    )
}

fn sheet(s: &App) -> El {
    if !s.sheet_open {
        return el().key("sheet-empty").w(0.0).h(0.0);
    }
    let title_text = logic::sheet_title(s.connected());
    let verified = s.connected();
    let checking = s.cookie_status == CookieStatus::Checking;
    let failed = matches!(s.cookie_status, CookieStatus::Failed(_));
    let (status_label, tone) = logic::connection_chip(verified, checking, s.cookie_expired, failed);
    let status_color = match tone {
        ConnectionTone::Accent => theme::done(),
        ConnectionTone::Muted => theme::muted(),
        ConnectionTone::Warn => theme::attention(),
    };
    let mut body = col()
        .key("sheet-scroll")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(8.0)
        .scroll(ScrollSpec::default())
        .child(text(status_label.to_owned()).font(BODY_T).color(status_color));
    if let Some((banner_text, at)) = &s.success_banner {
        if at.elapsed() < Duration::from_secs(6) {
            body = body.child(
                text(banner_text.clone())
                    .font(BODY_T)
                    .color(theme::done())
                    .wrap(),
            );
        }
    }
    if let CookieStatus::Failed(msg) = &s.cookie_status {
        body = body.child(text(msg.clone()).font(BODY_T).color(theme::failed()).wrap());
    }
    if let Some(offer) = &s.pending_offer {
        let offer_use = offer.clone();
        body = body
            .child(
                text(logic::offer_line(&offer.summary))
                    .font(BODY_T)
                    .color(theme::ink()),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(btn("offer-use", "Use", theme::raised(), theme::ink(), 72.0, 36.0, false, move |st: &mut App| {
                        let offer = offer_use.clone();
                        st.apply_offer(&offer);
                    }))
                    .child(btn("offer-dismiss", "Dismiss", theme::raised(), theme::ink(), 72.0, 36.0, false, |st: &mut App| {
                        st.dismiss_offer();
                    })),
            );
    }
    let has_cookie = !s.cookie.is_empty();
    let file_label = if has_cookie {
        "Replace cookie file"
    } else {
        "Choose cookie file"
    };
    body = body.child(btn("cookie-file", file_label, theme::raised(), theme::ink(), 296.0, 40.0, false, |st: &mut App| {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Cookie export", &["txt"])
            .pick_file()
        {
            st.connect_file(&path);
        }
    }));
    if has_cookie {
        body = body.child(btn("cookie-remove", "Remove", theme::surface(), theme::ink(), 296.0, 36.0, false, |st: &mut App| {
            st.disconnect();
        }));
    }
    if s.undo.is_some() {
        body = body.child(btn("cookie-undo", "Undo adoption", theme::surface(), theme::ink(), 296.0, 36.0, false, |st: &mut App| {
            st.undo_adopt();
        }));
    }
    if s.cookie.is_empty() {
        if let Some(report) = &s.detection_report {
            body = body.child(
                text(logic::truncate(report, 64))
                    .font(SMALL_T)
                    .color(theme::muted())
                    .wrap(),
            );
        }
    }
    body = body.child(text("Who can listen").font(BODY_T).color(theme::muted()));
    let mut privacy_row = row().key("privacy").w_full().gap(6.0);
    for privacy in [Privacy::Private, Privacy::Unlisted, Privacy::Public] {
        let choice = logic::privacy_choice(s.settings.privacy == privacy, privacy, s.accent);
        privacy_row = privacy_row.child(btn(
            format!("privacy-{}", privacy.label()).as_str(),
            &choice.label.clone(),
            choice.fill,
            choice.ink,
            92.0,
            40.0,
            false,
            move |st: &mut App| {
                st.settings.privacy = privacy;
                let _ = st.store.save_settings(&st.settings.clone());
            },
        ));
    }
    body = body.child(privacy_row);
    body = body.child(text("Filters").font(BODY_T).color(theme::muted()));
    for row_indexes in [0..3, 3..6] {
        let mut chips = row()
            .key(format!("chips-{}", row_indexes.start))
            .w_full()
            .gap(6.0);
        for index in row_indexes {
            let label = format!("{} {}", logic::Filter(index).label(), s.chip_counts[index]);
            let selected = index == s.filter;
            let fill = if selected {
                theme::accent_color(s.accent)
            } else {
                theme::raised()
            };
            chips = chips.child(btn(
                format!("filter-{index}").as_str(),
                &label,
                fill,
                if selected {
                    theme::canvas()
                } else {
                    theme::ink()
                },
                92.0,
                36.0,
                false,
                move |st: &mut App| {
                    st.filter = index;
                    st.rebuild_filtered();
                },
            ));
        }
        body = body.child(chips);
    }
    let audit_label = if s.audit_open { "Audit tail -" } else { "Audit tail +" };
    body = body.child(btn("audit-toggle", audit_label, theme::surface(), theme::muted(), 296.0, 36.0, false, |st: &mut App| {
        st.audit_open = !st.audit_open;
    }));
    if s.audit_open {
        let tail = s.store.log_tail(12);
        if tail.is_empty() {
            body = body.child(text("no entries yet").font(SMALL_T).color(theme::muted()));
        } else {
            for line in tail {
                body = body.child(
                    text(logic::truncate(&line, 44))
                        .font(SMALL_T)
                        .color(theme::muted()),
                );
            }
        }
    }
    if !s.reset_confirm {
        body = body.child(btn("reset-open", "Reset transfer", theme::surface(), theme::ink(), 296.0, 36.0, false, |st: &mut App| {
            st.reset_confirm = true;
        }));
    } else {
        body = body.child(btn("reset", "Confirm: delete queue and stop transfer", theme::failed(), theme::ink(), 296.0, 36.0, false, |st: &mut App| {
            st.reset_transfer();
        }));
    }
    let mut sheet_col = col()
        .key("sheet")
        .w(320.0)
        .h_full()
        .padding(12.0)
        .gap(8.0)
        .fill(theme::surface())
        .child(
            row()
                .key("sheet-head")
                .w_full()
                .items_center()
                .child(
                    text(title_text.to_owned())
                        .key("sheet-title")
                        .font(STRONG)
                        .color(theme::ink())
                        .grow(1.0),
                )
                .child(
                    el()
                        .key("sheet-close")
                        .role("button")
                        .label("Close settings")
                        .cursor(Cursor::Pointer)
                        .size(40.0, 40.0)
                        .center()
                        .child(text("\u{00D7}").font(HEADING).color(theme::muted()))
                        .on_press(|st: &mut App| st.set_sheet(false)),
                ),
        );
    if s.connected() {
        sheet_col = sheet_col.child(
            text(format!(
                "from {} \u{00B7} checked {}",
                s.cookie_source,
                s.checked_at.clone().unwrap_or_default()
            ))
            .font(SMALL_T)
            .color(theme::muted()),
        );
    }
    sheet_col.child(body)
}

fn footer(s: &App) -> El {
    let mut first_row = row().key("footer-row").w_full().gap(8.0).items_center();
    let mut reason: Option<String> = None;
    if s.queue_running {
        first_row = first_row.child(btn("cancel", "Cancel", theme::failed(), theme::canvas(), 180.0, 36.0, false, |st: &mut App| {
            st.cancel_queue();
        }));
    } else {
        let count = s
            .queue
            .iter()
            .filter(|item| item.status == QueueStatus::Queued)
            .count()
            + if s.active_index.is_some() { 1 } else { 0 };
        let label = format!(
            "Transfer {} playlist{}",
            count,
            if count == 1 { "" } else { "s" }
        );
        let ready = count > 0 && s.connected();
        if !ready {
            reason = Some(if s.connected() {
                "Add a playlist to the queue".to_owned()
            } else {
                "Connect YouTube Music to transfer".to_owned()
            });
        }
        let primary = btn(
            "primary",
            &label,
            if ready {
                theme::accent_color(s.accent)
            } else {
                theme::raised()
            },
            if ready {
                theme::canvas()
            } else {
                theme::ink()
            },
            180.0,
            36.0,
            false,
            |st: &mut App| st.start_queue(),
        );
        first_row = first_row.child(primary);
    }
    let decision = logic::clear_queue_decision(s.queue.is_empty(), s.queue_running, s.clear_confirm);
    let clear_label = match decision {
        logic::ClearQueue::Disabled | logic::ClearQueue::Clear => "Clear queue",
        logic::ClearQueue::Confirm => "Confirm clear queue",
    };
    first_row = first_row.child(btn(
        "clear",
        clear_label,
        theme::surface(),
        theme::muted(),
        120.0,
        36.0,
        decision == logic::ClearQueue::Disabled,
        move |st: &mut App| match decision {
            logic::ClearQueue::Confirm => st.clear_confirm = true,
            logic::ClearQueue::Clear => st.clear_queue(),
            logic::ClearQueue::Disabled => {}
        },
    ));
    let (done_n, total_n) = s.footer_counts();
    first_row = first_row
        .child(
            text(format!("{done_n} of {total_n} rows"))
                .key("counter")
                .font(BODY_T.mono())
                .color(theme::muted()),
        )
        .child(
            text(logic::MSG_FOOTER_LEGEND.to_owned())
                .font(SMALL_T)
                .color(theme::muted()),
        );
    let foot_h = if reason.is_some() { 82.0 } else { 66.0 };
    let mut foot = col()
        .key("footer")
        .w_full()
        .h(foot_h)
        .padding(8.0)
        .gap(2.0)
        .fill(theme::surface())
        .child(first_row);
    if let Some(reason_text) = reason {
        let connected = s.connected();
        foot = foot.child(
            el()
                .key("reason")
                .role("button")
                .label(reason_text.clone())
                .cursor(Cursor::Pointer)
                .w_full()
                .h(28.0)
                .child(text(reason_text).font(SMALL_T).color(theme::muted()))
                .on_press(move |st: &mut App| {
                    if connected {
                        st.focus_add = true;
                    } else {
                        st.set_sheet(true);
                    }
                }),
        );
    }
    foot
}

pub(crate) fn view(s: &App, cx: &mut Cx<App>) -> El {
    let (view_w, view_h) = cx.window_size();
    s.viewport_w.set(view_w);
    s.viewport_h.set(view_h);
    let mut main_row = row()
        .key("main")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .child(queue_column(s))
        .child(live_panel(s));
    if s.sheet_open {
        main_row = main_row.child(sheet(s));
    }
    let mut body = col()
        .key("body")
        .w_full()
        .h_full()
        .gap(0.0)
        .fill(theme::canvas())
        .child(top_bar(s))
        .child(main_row);
    if let Some(notice) = &s.notice {
        let tone = if s.notice_failed {
            theme::failed()
        } else {
            theme::muted()
        };
        body = body.child(
            row()
                .key("notice")
                .w_full()
                .h(24.0)
                .px(8.0)
                .items_center()
                .fill(theme::surface())
                .child(
                    text(logic::truncate(notice, 100))
                        .font(SMALL_T)
                        .color(tone),
                ),
        );
    }
    body = body.child(footer(s));
    el()
        .key("root")
        .w_full()
        .h_full()
        .fill(theme::canvas())
        .on_paste(|st: &mut App, text: &str, _tx: &mut Tx| {
            let owned = text.to_owned();
            if owned.is_empty() {
                st.set_notice(logic::MSG_CLIPBOARD_NO_TEXT, false);
                return;
            }
            let focused = st.add.focused;
            if focused && !logic::is_actionable_paste(&owned) {
                st.add.text.push_str(&owned.replace(['\r', '\n'], " "));
            } else {
                st.apply_paste(&owned, focused);
            }
        })
        .child(body)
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
        app.user_resized = saved.window_custom;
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
    pub fn test_poll(&mut self) {
        if !self.first_frame {
            self.first_frame = true;
            if self.fresh_start {
                self.save_state();
                self.fresh_start = false;
            }
        }
        if self.queue.is_empty() {
            self.selected = None;
        } else if self.selected.is_none() {
            self.selected = Some(0);
        }
        self.poll_replies();
        let _ = self.covers.poll();
        self.drive_queue();
        self.update_accent();
        self.poll_engine();
        self.sync_filtered_source();
    }

    #[cfg(test)]
    pub fn test_request_detection(&mut self) {
        if self
            .last_detection
            .map(|then| then.elapsed() >= Duration::from_secs(5))
            .unwrap_or(true)
        {
            self.last_detection = Some(Instant::now());
            self.request_detection();
        }
    }

    #[cfg(test)]
    pub fn test_press_key(&mut self, key: rune::Key, mods: rune::Mods, typing: bool) -> bool {
        let Some(action) = logic::map_key(&key, mods, typing) else {
            return false;
        };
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
                }
            }
        }
        true
    }

    #[cfg(test)]
    pub fn test_finish_hint(&self) -> Option<String> {
        self.finish_proof().map(|hint| hint.text)
    }

    #[cfg(test)]
    pub fn test_card_totals(&self) -> Vec<usize> {
        self.queue.iter().map(|item| item.total).collect()
    }

    #[cfg(test)]
    pub fn test_audit_open(&self) -> bool {
        self.audit_open
    }

    #[cfg(test)]
    pub fn test_set_clipboard(&mut self, text: Option<String>) {
        backends::set_test_clipboard(text);
    }

    #[cfg(test)]
    pub fn test_poll_clipboard(&mut self) {
        self.clipboard_last_poll = None;
        self.poll_clipboard();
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
        &self.add.text
    }

    #[cfg(test)]
    pub fn test_set_add_text(&mut self, text: &str) {
        self.add.text = text.to_owned();
    }

    #[cfg(test)]
    pub fn test_connected(&self) -> bool {
        self.connected()
    }

    #[cfg(test)]
    pub fn test_transfer_ready(&self) -> bool {
        let count = self
            .queue
            .iter()
            .filter(|item| item.status == QueueStatus::Queued)
            .count()
            + if self.active_index.is_some() { 1 } else { 0 };
        count > 0 && self.connected()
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
            out.push(format!("from {source} \u{00B7} checked {checked}"));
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

    #[cfg(test)]
    pub fn test_hint_colors() -> (Color, Color, Color) {
        (theme::muted(), theme::done(), theme::attention())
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

    #[cfg(test)]
    pub fn test_apply_paste(&mut self, text: &str, focused: bool) {
        self.apply_paste(text, focused);
    }

    #[cfg(test)]
    pub fn test_clipboard_paste(&mut self) {
        #[cfg(test)]
        let image_clipboard = self.test_image_clipboard;
        #[cfg(not(test))]
        let image_clipboard = false;
        match backends::clipboard_text() {
            Some(text) if !text.is_empty() => {
                let focused = self.add.focused;
                self.apply_paste(&text, focused);
            }
            None if image_clipboard => {
                self.set_notice(logic::MSG_CLIPBOARD_NO_TEXT, false);
            }
            _ => self.set_notice(logic::MSG_CLIPBOARD_EMPTY, false),
        }
    }

    #[cfg(test)]
    pub fn test_submit_add(&mut self) {
        let text = self.add.text.clone();
        self.add_link(&text);
    }

    #[cfg(test)]
    pub fn test_set_verified(&mut self) {
        self.cookie_status = CookieStatus::Verified(self.cookie_source.clone());
    }

    #[cfg(test)]
    pub fn test_select(&mut self, index: usize) {
        self.selected = Some(index);
    }

    #[cfg(test)]
    pub fn test_set_filter(&mut self, index: usize) {
        self.filter = index;
        self.rebuild_filtered();
    }

    #[cfg(test)]
    pub fn test_filter_index(&self) -> usize {
        self.filter
    }

    #[cfg(test)]
    pub fn test_chip_counts(&self) -> [usize; 6] {
        self.chip_counts
    }

    #[cfg(test)]
    pub fn test_remove_card(&mut self, index: usize) {
        self.drop_results(index);
        logic::remove_at(&mut self.queue, index);
        self.selected = logic::move_selection(self.selected, self.queue.len(), 0);
        self.save_state();
    }

    #[cfg(test)]
    pub fn test_clear_queue(&mut self) {
        self.clear_queue();
    }

    #[cfg(test)]
    pub fn test_cancel_queue(&mut self) {
        self.cancel_queue();
    }

    #[cfg(test)]
    pub fn test_start_queue(&mut self) {
        self.start_queue();
    }

    #[cfg(test)]
    pub fn test_press_reset_open(&mut self) {
        self.reset_confirm = true;
    }

    #[cfg(test)]
    pub fn test_press_reset_confirm(&mut self) {
        self.reset_transfer();
    }

    #[cfg(test)]
    pub fn test_filtered_titles(&self) -> Vec<String> {
        let mut titles = Vec::new();
        for &row_index in &self.filtered {
            let row = self
                .selected
                .and_then(|index| self.queue.get(index))
                .and_then(|item| self.results.get(&item.id))
                .and_then(|result| result.rows.get(row_index))
                .cloned()
                .unwrap_or_else(|| {
                    self.engine
                        .rows_page(row_index, 1)
                        .into_iter()
                        .next()
                        .unwrap_or_default()
                });
            titles.push(row.track.title);
        }
        titles
    }

    #[cfg(test)]
    pub fn test_phase_label(&self) -> String {
        let retained = self.active_index.is_none()
            && self
                .selected
                .and_then(|index| self.queue.get(index))
                .and_then(|item| self.results.get(&item.id))
                .is_some();
        if retained {
            let item = self.queue.get(self.selected.unwrap_or(0));
            let mut text = logic::retained_status_label(
                item.map(|item| item.status)
                    .unwrap_or(QueueStatus::Queued),
            )
            .to_owned();
            if item.map(|item| item.resumable).unwrap_or(false)
                && !text.contains("resumable")
            {
                text.push_str(" \u{00B7} resumable");
            }
            text
        } else {
            logic::live_phase(&self.view)
        }
    }

    #[cfg(test)]
    pub fn test_showing_line(&self) -> String {
        let retained_total = self.active_index.is_none()
            && self
                .selected
                .and_then(|index| self.queue.get(index))
                .and_then(|item| self.results.get(&item.id))
                .is_some();
        let total = if retained_total {
            self.selected
                .and_then(|index| self.queue.get(index))
                .and_then(|item| self.results.get(&item.id))
                .map(|result| result.rows.len())
                .unwrap_or(0)
        } else {
            self.outcomes.len()
        };
        format!(
            "showing {} of {} \u{00B7} {}",
            self.filtered.len(),
            total,
            logic::Filter(self.filter).label()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        AddReply, AppError, Candidate, CreateReply, Created, PlaylistRead, Result, Settings,
        SharedSpotify, SharedStore, SharedYt, SpotifyApi, Store, Track, YtApi,
    };
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemStore {
        settings: Mutex<Settings>,
        vault: Mutex<HashMap<String, String>>,
    }

    impl Store for MemStore {
        fn settings(&self) -> Settings {
            self.settings.lock().unwrap().clone()
        }
        fn save_settings(&self, s: &Settings) -> Result<()> {
            *self.settings.lock().unwrap() = s.clone();
            Ok(())
        }
        fn vault_get(&self, site: &str) -> Option<String> {
            self.vault.lock().unwrap().get(site).cloned()
        }
        fn vault_set(&self, site: &str, cookie: &str, _source: &str) -> Result<()> {
            self.vault
                .lock()
                .unwrap()
                .insert(site.to_owned(), cookie.to_owned());
            Ok(())
        }
        fn vault_remove(&self, site: &str) -> Result<()> {
            self.vault.lock().unwrap().remove(site);
            Ok(())
        }
        fn created_load(&self, _id: &str) -> Option<Created> {
            None
        }
        fn created_save(&self, _c: &Created) -> Result<()> {
            Ok(())
        }
        fn created_clear(&self, _id: &str) -> Result<()> {
            Ok(())
        }
        fn search_cache_get(&self, _key: &str) -> Option<Vec<Candidate>> {
            None
        }
        fn search_cache_put(&self, _key: &str, _c: &[Candidate]) -> Result<()> {
            Ok(())
        }
        fn log(&self, _event: &str, _detail: &str) {}
        fn log_tail(&self, _n: usize) -> Vec<String> {
            Vec::new()
        }
    }

    struct FakeYt;

    #[async_trait::async_trait]
    impl YtApi for FakeYt {
        async fn search(&self, _q: &str) -> Result<Vec<Candidate>> {
            Ok(Vec::new())
        }
        async fn search_batch(
            &self,
            queries: Vec<String>,
            _workers: usize,
        ) -> Vec<Result<Vec<Candidate>>> {
            queries.into_iter().map(|_| Ok(Vec::new())).collect()
        }
        async fn create_playlist(
            &self,
            _t: &str,
            _p: Privacy,
            _ids: &[String],
        ) -> Result<CreateReply> {
            Ok(CreateReply::default())
        }
        async fn add_one(&self, _p: &str, _v: &str) -> Result<AddReply> {
            Ok(AddReply::Added)
        }
        async fn read_playlist(&self, _id: &str) -> Result<PlaylistRead> {
            Ok(PlaylistRead::default())
        }
        async fn set_cover(&self, _p: &str, _c: &str) -> Result<()> {
            Ok(())
        }
        async fn check_cookie(&self, _c: &str) -> Result<()> {
            Ok(())
        }
    }

    struct FakeSpotify;

    #[async_trait::async_trait]
    impl SpotifyApi for FakeSpotify {
        async fn fetch_playlist(&self, _url: &str) -> Result<Playlist> {
            Ok(Playlist {
                id: "37i9dQZF1DXcBWIGoYBM5M".to_owned(),
                name: "Today".to_owned(),
                cover: None,
                total: 2,
                tracks: vec![
                    Track {
                        title: "One".to_owned(),
                        artist: "A".to_owned(),
                        ..Default::default()
                    },
                    Track {
                        title: "Two".to_owned(),
                        artist: "B".to_owned(),
                        ..Default::default()
                    },
                ],
            })
        }
    }

    struct FakeEngine;

    impl TransferControl for FakeEngine {
        fn start(&self, _u: String, _t: Option<String>, _p: Privacy) -> Result<u64> {
            Ok(7)
        }
        fn cancel(&self, _r: u64) {}
        fn retry_now(&self, _r: u64) {}
        fn snapshot(&self) -> RunView {
            RunView::default()
        }
        fn rows_page(&self, _s: usize, _l: usize) -> Vec<Row> {
            Vec::new()
        }
        fn row_count(&self) -> usize {
            0
        }
        fn rows_version(&self) -> u64 {
            0
        }
        fn reset(&self) -> Result<()> {
            Ok(())
        }
    }

    fn test_state() -> App {
        let rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap(),
        );
        let store: SharedStore = Arc::new(MemStore::default());
        let yt: SharedYt = Arc::new(FakeYt);
        let spotify: SharedSpotify = Arc::new(FakeSpotify);
        App::test_app(store, yt, spotify, Arc::new(FakeEngine), rt)
    }

    #[test]
    fn rune_add_press_queues_link_and_gear_opens_sheet() {
        use rune::{Env, Runtime};
        let mut rt = Runtime::new(test_state(), view, (1024.0, 720.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt.update(|s: &mut App, _tx: &mut Tx| {
            s.add.text = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".to_owned();
        });
        rt.frame(1.0 / 60.0);
        let press = |rt: &mut Runtime<App>, key: &str| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
        };
        press(&mut rt, "add-button");
        assert_eq!(rt.state.queue.len(), 1);
        assert_eq!(rt.state.queue[0].id, "37i9dQZF1DXcBWIGoYBM5M");
        press(&mut rt, "gear");
        assert!(rt.state.sheet_open);
        let sheet = rt.presented("sheet").expect("sheet presented");
        assert!(sheet.0[2] <= 1024.0, "sheet rect {sheet:?}");
    }

    #[test]
    fn rune_primary_press_without_cookie_notices() {
        use rune::{Env, Runtime};
        let mut rt = Runtime::new(test_state(), view, (1024.0, 720.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt.update(|s: &mut App, _tx: &mut Tx| {
            s.add.text = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".to_owned();
        });
        rt.frame(1.0 / 60.0);
        let press = |rt: &mut Runtime<App>, key: &str| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
        };
        press(&mut rt, "add-button");
        assert_eq!(rt.state.queue.len(), 1);
        press(&mut rt, "primary");
        assert_eq!(rt.state.notice.as_deref(), Some("Connect YouTube Music first"));
    }

    fn focused_add_runtime() -> rune::Runtime<App> {
        use rune::{Env, Runtime};
        let mut rt = Runtime::new(test_state(), view, (1024.0, 720.0), Env::new(true, 2.0));
        rt.frame(0.0);
        let (x, y) = rt.find("add-link").expect("add-link field");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        rt
    }

    #[test]
    fn rune_focused_paste_playlist_enqueues_and_clears() {
        let mut rt = focused_add_runtime();
        rt.paste("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.queue.len(), 1);
        assert_eq!(rt.state.queue[0].id, "37i9dQZF1DXcBWIGoYBM5M");
        assert!(rt.state.add.text.is_empty(), "field cleared after enqueue");
    }

    #[test]
    fn rune_focused_paste_plain_text_inserts_without_enqueue() {
        let mut rt = focused_add_runtime();
        rt.paste("hello");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.queue.is_empty());
        assert_eq!(rt.state.add.text, "hello");
    }

    #[test]
    fn rune_j_and_k_scroll_manifest_by_old_step() {
        use rune::{Env, Key, KeyEvent, Mods, Runtime};
        let step = (theme::ROW_HEIGHT + 8.0) * 3.0;
        let mut rt = Runtime::new(test_state(), view, (1024.0, 720.0), Env::new(true, 2.0));
        rt.on_key = Some(on_key);
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Text("j".to_owned()),
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.scroll_offset, step);
        assert!(rt.state.scroll_to.is_none(), "scroll target consumed by on_key");
        rt.key(KeyEvent {
            key: Key::Text("j".to_owned()),
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.scroll_offset, step * 2.0);
        rt.key(KeyEvent {
            key: Key::Text("k".to_owned()),
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.scroll_offset, step);
    }

    #[test]
    fn rune_resize_marks_custom_and_persists_size() {
        use rune::{Env, Runtime};
        let mut rt = Runtime::new(test_state(), view, (1024.0, 720.0), Env::new(true, 2.0));
        rt.poll = Some(poll);
        rt.state.last_detection = Some(Instant::now());
        rt.frame(0.0);
        assert!(!rt.state.user_resized);
        rt.set_viewport((1400.0, 900.0), 1.0);
        rt.frame(1.0 / 60.0);
        rt.frame(2.0 / 60.0);
        assert!(rt.state.user_resized, "resize must mark the window custom");
        assert_eq!(rt.state.window_size, (1400, 900));
        let saved = rt.state.state();
        assert!(saved.window_custom);
        assert_eq!((saved.width, saved.height), (1400, 900));
    }

    #[test]
    fn restored_custom_size_survives_a_save_with_no_resize() {
        let mut app = test_state();
        app.requested_size = (1400, 900);
        app.window_size = (1400, 900);
        app.user_resized = true;
        app.apply_window_observed((1400, 900));
        let saved = app.state();
        assert!(saved.window_custom);
        assert_eq!((saved.width, saved.height), (1400, 900));
    }
}
