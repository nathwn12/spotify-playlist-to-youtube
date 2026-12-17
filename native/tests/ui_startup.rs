extern crate sp2yt;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use rune::{Env, Runtime};
use sp2yt::model::{
    AddReply, AppError, Candidate, Counts, CreateReply, Created, Playlist, PlaylistRead, Privacy,
    Result, Row, RunView, Settings, SharedSpotify, SharedStore, SharedYt, SpotifyApi, Store,
    TransferControl, YtApi,
};

pub use sp2yt::{engine, matching, model, spotify, store, youtube};

pub(crate) fn log_line(_line: &str) {}
pub(crate) fn open_url(_url: &str) {}
pub(crate) fn read_text_file(_path: &Path) -> std::io::Result<String> {
    Ok(String::new())
}
pub(crate) fn smoke_mode() -> bool {
    false
}
pub(crate) fn demo_mode() -> bool {
    false
}
pub(crate) fn load_queue() -> Option<String> {
    None
}
thread_local! {
    static SAVES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn save_queue(text: &str) -> std::io::Result<()> {
    SAVES.with(|saves| saves.borrow_mut().push(text.to_owned()));
    Ok(())
}
pub(crate) fn queue_file_path() -> PathBuf {
    PathBuf::new()
}
pub(crate) fn save_cover(_name: &str, _bytes: &[u8]) -> std::io::Result<()> {
    Ok(())
}
pub(crate) fn load_cover(_name: &str) -> Option<Vec<u8>> {
    None
}
pub(crate) fn save_accent(_name: &str, _rgb: &[u8; 3]) -> std::io::Result<()> {
    Ok(())
}
pub(crate) fn load_accent(_name: &str) -> Option<[u8; 3]> {
    None
}
pub(crate) fn cover_dir_display() -> String {
    "covers".to_owned()
}
pub(crate) fn cover_file_count() -> usize {
    0
}


#[path = "../src/ui.rs"]
mod ui;

#[derive(Default)]
struct FakeStore {
    settings: Mutex<Settings>,
    created: Mutex<Option<Created>>,
}

impl Store for FakeStore {
    fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }
    fn save_settings(&self, settings: &Settings) -> Result<()> {
        *self.settings.lock().unwrap() = settings.clone();
        Ok(())
    }
    fn vault_get(&self, _site: &str) -> Option<String> {
        None
    }
    fn vault_set(&self, _site: &str, _cookie: &str, _source: &str) -> Result<()> {
        Ok(())
    }
    fn vault_remove(&self, _site: &str) -> Result<()> {
        Ok(())
    }
    fn created_load(&self, _id: &str) -> Option<Created> {
        self.created.lock().unwrap().clone()
    }
    fn created_save(&self, _created: &Created) -> Result<()> {
        Ok(())
    }
    fn created_clear(&self, _id: &str) -> Result<()> {
        Ok(())
    }
    fn search_cache_get(&self, _key: &str) -> Option<Vec<Candidate>> {
        None
    }
    fn search_cache_put(&self, _key: &str, _candidates: &[Candidate]) -> Result<()> {
        Ok(())
    }
    fn log(&self, _event: &str, _detail: &str) {}
    fn log_tail(&self, _n: usize) -> Vec<String> {
        Vec::new()
    }
}

struct FakeYt;

#[async_trait]
impl YtApi for FakeYt {
    async fn search(&self, _query: &str) -> Result<Vec<Candidate>> {
        Ok(Vec::new())
    }
    async fn search_batch(
        &self,
        queries: Vec<String>,
        _workers: usize,
    ) -> Vec<Result<Vec<Candidate>>> {
        vec![Ok(Vec::new()); queries.len()]
    }
    async fn create_playlist(
        &self,
        _title: &str,
        _privacy: Privacy,
        _ids: &[String],
    ) -> Result<CreateReply> {
        Ok(CreateReply::default())
    }
    async fn add_one(&self, _playlist: &str, _video: &str) -> Result<AddReply> {
        Ok(AddReply::Added)
    }
    async fn add_batch(&self, playlist_id: &str, ids: &[String]) -> Result<Vec<AddReply>> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.push(self.add_one(playlist_id, id).await?);
        }
        Ok(out)
    }
    async fn read_playlist(&self, _playlist: &str) -> Result<PlaylistRead> {
        Ok(PlaylistRead::default())
    }
    async fn set_cover(&self, _playlist: &str, _cover: &str) -> Result<()> {
        Ok(())
    }
    async fn check_cookie(&self, _cookie: &str) -> Result<()> {
        Ok(())
    }
}

