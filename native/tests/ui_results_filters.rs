extern crate sp2yt;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use eframe::egui::{self, epaint::Shape, Rect, Vec2};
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

#[derive(Default)]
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
            "added {} · 0 need a look · 0 skipped · of {} rows read",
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

fn window() -> Rect {
    Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(1024.0, 720.0))
}

fn frame(app: &mut ui::App, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<String> {
    let input = egui::RawInput {
        screen_rect: Some(window()),
        events,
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

fn frame_texts_with_positions(
    app: &mut ui::App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Pos2)> {
    let input = egui::RawInput {
        screen_rect: Some(window()),
        events,
        ..Default::default()
    };
    let output = ctx.run(input, |ctx| app.test_draw(ctx));
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Text(text) => Some((
                text.galley.text().to_owned(),
                text.pos + text.galley.rect.size() / 2.0,
            )),
            _ => None,
        })
        .collect()
}

fn button_center(app: &mut ui::App, ctx: &egui::Context, label: &str) -> egui::Pos2 {
    let positioned = frame_texts_with_positions(app, ctx, vec![]);
    let (_, at) = positioned
        .iter()
        .find(|(text, _)| text == label)
        .unwrap_or_else(|| panic!("no button {label:?} in {positioned:?}"));
    *at
}

fn click(app: &mut ui::App, ctx: &egui::Context, at: egui::Pos2) {
    frame(
        app,
        ctx,
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    frame(
        app,
        ctx,
        vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
}

fn card_center(app: &ui::App, index: usize) -> egui::Pos2 {
    let last = app.regions.get("card").expect("no card region");
    let step = 60.0_f32;
    egui::pos2(
        last.center().x,
        last.center().y - (step * (app.test_queue_len() - 1 - index) as f32),
    )
}

fn chip_center(app: &ui::App, ctx: &egui::Context, index: usize) -> egui::Pos2 {
    let row = *app.regions.get("chips").expect("no chip region");
    let spacing = ctx.style().spacing.item_spacing.y;
    let step = 36.0 + spacing;
    let first_row = egui::Rect::from_min_size(egui::pos2(row.min.x, row.min.y - step), row.size());
    let target = if index < 3 { first_row } else { row };
    let chip_width = ((target.width() - 16.0) / 3.0).max(64.0);
    let column = index % 3;
    egui::pos2(
        target.min.x + chip_width * (column as f32 + 0.5),
        target.center().y,
    )
}

fn result_titles(texts: &[String]) -> Vec<String> {
    let mut titles: Vec<String> = texts
        .iter()
        .filter(|text| text.starts_with("Row ") || text.starts_with("Second "))
        .cloned()
        .collect();
    titles.sort();
    titles.dedup();
    titles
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

fn text_digest_excluding_wall_clock(texts: &[String]) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    for text in texts {
        let line = if text.starts_with("from clipboard · checked ") {
            "from clipboard · checked <time>"
        } else {
            text.as_str()
        };
        for byte in line
            .as_bytes()
            .iter()
            .copied()
            .chain(std::iter::once(b'\n'))
        {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash
}

fn app_with_runs() -> (ui::App, Arc<FakeEngine>, egui::Context) {
    let runtime = Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let rows = fixture_rows();
    let engine = Arc::new(FakeEngine {
        state: Mutex::new(EngineState::default()),
        rows_by_id: rows,
        starts: Mutex::new(Vec::new()),
        retries: Mutex::new(Vec::new()),
        reset_refusal: Mutex::new(None),
    });
    let engine_trait: Arc<dyn TransferControl> = engine.clone();
    let mut app = ui::App::test_app_with_start(
        Arc::new(FakeStore),
        Arc::new(FakeYt),
        Arc::new(FakeSpotify),
        engine_trait,
        runtime,
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_seed_queue(2);
    app.test_set_saved_cookie_file(
        "# Netscape HTTP Cookie File\n.music.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\tvalue\n",
        "clipboard",
        PathBuf::from("cookies.txt"),
    );
    app.test_set_sheet(true);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, vec![]);
    let transfer = *app.regions.get("primary").expect("no Transfer button");
    click(&mut app, &ctx, transfer.center());
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_active_index(), Some(0), "run 0 did not start");

    engine.finish();
    sleep(Duration::from_millis(320));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_active_index(), Some(1), "run 1 did not start");

    engine.finish();
    sleep(Duration::from_millis(320));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_active_index(), None, "run 1 did not finish");
    (app, engine, ctx)
}

#[test]
fn terminal_results_survive_card_switches_and_repaint() {
    let (mut app, _engine, ctx) = app_with_runs();
    let expected = vec![
        "Row Added".to_owned(),
        "Row Duplicate".to_owned(),
        "Row Matched".to_owned(),
        "Row NotSent".to_owned(),
        "Row Refused".to_owned(),
        "Row Skipped".to_owned(),
    ];

    let second = card_center(&app, 1);
    click(&mut app, &ctx, second);
    let texts = frame(&mut app, &ctx, vec![]);
    assert_eq!(
        result_titles(&texts),
        vec!["Second Added".to_owned(), "Second Added Too".to_owned()],
        "second run results were not retained: {texts:?}"
    );

    let first = card_center(&app, 0);
    click(&mut app, &ctx, first);
    let texts = frame(&mut app, &ctx, vec![]);
    assert_eq!(
        result_titles(&texts),
        expected,
        "first run results were lost after switching back: {texts:?}"
    );
    assert!(
        !texts.iter().any(|line| line == "Reading playlist"),
        "a finished card fell back to preview dots: {texts:?}"
    );
    let repainted = frame(&mut app, &ctx, vec![]);
    assert_eq!(
        result_titles(&repainted),
        expected,
        "repaint lost the retained rows"
    );
}

#[test]
fn each_chip_narrows_the_retained_manifest_to_its_exact_rows() {
    let (mut app, _engine, ctx) = app_with_runs();
    let cases: [(usize, &[&str]); 6] = [
        (
            0,
            &[
                "Row Added",
                "Row Duplicate",
                "Row Matched",
                "Row NotSent",
                "Row Refused",
                "Row Skipped",
            ],
        ),
        (1, &["Row Added"]),
        (2, &["Row Matched"]),
        (3, &["Row Skipped"]),
        (4, &["Row Duplicate"]),
        (5, &["Row NotSent", "Row Refused"]),
    ];
    for (chip, expected) in cases {
        let at = chip_center(&app, &ctx, chip);
        click(&mut app, &ctx, at);
        let texts = frame(&mut app, &ctx, vec![]);
        let mut want: Vec<String> = expected.iter().map(|title| (*title).to_owned()).collect();
        want.sort();
        assert_eq!(
            result_titles(&texts),
            want,
            "chip {chip} showed the wrong rows: {texts:?}"
        );
    }

    let all = chip_center(&app, &ctx, 0);
    click(&mut app, &ctx, all);
    let second = card_center(&app, 1);
    click(&mut app, &ctx, second);
    let texts = frame(&mut app, &ctx, vec![]);
    assert_eq!(
        result_titles(&texts),
        vec!["Second Added".to_owned(), "Second Added Too".to_owned()],
        "filter must follow the selected card"
    );
    let matched = chip_center(&app, &ctx, 2);
    click(&mut app, &ctx, matched);
    let texts = frame(&mut app, &ctx, vec![]);
    assert!(
        result_titles(&texts).is_empty(),
        "Matched must be empty on the second run: {texts:?}"
    );
    assert!(
        texts.iter().any(|line| line.contains("No rows match")),
        "an empty filter needs an explicit empty state: {texts:?}"
    );
}

fn app_for_one_run_with_rows(
    rows: HashMap<String, Vec<Row>>,
) -> (ui::App, Arc<FakeEngine>, egui::Context) {
    let runtime = Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
    );
    let engine = Arc::new(FakeEngine {
        state: Mutex::new(EngineState::default()),
        rows_by_id: rows,
        starts: Mutex::new(Vec::new()),
        retries: Mutex::new(Vec::new()),
        reset_refusal: Mutex::new(None),
    });
    let engine_trait: Arc<dyn TransferControl> = engine.clone();
    let mut app = ui::App::test_app_with_start(
        Arc::new(FakeStore),
        Arc::new(FakeYt),
        Arc::new(FakeSpotify),
        engine_trait,
        runtime,
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_seed_queue(1);
    app.test_set_saved_cookie_file(
        "# Netscape HTTP Cookie File\n.music.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\tvalue\n",
        "clipboard",
        PathBuf::from("cookies.txt"),
    );
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, vec![]);
    (app, engine, ctx)
}

fn app_for_one_run() -> (ui::App, Arc<FakeEngine>, egui::Context) {
    app_for_one_run_with_rows(fixture_rows())
}

fn accept_transfer(app: &mut ui::App, ctx: &egui::Context) {
    let transfer = *app.regions.get("primary").expect("no Transfer button");
    assert!(
        app.test_transfer_ready(),
        "Transfer was not enabled before click: connected={:?}, running={}, notice={:?}, active={:?}, primary_rect={:?}, click_at={:?}",
        app.test_connected(),
        app.test_queue_running(),
        app.test_notice(),
        app.test_active_index(),
        transfer,
        transfer.center(),
    );
    click(app, ctx, transfer.center());
    frame(app, ctx, vec![]);
    assert_eq!(
        app.test_active_index(),
        Some(0),
        "Transfer was not accepted: connected={:?}, running={}, notice={:?}, active={:?}, primary_rect={:?}, click_at={:?}",
        app.test_connected(),
        app.test_queue_running(),
        app.test_notice(),
        app.test_active_index(),
        transfer,
        transfer.center(),
    );
}

#[test]
fn elapsed_starts_at_the_accepted_click_and_freezes_at_terminal() {
    let (mut app, engine, ctx) = app_for_one_run();
    accept_transfer(&mut app, &ctx);
    let started = app.test_active_elapsed().expect("no running elapsed");
    assert!(started < Duration::from_millis(200));
    sleep(Duration::from_millis(150));
    let running_text = frame(&mut app, &ctx, vec![]);
    let later = app.test_active_elapsed().expect("running elapsed vanished");
    assert!(
        later >= started + Duration::from_millis(100),
        "elapsed did not advance"
    );
    assert!(
        running_text.iter().any(|line| line.starts_with("Elapsed ")),
        "running elapsed was not displayed: {running_text:?}"
    );

    engine.finish();
    sleep(Duration::from_millis(320));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_active_index(), None);
    let frozen = app
        .test_result_elapsed(0)
        .expect("terminal elapsed was lost");
    assert!(frozen >= later, "terminal elapsed went backwards");
    sleep(Duration::from_millis(150));
    let texts = frame(&mut app, &ctx, vec![]);
    assert_eq!(
        app.test_result_elapsed(0),
        Some(frozen),
        "frozen elapsed moved"
    );
    assert!(
        texts.iter().any(|line| line.starts_with("Elapsed ")),
        "terminal elapsed was not displayed: {texts:?}"
    );
    assert_eq!(
        app.test_queue_status(0),
        ui::logic::QueueStatus::Attention,
        "the refused rows must stay in the attention bucket"
    );
}

