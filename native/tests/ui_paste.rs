extern crate sp2yt;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use eframe::egui::{self, Rect, Vec2};
use sp2yt::model::{
    AddReply, AppError, Candidate, CreateReply, Created, Playlist, PlaylistRead, Privacy, Result,
    Row, RunView, Settings, SharedSpotify, SharedYt, SpotifyApi, Store, TransferControl, YtApi,
};

pub use sp2yt::{engine, matching, model, spotify, store, youtube};

pub(crate) fn log_line(_line: &str) {}
pub(crate) fn open_url(_url: &str) {}
pub(crate) fn read_text_file(path: &Path) -> std::io::Result<String> {
    if path.to_string_lossy().contains("missing-cookies") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "file not found",
        ));
    }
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

struct FakeSpotify {
    fetches: Arc<AtomicUsize>,
    fail: Arc<AtomicBool>,
}

#[async_trait]
impl SpotifyApi for FakeSpotify {
    async fn fetch_playlist(&self, _url: &str) -> Result<Playlist> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err(AppError::user("offline"));
        }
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

fn export_at(value: &str, expiry: i64) -> String {
    format!(
        "# Netscape HTTP Cookie File\n.music.youtube.com\tTRUE\t/\tTRUE\t{expiry}\tSAPISID\t{value}\n.music.youtube.com\tTRUE\t/\tTRUE\t{expiry}\t__Secure-3PAPISID\t{value}\n"
    )
}

fn export(value: &str) -> String {
    export_at(value, 2_147_483_647)
}

fn make_app_tracked() -> (ui::App, Arc<FakeStore>, Arc<AtomicUsize>, Arc<AtomicBool>) {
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
    let fetches = Arc::new(AtomicUsize::new(0));
    let fail = Arc::new(AtomicBool::new(false));
    let spotify = Arc::new(FakeSpotify {
        fetches: fetches.clone(),
        fail: fail.clone(),
    });
    let engine: Arc<dyn TransferControl> = Arc::new(FakeEngine);
    (
        ui::App::test_app(store, yt, spotify, engine, runtime),
        store_ref,
        fetches,
        fail,
    )
}

fn make_app() -> (ui::App, Arc<FakeStore>) {
    let (app, store, _, _) = make_app_tracked();
    (app, store)
}

fn draw(app: &mut ui::App) {
    let window = Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(760.0, 600.0));
    let input = egui::RawInput {
        screen_rect: Some(window),
        ..Default::default()
    };
    let context = egui::Context::default();
    let _ = context.run(input, |ctx| app.test_draw(ctx));
}

const LINK_A: &str = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M";
const LINK_B: &str = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5N";
const ID_A: &str = "37i9dQZF1DXcBWIGoYBM5M";

fn draw_with_events(app: &mut ui::App, ctx: &egui::Context, events: Vec<egui::Event>) {
    let window = Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(760.0, 600.0));
    let input = egui::RawInput {
        screen_rect: Some(window),
        events,
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.test_draw(ctx));
}

fn paste(text: &str) -> egui::Event {
    egui::Event::Paste(text.to_owned())
}

fn ctrl_v() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::V,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            ctrl: true,
            ..Default::default()
        },
    }
}

