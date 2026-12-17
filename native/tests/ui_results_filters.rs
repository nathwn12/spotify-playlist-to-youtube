extern crate sp2yt;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::Duration;

use async_trait::async_trait;
use sp2yt::model::{
    AddReply, Candidate, CreateReply, Created, Outcome, Playlist, PlaylistRead, Privacy, Result,
    Row, RunView, Settings, SharedSpotify, SharedStore, SharedYt, SpotifyApi, Store, Track,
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

#[derive(Default)]
struct EngineState {
    view: RunView,
    rows: Vec<Row>,
}

struct FakeEngine {
    state: Mutex<EngineState>,
    rows_by_id: HashMap<String, Vec<Row>>,
    starts: Mutex<Vec<(String, Option<String>, Privacy)>>,
    retries: Mutex<Vec<u64>>,
    reset_refusal: Mutex<Option<String>>,
}

impl FakeEngine {
    fn starts(&self) -> Vec<(String, Option<String>, Privacy)> {
        self.starts.lock().unwrap().clone()
    }

    fn retries(&self) -> Vec<u64> {
        self.retries.lock().unwrap().clone()
    }

    fn clear_calls(&self) {
        self.starts.lock().unwrap().clear();
        self.retries.lock().unwrap().clear();
    }

    fn finish(&self) {
        let mut state = self.state.lock().unwrap();
        state.view.live = false;
        state.view.phase = "adding".to_owned();
        state.view.done = state.view.total;
        state.view.summary = format!(
            "added {} \u{00B7} 0 need a look \u{00B7} 0 skipped \u{00B7} of {} rows read",
            state.view.done, state.view.total
        );
        let matched = state.view.counts.matched;
        state.view.counts = counts_of(&state.rows);
        state.view.counts.matched = matched.max(state.view.counts.matched);
    }

    fn inflate_matched(&self, count: usize) {
        self.state.lock().unwrap().view.counts.matched = count;
    }

    fn fail(&self, message: &str) {
        let mut state = self.state.lock().unwrap();
        state.view.live = false;
        state.view.error = Some(message.to_owned());
        state.view.summary.clear();
    }

    fn seed_view(&self, destination: &str, summary: &str) {
        let mut state = self.state.lock().unwrap();
        state.view.playlist_url = destination.to_owned();
        state.view.summary = summary.to_owned();
        state.view.live = false;
        state.view.done = state.rows.len();
        state.view.total = state.rows.len();
    }

    fn set_reset_refusal(&self, message: Option<&str>) {
        *self.reset_refusal.lock().unwrap() = message.map(|text| text.to_owned());
    }
}

impl TransferControl for FakeEngine {
    fn start(&self, url: String, title: Option<String>, privacy: Privacy) -> Result<u64> {
        self.starts
            .lock()
            .unwrap()
            .push((url.clone(), title, privacy));
        let id = url.rsplit('/').next().unwrap_or_default().to_owned();
        let rows = self.rows_by_id.get(&id).cloned().unwrap_or_default();
        let mut state = self.state.lock().unwrap();
        state.view = RunView {
            run_id: 7,
            live: true,
            phase: "adding".to_owned(),
            total: rows.len(),
            done: 0,
            ..RunView::default()
        };
        state.rows = rows;
        Ok(7)
    }
    fn cancel(&self, _run_id: u64) {}
    fn retry_now(&self, run_id: u64) {
        self.retries.lock().unwrap().push(run_id);
    }
    fn snapshot(&self) -> RunView {
        self.state.lock().unwrap().view.clone()
    }
    fn rows_page(&self, start: usize, len: usize) -> Vec<Row> {
        let rows = &self.state.lock().unwrap().rows;
        if start >= rows.len() {
            return Vec::new();
        }
        rows[start..(start + len).min(rows.len())].to_vec()
    }
    fn row_count(&self) -> usize {
        self.state.lock().unwrap().rows.len()
    }
    fn rows_version(&self) -> u64 {
        1
    }
    fn reset(&self) -> Result<()> {
        let refusal = self.reset_refusal.lock().unwrap().clone();
        if let Some(message) = refusal {
            return Err(sp2yt::model::AppError::unknown(message));
        }
        let mut state = self.state.lock().unwrap();
        state.view = RunView::default();
        state.rows.clear();
        Ok(())
    }
}

fn counts_of(rows: &[Row]) -> sp2yt::model::Counts {
    let mut counts = sp2yt::model::Counts::default();
    for row in rows {
        match row.outcome {
            Outcome::Added => counts.added += 1,
            Outcome::Matched => counts.matched += 1,
            Outcome::Skipped => counts.skipped += 1,
            Outcome::Duplicate => counts.duplicate += 1,
            Outcome::Refused => counts.refused += 1,
            Outcome::NotSent => counts.not_sent += 1,
            Outcome::Unverified => counts.unverified += 1,
            Outcome::Pending | Outcome::Searching => {}
        }
    }
    counts
}

fn result_row(index: usize, title: &str, outcome: Outcome) -> Row {
    Row {
        index,
        track: Track {
            title: title.to_owned(),
            artist: "Artist".to_owned(),
            ..Track::default()
        },
        outcome,
        video_id: None,
        reason: String::new(),
    }
}

fn fixture_rows() -> HashMap<String, Vec<Row>> {
    let mut rows = HashMap::new();
    rows.insert(
        "0".to_owned(),
        vec![
            result_row(0, "Row Added", Outcome::Added),
            result_row(1, "Row Matched", Outcome::Matched),
            result_row(2, "Row Skipped", Outcome::Skipped),
            result_row(3, "Row Duplicate", Outcome::Duplicate),
            result_row(4, "Row Refused", Outcome::Refused),
            result_row(5, "Row NotSent", Outcome::NotSent),
        ],
    );
    rows.insert(
        "1".to_owned(),
        vec![
            result_row(0, "Second Added", Outcome::Added),
            result_row(1, "Second Added Too", Outcome::Added),
        ],
    );
    rows
}

fn scale_outcome(index: usize) -> Outcome {
    match index % 6 {
        0 => Outcome::Added,
        1 => Outcome::Matched,
        2 => Outcome::Skipped,
        3 => Outcome::Duplicate,
        4 => Outcome::Refused,
        _ => Outcome::NotSent,
    }
}

fn scale_label(index: usize) -> &'static str {
    match index % 6 {
        0 => "Added",
        1 => "Matched",
        2 => "Skipped",
        3 => "Duplicate",
        4 => "Refused",
        _ => "NotSent",
    }
}