#[test]
fn partial_failure_and_cancel_both_freeze_elapsed() {
    let (mut app, engine, ctx) = app_for_one_run();
    accept_transfer(&mut app, &ctx);
    engine.fail("partial failure");
    sleep(Duration::from_millis(320));
    frame(&mut app, &ctx, vec![]);
    let failed = app
        .test_result_elapsed(0)
        .expect("failed run elapsed was lost");
    assert_eq!(app.test_queue_status(0), ui::logic::QueueStatus::Failed);
    sleep(Duration::from_millis(120));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_result_elapsed(0), Some(failed));

    let (mut app, _engine, ctx) = app_for_one_run();
    accept_transfer(&mut app, &ctx);
    let cancel = *app.regions.get("cancel").expect("no Cancel button");
    click(&mut app, &ctx, cancel.center());
    frame(&mut app, &ctx, vec![]);
    let cancelled = app
        .test_result_elapsed(0)
        .expect("cancelled elapsed was lost");
    assert_eq!(app.test_queue_status(0), ui::logic::QueueStatus::Cancelled);
    sleep(Duration::from_millis(120));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_result_elapsed(0), Some(cancelled));
}

#[test]
fn row_x_removes_only_that_items_results_and_clear_queue_removes_the_rest() {
    let (mut app, _engine, ctx) = app_with_runs();
    assert_eq!(
        app.test_result_keys(),
        vec!["fixture-0".to_owned(), "fixture-1".to_owned()]
    );
    let last_card = *app.regions.get("card").expect("no card region");
    let first_card = egui::Rect::from_min_size(
        egui::pos2(last_card.min.x, last_card.min.y - 60.0),
        last_card.size(),
    );
    click(
        &mut app,
        &ctx,
        egui::pos2(first_card.right() - 26.0, first_card.center().y),
    );
    let texts = frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_queue_len(), 1, "row X did not remove the card");
    assert_eq!(app.test_result_keys(), vec!["fixture-1".to_owned()]);
    assert!(
        result_titles(&texts)
            .iter()
            .any(|title| title.starts_with("Second ")),
        "the remaining row must still show its retained results: {texts:?}"
    );

    let clear = *app.regions.get("clear").expect("no Clear queue button");
    click(&mut app, &ctx, clear.center());
    let texts = frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_queue_len(), 0, "Clear queue left cards behind");
    assert!(
        app.test_result_keys().is_empty(),
        "Clear queue left results behind"
    );
    assert!(
        result_titles(&texts).is_empty(),
        "cleared results were still painted: {texts:?}"
    );
}

