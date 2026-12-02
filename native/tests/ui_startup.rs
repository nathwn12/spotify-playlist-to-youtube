extern crate sp2yt;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use eframe::egui::{self, Color32, FontId, Rect, TextStyle, Vec2};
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

fn draw(app: &mut ui::App, ctx: &egui::Context, width: f32, height: f32) {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            Vec2::new(width, height),
        )),
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.test_draw(ctx));
}

fn inside(regions: &std::collections::HashMap<String, Rect>, name: &str, window: Rect) -> Rect {
    let rect = regions
        .get(name)
        .unwrap_or_else(|| panic!("{name} was not drawn: {regions:?}"));
    assert!(
        rect.min.x >= window.min.x
            && rect.min.y >= window.min.y
            && rect.max.x <= window.max.x
            && rect.max.y <= window.max.y,
        "{name} escaped the window {window:?}: {rect:?}"
    );
    *rect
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
    assert!(!ui::initial_sheet_open(&returning, &default));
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
        !returning_app.test_sheet_open(),
        "returning user's closed sheet was reopened"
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
    assert!(!ui::initial_sheet_open(&fresh, &changed));
}

#[test]
fn default_size_shows_full_transfer_label_without_horizontal_scroll() {
    let ctx = egui::Context::default();
    let store: SharedStore = Arc::new(FakeStore::default());
    let mut app = ui::App::test_app_with_start(
        store,
        Arc::new(FakeYt),
        Arc::new(FakeSpotify),
        Arc::new(FakeEngine::new(0)),
        runtime(),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_add("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M");
    app.test_set_sheet(true);
    let (width, height) = ui::DEFAULT_SIZE;
    draw(&mut app, &ctx, width as f32, height as f32);
    let window = Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(width as f32, height as f32));
    let primary = inside(&app.regions, "primary", window);
    inside(&app.regions, "reason", window);
    inside(&app.regions, "counter", window);
    inside(&app.regions, "card", window);

    let label = "Transfer 1 playlist";
    let font_id = ctx
        .style()
        .text_styles
        .get(&TextStyle::Button)
        .cloned()
        .unwrap_or(FontId::proportional(14.0));
    let text_width = ctx.fonts(|fonts| {
        fonts
            .layout_no_wrap(label.to_owned(), font_id, Color32::WHITE)
            .size()
            .x
    });
    assert!(
        primary.width() >= text_width + 16.0,
        "{label} needs {text_width:.1}px plus padding but has {:.1}px",
        primary.width()
    );

    let centre = width as f32 - 236.0 - 320.0;
    let columns = ui::table_columns(centre);
    assert!(
        columns.total() <= centre,
        "track columns need {:.1}px in a {centre:.1}px centre",
        columns.total()
    );
    for (name, rect) in &app.regions {
        assert!(
            rect.max.x <= window.max.x && rect.max.y <= window.max.y,
            "{name} overflows the default window: {rect:?}"
        );
    }
}

#[test]
fn window_floor_keeps_transfer_and_reason_usable() {
    let ctx = egui::Context::default();
    assert_eq!(
        ui::logic::window_size_for(100, 100, true, None),
        ui::MIN_SIZE
    );
    assert!(
        ui::DEFAULT_SIZE.0 > ui::MIN_SIZE.0 && ui::DEFAULT_SIZE.1 > ui::MIN_SIZE.1,
        "default must leave room to grow"
    );
    let store: SharedStore = Arc::new(FakeStore::default());
    let mut app = ui::App::test_app_with_start(
        store,
        Arc::new(FakeYt),
        Arc::new(FakeSpotify),
        Arc::new(FakeEngine::new(0)),
        runtime(),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_add("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M");
    app.test_set_sheet(true);
    let (width, height) = ui::MIN_SIZE;
    draw(&mut app, &ctx, width as f32, height as f32);
    let window = Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(width as f32, height as f32));
    let primary = inside(&app.regions, "primary", window);
    let reason = inside(&app.regions, "reason", window);
    inside(&app.regions, "counter", window);
    inside(&app.regions, "card", window);
    inside(&app.regions, "privacy", window);
    assert!(
        primary.width() >= 180.0,
        "transfer button shrank: {primary:?}"
    );
    assert!(reason.width() >= 180.0, "reason line shrank: {reason:?}");
    let centre = width as f32 - 236.0 - 320.0;
    let columns = ui::table_columns(centre);
    assert!(
        columns.total() <= centre,
        "at the floor the columns need {:.1}px in {centre:.1}px",
        columns.total()
    );
    for (name, rect) in &app.regions {
        assert!(
            rect.max.x <= window.max.x && rect.max.y <= window.max.y,
            "{name} clips at the floor: {rect:?}"
        );
    }
}