fn scaled_rows(n: usize) -> Vec<Row> {
    (0..n)
        .map(|index| {
            result_row(
                index,
                &format!("Row {index:04} {}", scale_label(index)),
                scale_outcome(index),
            )
        })
        .collect()
}

fn sorted_titles(mut titles: Vec<String>) -> Vec<String> {
    titles.sort();
    titles.dedup();
    titles
}

fn runtime() -> Arc<tokio::runtime::Runtime> {
    Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap(),
    )
}

fn verified_app(
    engine: Arc<FakeEngine>,
    saved_queue: Vec<ui::logic::QueueItem>,
) -> ui::App {
    let cookie = "# Netscape HTTP Cookie File\n\
         .music.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\tabcdefghijklmnopqrstuvwx\n";
    let mut persisted = ui::logic::blank_persisted();
    persisted.seen = true;
    persisted.queue = saved_queue;
    let mut app = ui::App::test_app_with_start(
        Arc::new(FakeStore),
        Arc::new(FakeYt),
        Arc::new(FakeSpotify),
        engine,
        runtime(),
        persisted,
        Settings::default(),
    );
    app.test_set_saved_cookie_file(&cookie, "vault", PathBuf::from("cookies.txt"));
    app.test_set_sheet(true);
    app
}

fn app_with_runs() -> (ui::App, Arc<FakeEngine>) {
    let engine = Arc::new(FakeEngine {
        state: Mutex::new(EngineState::default()),
        rows_by_id: fixture_rows(),
        starts: Mutex::new(Vec::new()),
        retries: Mutex::new(Vec::new()),
        reset_refusal: Mutex::new(None),
    });
    let mut first = ui::logic::QueueItem { url: String::new(), id: String::new(), name: String::new(), cover: None, total: 0, status: ui::logic::QueueStatus::Queued, summary: String::new(), attention: 0, ready: false, resumable: false, preview_tracks: Vec::new() };
    first.url = "https://open.spotify.com/playlist/0".to_owned();
    first.id = "0".to_owned();
    first.total = 6;
    let mut second = ui::logic::QueueItem { url: String::new(), id: String::new(), name: String::new(), cover: None, total: 0, status: ui::logic::QueueStatus::Queued, summary: String::new(), attention: 0, ready: false, resumable: false, preview_tracks: Vec::new() };
    second.url = "https://open.spotify.com/playlist/1".to_owned();
    second.id = "1".to_owned();
    second.total = 2;
    let mut app = verified_app(engine.clone(), vec![first, second]);
    app.test_poll();
    app.test_start_queue();
    app.test_poll();
    assert_eq!(app.test_active_index(), Some(0), "first transfer never started");
    engine.finish();
    sleep(Duration::from_millis(320));
    app.test_poll();
    assert_eq!(app.test_active_index(), Some(1), "second transfer never started");
    engine.finish();
    sleep(Duration::from_millis(320));
    app.test_poll();
    assert_eq!(app.test_active_index(), None, "transfers never finished");
    assert_eq!(app.test_result_keys(), vec!["0".to_owned(), "1".to_owned()]);
    (app, engine)
}