#[test]
fn connect_sheet_has_no_watch_folder_control() {
    let (mut app, _engine, ctx) = app_with_runs();
    let texts = frame(&mut app, &ctx, vec![]);
    assert!(
        !texts
            .iter()
            .any(|line| { line.contains("Watch folder") || line.contains("optional folder") }),
        "the watch folder control survived: {texts:?}"
    );
}

#[test]
fn chip_feedback_names_the_filter_and_empty_state_points_back_to_all() {
    let (mut app, _engine, ctx) = app_with_runs();
    let attention = chip_center(&app, &ctx, 5);
    click(&mut app, &ctx, attention);
    let texts = frame(&mut app, &ctx, vec![]);
    assert!(
        texts
            .iter()
            .any(|line| line == "showing 2 of 6 · Attention"),
        "the active chip needs a count and a name: {texts:?}"
    );
    assert_eq!(
        result_titles(&texts),
        vec!["Row NotSent".to_owned(), "Row Refused".to_owned()],
        "filter feedback must not change the row set: {texts:?}"
    );

    let all = chip_center(&app, &ctx, 0);
    click(&mut app, &ctx, all);
    let second = card_center(&app, 1);
    click(&mut app, &ctx, second);
    let matched = chip_center(&app, &ctx, 2);
    click(&mut app, &ctx, matched);
    let texts = frame(&mut app, &ctx, vec![]);
    assert!(
        texts
            .iter()
            .any(|line| line == "No rows match Matched — choose All or Alt+1"),
        "the empty state must name the filter and the way back: {texts:?}"
    );
}