fn key_press(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn settle() {
    std::thread::sleep(Duration::from_millis(80));
}

fn candidate(source: &str, value: &str, mtime: i64) -> ui::logic::CookieCandidate {
    ui::logic::CookieCandidate {
        source: source.to_owned(),
        raw: export(value),
        mtime,
        expires_at: 0,
    }
}

fn detected(source: &str, value: &str, mtime: i64) -> sp2yt::store::DetectedCookie {
    sp2yt::store::DetectedCookie {
        site: "yt".to_owned(),
        name: "cookies.txt".to_owned(),
        path: PathBuf::from(source).join("cookies.txt"),
        raw: export(value),
        source: source.to_owned(),
        mtime,
        expires_at: 0,
        len: 0,
        has_sapisid: true,
        has_secure_3psid: true,
    }
}

fn contrast(foreground: egui::Color32, background: egui::Color32) -> f32 {
    let luminance = |c: egui::Color32| {
        let channel = |v: u8| {
            let value = v as f32 / 255.0;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    };
    let a = luminance(foreground);
    let b = luminance(background);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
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
fn ctrl_v_anywhere_with_a_spotify_link_adds_it_to_the_queue() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    draw_with_events(&mut app, &ctx, vec![paste(LINK_A)]);
    assert_eq!(app.test_queue_len(), 1, "a blind paste must queue the link");
    assert_eq!(app.test_queue_id(0), ID_A);
    assert_eq!(
        app.test_add_text(),
        "",
        "the link must not linger in the field"
    );
}

#[test]
fn pasting_the_same_link_twice_queues_it_once() {
    let (mut app, _, fetches, _) = make_app_tracked();
    let ctx = egui::Context::default();
    draw_with_events(&mut app, &ctx, vec![paste(LINK_A)]);
    draw_with_events(
        &mut app,
        &ctx,
        vec![paste(&format!("spotify:playlist:{ID_A}?si=abc"))],
    );
    assert_eq!(app.test_queue_len(), 1, "a blind paste must queue the link");
    assert!(app
        .test_notice()
        .as_deref()
        .unwrap_or("")
        .contains("Already queued"));
    settle();
    draw_with_events(&mut app, &ctx, vec![]);
    assert_eq!(fetches.load(Ordering::SeqCst), 1, "a duplicate reloaded");
}

#[test]
fn pasting_a_different_link_queues_a_second_item() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    draw_with_events(&mut app, &ctx, vec![paste(LINK_A)]);
    draw_with_events(&mut app, &ctx, vec![paste(LINK_B)]);
    assert_eq!(
        app.test_queue_ids(),
        vec![ID_A.to_owned(), "37i9dQZF1DXcBWIGoYBM5N".to_owned()]
    );
}

#[test]
fn ctrl_v_with_a_cookie_adopts_it_and_never_overwrites_a_saved_one() {
    let (mut app, store) = make_app();
    let ctx = egui::Context::default();
    app.test_set_clipboard(Some(export("aaaaaaaaaaaaaaaaaaaaaaaaaa")));
    draw_with_events(&mut app, &ctx, vec![ctrl_v()]);
    assert_eq!(
        *store.set_calls.lock().unwrap(),
        1,
        "the cookie was not adopted"
    );
    assert!(app
        .test_notice()
        .as_deref()
        .unwrap_or("")
        .contains("adopted from the clipboard"));

    app.test_set_clipboard(Some(export("bbbbbbbbbbbbbbbbbbbbbbbbbb")));
    draw_with_events(&mut app, &ctx, vec![ctrl_v()]);
    assert_eq!(
        *store.set_calls.lock().unwrap(),
        1,
        "a saved cookie was overwritten"
    );
    assert_eq!(
        app.test_notice().as_deref().unwrap_or(""),
        ui::logic::MSG_ALREADY_SAVED
    );
}

#[test]
fn ctrl_v_with_other_text_explains_what_was_expected() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    draw_with_events(&mut app, &ctx, vec![paste("just some words")]);
    assert_eq!(
        app.test_notice().as_deref().unwrap_or(""),
        ui::logic::MSG_NOT_SPOTIFY
    );

    let (mut focused, _) = make_app();
    let focused_ctx = egui::Context::default();
    focused.test_focus_add();
    draw_with_events(&mut focused, &focused_ctx, vec![]);
    draw_with_events(&mut focused, &focused_ctx, vec![paste("typed words")]);
    assert_eq!(focused.test_add_text(), "typed words");
}

#[test]
fn privacy_selection_is_visually_distinguishable() {
    let (app, _) = make_app();
    let selected = app.test_privacy_choice(Privacy::Private);
    let unselected = app.test_privacy_choice(Privacy::Public);
    assert_eq!(selected.fill, egui::Color32::from_rgb(0xD8, 0xB2, 0x6A));
    assert_eq!(selected.ink, egui::Color32::from_rgb(0x10, 0x11, 0x14));
    assert!(selected.label.starts_with('✓'));
    assert_eq!(unselected.fill, egui::Color32::from_rgb(0x1C, 0x1F, 0x24));
    assert!(!unselected.label.contains('✓'));
    assert!(
        contrast(selected.ink, selected.fill) >= 4.5,
        "dark ink on the accent must be readable"
    );
    assert!(
        contrast(egui::Color32::from_rgb(0xE9, 0xEA, 0xEC), selected.fill) < 2.0,
        "light ink on the accent is unreadable"
    );

    let (mut drawn, _) = make_app();
    drawn.test_set_sheet(true);
    draw(&mut drawn);
    assert!(
        drawn
            .test_rendered_text()
            .iter()
            .any(|line| line == "✓ Private"),
        "the selected choice needs a check glyph on screen"
    );
}