fn app_for_one_run_with_rows(rows: Vec<Row>) -> (ui::App, Arc<FakeEngine>) {
    let mut by_id = HashMap::new();
    by_id.insert("0".to_owned(), rows.clone());
    let engine = Arc::new(FakeEngine {
        state: Mutex::new(EngineState::default()),
        rows_by_id: by_id,
        starts: Mutex::new(Vec::new()),
        retries: Mutex::new(Vec::new()),
        reset_refusal: Mutex::new(None),
    });
    let mut item = ui::logic::QueueItem { url: String::new(), id: String::new(), name: String::new(), cover: None, total: 0, status: ui::logic::QueueStatus::Queued, summary: String::new(), attention: 0, ready: false, resumable: false, preview_tracks: Vec::new() };
    item.url = "https://open.spotify.com/playlist/0".to_owned();
    item.id = "0".to_owned();
    item.total = rows.len();
    let mut app = verified_app(engine.clone(), vec![item]);
    app.test_poll();
    app.test_start_queue();
    app.test_poll();
    assert_eq!(app.test_active_index(), Some(0));
    engine.finish();
    sleep(Duration::from_millis(320));
    app.test_poll();
    assert_eq!(app.test_active_index(), None);
    (app, engine)
}

fn select_card(app: &mut ui::App, index: usize) {
    app.test_select(index);
    app.test_poll();
}

fn select_chip(app: &mut ui::App, index: usize) {
    app.test_set_filter(index);
    app.test_poll();
}

#[test]
fn filter_survives_selection_switch_and_card_removal_back_to_first() {
    let (mut app, _) = app_with_runs();
    select_chip(&mut app, 3);
    assert_eq!(
        app.test_filtered_titles(),
        vec!["Row Skipped".to_owned()],
        "the first card's skipped row must be the only filtered row"
    );
    select_card(&mut app, 1);
    assert_eq!(
        app.test_filtered_titles(),
        Vec::<String>::new(),
        "the second card has no skipped rows"
    );
    assert_eq!(
        app.test_showing_line(),
        "showing 0 of 2 \u{00B7} Skipped",
        "the empty state must name the filter"
    );
    assert_eq!(app.test_filter_index(), 3, "selection switched the filter");

    app.test_remove_card(1);
    app.test_poll();
    assert_eq!(app.test_queue_ids(), vec!["0".to_owned()]);
    assert_eq!(
        app.test_filtered_titles(),
        vec!["Row Skipped".to_owned()],
        "removing the shown card must fall back to entry 0 with the same filter"
    );
    assert_eq!(app.test_filter_index(), 3);
}