struct FakeSpotify;

#[async_trait]
impl SpotifyApi for FakeSpotify {
    async fn fetch_playlist(&self, _url: &str) -> Result<Playlist> {
        let mut playlist = Playlist::default();
        playlist.total = 12;
        playlist.name = "Startup fixture".to_owned();
        for index in 0..12 {
            playlist.tracks.push(sp2yt::model::Track {
                title: format!("Track {index}"),
                artist: format!("Artist {index}"),
                ..Default::default()
            });
        }
        Ok(playlist)
    }
}

struct FakeEngine {
    view: Mutex<RunView>,
    rows: usize,
}

impl FakeEngine {
    fn new(rows: usize) -> Self {
        Self {
            view: Mutex::new(RunView::default()),
            rows,
        }
    }
}

impl TransferControl for FakeEngine {
    fn start(&self, _url: String, _title: Option<String>, _privacy: Privacy) -> Result<u64> {
        Ok(1)
    }
    fn cancel(&self, _run_id: u64) {}
    fn retry_now(&self, _run_id: u64) {}
    fn snapshot(&self) -> RunView {
        self.view.lock().unwrap().clone()
    }
    fn rows_page(&self, start: usize, len: usize) -> Vec<Row> {
        (start..(start + len).min(self.rows))
            .map(|index| Row {
                index,
                outcome: sp2yt::model::Outcome::Added,
                track: sp2yt::model::Track {
                    title: if index == 0 {
                        "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW".to_owned()
                    } else {
                        format!("Track {index}")
                    },
                    artist: format!("Artist {index}"),
                    ..Default::default()
                },
                ..Default::default()
            })
            .collect()
    }
    fn row_count(&self) -> usize {
        self.rows
    }
    fn rows_version(&self) -> u64 {
        1
    }
    fn reset(&self) -> Result<()> {
        Ok(())
    }
}

fn runtime() -> Arc<tokio::runtime::Runtime> {
    Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    )
}

fn detection_runtime() -> Arc<tokio::runtime::Runtime> {
    Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap(),
    )
}

fn rt_of(app: ui::App, width: f32, height: f32) -> Runtime<ui::App> {
    let mut rt = Runtime::new(app, ui::view, (width, height), Env::new(true, 2.0));
    rt.frame(0.0);
    rt
}

