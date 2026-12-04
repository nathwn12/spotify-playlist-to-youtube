extern crate sp2yt;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use eframe::egui::{self, epaint::Shape, Rect, Vec2};
use sp2yt::model::{
    AddReply, Candidate, Counts, CreateReply, Created, Playlist, PlaylistRead, Privacy, Result,
    Row, RunView, Settings, SharedSpotify, SharedStore, SharedYt, SpotifyApi, Store,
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
pub(crate) fn save_queue(_text: &str) -> std::io::Result<()> {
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
struct FakeStore;

impl Store for FakeStore {
    fn settings(&self) -> Settings {
        Settings::default()
    }
    fn save_settings(&self, _s: &Settings) -> Result<()> {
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
    fn created_load(&self, _spotify_id: &str) -> Option<Created> {
        None
    }
    fn created_save(&self, _c: &Created) -> Result<()> {
        Ok(())
    }
    fn created_clear(&self, _spotify_id: &str) -> Result<()> {
        Ok(())
    }
    fn search_cache_get(&self, _key: &str) -> Option<Vec<Candidate>> {
        None
    }
    fn search_cache_put(&self, _key: &str, _cands: &[Candidate]) -> Result<()> {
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
        _video_ids: &[String],
    ) -> Result<CreateReply> {
        Ok(CreateReply::default())
    }
    async fn add_one(&self, _playlist_id: &str, _video_id: &str) -> Result<AddReply> {
        Ok(AddReply::Added)
    }
    async fn read_playlist(&self, _playlist_id: &str) -> Result<PlaylistRead> {
        Ok(PlaylistRead::default())
    }
    async fn set_cover(&self, _playlist_id: &str, _cover_url: &str) -> Result<()> {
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

struct FakeEngine {
    view: Mutex<RunView>,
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
    fn rows_page(&self, _start: usize, _len: usize) -> Vec<Row> {
        Vec::new()
    }
    fn row_count(&self) -> usize {
        0
    }
    fn rows_version(&self) -> u64 {
        1
    }
    fn reset(&self) -> Result<()> {
        Ok(())
    }
}

const DEST_URL: &str = "https://music.youtube.com/playlist?list=PL_DEST_070";
const DEST_ID: &str = "PL_DEST_070";

fn runtime() -> Arc<tokio::runtime::Runtime> {
    Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    )
}

fn live_view(url: &str, done: usize, total: usize) -> RunView {
    RunView {
        run_id: 1,
        live: true,
        phase: "adding".to_owned(),
        playlist_id: DEST_ID.to_owned(),
        playlist_url: url.to_owned(),
        total,
        done,
        counts: Counts {
            added: done,
            skipped: 3,
            ..Counts::default()
        },
        ..RunView::default()
    }
}

fn draw(app: &mut ui::App, ctx: &egui::Context) -> Vec<String> {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            Vec2::new(1024.0, 720.0),
        )),
        ..Default::default()
    };
    let output = ctx.run(input, |ctx| app.test_draw(ctx));
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

fn app_for(view: RunView) -> ui::App {
    let engine: Arc<dyn TransferControl> = Arc::new(FakeEngine {
        view: Mutex::new(view),
    });
    let mut app = ui::App::test_app_with_start(
        Arc::new(FakeStore),
        Arc::new(FakeYt),
        Arc::new(FakeSpotify),
        engine,
        runtime(),
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_seed_queue(1);
    app.test_set_running(0);
    app
}

#[test]
fn empty_view_renders_no_destination() {
    let mut view = live_view("", 0, 10);
    view.playlist_id.clear();
    let destination = ui::logic::destination(&view);
    assert!(
        destination.label.is_empty(),
        "empty view had a label: {destination:?}"
    );
    assert!(
        destination.link.is_empty(),
        "empty view had a link: {destination:?}"
    );

    let texts = draw(&mut app_for(view), &egui::Context::default());
    assert!(
        !texts.iter().any(|text| text.contains("Destination:")),
        "empty view still rendered a destination: {texts:?}"
    );
}

#[test]
fn url_is_preferred_and_rendered_as_a_destination_link() {
    let view = live_view(DEST_URL, 5, 10);
    let destination = ui::logic::destination(&view);
    assert_eq!(destination.label, DEST_URL);
    assert_eq!(destination.link, DEST_URL);

    let texts = draw(&mut app_for(view), &egui::Context::default());
    let line = format!("Destination: {DEST_URL}");
    assert!(
        texts.iter().any(|text| text.contains(&line)),
        "destination link was not painted: {texts:?}"
    );
}

#[test]
fn mid_run_live_view_shows_destination_and_early_progress() {
    let view = live_view(DEST_URL, 42, 100);
    let texts = draw(&mut app_for(view), &egui::Context::default());
    assert!(
        texts
            .iter()
            .any(|text| text.contains(&format!("Destination: {DEST_URL}"))),
        "live destination was not painted: {texts:?}"
    );
    assert!(
        texts.iter().any(|text| text.contains("42 of 100, 42%")),
        "early progress was not painted: {texts:?}"
    );
    assert!(
        texts.iter().any(|text| text.contains("42 added")),
        "early counts were not painted: {texts:?}"
    );
}

#[test]
fn completed_view_renders_summary() {
    let mut view = live_view(DEST_URL, 100, 100);
    view.live = false;
    view.summary = "added 100 · 0 need a look · 0 skipped · of 100 rows read".to_owned();
    let texts = draw(&mut app_for(view), &egui::Context::default());
    assert!(
        texts
            .iter()
            .any(|text| text.contains("added 100 · 0 need a look · 0 skipped · of 100 rows read")),
        "completion summary was not painted: {texts:?}"
    );
}