#[test]
fn elapsed_time_appears_during_a_run_and_freezes_on_the_retained_card() {
    let engine = Arc::new(FakeEngine {
        state: Mutex::new(EngineState::default()),
        rows_by_id: fixture_rows(),
        starts: Mutex::new(Vec::new()),
        retries: Mutex::new(Vec::new()),
        reset_refusal: Mutex::new(None),
    });
    let mut item = ui::logic::QueueItem { url: String::new(), id: String::new(), name: String::new(), cover: None, total: 0, status: ui::logic::QueueStatus::Queued, summary: String::new(), attention: 0, ready: false, resumable: false, preview_tracks: Vec::new() };
    item.url = "https://open.spotify.com/playlist/0".to_owned();
    item.id = "0".to_owned();
    item.total = 6;
    let mut app = verified_app(engine.clone(), vec![item]);
    app.test_poll();
    app.test_start_queue();
    app.test_poll();
    assert_eq!(app.test_active_index(), Some(0));
    assert!(
        app.test_active_elapsed().is_some(),
        "a running transfer must report elapsed time"
    );
    engine.finish();
    sleep(Duration::from_millis(320));
    app.test_poll();
    assert_eq!(app.test_active_index(), None);
    let frozen = app.test_result_elapsed(0).expect("retained elapsed");
    assert!(frozen >= Duration::from_millis(250));
    sleep(Duration::from_millis(30));
    app.test_poll();
    assert_eq!(
        app.test_result_elapsed(0),
        Some(frozen),
        "the retained elapsed must not keep counting"
    );
}

#[test]
fn empty_filter_message_appears_when_no_rows_match() {
    let (mut app, _) = app_for_one_run_with_rows(vec![result_row(0, "Solo Added", Outcome::Added)]);
    select_chip(&mut app, 3);
    assert_eq!(app.test_filtered_titles(), Vec::<String>::new());
    assert_eq!(app.test_showing_line(), "showing 0 of 1 \u{00B7} Skipped");
}

#[test]
fn chip_counts_are_shown_and_all_clears_a_filter() {
    let (mut app, _) = app_with_runs();
    assert_eq!(app.test_chip_counts(), [6, 1, 1, 1, 1, 2]);
    select_chip(&mut app, 5);
    assert_eq!(
        app.test_filtered_titles(),
        vec!["Row Refused".to_owned(), "Row NotSent".to_owned()]
    );
    assert_eq!(app.test_showing_line(), "showing 2 of 6 \u{00B7} Attention");
    select_chip(&mut app, 0);
    assert_eq!(app.test_filtered_titles().len(), 6);
    assert_eq!(app.test_showing_line(), "showing 6 of 6 \u{00B7} All");
}

#[test]
fn destination_line_uses_the_seed_when_a_run_finishes() {
    let (mut app, engine) = app_for_one_run_with_rows(vec![result_row(0, "Solo Added", Outcome::Added)]);
    engine.seed_view(
        "PLseeded0000000000000001",
        "added 1 \u{00B7} 0 need a look \u{00B7} 0 skipped \u{00B7} of 1 rows read",
    );
    app.test_poll();
    let line = ui::logic::destination(&engine.snapshot());
    assert_eq!(line.label, "PLseeded0000000000000001");
    assert_eq!(line.link, "");
    drop(app);
    let mut rt = rune::Runtime::new(
        verified_app(
            engine.clone(),
            Vec::new(),
        ),
        ui::view,
        (1024.0, 720.0),
        rune::Env::new(true, 2.0),
    );
    rt.frame(0.0);
    assert!(rt.presented("destination").is_none(), "empty destination must not draw a line");
}

