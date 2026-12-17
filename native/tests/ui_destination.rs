extern crate sp2yt;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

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
        0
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

fn app_for(view: RunView) -> (ui::App, Arc<FakeEngine>) {
    let engine = Arc::new(FakeEngine {
        view: Mutex::new(view),
    });
    let store: SharedStore = Arc::new(FakeStore);
    let yt: SharedYt = Arc::new(FakeYt);
    let spotify: SharedSpotify = Arc::new(FakeSpotify);
    let mut app = ui::App::test_app(store, yt, spotify, engine.clone(), runtime());
    app.test_poll();
    (app, engine)
}

fn running(done: usize, total: usize, destination: &str) -> RunView {
    RunView {
        run_id: 3,
        live: true,
        phase: "adding".to_owned(),
        done,
        total,
        playlist_url: destination.to_owned(),
        counts: Default::default(),
        ..RunView::default()
    }
}

#[test]
fn destination_label_renders_a_full_url_when_the_seed_is_a_url() {
    assert_eq!(
        ui::logic::destination(&running(0, 10, "https://music.youtube.com/playlist?list=PLx")).link,
        "https://music.youtube.com/playlist?list=PLx"
    );
}

#[test]
fn destination_label_shortens_a_long_run_id_instead_of_the_url() {
    let destination = ui::logic::destination(&running(
        0,
        10,
        "https://music.youtube.com/playlist?list=PL1234567890abcdefghijklmnopqrstuv",
    ));
    assert_eq!(
        ui::logic::destination_display(&destination.label),
        "PL1234567890abcdefghijklmnopqrstuv"
    );
    assert_eq!(
        destination.link,
        "https://music.youtube.com/playlist?list=PL1234567890abcdefghijklmnopqrstuv"
    );
}

#[test]
fn a_plausible_id_seed_renders_as_an_unlinked_destination_label() {
    let destination = ui::logic::destination(&running(0, 10, "PL1234567890abcdefghijklmnopqrstuv"));
    assert_eq!(destination.label, "PL1234567890abcdefghijklmnopqrstuv");
    assert_eq!(destination.link, "");
    assert!(
        destination.label.len() <= 34,
        "the destination label must stay on one line"
    );
}

#[test]
fn a_plausible_id_seed_presents_a_readable_destination_line() {
    let (app, _) = app_for(running(0, 10, "PL1234567890abcdefghijklmnopqrstuv"));
    let mut rt = Runtime::new(app, ui::view, (1024.0, 720.0), Env::new(true, 2.0));
    rt.frame(0.0);
    let line = rt
        .presented("destination")
        .expect("destination line was not presented")
        .0;
    assert!(line[2] > 100.0, "destination line shrank: {line:?}");
    assert!(
        line[0] + line[2] <= 1024.0,
        "destination line escaped the centre: {line:?}"
    );
}

#[test]
fn empty_destination_keeps_the_centre_clean() {
    let (app, _) = app_for(running(0, 10, ""));
    let mut rt = Runtime::new(app, ui::view, (1024.0, 720.0), Env::new(true, 2.0));
    rt.frame(0.0);
    assert!(
        rt.presented("destination").is_none(),
        "an empty destination drew a line"
    );
    assert_eq!(ui::logic::destination(&running(0, 10, "")).label, "");
}

#[test]
fn progress_line_uses_thousands_separators() {
    assert_eq!(ui::logic::format_progress(0, 5_000), "0 of 5 000, 0%");
    assert_eq!(ui::logic::format_progress(42, 5_000), "42 of 5 000, 0%");
    assert_eq!(ui::logic::format_progress(1200, 5_000), "1 200 of 5 000, 24%");
    assert_eq!(ui::logic::format_progress(5_000, 5_000), "5 000 of 5 000, 100%");
    assert_eq!(ui::logic::format_progress(0, 0), "0 of 0, 0%");
}