#[test]
fn retained_partial_failed_and_cancelled_runs_never_claim_finished_or_full() {
    let (mut app, engine, ctx) = app_for_one_run();
    accept_transfer(&mut app, &ctx);
    engine.finish();
    sleep(Duration::from_millis(320));
    frame(&mut app, &ctx, vec![]);
    let texts = frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_queue_status(0), ui::logic::QueueStatus::Attention);
    assert!(
        !texts
            .iter()
            .any(|line| line.contains("finished") || line.contains("100%")),
        "a partial run claimed completion: {texts:?}"
    );
    assert!(
        texts.iter().any(|line| line.contains("needs attention")),
        "the partial run needs an honest status label: {texts:?}"
    );

    let (mut app, engine, ctx) = app_for_one_run();
    accept_transfer(&mut app, &ctx);
    engine.fail("upstream refused the write");
    sleep(Duration::from_millis(320));
    frame(&mut app, &ctx, vec![]);
    let texts = frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_queue_status(0), ui::logic::QueueStatus::Failed);
    assert!(
        !texts
            .iter()
            .any(|line| line.contains("finished") || line.contains("100%")),
        "a failed run claimed completion: {texts:?}"
    );
    assert!(
        texts.iter().any(|line| line.contains("failed")),
        "the failed run needs an honest status label: {texts:?}"
    );

    let (mut app, _engine, ctx) = app_for_one_run();
    accept_transfer(&mut app, &ctx);
    let cancel = *app.regions.get("cancel").expect("no Cancel button");
    click(&mut app, &ctx, cancel.center());
    let texts = frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_queue_status(0), ui::logic::QueueStatus::Cancelled);
    assert!(
        !texts
            .iter()
            .any(|line| line.contains("finished") || line.contains("100%")),
        "a cancelled run claimed completion: {texts:?}"
    );
    assert!(
        texts.iter().any(|line| line.contains("cancelled")),
        "the cancelled run needs an honest status label: {texts:?}"
    );
}

