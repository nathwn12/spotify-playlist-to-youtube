extern crate sp2yt;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use rune::{Env, Runtime};
use sp2yt::model::{
    AddReply, Candidate, CreateReply, Created, Playlist, PlaylistRead, Privacy, Result, Row,
    RunView, Settings, SharedSpotify, SharedStore, SharedYt, SpotifyApi, Store, TransferControl,
    YtApi,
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

struct FakeStore;

impl Store for FakeStore {
    fn settings(&self) -> Settings {
        Settings::default()
    }
    fn save_settings(&self, _settings: &Settings) -> Result<()> {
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
    fn created_save(&self, _created: &Created) -> Result<()> {
        Ok(())
    }
    fn created_clear(&self, _spotify_id: &str) -> Result<()> {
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
        _video_ids: &[String],
    ) -> Result<CreateReply> {
        Ok(CreateReply::default())
    }
    async fn add_one(&self, _playlist_id: &str, _video_id: &str) -> Result<AddReply> {
        Ok(AddReply::Added)
    }
    async fn add_batch(&self, playlist_id: &str, ids: &[String]) -> Result<Vec<AddReply>> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.push(self.add_one(playlist_id, id).await?);
        }
        Ok(out)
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

const LINK: &str = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M";
const ID: &str = "37i9dQZF1DXcBWIGoYBM5M";

fn app() -> ui::App {
    let runtime = Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    ui::App::test_app(
        Arc::new(FakeStore),
        Arc::new(FakeYt),
        Arc::new(FakeSpotify),
        Arc::new(FakeEngine),
        runtime,
    )
}

fn rt_of(app: ui::App, width: f32, height: f32) -> Runtime<ui::App> {
    let mut rt = Runtime::new(app, ui::view, (width, height), Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn rect(rt: &Runtime<ui::App>, key: &str) -> [f32; 4] {
    rt.presented(key)
        .unwrap_or_else(|| panic!("{key} was not presented"))
        .0
}

fn assert_inside(window: (f32, f32), named: &[(&str, [f32; 4])]) {
    for (name, r) in named {
        assert!(
            r[0] >= 0.0
                && r[1] >= 0.0
                && r[0] + r[2] <= window.0 + 1.0
                && r[1] + r[3] <= window.1 + 1.0,
            "{name} {r:?} escaped {:?}",
            window
        );
    }
}

fn assert_no_overlap(named: &[(&str, [f32; 4])]) {
    for (a_name, a) in named {
        for (b_name, b) in named {
            if a_name >= b_name && !std::ptr::eq(a_name, b_name) {
                continue;
            }
            if std::ptr::eq(a_name, b_name) {
                continue;
            }
            let overlap_x = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
            let overlap_y = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
            assert!(
                overlap_x <= 0.0 || overlap_y <= 0.0,
                "{a_name} {a:?} overlaps {b_name} {b:?}"
            );
        }
    }
}

fn column_budget(width: f32, sheet_open: bool) -> i32 {
    let sheet_w = if sheet_open { 320.0 } else { 0.0 };
    (width - 236.0 - sheet_w) as i32
}

#[test]
fn default_size_keeps_every_control_inside_and_unoverlapped() {
    let mut app = app();
    app.test_add(LINK);
    app.test_set_sheet(true);
    let window = (1024.0, 720.0);
    let rt = rt_of(app, window.0, window.1);
    let named = [
        ("brand", rect(&rt, "brand")),
        ("state", rect(&rt, "state")),
        ("chip", rect(&rt, "chip")),
        ("gear", rect(&rt, "gear")),
        ("add_field", rect(&rt, "add-link")),
        ("add_button", rect(&rt, "add-button")),
        ("card", rect(&rt, ID)),
        ("sheet_title", rect(&rt, "sheet-title")),
        ("primary", rect(&rt, "primary")),
        ("clear", rect(&rt, "clear")),
        ("counter", rect(&rt, "counter")),
        ("reason", rect(&rt, "reason")),
    ];
    assert_inside(window, &named);
    assert_inside(window, &[("footer", rect(&rt, "footer"))]);
    assert_no_overlap(&named);
    let central = rect(&rt, "central");
    assert!(
        central[2] >= 260.0,
        "centre squeezed to {:.1}px; track/artist columns cannot breathe",
        central[2]
    );
    let columns = ui::table_columns(central[2]);
    assert!(
        (columns.total() as i32) <= column_budget(window.0, true),
        "columns {:.1}px exceed the centre budget {}px",
        columns.total(),
        column_budget(window.0, true)
    );
    assert!(ui::table_columns(central[2]).artist >= 90.0);
}

#[test]
fn small_size_keeps_controls_present_and_unoverlapped() {
    // Rune fixes the queue at 236px and the sheet at 320px like the egui
    // panels; below the old egui floor the centre shrinks but controls
    // must still present without overlap.
    let mut app = app();
    app.test_add(LINK);
    app.test_set_sheet(true);
    let window = (760.0, 560.0);
    let rt = rt_of(app, window.0, window.1);
    let named = [
        ("brand", rect(&rt, "brand")),
        ("state", rect(&rt, "state")),
        ("chip", rect(&rt, "chip")),
        ("gear", rect(&rt, "gear")),
        ("add_field", rect(&rt, "add-link")),
        ("add_button", rect(&rt, "add-button")),
        ("card", rect(&rt, ID)),
        ("sheet_title", rect(&rt, "sheet-title")),
        ("primary", rect(&rt, "primary")),
        ("clear", rect(&rt, "clear")),
        ("counter", rect(&rt, "counter")),
        ("reason", rect(&rt, "reason")),
    ];
    assert_inside(window, &named);
    assert_no_overlap(&named);
    let central = rect(&rt, "central");
    assert!(
        central[2] >= 120.0,
        "centre collapsed to {:.1}px",
        central[2]
    );
    assert!(
        ui::table_columns(central[2]).total() <= column_budget(window.0, true).max(0) as f32,
        "small-window columns exceed the budget"
    );
}

#[test]
fn narrow_size_keeps_controls_present_and_unoverlapped() {
    let mut app = app();
    app.test_add(LINK);
    app.test_set_sheet(true);
    let window = (620.0, 520.0);
    let rt = rt_of(app, window.0, window.1);
    let named = [
        ("brand", rect(&rt, "brand")),
        ("state", rect(&rt, "state")),
        ("chip", rect(&rt, "chip")),
        ("gear", rect(&rt, "gear")),
        ("add_field", rect(&rt, "add-link")),
        ("add_button", rect(&rt, "add-button")),
        ("card", rect(&rt, ID)),
        ("sheet_title", rect(&rt, "sheet-title")),
        ("primary", rect(&rt, "primary")),
        ("clear", rect(&rt, "clear")),
        ("counter", rect(&rt, "counter")),
        ("reason", rect(&rt, "reason")),
    ];
    assert_inside(window, &named);
    assert_no_overlap(&named);
}

#[test]
fn closed_sheet_gives_the_centre_back() {
    let mut app = app();
    app.test_add(LINK);
    app.test_set_sheet(false);
    let window = (1024.0, 720.0);
    let rt = rt_of(app, window.0, window.1);
    let central = rect(&rt, "central");
    assert!(
        central[2] > column_budget(window.0, true) as f32,
        "closing settings did not widen the centre ({:.1}px)",
        central[2]
    );
}

#[test]
fn sheet_widgets_do_not_overlap_at_default_size() {
    let mut app = app();
    app.test_add(LINK);
    app.test_set_sheet(true);
    let window = (1024.0, 720.0);
    let rt = rt_of(app, window.0, window.1);
    let named = [
        ("privacy", rect(&rt, "privacy")),
        ("filter-0", rect(&rt, "filter-0")),
        ("filter-3", rect(&rt, "filter-3")),
        ("cookie-file", rect(&rt, "cookie-file")),
        ("audit-toggle", rect(&rt, "audit-toggle")),
        ("reset-open", rect(&rt, "reset-open")),
    ];
    assert_inside(window, &named);
    assert_no_overlap(&named);
}

#[test]
fn footer_is_below_the_central_panel_at_every_size() {
    for (width, height) in [(620.0, 520.0), (760.0, 560.0), (1024.0, 720.0)] {
        let mut app = app();
        app.test_add(LINK);
        let window = (width, height);
        let rt = rt_of(app, window.0, window.1);
        let central = rect(&rt, "central");
        let footer = rect(&rt, "footer");
        assert!(
            footer[1] >= central[1] + central[3] - 1.0,
            "at {width}x{height} footer {footer:?} is not below centre {central:?}"
        );
        assert_inside(window, &[("footer", footer), ("central", central)]);
    }
}
