extern crate sp2yt;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use eframe::egui::{self, Rect, Vec2};
use sp2yt::model::{
    AddReply, Candidate, CreateReply, Created, Playlist, PlaylistRead, Privacy, Result, Row,
    RunView, Settings, SharedSpotify, SharedYt, SpotifyApi, Store, TransferControl, YtApi,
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
    static SAVE_CALLS: RefCell<usize> = const { RefCell::new(0) };
}
pub(crate) fn save_queue(_text: &str) -> std::io::Result<()> {
    SAVE_CALLS.with(|count| *count.borrow_mut() += 1);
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
    vault: Mutex<std::collections::HashMap<String, String>>,
    set_calls: Mutex<usize>,
}

impl Store for FakeStore {
    fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }
    fn save_settings(&self, settings: &Settings) -> Result<()> {
        *self.settings.lock().unwrap() = settings.clone();
        Ok(())
    }
    fn vault_get(&self, site: &str) -> Option<String> {
        self.vault.lock().unwrap().get(site).cloned()
    }
    fn vault_set(&self, site: &str, cookie: &str, _source: &str) -> Result<()> {
        *self.set_calls.lock().unwrap() += 1;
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
        Ok(Playlist::default())
    }
}

struct FakeEngine;

impl TransferControl for FakeEngine {
    fn start(&self, _url: String, _title: Option<String>, _privacy: Privacy) -> Result<u64> {
        Ok(1)
    }
    fn cancel(&self, _run_id: u64) {}
    fn retry_now(&self, _run_id: u64) {}
    fn snapshot(&self) -> RunView {
        RunView::default()
    }
    fn rows_page(&self, _start: usize, _len: usize) -> Vec<Row> {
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

const SECRET: &str = "supersecretvalue1234567890";

fn export(value: &str) -> String {
    format!(
        "# Netscape HTTP Cookie File\n.music.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\t{value}\n.music.youtube.com\tTRUE\t/\tTRUE\t2147483647\t__Secure-3PAPISID\t{value}\n"
    )
}

fn make_app() -> (ui::App, Arc<FakeStore>) {
    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap(),
    );
    let store = Arc::new(FakeStore::default());
    let store_ref = store.clone();
    let yt: SharedYt = Arc::new(FakeYt);
    let spotify: SharedSpotify = Arc::new(FakeSpotify);
    let engine: Arc<dyn TransferControl> = Arc::new(FakeEngine);
    (
        ui::App::test_app(store, yt, spotify, engine, runtime),
        store_ref,
    )
}

fn draw(app: &mut ui::App) {
    let _ = draw_with_events(app, Vec::new());
}

fn run_frame(app: &mut ui::App, ctx: &egui::Context, events: Vec<egui::Event>, time: f64) {
    let window = Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(760.0, 600.0));
    let input = egui::RawInput {
        screen_rect: Some(window),
        events,
        time: Some(time),
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.test_draw(ctx));
}

fn draw_with_events(app: &mut ui::App, events: Vec<egui::Event>) -> egui::Context {
    let context = egui::Context::default();
    run_frame(app, &context, events, 0.0);
    context
}