#[test]
fn done_status_has_a_direct_retained_elapsed_assertion() {
    let rows = vec![
        result_row(0, "Done A", Outcome::Added),
        result_row(1, "Done B", Outcome::Added),
    ];
    let mut by_id = HashMap::new();
    by_id.insert("0".to_owned(), rows);
    let (mut app, engine, ctx) = app_for_one_run_with_rows(by_id);
    accept_transfer(&mut app, &ctx);
    engine.finish();
    sleep(Duration::from_millis(320));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_queue_status(0), ui::logic::QueueStatus::Done);
    assert!(
        app.test_result_elapsed(0).is_some(),
        "a Done run must carry its own frozen elapsed"
    );
    let texts = frame(&mut app, &ctx, vec![]);
    assert!(texts.iter().any(|line| line.starts_with("Elapsed ")));
    assert!(texts.iter().any(|line| line.contains("done")));
}

struct RealYt {
    entries: Mutex<Vec<String>>,
}

#[async_trait]
impl YtApi for RealYt {
    async fn search(&self, query: &str) -> Result<Vec<Candidate>> {
        Ok(vec![Candidate {
            video_id: query.to_owned(),
            title: query.to_owned(),
            ..Candidate::default()
        }])
    }
    async fn search_batch(
        &self,
        queries: Vec<String>,
        _workers: usize,
    ) -> Vec<Result<Vec<Candidate>>> {
        queries
            .into_iter()
            .map(|query| {
                if query.contains("Skipped") {
                    Ok(Vec::new())
                } else {
                    let title = ["Real Add One", "Real Add Two"]
                        .into_iter()
                        .find(|name| query.contains(name))
                        .unwrap_or("Real Add One");
                    Ok(vec![Candidate {
                        video_id: format!("video-{title}"),
                        title: title.to_owned(),
                        artist: "Real Artist".to_owned(),
                        duration_s: Some(180),
                        ..Candidate::default()
                    }])
                }
            })
            .collect()
    }
    async fn create_playlist(
        &self,
        _title: &str,
        _privacy: Privacy,
        ids: &[String],
    ) -> Result<CreateReply> {
        *self.entries.lock().unwrap() = ids.to_vec();
        Ok(CreateReply {
            playlist_id: "dest".to_owned(),
            url: "https://music.youtube.com/playlist?list=dest".to_owned(),
            title: "Real".to_owned(),
        })
    }
    async fn add_one(&self, _playlist_id: &str, video_id: &str) -> Result<AddReply> {
        self.entries.lock().unwrap().push(video_id.to_owned());
        Ok(AddReply::Added)
    }
    async fn add_batch(&self, playlist_id: &str, ids: &[String]) -> Result<Vec<AddReply>> {
        let mut out = Vec::new();
        for id in ids {
            out.push(self.add_one(playlist_id, id).await?);
        }
        Ok(out)
    }
    async fn read_playlist(&self, _playlist_id: &str) -> Result<PlaylistRead> {
        Ok(PlaylistRead {
            playlist_id: "dest".to_owned(),
            title: "Real".to_owned(),
            entries: self.entries.lock().unwrap().clone(),
            complete: true,
        })
    }
    async fn set_cover(&self, _playlist_id: &str, _cover: &str) -> Result<()> {
        Ok(())
    }
    async fn check_cookie(&self, _cookie: &str) -> Result<()> {
        Ok(())
    }
}

struct RealSpotify;