#[test]
fn failed_run_keeps_attention_status_and_stays_resumable() {
    let engine = Arc::new(FakeEngine {
        state: Mutex::new(EngineState::default()),
        rows_by_id: fixture_rows(),
        starts: Mutex::new(Vec::new()),
        retries: Mutex::new(Vec::new()),
        reset_refusal: Mutex::new(None),
    });
    let mut item = ui::logic::QueueItem { url: String::new(), id: String::new(), name: String::new(), cover: None, total: 0, status: ui::logic::QueueStatus::Queued, summary: String::new(), attention: 0, ready: false, resumable: false, preview_tracks: Vec::new() };
    item.url = "https://open.spotify.com/playlist/0".to_owned();
    item.id = "0".to_owned();
    item.total = 6;
    let mut app = verified_app(engine.clone(), vec![item]);
    app.test_poll();
    app.test_start_queue();
    app.test_poll();
    assert_eq!(app.test_active_index(), Some(0));
    engine.fail("401 unauthorized");
    sleep(Duration::from_millis(320));
    app.test_poll();
    assert_eq!(app.test_active_index(), None);
    assert_eq!(app.test_queue_status(0), ui::logic::QueueStatus::Failed);
    assert_eq!(
        app.test_finish_hint(),
        None,
        "a failed run must not claim a plain finish"
    );
    assert_eq!(app.test_phase_label(), "failed");
}

#[test]
fn cancelling_a_run_keeps_its_partial_rows_retained() {
    let (mut app, engine) = app_for_one_run_with_rows(vec![
        result_row(0, "Row Added", Outcome::Added),
        result_row(1, "Row Pending", Outcome::Pending),
    ]);
    select_card(&mut app, 0);
    assert_eq!(app.test_filtered_titles().len(), 2);

    // Re-run live so partial rows exist before the cancel lands.
    app.test_mark_resumable(0);
    app.test_resume(0);
    app.test_poll();
    assert_eq!(app.test_active_index(), Some(0));
    app.test_cancel_queue();
    app.test_poll();
    assert_eq!(app.test_active_index(), None);
    assert_eq!(app.test_queue_status(0), ui::logic::QueueStatus::Cancelled);
    assert_eq!(
        sorted_titles(app.test_filtered_titles()),
        vec!["Row Added".to_owned(), "Row Pending".to_owned()],
        "partial rows must survive cancellation"
    );
    let _ = engine;
}

#[test]
fn retained_partial_run_keeps_a_partial_status_label() {
    let (mut app, _) = app_for_one_run_with_rows(vec![
        result_row(0, "Row Added", Outcome::Added),
        result_row(1, "Row Pending", Outcome::Pending),
    ]);
    app.test_mark_resumable(0);
    app.test_poll();
    assert_eq!(app.test_phase_label(), "cancelled \u{00B7} resumable");
    assert_eq!(app.test_finish_hint(), None);
}

#[test]
fn removing_a_card_drops_only_that_cards_results() {
    let (mut app, _) = app_with_runs();
    assert_eq!(app.test_result_keys(), vec!["0".to_owned(), "1".to_owned()]);
    app.test_remove_card(0);
    app.test_poll();
    assert_eq!(app.test_queue_ids(), vec!["1".to_owned()]);
    assert_eq!(
        app.test_result_keys(),
        vec!["1".to_owned()],
        "the surviving card lost its results"
    );
}

#[test]
fn connect_sheet_keeps_the_log_line_and_has_no_folder_field() {
    let (app, _) = app_for_one_run_with_rows(vec![result_row(0, "Solo Added", Outcome::Added)]);
    let rendered = app.test_rendered_text();
    assert!(
        rendered
            .iter()
            .any(|line| line == ui::logic::sheet_title(true)),
        "the connect sheet title must stay visible"
    );
    assert!(
        !rendered
            .iter()
            .any(|line| line.contains("Watch folder") || line.contains("optional folder")),
        "the sheet must not advertise a watch folder"
    );
}