#[test]
fn enter_in_the_link_field_adds_and_escape_closes_the_sheet() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    app.test_set_sheet(true);
    app.test_focus_add();
    draw_with_events(&mut app, &ctx, vec![]);
    draw_with_events(&mut app, &ctx, vec![egui::Event::Text(LINK_A.to_owned())]);
    assert_eq!(app.test_add_text(), LINK_A);
    draw_with_events(&mut app, &ctx, vec![key_press(egui::Key::Enter)]);
    assert_eq!(app.test_queue_len(), 1, "Enter must commit the link");
    assert_eq!(app.test_add_text(), "");
    draw_with_events(&mut app, &ctx, vec![key_press(egui::Key::Escape)]);
    assert!(!app.test_sheet_open(), "Esc must close the sheet");
}

#[test]
fn a_saved_cookie_is_never_overwritten_by_detection() {
    let (mut app, store) = make_app();
    let saved = export("aaaaaaaaaaaaaaaaaaaaaaaaaa");
    app.test_set_saved_cookie(&saved);
    app.test_set_clipboard(Some(export("bbbbbbbbbbbbbbbbbbbbbbbbbb")));
    app.test_poll_clipboard();
    app.test_detect_candidates(vec![candidate(
        "Desktop",
        "cccccccccccccccccccccccccc",
        200,
    )]);
    draw(&mut app);
    assert_eq!(
        *store.set_calls.lock().unwrap(),
        0,
        "detection overwrote a saved cookie"
    );
    assert_eq!(
        app.test_notice().as_deref().unwrap_or(""),
        ui::logic::MSG_ALREADY_SAVED
    );
}

#[test]
fn ctrl_v_lands_in_the_link_field_when_nothing_else_claims_it() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    app.test_focus_add();
    draw_with_events(&mut app, &ctx, vec![]);
    app.test_set_clipboard(Some("typed words".to_owned()));
    draw_with_events(&mut app, &ctx, vec![ctrl_v()]);
    assert_eq!(app.test_add_text(), "typed words");
    assert_eq!(app.test_queue_len(), 0);
}

#[test]
fn multi_paste_adds_each_unique_link() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    let third = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5P";
    let text = format!("{LINK_A}\n{LINK_B}, {third}");
    draw_with_events(&mut app, &ctx, vec![paste(&text)]);
    assert_eq!(
        app.test_queue_len(),
        3,
        "one paste must queue every unique link"
    );
    assert_eq!(
        app.test_queue_ids(),
        vec![
            ID_A.to_owned(),
            "37i9dQZF1DXcBWIGoYBM5N".to_owned(),
            "37i9dQZF1DXcBWIGoYBM5P".to_owned()
        ]
    );
}

#[test]
fn duplicate_heavy_paste_adds_once_with_the_skip_count() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    let text = format!(
        "{LINK_A}\nspotify:playlist:{ID_A}?si=abc\n{LINK_A}\nhttps://open.spotify.com/intl-de/playlist/{ID_A}/?si=2"
    );
    draw_with_events(&mut app, &ctx, vec![paste(&text)]);
    assert_eq!(app.test_queue_len(), 1);
    assert_eq!(app.test_queue_id(0), ID_A);
    assert_eq!(
        app.test_notice().as_deref().unwrap_or(""),
        ui::logic::already_queued_line(3)
    );
}

#[test]
fn newest_wins_among_two_detected_exports() {
    let (mut app, store) = make_app();
    app.test_set_clipboard(None);
    app.test_detect_candidates(vec![
        candidate("Downloads", "aaaaaaaaaaaaaaaaaaaaaaaaaa", 100),
        candidate("Desktop", "bbbbbbbbbbbbbbbbbbbbbbbbbb", 200),
    ]);
    draw(&mut app);
    assert_eq!(*store.set_calls.lock().unwrap(), 1);
    assert!(app
        .test_notice()
        .as_deref()
        .unwrap_or("")
        .starts_with("Newest cookie from Desktop · checked "));
}