#[async_trait]
impl SpotifyApi for RealSpotify {
    async fn fetch_playlist(&self, _url: &str) -> Result<Playlist> {
        let titles = [
            "Real Add One",
            "Real Add Two",
            "Real Skipped One",
            "Real Skipped Two",
        ];
        let tracks = titles
            .iter()
            .enumerate()
            .map(|(index, title)| Track {
                title: (*title).to_owned(),
                artist: "Real Artist".to_owned(),
                duration_ms: 180_000,
                ..Track::default()
            })
            .collect();
        Ok(Playlist {
            id: "0".to_owned(),
            name: "Real list".to_owned(),
            total: titles.len(),
            tracks,
            ..Playlist::default()
        })
    }
}

const REAL_ENGINE_COOKIE_EXPORT: &str = concat!(
    "# Netscape HTTP Cookie File\n",
    ".music.youtube.com\tTRUE\t/\tTRUE\t2147483647\tSAPISID\tvalue\n"
);

struct CookieFixture(PathBuf);

impl CookieFixture {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("native crate has a parent")
            .join(".nstack")
            .join("scratch-root");
        std::fs::create_dir_all(&root).expect("scratch root");
        let path = root.join("ui_results_filters_real_engine_cookies.txt");
        std::fs::write(&path, REAL_ENGINE_COOKIE_EXPORT).expect("cookie fixture");
        let absolute = std::fs::canonicalize(&path).expect("absolute cookie fixture");
        Self(absolute)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for CookieFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        if let Some(root) = self.0.parent() {
            let _ = std::fs::remove_dir(root);
        }
    }
}

#[test]
fn real_engine_rows_flow_through_app_chips_on_one_selected_source() {
    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap(),
    );
    let engine = sp2yt::engine::Engine::new(
        Arc::new(FakeStore),
        Arc::new(RealYt {
            entries: Mutex::new(Vec::new()),
        }),
        Arc::new(RealSpotify),
    );
    engine.set_pace(Duration::ZERO, Duration::ZERO, Duration::ZERO);
    engine.set_runtime(runtime.handle().clone());
    let engine_trait: Arc<dyn TransferControl> = engine.clone();
    let mut app = ui::App::test_app_with_start(
        Arc::new(FakeStore),
        Arc::new(FakeYt),
        Arc::new(RealSpotify),
        engine_trait,
        runtime,
        ui::logic::blank_persisted(),
        Settings::default(),
    );
    app.test_seed_queue(1);
    let cookie_fixture = CookieFixture::new();
    app.test_set_saved_cookie_file(
        REAL_ENGINE_COOKIE_EXPORT,
        "clipboard",
        cookie_fixture.path().to_path_buf(),
    );
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, vec![]);
    // Detection runs live here; a no-cookie report must not demote the saved path.
    app.test_detect(None, "looked in Desktop, Downloads");
    accept_transfer(&mut app, &ctx);
    for _ in 0..300 {
        if app.test_active_index().is_none() && !app.test_queue_running() {
            break;
        }
        sleep(Duration::from_millis(20));
        frame(&mut app, &ctx, vec![]);
    }
    assert!(!engine.snapshot().live, "the real engine never finished");
    assert_eq!(app.test_active_index(), None);
    let frozen: Vec<String> = (0..engine.row_count())
        .filter_map(|index| engine.rows_page(index, 1).into_iter().next())
        .map(|row| row.track.title.clone())
        .collect();
    assert_eq!(
        frozen.len(),
        4,
        "real engine rows were not frozen: {frozen:?}"
    );

    let cases: [(usize, &[&str]); 6] = [
        (
            0,
            &[
                "Real Add One",
                "Real Add Two",
                "Real Skipped One",
                "Real Skipped Two",
            ],
        ),
        (1, &["Real Add One", "Real Add Two"]),
        (2, &[]),
        (3, &["Real Skipped One", "Real Skipped Two"]),
        (4, &[]),
        (5, &[]),
    ];
    for (chip, expected) in cases {
        let at = chip_center(&app, &ctx, chip);
        click(&mut app, &ctx, at);
        let texts = frame(&mut app, &ctx, vec![]);
        let known = [
            "Real Add One",
            "Real Add Two",
            "Real Skipped One",
            "Real Skipped Two",
        ];
        let mut got: Vec<String> = texts
            .iter()
            .filter(|line| known.contains(&line.as_str()))
            .cloned()
            .collect();
        got.sort();
        got.dedup();
        let mut want: Vec<String> = expected.iter().map(|title| (*title).to_owned()).collect();
        want.sort();
        assert_eq!(
            got, want,
            "real-engine chip {chip} showed the wrong rows: {texts:?}"
        );
    }
}