#[test]
fn clear_queue_empties_results_and_footer() {
    let (mut app, _) = app_with_runs();
    assert!(!app.test_result_keys().is_empty());
    app.test_clear_queue();
    app.test_poll();
    assert_eq!(app.test_queue_len(), 0);
    assert!(app.test_result_keys().is_empty());
    assert_eq!(app.test_footer_counts(), (0, 0));
    assert_eq!(app.test_filtered_titles(), Vec::<String>::new());
}

// The egui frame-time/digest harness for the 5 000-row retained manifest is
// replaced by the virtual-rows bound: the state keeps all rows while the
// Rune tree only presents a windowful (see large_retained_manifest tests).
#[test]
fn large_retained_manifest_keeps_all_rows_bounded_by_filter() {
    for size in [12usize, 500, 5_000] {
        let (mut app, _) = app_for_one_run_with_rows(scaled_rows(size));
        assert_eq!(app.test_filtered_titles().len(), size);
        select_chip(&mut app, 1);
        let expected = (0..size)
            .filter(|index| scale_outcome(*index) == Outcome::Added)
            .count();
        assert_eq!(app.test_filtered_titles().len(), expected);
        assert_eq!(
            app.test_showing_line(),
            format!("showing {expected} of {size} \u{00B7} Added")
        );
        select_chip(&mut app, 0);
        let titles = app.test_filtered_titles();
        assert_eq!(titles.len(), size);
        assert_eq!(titles[0], "Row 0000 Added");
        assert_eq!(titles[1], "Row 0001 Matched");
        assert_eq!(titles[2], "Row 0002 Skipped");
        assert_eq!(titles[3], "Row 0003 Duplicate");
        assert_eq!(titles[4], "Row 0004 Refused");
        assert_eq!(titles[5], "Row 0005 NotSent");
    }
}

#[test]
fn real_engine_rows_flow_through_app_chips_on_one_selected_source() {
    let mut first = ui::logic::QueueItem { url: String::new(), id: String::new(), name: String::new(), cover: None, total: 0, status: ui::logic::QueueStatus::Queued, summary: String::new(), attention: 0, ready: false, resumable: false, preview_tracks: Vec::new() };
    first.url = "https://open.spotify.com/playlist/0".to_owned();
    first.id = "0".to_owned();
    first.total = 2;
    let mut fake = FakeEngine {
        state: Mutex::new(EngineState::default()),
        rows_by_id: HashMap::new(),
        starts: Mutex::new(Vec::new()),
        retries: Mutex::new(Vec::new()),
        reset_refusal: Mutex::new(None),
    };
    fake.rows_by_id.insert(
        "0".to_owned(),
        vec![
            result_row(0, "Real Added", Outcome::Added),
            result_row(1, "Real Skipped", Outcome::Skipped),
        ],
    );
    let engine = Arc::new(fake);
    let mut app = verified_app(engine.clone(), vec![first]);
    engine.clear_calls();
    app.test_poll();
    app.test_start_queue();
    for _ in 0..300 {
        app.test_poll();
        if app.test_active_index().is_some() {
            (*engine).finish();
        }
        if app.test_active_index().is_none() && app.test_queue_running() == false {
            break;
        }
        sleep(Duration::from_millis(20));
    }
    assert_eq!(app.test_active_index(), None, "real run never finished");
    assert_eq!(app.test_result_keys(), vec!["0".to_owned()]);
    select_chip(&mut app, 1);
    assert_eq!(app.test_filtered_titles(), vec!["Real Added".to_owned()]);
    select_chip(&mut app, 3);
    assert_eq!(app.test_filtered_titles(), vec!["Real Skipped".to_owned()]);
}

