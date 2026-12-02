extern crate sp2yt;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use eframe::egui::{self, Rect, Vec2};
use sp2yt::model::{
    AddReply, AppError, Candidate, CreateReply, Created, Playlist, PlaylistRead, Privacy, Result,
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
struct FakeStore {
    settings: Mutex<Settings>,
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

struct FakeSpotify;

#[async_trait]
impl SpotifyApi for FakeSpotify {
    async fn fetch_playlist(&self, _url: &str) -> Result<Playlist> {
        let mut playlist = Playlist::default();
        playlist.total = 12;
        playlist.name = "Layout fixture".to_owned();
        for index in 0..12 {
            playlist.tracks.push(sp2yt::model::Track {
                title: format!("Track {}", index),
                artist: format!("Artist {}", index),
                ..Default::default()
            });
        }
        Ok(playlist)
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

fn run_case(
    width: f32,
    height: f32,
    sheet: bool,
) -> (std::collections::HashMap<String, Rect>, Rect) {
    let runtime = Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let store: SharedStore = Arc::new(FakeStore::default());
    let yt: SharedYt = Arc::new(FakeYt);
    let spotify: SharedSpotify = Arc::new(FakeSpotify);
    let engine: Arc<dyn TransferControl> = Arc::new(FakeEngine);
    let mut app = ui::App::test_app(store, yt, spotify, engine, runtime);
    app.test_add("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M");
    app.test_set_sheet(sheet);
    let window = Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(width, height));
    let input = egui::RawInput {
        screen_rect: Some(window),
        ..Default::default()
    };
    let context = egui::Context::default();
    let _ = context.run(input, |ctx| app.test_draw(ctx));
    (app.regions, window)
}

fn assert_case(width: f32, height: f32, sheet: bool) {
    let (regions, window) = run_case(width, height, sheet);
    let mut names = vec![
        "brand",
        "state",
        "add_field",
        "add_button",
        "card",
        "primary",
    ];
    if sheet {
        names.extend(["chips", "sheet_title", "privacy"]);
    }
    if width >= ui::MIN_SIZE.0 as f32 {
        names.extend(["reason", "counter"]);
    }
    for name in &names {
        let rect = regions.get(*name).unwrap_or_else(|| {
            panic!(
                "{} missing at {}x{} sheet={}: regions={:?}",
                name, width, height, sheet, regions
            )
        });
        assert!(
            rect.min.x >= window.min.x
                && rect.min.y >= window.min.y
                && rect.max.x <= window.max.x
                && rect.max.y <= window.max.y,
            "{} outside window at {}x{} sheet={}: {:?}",
            name,
            width,
            height,
            sheet,
            rect
        );
    }
    let recorded: Vec<(&String, &Rect)> = regions
        .iter()
        .filter(|(name, _)| names.contains(&name.as_str()))
        .collect();
    for (index, (first_name, first)) in recorded.iter().enumerate() {
        for (second_name, second) in recorded.iter().skip(index + 1) {
            assert!(
                !first.intersects(**second),
                "{} overlaps {} at {}x{} sheet={}: {:?} / {:?}",
                first_name,
                second_name,
                width,
                height,
                sheet,
                first,
                second
            );
        }
    }
    println!(
        "layout_reflow {}x{} sheet={}: {} regions ok",
        width as u32,
        height as u32,
        sheet,
        regions.len()
    );
}

#[test]
fn layout_reflow_860x520_sheet_closed() {
    assert_case(ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32, false);
}

#[test]
fn layout_reflow_860x520_sheet_open() {
    assert_case(ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32, true);
}

#[test]
fn layout_reflow_760x600_sheet_closed() {
    assert_case(760.0, 600.0, false);
}

#[test]
fn layout_reflow_760x600_sheet_open() {
    assert_case(760.0, 600.0, true);
}

#[test]
fn layout_reflow_1000x844_sheet_closed() {
    assert_case(1000.0, 844.0, false);
}

#[test]
fn layout_reflow_1000x844_sheet_open() {
    assert_case(1000.0, 844.0, true);
}

#[test]
fn table_columns_are_fixed_and_width_derived() {
    let wide = ui::table_columns(900.0);
    let narrow = ui::table_columns(500.0);
    assert_eq!(wide.number, narrow.number);
    assert!(narrow.artist >= 120.0);
    assert!(wide.artist >= narrow.artist);
    assert!(wide.total() <= 900.0);
    assert!(narrow.total() <= 500.0);
}

#[test]
fn footer_sits_below_the_central_panel() {
    let (regions, window) = run_case(ui::MIN_SIZE.0 as f32, ui::MIN_SIZE.1 as f32, false);
    let central = regions.get("central_rect").unwrap_or_else(|| {
        panic!(
            "central_rect was not recorded: {:?}",
            regions.keys().collect::<Vec<_>>()
        )
    });
    let footer = regions.get("footer_rect").expect("footer_rect");
    assert!(
        !central.intersects(*footer) && central.max.y <= footer.min.y + 1.0,
        "footer {:?} paints over centre {:?}",
        footer,
        central
    );
    assert!(central.max.y <= window.max.y + 1.0);
}

#[test]
fn table_columns_fit_every_width_from_200_to_3000() {
    for width in 200..=3000u32 {
        let cols = ui::table_columns(width as f32);
        assert!(
            cols.total() <= width as f32 + 0.5,
            "columns need {:.1}px in {}px: {:?}",
            cols.total(),
            width,
            cols.widths()
        );
    }
}