#[test]
fn stale_saved_cookie_is_demoted_and_replaced_by_a_newer_valid_one() {
    let (mut app, store) = make_app();
    app.test_set_clipboard(None);
    let old = export("aaaaaaaaaaaaaaaaaaaaaaaaaa");
    app.test_set_saved_cookie_file(&old, "cookies.txt", PathBuf::from("cookies.txt"));
    app.test_detect_candidates(vec![candidate(
        "Desktop",
        "bbbbbbbbbbbbbbbbbbbbbbbbbb",
        200,
    )]);
    app.test_cookie_fail("expired");
    draw(&mut app);
    assert_eq!(app.test_chip().0, "Cookie expired");
    assert!(app
        .test_rendered_text()
        .iter()
        .any(|line| line == ui::logic::MSG_COOKIE_EXPIRED));
    assert_eq!(
        *store.set_calls.lock().unwrap(),
        1,
        "newer cookie not adopted"
    );
    assert!(app
        .test_notice()
        .as_deref()
        .unwrap_or("")
        .starts_with("Newest cookie from Desktop"));
}

#[test]
fn mixed_cookie_and_link_paste_performs_both() {
    let (mut app, store) = make_app();
    let ctx = egui::Context::default();
    let text = format!("{}\n{}", export(SECRET), LINK_A);
    draw_with_events(&mut app, &ctx, vec![paste(&text)]);
    assert_eq!(*store.set_calls.lock().unwrap(), 1);
    assert_eq!(app.test_queue_len(), 1);
    let rendered = app.test_rendered_text();
    assert!(rendered.iter().any(|line| line.contains("adopted")));
    assert!(
        rendered
            .iter()
            .any(|line| line.contains("Cookie already saved")
                || line.to_ascii_lowercase().contains("queued")),
        "the mixed paste needs two visible lines"
    );
}

#[test]
fn new_user_strings_use_plain_language() {
    let banned = ["latch", "vault", "affordance", "dedupe", "canonical"];
    for line in ui::logic::user_strings() {
        let lower = line.to_ascii_lowercase();
        for word in banned {
            assert!(!lower.contains(word), "{line:?} exposes {word:?}");
        }
    }
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    draw_with_events(&mut app, &ctx, vec![paste("nonsense")]);
    let first = app.test_rendered_text();
    assert!(
        first.iter().any(|line| line == ui::logic::MSG_NOT_SPOTIFY),
        "the expected kind must be named on screen"
    );
    draw_with_events(&mut app, &ctx, vec![paste(LINK_A)]);
    app.test_set_clipboard(None);
    draw_with_events(&mut app, &ctx, vec![ctrl_v()]);
    let rendered = app.test_rendered_text();
    assert!(
        rendered
            .iter()
            .any(|line| line == ui::logic::MSG_CLIPBOARD_EMPTY),
        "an empty clipboard must be named on screen"
    );
    for line in &rendered {
        if line.starts_with("from vault · checked") {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        for word in banned {
            assert!(
                !lower.contains(word),
                "rendered line {line:?} exposes {word:?}"
            );
        }
    }
}

#[test]
fn cookie_file_appearing_while_running_is_adopted_with_one_line() {
    let (mut app, store) = make_app();
    app.test_set_clipboard(None);
    app.test_detect(
        Some(detected("Desktop", "aaaaaaaaaaaaaaaaaaaaaaaaaa", 100)),
        "looked in Desktop",
    );
    draw(&mut app);
    assert_eq!(*store.set_calls.lock().unwrap(), 1);
    assert!(app
        .test_notice()
        .as_deref()
        .unwrap_or("")
        .starts_with("Newest cookie from Desktop · checked "));
}

#[test]
fn deleted_cookie_file_falls_back_to_not_connected() {
    let (mut app, _) = make_app();
    let saved = export("aaaaaaaaaaaaaaaaaaaaaaaaaa");
    app.test_set_saved_cookie_file(&saved, "cookies.txt", PathBuf::from("missing-cookie.txt"));
    app.test_detect(None, "looked in Desktop, Downloads");
    draw(&mut app);
    assert_eq!(app.test_chip().0, "Not connected");
    assert_eq!(
        app.test_notice().as_deref().unwrap_or(""),
        ui::logic::MSG_COOKIE_GONE
    );
}

#[test]
fn paste_during_transfer_queues_a_pending_item_without_touching_the_run() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    draw_with_events(&mut app, &ctx, vec![paste(LINK_A)]);
    app.test_set_running(0);
    draw_with_events(&mut app, &ctx, vec![paste(LINK_B)]);
    assert_eq!(app.test_queue_len(), 2);
    assert_eq!(app.test_queue_id(1), "37i9dQZF1DXcBWIGoYBM5N");
    assert_eq!(app.test_queue_status(1), ui::logic::QueueStatus::Queued);
    assert!(app.test_queue_running(), "the transfer must keep running");
    assert_eq!(app.test_active_index(), Some(0));
    assert_eq!(app.test_queue_status(0), ui::logic::QueueStatus::Reading);
}