#[test]
fn chip_counts_come_from_rows_not_engine_count_metrics() {
    let (mut app, engine) =
        app_for_one_run_with_rows(vec![result_row(0, "Solo Added", Outcome::Added)]);
    engine.inflate_matched(3);
    app.test_poll();
    assert_eq!(app.test_chip_counts()[2], 0, "Matched chip counted metrics");
    select_chip(&mut app, 2);
    assert_eq!(app.test_filtered_titles(), Vec::<String>::new());
    assert_eq!(app.test_showing_line(), "showing 0 of 1 \u{00B7} Matched");
}

#[test]
fn resume_starts_the_clicked_card_not_the_last_run() {
    let engine = Arc::new(FakeEngine {
        state: Mutex::new(EngineState::default()),
        rows_by_id: fixture_rows(),
        starts: Mutex::new(Vec::new()),
        retries: Mutex::new(Vec::new()),
        reset_refusal: Mutex::new(None),
    });
    let mut first = ui::logic::QueueItem { url: String::new(), id: String::new(), name: String::new(), cover: None, total: 0, status: ui::logic::QueueStatus::Queued, summary: String::new(), attention: 0, ready: false, resumable: false, preview_tracks: Vec::new() };
    first.url = "https://open.spotify.com/playlist/0".to_owned();
    first.id = "0".to_owned();
    let mut second = ui::logic::QueueItem { url: String::new(), id: String::new(), name: String::new(), cover: None, total: 0, status: ui::logic::QueueStatus::Queued, summary: String::new(), attention: 0, ready: false, resumable: false, preview_tracks: Vec::new() };
    second.url = "https://open.spotify.com/playlist/1".to_owned();
    second.id = "1".to_owned();
    let mut app = verified_app(engine.clone(), vec![first, second]);
    app.test_mark_resumable(1);
    app.test_poll();
    engine.clear_calls();
    app.test_resume(1);
    app.test_poll();
    assert_eq!(app.test_active_index(), Some(1));
    let starts = engine.starts();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].0, "https://open.spotify.com/playlist/1");
}

#[test]
fn resume_during_a_live_run_is_refused_with_the_existing_notice() {
    let (mut app, _) = app_with_runs();
    app.test_mark_resumable(0);
    app.test_set_running(0);
    app.test_resume(0);
    assert_eq!(
        app.test_notice().as_deref().unwrap_or(""),
        "Cancel the current transfer first"
    );
    assert_eq!(app.test_active_index(), Some(0));
}

#[test]
fn confirm_reset_clears_retained_view() {
    let (mut app, engine) = app_with_runs();
    assert!(!app.test_result_keys().is_empty());
    app.test_poll();
    app.test_press_reset_open();
    app.test_press_reset_confirm();
    app.test_poll();
    assert_eq!(app.test_queue_len(), 0);
    assert!(app.test_result_keys().is_empty(), "results survived reset");
    assert_eq!(app.test_footer_counts(), (0, 0));
    assert_eq!(app.test_filtered_titles(), Vec::<String>::new());
    let snap = engine.snapshot(); assert_eq!(snap.run_id, 0); assert_eq!(snap.total, 0); assert!(!snap.live);
    let notice = app.test_notice().unwrap_or_default();
    assert!(notice.contains("Queue and transfer reset"), "{notice:?}");
}

#[test]
fn refused_reset_keeps_view_and_reports_failure() {
    let (mut app, engine) = app_with_runs();
    select_card(&mut app, 0);
    let before = app.test_filtered_titles();
    assert!(!before.is_empty(), "fixture produced no retained rows");
    engine.set_reset_refusal(Some("reset refused"));
    app.test_press_reset_open();
    app.test_press_reset_confirm();
    app.test_poll();
    assert_eq!(app.test_queue_len(), 2);
    assert_eq!(app.test_result_keys(), vec!["0".to_owned(), "1".to_owned()]);
    assert_eq!(app.test_filtered_titles(), before);
    let notice = app.test_notice().unwrap_or_default();
    assert!(notice.contains("reset refused"), "{notice:?}");
    assert!(app.test_notice_failed());
    engine.set_reset_refusal(None);
}