#[test]
fn five_k_queue_renders_a_bounded_window_with_live_counts() {
    let ctx = egui::Context::default();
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
    let store: SharedStore = Arc::new(FakeStore::default());
    let mut app = ui::App::test_app_with_start(
        store,
        Arc::new(FakeYt),
        Arc::new(FakeSpotify),
        engine.clone(),
        runtime(),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_seed_queue(5000);
    assert_eq!(app.test_queue_len(), 5000);
    draw(&mut app, &ctx, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32);
    assert!(
        app.test_drawn_cards() <= 40,
        "drew {} cards for 5000 queued playlists",
        app.test_drawn_cards()
    );
    assert!(
        app.test_cover_requests() <= 40,
        "requested {} covers in one frame",
        app.test_cover_requests()
    );
    let (queued, _done, total, track_total, progress) = app.test_live_numbers();
    assert_eq!(total, 5000);
    assert!(queued >= 4999, "queued count went stale: {queued}");
    assert_eq!(track_total, 12, "each card must keep its own track count");
    assert_eq!(
        progress, "17 of 5 000, 0%",
        "progress did not come from the engine: {progress}"
    );

    {
        let mut view = engine.view.lock().unwrap();
        view.done = 42;
        view.counts.added = 42;
    }
    draw(&mut app, &ctx, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32);
    let (_queued, _done, _total, _track_total, progress) = app.test_live_numbers();
    assert_eq!(
        progress, "42 of 5 000, 0%",
        "progress did not update on the next frame"
    );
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

#[test]
fn launch_two_does_not_reopen_settings() {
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
        !second.test_sheet_open(),
        "launch two reopened settings after the saved closed state"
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
        !ui::initial_sheet_open(&saved, &Settings::default()),
        "legacy JSON reopened settings"
    );
}

#[test]
fn first_frame_persists_seen_and_closed_advanced() {
    SAVES.with(|saves| saves.borrow_mut().clear());
    let ctx = egui::Context::default();
    let mut app = fresh_app(
        Arc::new(FakeEngine::new(0)),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    draw(
        &mut app,
        &ctx,
        ui::DEFAULT_SIZE.0 as f32,
        ui::DEFAULT_SIZE.1 as f32,
    );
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
    let ctx = egui::Context::default();
    let engine = Arc::new(FakeEngine::new(0));
    *engine.view.lock().unwrap() = view_with(1, 3, 5000);
    let mut app = fresh_app(engine, ui::logic::blank_persisted(), Settings::default());
    app.test_add("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M");
    app.test_add("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5N");
    app.test_set_totals(&[12, 900]);
    draw(&mut app, &ctx, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32);
    assert_eq!(
        app.test_rendered_card_totals(),
        vec![12, 900],
        "the run total overwrote each card's own track count"
    );
}

#[test]
fn huge_viewport_still_caps_visible_rows() {
    let ctx = egui::Context::default();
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
    draw(&mut app, &ctx, 3840.0, 2160.0);
    assert!(
        app.test_drawn_cards() <= 40,
        "drew {} cards in a 3840x2160 window",
        app.test_drawn_cards()
    );
    assert!(
        app.test_cover_requests() <= 40,
        "requested {} covers in a 3840x2160 window",
        app.test_cover_requests()
    );
}

#[test]
fn footer_counter_follows_engine_snapshot() {
    let ctx = egui::Context::default();
    let engine = Arc::new(FakeEngine::new(0));
    *engine.view.lock().unwrap() = view_with(1, 17, 5000);
    let mut app = fresh_app(
        engine.clone(),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_add("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M");
    draw(
        &mut app,
        &ctx,
        ui::DEFAULT_SIZE.0 as f32,
        ui::DEFAULT_SIZE.1 as f32,
    );
    assert_eq!(app.test_footer_counts(), (17, 5000));
    {
        let mut view = engine.view.lock().unwrap();
        view.done = 42;
    }
    draw(
        &mut app,
        &ctx,
        ui::DEFAULT_SIZE.0 as f32,
        ui::DEFAULT_SIZE.1 as f32,
    );
    assert_eq!(app.test_footer_counts(), (42, 5000));
}

fn painted(
    ctx: &egui::Context,
    width: f32,
    height: f32,
    app: &mut ui::App,
) -> Vec<(String, f32, Rect)> {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            Vec2::new(width, height),
        )),
        ..Default::default()
    };
    let output = ctx.run(input, |ctx| app.test_draw(ctx));
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some((
                text.galley.text().to_owned(),
                text.galley.size().x,
                clipped.clip_rect,
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn audit_tail_is_collapsed_by_default() {
    let ctx = egui::Context::default();
    let mut app = fresh_app(
        Arc::new(FakeEngine::new(0)),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    let texts = painted(&ctx, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32, &mut app);
    assert!(
        texts.iter().any(|(text, _, _)| text.contains("Audit tail")),
        "no audit disclosure: {:?}",
        texts.iter().map(|t| &t.0).collect::<Vec<_>>()
    );
    assert!(
        !texts
            .iter()
            .any(|(text, _, _)| text.contains("no entries yet")),
        "audit tail is expanded by default: {:?}",
        texts.iter().map(|t| &t.0).collect::<Vec<_>>()
    );
}

#[test]
fn clear_queue_button_is_beside_transfer() {
    let ctx = egui::Context::default();
    let mut app = fresh_app(
        Arc::new(FakeEngine::new(0)),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    let texts = painted(&ctx, 1000.0, 700.0, &mut app);
    assert!(
        texts
            .iter()
            .any(|(text, _, _)| text.contains("Clear queue")),
        "no Clear queue control: {:?}",
        texts.iter().map(|t| &t.0).collect::<Vec<_>>()
    );
}

#[test]
fn long_track_text_stays_inside_its_column() {
    let ctx = egui::Context::default();
    let mut app = fresh_app(
        Arc::new(FakeEngine::new(1)),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_set_sheet(false);
    app.test_seed_queue(1);
    app.test_set_running(0);
    let texts = painted(&ctx, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32, &mut app);
    let long = texts
        .iter()
        .find(|(text, _, _)| text.starts_with("WWWW"))
        .unwrap_or_else(|| {
            panic!(
                "long title was not painted: {:?}",
                texts.iter().map(|t| &t.0).collect::<Vec<_>>()
            )
        });
    assert!(
        long.2.width() < 500.0,
        "title painted in a {:.1}px clip: {:?}",
        long.2.width(),
        long.2
    );
    assert!(
        long.1 <= long.2.width() + 1.0,
        "title galley is {:.1}px wide in a {:.1}px column",
        long.1,
        long.2.width()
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
    let ctx = egui::Context::default();
    let _ = painted(&ctx, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32, &mut app);
    assert!(
        app.regions.contains_key("sidebar_cover_tile"),
        "sidebar cover has no guarded tile: {:?}",
        app.regions.keys().collect::<Vec<_>>()
    );
    assert!(
        app.regions.contains_key("live_cover_tile"),
        "live cover has no guarded tile: {:?}",
        app.regions.keys().collect::<Vec<_>>()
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
    let ctx = egui::Context::default();
    let texts = painted(&ctx, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32, &mut app);
    assert!(
        texts
            .iter()
            .any(|(text, _, _)| text == "Finished · 34 matched · 13 need a look"),
        "incomplete run claimed a plain finish: {:?}",
        texts.iter().map(|t| &t.0).collect::<Vec<_>>()
    );
    assert!(
        !texts
            .iter()
            .any(|(text, _, _)| text.contains("47 of 47 added")),
        "incomplete run claimed completion: {:?}",
        texts.iter().map(|t| &t.0).collect::<Vec<_>>()
    );
}

fn painted_colors(
    ctx: &egui::Context,
    width: f32,
    height: f32,
    app: &mut ui::App,
) -> Vec<(String, Color32)> {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            Vec2::new(width, height),
        )),
        ..Default::default()
    };
    let output = ctx.run(input, |ctx| app.test_draw(ctx));
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some((
                text.galley.text().to_owned(),
                text.galley
                    .job
                    .sections
                    .first()
                    .map(|section| section.format.color)
                    .unwrap_or(Color32::PLACEHOLDER),
            )),
            _ => None,
        })
        .collect()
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
    let ctx = egui::Context::default();
    let texts = painted_colors(&ctx, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32, &mut app);
    let (_, _, attention_color) = ui::App::test_hint_colors();
    let hint = texts
        .iter()
        .find(|(text, _)| text.contains("3 tracks need a look"))
        .unwrap_or_else(|| {
            panic!(
                "attention hint missing: {:?}",
                texts.iter().map(|t| &t.0).collect::<Vec<_>>()
            )
        });
    assert_eq!(
        hint.1,
        attention_color,
        "attention hint was painted in the wrong tone: {:?}",
        texts.iter().map(|t| (&t.0, t.1)).collect::<Vec<_>>()
    );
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
    let ctx = egui::Context::default();
    let texts = painted(&ctx, ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32, &mut app);
    assert!(
        !texts
            .iter()
            .any(|(text, _, _)| text.contains("47 of 47 added")),
        "fatal rerun claimed a plain finish from a stale record: {:?}",
        texts.iter().map(|t| &t.0).collect::<Vec<_>>()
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
    let ctx = egui::Context::default();
    draw(&mut app, &ctx, 1024.0, 720.0);
    std::thread::sleep(std::time::Duration::from_millis(50));
    draw(&mut app, &ctx, 1024.0, 720.0);
    draw(&mut app, &ctx, 1024.0, 720.0);
    let lines = app.test_rendered_text();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("looked in Desktop, Downloads")),
        "production detection never produced a reachable report: {lines:?}"
    );
}