#[test]
fn paste_of_a_finished_playlist_says_it_is_done() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    draw_with_events(&mut app, &ctx, vec![paste(LINK_A)]);
    app.test_mark_done(0);
    draw_with_events(&mut app, &ctx, vec![paste(LINK_A)]);
    assert_eq!(app.test_queue_len(), 1);
    assert_eq!(
        app.test_notice().as_deref().unwrap_or(""),
        ui::logic::MSG_ALREADY_DONE
    );
}

#[test]
fn offline_spotify_read_keeps_the_item_queued() {
    let (mut app, _, _, fail) = make_app_tracked();
    fail.store(true, Ordering::SeqCst);
    let ctx = egui::Context::default();
    draw_with_events(&mut app, &ctx, vec![paste(LINK_A)]);
    settle();
    draw_with_events(&mut app, &ctx, vec![]);
    assert_eq!(
        app.test_queue_len(),
        1,
        "a failed read must not drop the row"
    );
    assert_eq!(app.test_queue_status(0), ui::logic::QueueStatus::Queued);
    assert_eq!(app.test_queue_summary(0), ui::logic::MSG_SPOTIFY_OFFLINE);
    assert!(!app.test_queue_ready(0));
}

#[test]
fn empty_clipboard_ctrl_v_says_the_clipboard_is_empty() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    app.test_set_clipboard(None);
    draw_with_events(&mut app, &ctx, vec![ctrl_v()]);
    assert_eq!(
        app.test_notice().as_deref().unwrap_or(""),
        ui::logic::MSG_CLIPBOARD_EMPTY
    );
}

#[test]
fn image_only_clipboard_names_what_was_expected() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    app.test_set_clipboard(None);
    app.test_set_clipboard_image(true);
    draw_with_events(&mut app, &ctx, vec![ctrl_v()]);
    assert_eq!(
        app.test_notice().as_deref().unwrap_or(""),
        ui::logic::MSG_CLIPBOARD_NO_TEXT
    );
}

#[test]
fn a_rejected_cookie_file_names_its_cause_and_next_step_in_the_failure_colour() {
    let (mut app, _) = make_app();
    app.test_connect_bad_file(PathBuf::from("missing-cookies.txt"));
    let note = app.test_notice().unwrap_or_default();
    assert!(note.contains("Could not read cookie file"), "{note:?}");
    assert!(
        note.to_ascii_lowercase()
            .contains("choose a newer cookie export"),
        "{note:?}"
    );
    assert!(
        app.test_notice_failed(),
        "the line must use the failure colour"
    );
}

#[test]
fn track_links_are_named_instead_of_queued() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    draw_with_events(
        &mut app,
        &ctx,
        vec![paste(
            "https://open.spotify.com/track/37i9dQZF1DXcBWIGoYBM5M",
        )],
    );
    assert_eq!(app.test_queue_len(), 0);
    assert_eq!(
        app.test_notice().as_deref().unwrap_or(""),
        ui::logic::MSG_TRACK_LINK
    );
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

#[test]
fn pasting_a_fresh_cookie_replaces_an_expired_saved_one() {
    let (mut app, store) = make_app();
    let ctx = egui::Context::default();
    app.test_set_saved_cookie(&export("aaaaaaaaaaaaaaaaaaaaaaaaaa"));
    app.test_cookie_fail("cookie expired");
    settle();
    draw_with_events(&mut app, &ctx, vec![]);
    assert!(
        app.test_notice()
            .unwrap_or_default()
            .to_lowercase()
            .contains("expired"),
        "the saved cookie must first be known as expired"
    );

    draw_with_events(
        &mut app,
        &ctx,
        vec![paste(&export("bbbbbbbbbbbbbbbbbbbbbbbbbb"))],
    );
    assert_eq!(
        *store.set_calls.lock().unwrap(),
        1,
        "a fresh export was refused while an expired cookie was saved"
    );
    let notice = app.test_notice().unwrap_or_default();
    assert!(notice.to_lowercase().contains("expired"), "{notice}");
    assert!(notice.to_lowercase().contains("replaced"), "{notice}");
    assert!(notice.to_lowercase().contains("try"), "{notice}");
}