#[test]
fn chip_counts_come_from_rows_not_engine_count_metrics() {
    let rows = vec![
        result_row(0, "Count A", Outcome::Added),
        result_row(1, "Count B", Outcome::Added),
    ];
    let mut by_id = HashMap::new();
    by_id.insert("0".to_owned(), rows);
    let (mut app, engine, ctx) = app_for_one_run_with_rows(by_id);
    accept_transfer(&mut app, &ctx);
    engine.inflate_matched(3);
    engine.finish();
    sleep(Duration::from_millis(320));
    frame(&mut app, &ctx, vec![]);
    let matched = chip_center(&app, &ctx, 2);
    click(&mut app, &ctx, matched);
    let texts = frame(&mut app, &ctx, vec![]);
    assert!(
        texts.iter().any(|line| line == "showing 0 of 2 · Matched"),
        "chip count must follow the rows it displays: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|line| line.contains("No rows match Matched")),
        "the empty state must be visible: {texts:?}"
    );
    assert!(
        !texts.iter().any(|line| line.contains("Matched 3")),
        "an engine metric was shown as a chip count: {texts:?}"
    );
}

#[test]
fn resume_starts_the_clicked_card_not_the_last_run() {
    let (mut app, engine, _ctx) = app_with_runs();
    engine.clear_calls();
    app.test_mark_resumable(0);
    app.test_resume(0);
    let starts = engine.starts();
    assert_eq!(
        starts,
        vec![(
            "https://open.spotify.com/playlist/0".to_owned(),
            Some("Playlist 0".to_owned()),
            Privacy::Private
        )],
        "Resume started a different playlist: {starts:?}"
    );
    assert!(
        engine.retries().is_empty(),
        "Resume changed retry_now semantics"
    );
    assert!(
        app.test_queue_running() && app.test_active_index() == Some(0),
        "the resumed card must be the one active run"
    );
    assert_eq!(engine.starts().len(), 1, "resume started more than one run");
}

#[test]
fn resume_during_a_live_run_is_refused_with_the_existing_notice() {
    let (mut app, engine, ctx) = app_for_one_run();
    accept_transfer(&mut app, &ctx);
    engine.clear_calls();
    app.test_mark_resumable(0);
    app.test_resume(0);
    assert_eq!(
        app.test_notice().as_deref(),
        Some("Cancel the current transfer first"),
        "the live-run refusal text changed"
    );
    assert!(
        engine.starts().is_empty(),
        "a second run was started while live"
    );
}