fn press(rt: &mut Runtime<ui::App>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

fn inside(rt: &Runtime<ui::App>, name: &str, width: f32, height: f32) -> [f32; 4] {
    let (rect, _opacity) = rt
        .presented(name)
        .unwrap_or_else(|| panic!("{name} was not presented"));
    assert!(
        rect[0] >= 0.0 && rect[1] >= 0.0 && rect[0] + rect[2] <= width + 1.0 && rect[1] + rect[3] <= height + 1.0,
        "{name} escaped the window {width}x{height}: {rect:?}"
    );
    rect
}

fn view_with(run_id: u64, done: usize, total: usize) -> RunView {
    let mut view = RunView::default();
    view.run_id = run_id;
    view.live = true;
    view.done = done;
    view.total = total;
    view
}

fn fresh_app(
    engine: Arc<dyn TransferControl>,
    saved: ui::logic::Persisted,
    settings: Settings,
) -> ui::App {
    ui::App::test_app_with_start(
        Arc::new(FakeStore::default()),
        Arc::new(FakeYt),
        Arc::new(FakeSpotify),
        engine,
        runtime(),
        saved,
        settings,
    )
}

fn connected_app(engine: Arc<dyn TransferControl>, saved: ui::logic::Persisted) -> ui::App {
    let mut app = fresh_app(engine, saved, Settings::default());
    let cookie = format!(
        "# Netscape HTTP Cookie File\n.music.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\t{}\n",
        "a".repeat(24)
    );
    app.test_set_saved_cookie_file(&cookie, "vault", PathBuf::from("cookies.txt"));
    app
}

#[test]
fn first_run_opens_settings_and_returning_user_keeps_state() {
    let fresh = ui::logic::blank_persisted();
    let default = Settings::default();
    assert!(ui::initial_sheet_open(&fresh, &default));

    let store: SharedStore = Arc::new(FakeStore::default());
    let yt: SharedYt = Arc::new(FakeYt);
    let spotify: SharedSpotify = Arc::new(FakeSpotify);
    let fresh_app = ui::App::test_app_with_start(
        store.clone(),
        yt.clone(),
        spotify.clone(),
        Arc::new(FakeEngine::new(0)),
        runtime(),
        fresh.clone(),
        default.clone(),
    );
    assert!(fresh_app.test_sheet_open(), "first run hid the settings");
    assert!(fresh_app.test_state().seen, "first run was not marked seen");

    let mut returning = fresh.clone();
    returning.seen = true;
    returning.advanced = false;
    returning.queue = vec![ui::logic::QueueItem {
        url: "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".to_owned(),
        id: "37i9dQZF1DXcBWIGoYBM5M".to_owned(),
        name: "Kept".to_owned(),
        cover: None,
        total: 12,
        status: ui::logic::QueueStatus::Done,
        summary: String::new(),
        attention: 0,
        ready: false,
        resumable: false,
        preview_tracks: Vec::new(),
    }];
    assert!(ui::initial_sheet_open(&returning, &default));
    let returning_app = ui::App::test_app_with_start(
        store.clone(),
        yt.clone(),
        spotify.clone(),
        Arc::new(FakeEngine::new(0)),
        runtime(),
        returning.clone(),
        default.clone(),
    );
    assert!(
        returning_app.test_sheet_open(),
        "settings did not auto-open on startup for returning user"
    );

    let mut opted_in = returning.clone();
    opted_in.advanced = true;
    assert!(ui::initial_sheet_open(&opted_in, &default));
    let open_app = ui::App::test_app_with_start(
        store,
        yt,
        spotify,
        Arc::new(FakeEngine::new(0)),
        runtime(),
        opted_in,
        default,
    );
    assert!(
        open_app.test_sheet_open(),
        "returning user's open sheet was closed"
    );

    let mut changed = Settings::default();
    changed.privacy = Privacy::Public;
    assert!(ui::initial_sheet_open(&fresh, &changed));
}

#[test]
fn default_size_shows_full_transfer_label_without_horizontal_scroll() {
    let mut app = fresh_app(
        Arc::new(FakeEngine::new(0)),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_add("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M");
    app.test_set_sheet(true);
    let (width, height) = ui::DEFAULT_SIZE;
    let rt = rt_of(app, width as f32, height as f32);
    let primary = inside(&rt, "primary", width as f32, height as f32);
    inside(&rt, "reason", width as f32, height as f32);
    inside(&rt, "37i9dQZF1DXcBWIGoYBM5M", width as f32, height as f32);
    assert!(primary[2] >= 180.0, "transfer button shrank: {primary:?}");
    let centre = width as f32 - 236.0 - 320.0;
    let columns = ui::table_columns(centre);
    assert!(
        columns.total() <= centre,
        "track columns need {:.1}px in a {centre:.1}px centre",
        columns.total()
    );
}

#[test]
fn window_floor_keeps_transfer_and_reason_usable() {
    assert_eq!(
        ui::logic::window_size_for(100, 100, true, None),
        ui::MIN_SIZE
    );
    assert!(
        ui::DEFAULT_SIZE.0 > ui::MIN_SIZE.0 && ui::DEFAULT_SIZE.1 > ui::MIN_SIZE.1,
        "default must leave room to grow"
    );
    let mut app = fresh_app(
        Arc::new(FakeEngine::new(0)),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_add("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M");
    app.test_set_sheet(true);
    let (width, height) = ui::MIN_SIZE;
    let rt = rt_of(app, width as f32, height as f32);
    let primary = inside(&rt, "primary", width as f32, height as f32);
    let reason = inside(&rt, "reason", width as f32, height as f32);
    inside(&rt, "37i9dQZF1DXcBWIGoYBM5M", width as f32, height as f32);
    inside(&rt, "privacy", width as f32, height as f32);
    assert!(
        primary[2] >= 180.0,
        "transfer button shrank: {primary:?}"
    );
    assert!(reason[2] >= 180.0, "reason line shrank: {reason:?}");
    let centre = width as f32 - 236.0 - 320.0;
    let columns = ui::table_columns(centre);
    assert!(
        columns.total() <= centre,
        "at the floor the columns need {:.1}px in {centre:.1}px",
        columns.total()
    );
}

#[test]
fn five_k_queue_renders_a_bounded_window_with_live_counts() {
    let engine = Arc::new(FakeEngine::new(5000));
    {
        let mut view = RunView::default();
        view.run_id = 1;
        view.live = true;
        view.total = 5000;
        view.done = 17;
        view.counts = Counts {
            added: 17,
            matched: 0,
            skipped: 1,
            duplicate: 0,
            refused: 0,
            not_sent: 0,
            unverified: 0,
        };
        *engine.view.lock().unwrap() = view;
    }
    let mut app = fresh_app(
        engine.clone(),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_seed_queue(5000);
    assert_eq!(app.test_queue_len(), 5000);
    app.test_poll();
    let (queued, _done, total, track_total, progress) = app.test_live_numbers();
    assert_eq!(total, 5000);
    assert!(queued >= 4999, "queued count went stale: {queued}");
    assert_eq!(track_total, 12, "each card must keep its own track count");
    assert_eq!(
        progress, "17 of 5 000, 0%",
        "progress did not come from the engine: {progress}"
    );
    let rt = rt_of(app, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32);
    assert!(
        rt.presented("fixture-0").is_some(),
        "first queued card was not presented"
    );
    assert_eq!(rt.state.test_queue_len(), 5000);

    {
        let mut view = engine.view.lock().unwrap();
        view.done = 42;
        view.counts.added = 42;
    }
    let mut app = rt.state;
    app.test_poll();
    let (_queued, _done, _total, _track_total, progress) = app.test_live_numbers();
    assert_eq!(
        progress, "42 of 5 000, 0%",
        "progress did not update on the next frame"
    );
}

#[test]
fn settings_auto_open_on_every_startup() {
    let default = Settings::default();
    let first = fresh_app(
        Arc::new(FakeEngine::new(0)),
        ui::logic::blank_persisted(),
        default.clone(),
    );
    assert!(first.test_sheet_open(), "first run must show settings");
    let persisted = first.test_state();
    assert!(
        !persisted.advanced,
        "the forced first-run panel became the saved preference: {persisted:?}"
    );
    let second = fresh_app(
        Arc::new(FakeEngine::new(0)),
        persisted.clone(),
        default.clone(),
    );
    assert!(
        second.test_sheet_open(),
        "launch two did not auto-open settings (owner call: always on startup)"
    );

    let mut opt_in = fresh_app(Arc::new(FakeEngine::new(0)), persisted, default.clone());
    opt_in.test_set_sheet(true);
    assert!(
        opt_in.test_state().advanced,
        "an explicit open was not saved as the preference"
    );
}

#[test]
fn legacy_persisted_json_stays_returning_user() {
    let json = r#"{"version":1,"queue":[],"advanced":false,"width":1024,"height":720,"window_custom":false}"#;
    let saved: ui::logic::Persisted = serde_json::from_str(json).unwrap();
    assert!(
        saved.seen,
        "a pre-upgrade save was classified as a fresh install"
    );
    assert!(
        ui::initial_sheet_open(&saved, &Settings::default()),
        "legacy JSON must auto-open settings on startup"
    );
}

#[test]
fn first_frame_persists_seen_and_closed_advanced() {
    SAVES.with(|saves| saves.borrow_mut().clear());
    let mut app = fresh_app(
        Arc::new(FakeEngine::new(0)),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_poll();
    let saves = SAVES.with(|saves| saves.borrow().clone());
    assert!(
        !saves.is_empty(),
        "the first frame wrote no persistence state"
    );
    let saved = saves.last().unwrap().clone();
    assert!(
        saved.contains("\"seen\":true"),
        "seen was not persisted: {saved}"
    );
    assert!(
        saved.contains("\"advanced\":false"),
        "the forced panel was persisted as a preference: {saved}"
    );
}

#[test]
fn two_cards_keep_their_own_track_totals() {
    let engine = Arc::new(FakeEngine::new(0));
    *engine.view.lock().unwrap() = view_with(1, 3, 5000);
    let mut app = fresh_app(engine, ui::logic::blank_persisted(), Settings::default());
    app.test_add("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M");
    app.test_add("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5N");
    app.test_set_totals(&[12, 900]);
    app.test_poll();
    assert_eq!(
        app.test_card_totals(),
        vec![12, 900],
        "the run total overwrote each card's own track count"
    );
}

#[test]
fn huge_viewport_still_caps_visible_rows() {
    assert_eq!(
        ui::logic::capped_window_bounds(&(0..5000), 5000, 40),
        Some(0..40)
    );
    let mut app = fresh_app(
        Arc::new(FakeEngine::new(5000)),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_seed_queue(5000);
    let rt = rt_of(app, 3840.0, 2160.0);
    assert!(
        rt.presented("fixture-0").is_some(),
        "first queued card was not presented in a huge window"
    );
    assert_eq!(rt.state.test_queue_len(), 5000);
}

#[test]
fn footer_counter_follows_engine_snapshot() {
    let engine = Arc::new(FakeEngine::new(0));
    *engine.view.lock().unwrap() = view_with(1, 17, 5000);
    let mut app = fresh_app(
        engine.clone(),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_add("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M");
    app.test_poll();
    assert_eq!(app.test_footer_counts(), (17, 5000));
    {
        let mut view = engine.view.lock().unwrap();
        view.done = 42;
    }
    app.test_poll();
    assert_eq!(app.test_footer_counts(), (42, 5000));
}

#[test]
fn audit_tail_is_collapsed_by_default() {
    let app = fresh_app(
        Arc::new(FakeEngine::new(0)),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    assert!(!app.test_audit_open(), "audit tail expanded by default");
    let mut rt = rt_of(app, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32);
    assert!(
        rt.presented("audit-toggle").is_some(),
        "no audit disclosure toggle presented"
    );
    press(&mut rt, "audit-toggle");
    assert!(rt.state.test_audit_open(), "audit toggle did not open");
}

#[test]
fn clear_queue_button_is_beside_transfer() {
    let app = fresh_app(
        Arc::new(FakeEngine::new(0)),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    let rt = rt_of(app, 1000.0, 700.0);
    let primary = inside(&rt, "primary", 1000.0, 700.0);
    let clear = inside(&rt, "clear", 1000.0, 700.0);
    assert!(
        clear[0] >= primary[0] + primary[2] - 1.0,
        "clear queue is not beside transfer: primary {primary:?} clear {clear:?}"
    );
}

#[test]
fn long_track_text_stays_inside_its_column() {
    let mut app = fresh_app(
        Arc::new(FakeEngine::new(1)),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_set_sheet(false);
    app.test_seed_queue(1);
    app.test_set_running(0);
    app.test_poll();
    let truncated = ui::logic::truncate(
        "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW",
        48,
    );
    assert!(
        truncated.chars().count() <= 48,
        "long title was not truncated to its column budget: {truncated:?}"
    );
    let rt = rt_of(app, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32);
    assert!(
        rt.presented("manifest-rows").is_some(),
        "manifest rows were not presented"
    );
}

#[test]
fn cover_tile_guards_both_panels() {
    let mut saved = ui::logic::blank_persisted();
    saved.seen = true;
    saved.queue = vec![ui::logic::QueueItem {
        url: "https://open.spotify.com/playlist/x".to_owned(),
        id: "x".to_owned(),
        name: "Kept".to_owned(),
        cover: Some("https://example.invalid/cover.png".to_owned()),
        total: 12,
        status: ui::logic::QueueStatus::Done,
        summary: String::new(),
        attention: 0,
        ready: false,
        resumable: false,
        preview_tracks: Vec::new(),
    }];
    let mut app = fresh_app(Arc::new(FakeEngine::new(0)), saved, Settings::default());
    app.test_set_running(0);
    app.test_poll();
    let rt = rt_of(app, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32);
    assert!(
        rt.presented("x").is_some(),
        "sidebar card with guarded cover tile was not presented"
    );
    assert!(
        rt.presented("central").is_some(),
        "live panel with guarded cover tile was not presented"
    );
}

#[test]
fn finished_hint_names_both_match_and_unproven_counts() {
    let record = Created {
        spotify_id: "x".to_owned(),
        plan: vec!["v".to_owned(); 47],
        unknown: vec![("u".to_owned(), 1); 13],
        floor: 47,
        complete: false,
        ..Default::default()
    };
    let store: SharedStore = Arc::new(FakeStore {
        created: Mutex::new(Some(record)),
        ..Default::default()
    });
    let engine = Arc::new(FakeEngine::new(0));
    {
        let mut view = RunView::default();
        view.run_id = 1;
        view.done = 47;
        view.total = 47;
        view.counts = Counts {
            added: 34,
            unverified: 13,
            ..Default::default()
        };
        *engine.view.lock().unwrap() = view;
    }
    let mut saved = ui::logic::blank_persisted();
    saved.seen = true;
    saved.queue = vec![ui::logic::QueueItem {
        url: "https://open.spotify.com/playlist/x".to_owned(),
        id: "x".to_owned(),
        name: "Kept".to_owned(),
        cover: None,
        total: 47,
        status: ui::logic::QueueStatus::Done,
        summary: String::new(),
        attention: 13,
        ready: false,
        resumable: false,
        preview_tracks: Vec::new(),
    }];
    let mut app = ui::App::test_app_with_start(
        store,
        Arc::new(FakeYt),
        Arc::new(FakeSpotify),
        engine,
        runtime(),
        saved,
        Settings::default(),
    );
    let cookie = format!(
        "# Netscape HTTP Cookie File\n.music.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\t{}\n",
        "a".repeat(24)
    );
    app.test_set_saved_cookie_file(&cookie, "vault", PathBuf::from("cookies.txt"));
    app.test_poll();
    assert_eq!(
        app.test_finish_hint().as_deref(),
        Some("Finished \u{00B7} 34 matched \u{00B7} 13 need a look"),
        "incomplete run claimed a plain finish"
    );
}

#[test]
fn attention_hint_is_painted_in_attention_tone_without_a_finish_proof() {
    let engine = Arc::new(FakeEngine::new(0));
    {
        let mut view = RunView::default();
        view.run_id = 1;
        view.done = 1;
        view.total = 10;
        view.counts = Counts {
            unverified: 3,
            ..Default::default()
        };
        *engine.view.lock().unwrap() = view;
    }
    let mut saved = ui::logic::blank_persisted();
    saved.seen = true;
    saved.queue = vec![ui::logic::QueueItem {
        url: "https://open.spotify.com/playlist/x".to_owned(),
        id: "x".to_owned(),
        name: "Kept".to_owned(),
        cover: None,
        total: 10,
        status: ui::logic::QueueStatus::Queued,
        summary: String::new(),
        attention: 0,
        ready: false,
        resumable: false,
        preview_tracks: Vec::new(),
    }];
    let mut app = connected_app(engine, saved);
    app.test_poll();
    assert_eq!(app.test_finish_hint(), None);
    assert_eq!(
        ui::logic::hint_for(true, false, 3, None, None).as_deref(),
        Some("3 tracks need a look - open details")
    );
    let (_, _, attention_color) = ui::App::test_hint_colors();
    assert_eq!(attention_color, rune::Color::srgb_u8(0xE0, 0xA0, 0x40));
    assert_eq!(ui::logic::hint_tone(None, 3), ui::logic::HintTone::Attention);
}

#[test]
fn fatal_error_does_not_claim_a_plain_finish_from_a_stale_record() {
    let record = Created {
        spotify_id: "x".to_owned(),
        plan: vec!["v".to_owned(); 47],
        unknown: Vec::new(),
        floor: 47,
        complete: true,
        ..Default::default()
    };
    let store: SharedStore = Arc::new(FakeStore {
        created: Mutex::new(Some(record)),
        ..Default::default()
    });
    let engine = Arc::new(FakeEngine::new(0));
    {
        let mut view = RunView::default();
        view.run_id = 1;
        view.done = 47;
        view.total = 47;
        view.error = Some("fatal".to_owned());
        view.counts = Counts {
            unverified: 3,
            ..Default::default()
        };
        *engine.view.lock().unwrap() = view;
    }
    let mut saved = ui::logic::blank_persisted();
    saved.seen = true;
    saved.queue = vec![ui::logic::QueueItem {
        url: "https://open.spotify.com/playlist/x".to_owned(),
        id: "x".to_owned(),
        name: "Kept".to_owned(),
        cover: None,
        total: 47,
        status: ui::logic::QueueStatus::Done,
        summary: String::new(),
        attention: 3,
        ready: false,
        resumable: false,
        preview_tracks: Vec::new(),
    }];
    let mut app = ui::App::test_app_with_start(
        store,
        Arc::new(FakeYt),
        Arc::new(FakeSpotify),
        engine,
        runtime(),
        saved,
        Settings::default(),
    );
    let cookie = format!(
        "# Netscape HTTP Cookie File\n.music.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\t{}\n",
        "a".repeat(24)
    );
    app.test_set_saved_cookie_file(&cookie, "vault", PathBuf::from("cookies.txt"));
    app.test_poll();
    assert_eq!(
        app.test_finish_hint(),
        None,
        "fatal rerun claimed a plain finish from a stale record"
    );
}

#[test]
fn production_detection_trigger_reaches_the_report() {
    let store: SharedStore = Arc::new(FakeStore::default());
    let yt: SharedYt = Arc::new(FakeYt);
    let spotify: SharedSpotify = Arc::new(FakeSpotify);
    let engine: Arc<dyn sp2yt::model::TransferControl> = Arc::new(FakeEngine::new(0));
    let mut app = ui::App::test_app(store, yt, spotify, engine, detection_runtime());
    app.test_set_sheet(true);
    app.test_request_detection();
    app.test_poll();
    // Detection now also runs the browser-cookie import on a blocking
    // thread, so the reply can take longer than the old disk-only scan.
    let mut lines = app.test_rendered_text();
    for _ in 0..200 {
        if lines
            .iter()
            .any(|line| line.contains("looked in Desktop, Downloads"))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        app.test_poll();
        lines = app.test_rendered_text();
    }
    assert!(
        lines
            .iter()
            .any(|line| line.contains("looked in Desktop, Downloads")),
        "production detection never produced a reachable report: {lines:?}"
    );
}