#[test]
fn an_older_pasted_cookie_never_replaces_a_working_one() {
    let (mut app, store) = make_app();
    let ctx = egui::Context::default();
    let saved = export_at("aaaaaaaaaaaaaaaaaaaaaaaaaa", 2_147_483_647);
    app.test_set_saved_cookie_file(&saved, "Desktop", PathBuf::from("cookies.txt"));
    let older = export_at("bbbbbbbbbbbbbbbbbbbbbbbbbb", 1_900_000_000);
    draw_with_events(&mut app, &ctx, vec![paste(&older)]);
    assert_eq!(
        *store.set_calls.lock().unwrap(),
        0,
        "an older export overwrote a working cookie"
    );
    let notice = app.test_notice().unwrap_or_default();
    assert!(notice.to_lowercase().contains("older"), "{notice}");
    assert!(notice.to_lowercase().contains("fresh"), "{notice}");
}

#[test]
fn ctrl_v_lands_in_the_watch_folder_field_and_a_link_still_queues() {
    let (mut app, _) = make_app();
    let ctx = egui::Context::default();
    app.test_set_sheet(true);
    draw_with_events(&mut app, &ctx, vec![]);
    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("watch-folder")));

    let folder = r"C:\Users\nathan\Cookies";
    app.test_set_clipboard(Some(folder.to_owned()));
    draw_with_events(&mut app, &ctx, vec![ctrl_v()]);
    assert_eq!(
        app.test_watch_folder(),
        folder,
        "the watch folder field did not receive the pasted path"
    );
    assert_eq!(app.test_queue_len(), 0, "a folder path is not a playlist");

    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("watch-folder")));
    app.test_set_clipboard(Some(LINK_A.to_owned()));
    draw_with_events(&mut app, &ctx, vec![ctrl_v()]);
    assert_eq!(
        app.test_queue_len(),
        1,
        "a link must still queue while a text field is focused"
    );
    assert_eq!(
        app.test_watch_folder(),
        folder,
        "the link must not overwrite the folder path"
    );
}

#[test]
fn a_single_space_flattened_row_is_classified_as_a_cookie() {
    let row = ".music.youtube.com TRUE / TRUE 2147483647 SAPISID flattenedvalue1234567890";
    assert!(
        ui::logic::is_cookie_export(row),
        "the paste sniff must agree with the store parser"
    );
    let (mut app, store) = make_app();
    let ctx = egui::Context::default();
    draw_with_events(&mut app, &ctx, vec![paste(row)]);
    assert_eq!(
        *store.set_calls.lock().unwrap(),
        1,
        "a single flattened row was not adopted"
    );
}

#[test]
fn a_corrupt_database_names_the_file_and_offers_retry() {
    let dir = std::env::temp_dir().join(format!(
        "sp2yt-corrupt-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("native.db"), vec![b'x'; 512]).unwrap();
    let error = match sp2yt::store::SqliteStore::open_in(&dir) {
        Ok(_) => panic!("corrupt database was accepted"),
        Err(error) => error,
    };
    let _ = std::fs::remove_dir_all(&dir);

    let mut screen = ui::test_store_error(error);
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            Vec2::new(760.0, 600.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| screen.test_draw(ctx));

    let message = screen.test_message();
    let lower = message.to_lowercase();
    assert!(lower.contains("native.db"), "{message}");
    assert!(lower.contains("saved cookies"), "{message}");
    assert!(
        lower.contains("back up") || lower.contains("rename"),
        "{message} does not say what to do with the file"
    );
    assert!(
        screen.test_buttons().iter().any(|button| button == "retry"),
        "no Retry button: {:?}",
        screen.test_buttons()
    );
}

#[test]
fn a_permission_error_keeps_the_writable_hint() {
    let error = AppError::unknown("store directory: Access is denied. (os error 5)");
    let screen = ui::test_store_error(error);
    let message = screen.test_message();
    assert!(
        message.contains("%APPDATA% is writable"),
        "a permission failure still needs the permission hint: {message}"
    );
    assert!(
        !message.to_lowercase().contains("back up"),
        "a permission failure is not corruption: {message}"
    );
}