fn click_at(app: &mut ui::App, rect: Rect) {
    let context = egui::Context::default();
    run_frame(app, &context, Vec::new(), 0.0);
    let center = rect.center();
    run_frame(
        app,
        &context,
        vec![
            egui::Event::PointerMoved(center),
            egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        0.01,
    );
    run_frame(
        app,
        &context,
        vec![egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        0.02,
    );
}

#[test]
fn paste_box_geometry_is_identical_for_short_and_30kb_pastes() {
    let short = format!("Cookie: SID={}", "a".repeat(18));
    assert_eq!(short.len(), 30);
    let long = format!("{}{}", export(SECRET), "x".repeat(30_000));

    let (short_box, short_sheet) = {
        let mut app = make_app().0;
        app.test_set_paste(&short);
        draw(&mut app);
        (app.regions["paste_box"], app.regions["sheet"])
    };
    let (long_box, long_sheet) = {
        let mut app = make_app().0;
        app.test_set_paste(&long);
        draw(&mut app);
        (app.regions["paste_box"], app.regions["sheet"])
    };

    assert_eq!(short_box.size(), long_box.size());
    assert_eq!(short_box, long_box);
    assert_eq!(short_sheet, long_sheet);
    assert!(
        (96.0..=120.0).contains(&short_box.height()),
        "paste box height out of range: {:?}",
        short_box
    );
    assert!(
        short_box.width() <= 296.0,
        "paste box width: {:?}",
        short_box
    );
}

#[test]
fn ctrl_v_paste_event_lands_text_and_focuses_the_box_without_prior_focus() {
    let text = export(SECRET);
    let mut app = make_app().0;
    app.test_set_sheet(true);
    assert!(!app.test_paste_open());

    let ctx = draw_with_events(&mut app, vec![egui::Event::Paste(text.clone())]);

    assert_eq!(app.test_paste_text(), text);
    assert!(app.test_paste_open());
    assert!(app.regions.contains_key("paste_box"));
    assert!(
        ctx.memory(|m| m.has_focus(egui::Id::new("paste_box_text"))),
        "the editor did not take focus on the first paste"
    );
    assert_eq!(
        app.test_paste_text().matches(SECRET).count(),
        2,
        "the paste event was applied twice"
    );
    for line in app.test_rendered_text() {
        assert!(!line.contains(SECRET), "rendered leaked: {line}");
    }

    let mut closed = make_app().0;
    let _ = draw_with_events(&mut closed, vec![egui::Event::Paste(text)]);
    assert_eq!(closed.test_paste_text(), "");
    assert!(!closed.test_paste_open());
}

#[test]
fn paste_from_clipboard_button_sets_raw_text_without_a_parse_gate() {
    let raw = "not a cookie export at all: @@@".to_owned();
    let (mut app, store) = make_app();
    app.test_set_sheet(true);
    app.test_set_paste("");
    draw(&mut app);
    let button = app.regions["paste_clipboard_button"];
    app.test_set_clipboard(Some(raw.clone()));

    click_at(&mut app, button);

    assert_eq!(app.test_paste_text(), raw);
    assert!(app.test_paste_open());
    assert_eq!(
        *store.set_calls.lock().unwrap(),
        0,
        "button must not adopt anything"
    );
    draw(&mut app);
    assert!(
        app.test_paste_error().is_some(),
        "unparsable text must be named"
    );
}

#[test]
fn busy_clipboard_reports_a_specific_notice() {
    let (mut app, _) = make_app();
    app.test_set_sheet(true);
    app.test_set_paste("");
    draw(&mut app);
    let button = app.regions["paste_clipboard_button"];
    app.test_set_clipboard(None);

    click_at(&mut app, button);

    assert_eq!(
        app.test_notice().as_deref(),
        Some(
            "Clipboard is busy or empty — copy the cookie again, then click Paste from clipboard."
        )
    );
}

#[test]
fn unparsable_paste_shows_a_failure_line_and_disables_use() {
    let mut app = make_app().0;
    app.test_set_paste("this is not a cookie export");
    draw(&mut app);

    assert!(!app.test_use_pasted_enabled());
    let expected = ui::logic::error_sentence(
        sp2yt::model::ErrKind::Parse,
        "no cookie pairs in the pasted text",
    );
    assert_eq!(app.test_paste_error().as_deref(), Some(expected.as_str()));
    assert!(
        app.test_rendered_text()
            .iter()
            .any(|line| line == &expected),
        "failure line was not rendered"
    );

    let mut valid = make_app().0;
    valid.test_set_paste(&export(SECRET));
    draw(&mut valid);
    assert!(valid.test_use_pasted_enabled());
    assert!(valid.test_paste_error().is_none());
}

#[test]
fn a_pasted_value_is_never_rendered() {
    let text = export(SECRET);
    let mut app = make_app().0;
    app.test_set_paste(&text);
    draw(&mut app);

    let summary = ui::logic::cookie_summary(&text);
    let lines = summary.lines();
    assert!(lines.iter().any(|line| line.contains(".music.youtube.com")));
    assert!(lines.iter().any(|line| line.contains("SAPISID=…7890")));
    assert_eq!(summary.auth_names(), vec!["SAPISID", "__Secure-3PAPISID"]);

    for line in &lines {
        assert!(!line.contains(SECRET), "summary leaked: {line}");
    }
    assert!(!ui::logic::connection_banner(&summary).contains(SECRET));
    assert!(!ui::logic::offer_line(&summary).contains(SECRET));
    for rendered in app.test_rendered_text() {
        assert!(!rendered.contains(SECRET), "rendered leaked: {rendered}");
    }
}

#[test]
fn clipboard_offer_dedupes_supersedes_and_never_applies_when_saved() {
    let first = export("aaaaaaaaaaaaaaaaaaaaaaaaaa");
    let newer = export("bbbbbbbbbbbbbbbbbbbbbbbbbb");
    let (mut app, store) = make_app();
    app.test_set_saved_cookie(&first);
    app.test_set_sheet(true);

    app.test_set_clipboard(Some(first.clone()));
    app.test_poll_clipboard();
    let offer = app
        .test_pending_offer()
        .expect("first export should be offered");
    assert_eq!(offer.summary.cookies, 2);
    let first_hash = offer.hash.clone();

    app.test_set_clipboard(Some(first.clone()));
    app.test_poll_clipboard();
    assert_eq!(app.test_pending_offer().unwrap().hash, first_hash);
    assert!(ui::logic::make_offer(Some(&first_hash), Some(&first), "clipboard").is_none());

    app.test_set_clipboard(Some(newer.clone()));
    app.test_poll_clipboard();
    let replaced = app
        .test_pending_offer()
        .expect("newer export should replace");
    assert_ne!(replaced.hash, first_hash);
    assert_eq!(replaced.summary.cookies, 2);
    let offers: Vec<String> = app
        .test_rendered_text()
        .into_iter()
        .filter(|line| line.starts_with("Cookie export on the clipboard:"))
        .collect();
    assert_eq!(offers.len(), 1, "offers stacked instead of superseding");

    assert_eq!(
        *store.set_calls.lock().unwrap(),
        0,
        "a saved cookie must not be silently replaced"
    );
    assert!(!app
        .test_notice()
        .map(|note| note.contains("adopted"))
        .unwrap_or(false));
}

#[test]
fn auto_apply_reports_adoption_with_undo_and_latches_the_chip() {
    let text = export(SECRET);
    let (mut app, store) = make_app();
    app.test_set_sheet(true);
    app.test_set_clipboard(Some(text));
    app.test_poll_clipboard();

    assert!(app
        .test_notice()
        .unwrap()
        .contains("adopted from the clipboard"));
    assert_eq!(
        app.test_banner().as_deref(),
        Some("Connected — 2 cookies, .music.youtube.com, SAPISID")
    );
    assert_eq!(*store.set_calls.lock().unwrap(), 1);

    std::thread::sleep(Duration::from_millis(40));
    draw(&mut app);
    assert!(app.test_connected(), "cookie did not latch after the check");
    let (label, tone) = app.test_chip();
    assert_eq!(label, "Connected");
    assert_eq!(format!("{tone:?}"), "Accent");
    let rendered = app.test_rendered_text();
    assert!(rendered.iter().any(|line| line == "Connected"));
    assert!(rendered.iter().any(|line| line.contains("checked")));
    assert!(!rendered.iter().any(|line| line.contains(SECRET)));
}

#[test]
fn a_fresh_state_starts_with_an_empty_add_field_and_demo_is_not_persisted() {
    let mut app = make_app().0;
    assert_eq!(app.test_add_text(), "");
    app.test_add("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M");
    assert_eq!(app.test_add_text(), "");

    SAVE_CALLS.with(|count| *count.borrow_mut() = 0);
    app.test_seed_demo("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5N");
    assert_eq!(SAVE_CALLS.with(|count| *count.borrow()), 0);
    assert_eq!(app.test_add_text(), "");
}

#[test]
fn empty_auto_connect_scan_names_what_it_searched() {
    assert_eq!(
        ui::logic::scan_report("/cookies", false),
        "looked in Desktop, Downloads and /cookies: no cookie export found"
    );
    assert_eq!(
        ui::logic::scan_report("  ", false),
        "looked in Desktop, Downloads and no watch folder set: no cookie export found"
    );
    assert_eq!(
        ui::logic::scan_report("/cookies", true),
        "looked in Desktop, Downloads and /cookies"
    );
}