#[test]
fn large_retained_manifest_frame_time_and_rendered_text_are_stable() {
    const BASELINE_DIGESTS: [u64; 2] = [0x52197dfb5e5e49f1, 0xef2382eaf4cc8814];
    let cases = [
        (
            12usize,
            "6 of 12, 50%",
            "2 added · 2 skipped · 4 need a look",
            "showing 12 of 12 · All",
            [
                "All 12",
                "Added 2",
                "Matched 2",
                "Skipped 2",
                "Duplicate 2",
                "Attention 4",
            ],
        ),
        (
            5000usize,
            "2 501 of 5 000, 50%",
            "834 added · 833 skipped · 1666 need a look",
            "showing 5000 of 5000 · All",
            [
                "All 5000",
                "Added 834",
                "Matched 834",
                "Skipped 833",
                "Duplicate 833",
                "Attention 1666",
            ],
        ),
    ];
    for (case_index, (n, progress, tally, showing, chips)) in cases.into_iter().enumerate() {
        let mut by_id = HashMap::new();
        by_id.insert("0".to_owned(), scaled_rows(n));
        let (mut app, engine, ctx) = app_for_one_run_with_rows(by_id);
        accept_transfer(&mut app, &ctx);
        engine.finish();
        sleep(Duration::from_millis(320));
        for _ in 0..5 {
            frame(&mut app, &ctx, vec![]);
        }

        let texts = frame(&mut app, &ctx, vec![]);
        for expected in [progress, tally, showing].into_iter().chain(chips) {
            assert!(
                texts.iter().any(|line| line == expected),
                "missing {expected:?} at N={n}: {texts:?}"
            );
        }
        let titles = result_titles(&texts);
        let expected_titles: Vec<String> = (0..n.min(40))
            .map(|index| format!("Row {index:04} {}", scale_label(index)))
            .collect();
        assert!(!titles.is_empty(), "no result titles rendered at N={n}");
        assert!(
            titles.len() <= 40,
            "result rows exceeded MAX_VISIBLE_ROWS at N={n}: {}",
            titles.len()
        );
        assert!(
            titles.iter().eq(expected_titles.iter().take(titles.len())),
            "visible result titles changed at N={n}: {titles:?}"
        );
        assert!(
            app.test_drawn_cards() <= 40,
            "queue cards were not virtualized: {}",
            app.test_drawn_cards()
        );
        let digest = text_digest_excluding_wall_clock(&texts);
        println!("render N={n}: lines={} digest={digest:#x}", texts.len());
        assert_eq!(
            digest, BASELINE_DIGESTS[case_index],
            "rendered text changed at N={n}"
        );

        let mut trial_medians = Vec::new();
        for _ in 0..3 {
            let mut samples = Vec::with_capacity(200);
            for _ in 0..200 {
                let input = egui::RawInput {
                    screen_rect: Some(window()),
                    ..Default::default()
                };
                let started = Instant::now();
                let output = ctx.run(input, |ctx| app.test_draw(ctx));
                let elapsed = started.elapsed();
                drop(output);
                samples.push(elapsed);
            }
            samples.sort_unstable();
            trial_medians.push(samples[samples.len() / 2]);
        }
        trial_medians.sort_unstable();
        println!(
            "frame-time N={n}: median={:?} trials={:?}",
            trial_medians[1],
            trial_medians
                .iter()
                .map(|duration| format!("{duration:?}"))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn confirm_reset_clears_retained_view() {
    let (mut app, engine, ctx) = app_with_runs();
    engine.seed_view(
        "https://music.youtube.com/playlist?list=PLKD78-dEBgW4",
        "added 8 · 0 need a look · 0 skipped · of 12 rows read",
    );
    app.test_set_sheet(true);
    frame(&mut app, &ctx, vec![]);
    let at = button_center(&mut app, &ctx, "Reset transfer");
    click(&mut app, &ctx, at);
    let at = button_center(&mut app, &ctx, "Confirm: delete queue and stop transfer");
    click(&mut app, &ctx, at);
    let texts = frame(&mut app, &ctx, vec![]);
    assert_eq!(app.test_footer_counts(), (0, 0));
    assert_eq!(
        app.test_notice().as_deref(),
        Some("Queue and transfer reset")
    );
    assert!(
        !texts.iter().any(|line| line.contains("PLKD78")),
        "retained destination survived reset: {texts:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|line| line.contains("added 8 · 0 need a look · 0 skipped · of 12 rows read")),
        "retained summary survived reset: {texts:?}"
    );
}

#[test]
fn refused_reset_keeps_view_and_reports_failure() {
    let (mut app, engine, ctx) = app_with_runs();
    engine.seed_view(
        "https://music.youtube.com/playlist?list=PLKD78-dEBgW4",
        "added 8 · 0 need a look · 0 skipped · of 12 rows read",
    );
    engine.set_reset_refusal(Some("23 copies are unproven; confirm to discard"));
    app.test_set_sheet(true);
    frame(&mut app, &ctx, vec![]);
    let at = button_center(&mut app, &ctx, "Reset transfer");
    click(&mut app, &ctx, at);
    let at = button_center(&mut app, &ctx, "Confirm: delete queue and stop transfer");
    click(&mut app, &ctx, at);
    let texts = frame(&mut app, &ctx, vec![]);
    assert!(app.test_notice_failed(), "refusal was not marked as failed");
    assert_eq!(
        app.test_notice().as_deref(),
        Some("23 copies are unproven; confirm to discard")
    );
    assert!(
        texts.iter().any(|line| line.contains("PLKD78")),
        "refused reset discarded the retained view: {texts:?}"
    );
}
