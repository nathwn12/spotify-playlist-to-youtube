use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use sp2yt::engine::{Engine, ADD_INTERVAL, SEARCH_INTERVAL, THROTTLE_BACKOFF, YT_PLAYLIST_CAP};
use sp2yt::matching;
use sp2yt::model::*;
use sp2yt::youtube::{collect_paced_pages, HttpReply};
use std::sync::OnceLock;
use tokio::sync::Semaphore;

const URL: &str = "https://open.spotify.com/playlist/sp";

#[derive(Default)]
struct YtState {
    playlists: HashMap<String, Vec<String>>,
    add_log: Vec<String>,
    create_calls: usize,
    replies: VecDeque<AddReply>,
    read_flags: VecDeque<bool>,
    add_calls: usize,
    read_calls: usize,
}

struct FakeYt {
    state: Mutex<YtState>,
    candidates: Mutex<HashMap<String, Candidate>>,
    pause_read_at: AtomicUsize,
    gate: Arc<Semaphore>,
    pause_add_at: AtomicUsize,
    add_gate: Arc<Semaphore>,
    cancel_at: AtomicUsize,
    fail_at: AtomicUsize,
    fail_msg: Mutex<Option<String>>,
    short_reads: AtomicBool,
    cancel_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    fired: AtomicBool,
}

impl FakeYt {
    fn new(candidates: HashMap<String, Candidate>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(YtState::default()),
            candidates: Mutex::new(candidates),
            pause_read_at: AtomicUsize::new(usize::MAX),
            gate: Arc::new(Semaphore::new(0)),
            pause_add_at: AtomicUsize::new(usize::MAX),
            add_gate: Arc::new(Semaphore::new(0)),
            cancel_at: AtomicUsize::new(usize::MAX),
            fail_at: AtomicUsize::new(usize::MAX),
            fail_msg: Mutex::new(None),
            short_reads: AtomicBool::new(false),
            cancel_hook: Mutex::new(None),
            fired: AtomicBool::new(false),
        })
    }

    fn add_candidates(&self, extra: HashMap<String, Candidate>) {
        self.candidates.lock().unwrap().extend(extra);
    }

    fn set_replies(&self, replies: Vec<AddReply>) {
        self.state.lock().unwrap().replies = replies.into();
    }

    fn set_reads(&self, flags: Vec<bool>) {
        self.state.lock().unwrap().read_flags = flags.into();
    }

    fn pause_read(&self, at: usize) {
        self.pause_read_at.store(at, Ordering::SeqCst);
    }

    fn release_read(&self) {
        self.gate.add_permits(1);
    }

    fn pause_add(&self, at: usize) {
        self.pause_add_at.store(at, Ordering::SeqCst);
    }

    fn release_add(&self) {
        self.add_gate.add_permits(1);
    }

    fn arm_failure(&self, at: usize, msg: String) {
        *self.fail_msg.lock().unwrap() = Some(msg);
        self.fail_at.store(at, Ordering::SeqCst);
    }

    fn short_reads(&self) {
        self.short_reads.store(true, Ordering::SeqCst);
    }

    fn arm_cancel(&self, after_adds: usize, hook: Arc<dyn Fn() + Send + Sync>) {
        *self.cancel_hook.lock().unwrap() = Some(hook);
        self.cancel_at.store(after_adds, Ordering::SeqCst);
    }

    fn add_count(&self) -> usize {
        self.state.lock().unwrap().add_calls
    }

    fn entry_count(&self) -> usize {
        self.state
            .lock()
            .unwrap()
            .playlists
            .values()
            .map(|v| v.len())
            .sum()
    }

    fn read_count(&self) -> usize {
        self.state.lock().unwrap().read_calls
    }
}

#[async_trait::async_trait]
impl YtApi for FakeYt {
    async fn search(&self, _query: &str) -> Result<Vec<Candidate>> {
        Ok(Vec::new())
    }

    async fn search_batch(
        &self,
        queries: Vec<String>,
        _workers: usize,
    ) -> Vec<Result<Vec<Candidate>>> {
        queries
            .into_iter()
            .map(|q| {
                Ok(self
                    .candidates
                    .lock()
                    .unwrap()
                    .get(&q)
                    .cloned()
                    .into_iter()
                    .collect::<Vec<_>>())
            })
            .collect()
    }

    async fn create_playlist(
        &self,
        title: &str,
        _privacy: Privacy,
        ids: &[String],
    ) -> Result<CreateReply> {
        let mut st = self.state.lock().unwrap();
        st.create_calls += 1;
        let playlist_id = format!("PL{}", st.create_calls);
        st.playlists.insert(playlist_id.clone(), ids.to_vec());
        Ok(CreateReply {
            url: format!("https://music.youtube.com/playlist?list={}", playlist_id),
            playlist_id,
            title: title.to_string(),
        })
    }

    async fn add_one(&self, playlist_id: &str, video_id: &str) -> Result<AddReply> {
        let (count, reply, hook) = {
            let mut st = self.state.lock().unwrap();
            let failure = if st.add_calls + 1 == self.fail_at.load(Ordering::SeqCst) {
                self.fail_msg.lock().unwrap().clone()
            } else {
                None
            };
            if let Some(msg) = failure {
                return Err(AppError::auth(msg));
            }
            st.add_calls += 1;
            st.add_log.push(video_id.to_string());
            let reply_value = st.replies.pop_front().unwrap_or(AddReply::Added);
            if reply_value == AddReply::Added {
                st.playlists
                    .entry(playlist_id.to_string())
                    .or_default()
                    .push(video_id.to_string());
            }
            (
                st.add_calls,
                reply_value,
                self.cancel_hook.lock().unwrap().clone(),
            )
        };
        if count == self.pause_add_at.load(Ordering::SeqCst) {
            let _ = self.add_gate.acquire().await;
        }
        if count == self.cancel_at.load(Ordering::SeqCst)
            && !self.fired.swap(true, Ordering::SeqCst)
        {
            if let Some(hook) = hook {
                hook();
            }
        }
        Ok(reply)
    }

    async fn add_batch(&self, playlist_id: &str, ids: &[String]) -> Result<Vec<AddReply>> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.push(self.add_one(playlist_id, id).await?);
        }
        Ok(out)
    }

    async fn read_playlist(&self, playlist_id: &str) -> Result<PlaylistRead> {
        let (complete, entries, gate, pause) = {
            let mut st = self.state.lock().unwrap();
            st.read_calls += 1;
            let complete = !self.short_reads.load(Ordering::SeqCst)
                && st.read_flags.pop_front().unwrap_or(true);
            let entries = st.playlists.get(playlist_id).cloned().unwrap_or_default();
            (
                complete,
                entries,
                self.gate.clone(),
                st.read_calls == self.pause_read_at.load(Ordering::SeqCst),
            )
        };
        if pause {
            let _ = gate.acquire().await;
        }
        Ok(PlaylistRead {
            playlist_id: playlist_id.to_string(),
            title: "fake".into(),
            entries,
            complete,
        })
    }

    async fn set_cover(&self, _playlist_id: &str, _cover_url: &str) -> Result<()> {
        Ok(())
    }

    async fn check_cookie(&self, _cookie: &str) -> Result<()> {
        Ok(())
    }
}

#[derive(Default)]
struct FakeStore {
    created: Mutex<HashMap<String, Created>>,
}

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
    fn created_load(&self, spotify_id: &str) -> Option<Created> {
        self.created.lock().unwrap().get(spotify_id).cloned()
    }
    fn created_save(&self, c: &Created) -> Result<()> {
        self.created
            .lock()
            .unwrap()
            .insert(c.spotify_id.clone(), c.clone());
        Ok(())
    }
    fn created_clear(&self, spotify_id: &str) -> Result<()> {
        self.created.lock().unwrap().remove(spotify_id);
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

struct FakeSpotify {
    playlist: Playlist,
}

#[async_trait::async_trait]
impl SpotifyApi for FakeSpotify {
    async fn fetch_playlist(&self, _url: &str) -> Result<Playlist> {
        Ok(self.playlist.clone())
    }
}

fn fixture(n: usize) -> (Playlist, HashMap<String, Candidate>) {
    let tracks: Vec<Track> = (0..n)
        .map(|i| Track {
            title: format!("song {i}"),
            artist: "Test Artist".into(),
            album: "Test Album".into(),
            duration_ms: 180_000,
        })
        .collect();
    let mut candidates = HashMap::new();
    for (i, track) in tracks.iter().enumerate() {
        let candidate = Candidate {
            video_id: format!("vid{i}"),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            duration_s: Some(180),
            ..Candidate::default()
        };
        for query in matching::queries(track) {
            candidates.insert(query, candidate.clone());
        }
    }
    (
        Playlist {
            id: "sp".into(),
            name: "Fake list".into(),
            cover: None,
            total: n,
            tracks,
        },
        candidates,
    )
}

fn setup(n: usize) -> (Arc<FakeYt>, Arc<FakeStore>, Arc<Engine>) {
    let (playlist, candidates) = fixture(n);
    setup_with(playlist, candidates)
}

fn setup_with(
    playlist: Playlist,
    candidates: HashMap<String, Candidate>,
) -> (Arc<FakeYt>, Arc<FakeStore>, Arc<Engine>) {
    let yt = FakeYt::new(candidates);
    let store = Arc::new(FakeStore::default());
    let engine = Engine::new(
        store.clone(),
        yt.clone(),
        Arc::new(FakeSpotify { playlist }),
    );
    engine.set_pace(Duration::ZERO, Duration::ZERO, Duration::ZERO);
    (yt, store, engine)
}

fn start(engine: &Engine) -> u64 {
    engine
        .start(URL.into(), None, Privacy::Private)
        .expect("start is accepted")
}

async fn wait_idle(engine: &Engine) {
    for _ in 0..5000 {
        if !engine.snapshot().live {
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("transfer did not finish");
}

async fn wait_for(predicate: impl Fn() -> bool) {
    for _ in 0..5000 {
        if predicate() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("expected mid-run state never appeared");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn incomplete_read_stops_further_slices() {
    let n = 379;
    let (yt, store, engine) = setup(n);
    yt.set_reads(vec![false, false, false, false]);
    start(&engine);
    wait_idle(&engine).await;

    assert_eq!(
        yt.add_count(),
        25,
        "a short read stops before the next slice is sent"
    );
    let snap = engine.snapshot();
    assert_eq!(snap.done, n, "every row reaches a final outcome");
    assert_eq!(snap.counts.added, 25, "only the proved slice is counted");
    assert_eq!(snap.counts.not_sent, n - 25, "every remaining row is named");
    assert!(snap.error.is_none(), "a short read is not a terminal error");
    assert!(
        snap.summary.contains(&format!("{} need a look", n - 25)),
        "the summary names what is left for retry"
    );
    assert_eq!(
        store.created_load("sp").unwrap().complete,
        false,
        "a short read never marks the transfer complete"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn short_read_names_unsent_rows_with_a_retryable_reason() {
    let n = 60;
    let (yt, _store, engine) = setup(n);
    yt.set_reads(vec![false, false]);
    start(&engine);
    wait_idle(&engine).await;
    let row = engine.rows_page(25, 1).remove(0);
    assert_eq!(row.outcome, Outcome::NotSent, "the rest is not sent");
    assert!(
        row.reason.contains("playlist read came back short") && row.reason.contains("retry"),
        "the reason is displayable and retryable: {row:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn short_read_does_not_raise_the_resume_floor() {
    let n = 60;
    let (yt, store, engine) = setup(n);
    yt.set_reads(vec![false, false]);
    start(&engine);
    wait_idle(&engine).await;
    assert_eq!(
        store.created_load("sp").unwrap().floor,
        0,
        "only a complete read may raise the resume floor"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_skips_one_copy_and_continues() {
    let n = 60;
    let (yt, _store, engine) = setup(n);
    yt.set_replies(vec![AddReply::Duplicate]);
    start(&engine);
    wait_idle(&engine).await;

    assert_eq!(
        yt.add_count(),
        n,
        "the duplicate copy does not end the batch"
    );
    let snap = engine.snapshot();
    assert_eq!(snap.counts.duplicate, 1);
    assert_eq!(snap.counts.added, n - 1);
    assert_eq!(snap.counts.not_sent, 0, "later copies were still sent");
    assert!(snap.error.is_none(), "a duplicate is not an error");
    let rows = engine.rows_page(0, 2);
    assert_eq!(rows[0].outcome, Outcome::Duplicate);
    assert_eq!(
        rows[1].outcome,
        Outcome::Added,
        "the copy after a duplicate is still added"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn progress_counts_advance_after_every_slice() {
    let n = 379;
    let (yt, _store, engine) = setup(n);
    yt.pause_read(2);
    start(&engine);
    wait_for(|| yt.read_count() >= 2).await;

    let mid = engine.snapshot();
    assert_eq!(yt.add_count(), 125, "the first batches finished");
    assert_eq!(mid.phase, "checking what YouTube saved");
    assert_eq!(mid.counts.added, 125, "counts move before the run ends");
    assert_eq!(mid.done, 125, "done moves before the run ends");
    assert!(
        mid.summary.contains("added 125 · ") && mid.summary.contains("of 379 rows read"),
        "the live summary names real progress"
    );
    assert!(
        mid.summary.contains("need a look"),
        "the live summary is plain language"
    );

    yt.release_read();
    wait_idle(&engine).await;
    assert_eq!(engine.snapshot().done, n);
    assert_eq!(engine.snapshot().phase, "done");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_continues_after_the_last_proven_entry() {
    let n = 500;
    let (yt, store, engine) = setup(n);
    let run_id = start(&engine);
    {
        let e = engine.clone();
        yt.arm_cancel(
            300,
            Arc::new(move || {
                e.cancel(run_id);
            }),
        );
    }
    wait_idle(&engine).await;
    assert_eq!(yt.add_count(), 325, "cancel stops further sends");
    let first = store.created_load("sp").unwrap();
    assert_eq!(first.plan.len(), n, "the plan survives a cancel");
    assert_eq!(first.floor, 325, "the floor keeps the last proven read");
    assert!(!first.complete, "a cancelled run is not marked complete");

    start(&engine);
    wait_idle(&engine).await;
    assert_eq!(yt.add_count(), n, "the retry sends only the rest");
    let last = store.created_load("sp").unwrap();
    assert_eq!(last.floor, n, "the floor advances to what was read");
    assert_eq!(
        last.floor,
        yt.entry_count(),
        "the floor matches proven entries"
    );
    assert!(last.complete, "the resumed run completes");
    assert_eq!(engine.snapshot().done, n);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn five_hundred_plan_survives_a_short_read_and_a_duplicate() {
    let n = 500;
    let (yt, store, engine) = setup(n);
    let mut replies = vec![AddReply::Added; 250];
    replies.push(AddReply::Duplicate);
    yt.set_replies(replies);
    yt.set_reads(vec![true, true, true, true]);
    start(&engine);
    wait_idle(&engine).await;

    assert_eq!(yt.add_count(), n, "every batch was sent");
    let snap = engine.snapshot();
    assert_eq!(snap.done, n, "the whole plan reached a final outcome");
    assert_eq!(snap.counts.added, n - 1, "one duplicate was skipped");
    assert_eq!(snap.counts.duplicate, 1);
    assert_eq!(snap.counts.not_sent, 0, "nothing was left behind");
    assert!(
        snap.error.is_none(),
        "neither a short read nor a duplicate is terminal"
    );
    assert!(snap.phase == "done");
    assert!(
        snap.summary.contains("added 499 · ") && snap.summary.contains("of 500 rows read"),
        "the final summary names the added count"
    );
    assert!(
        snap.summary.contains("0 skipped"),
        "the summary names skips"
    );
    assert!(
        snap.summary.contains("1 need a look"),
        "the summary names what needs a look"
    );
    assert!(
        snap.summary.contains("open details"),
        "the summary gives a plain next step"
    );
    let rec = store.created_load("sp").unwrap();
    assert_eq!(
        rec.floor,
        yt.entry_count(),
        "proven entries match the read floor"
    );
    assert_eq!(rec.plan.len(), n, "the whole plan is on disk for resume");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn five_thousand_plan_completes_with_a_throttle() {
    let n = 5000;
    let (yt, store, engine) = setup(n);
    let mut replies = vec![AddReply::Added; 2000];
    replies.push(AddReply::Unsure(
        "add answered HTTP 429 — not resending".into(),
    ));
    replies.extend(vec![AddReply::Added; 1499]);
    replies.push(AddReply::Duplicate);
    yt.set_replies(replies);
    let started = Instant::now();
    start(&engine);
    wait_idle(&engine).await;
    let elapsed = started.elapsed();
    println!("5000-plan run with a throttle: {:?}", elapsed);
    assert!(
        elapsed < Duration::from_secs(10),
        "5000-plan run took {:?}",
        elapsed
    );

    assert_eq!(yt.add_count(), n, "every batch was sent");
    let snap = engine.snapshot();
    assert_eq!(snap.done, n, "all 5000 rows reached a final outcome");
    assert_eq!(
        snap.counts.added,
        n - 2,
        "one duplicate and one throttle were skipped"
    );
    assert_eq!(snap.counts.duplicate, 1);
    assert_eq!(
        snap.counts.unverified, 1,
        "the throttled copy is unproven, not lost"
    );
    assert_eq!(
        snap.counts.not_sent, 0,
        "a throttle never marks rows not sent"
    );
    assert!(snap.error.is_none(), "throttling is not a terminal error");
    assert_eq!(snap.phase, "done");
    let report = engine.pace_report();
    assert!(report.adds >= 50, "every append batch was paced");
    assert!(report.searches >= 50, "search requests were paced");
    assert!(report.backoffs >= 1, "the throttle caused a backoff");
    assert_eq!(
        report.retry_after, 0,
        "this fake sent no Retry-After header"
    );
    assert!(
        snap.summary.contains("added 4998 · ") && snap.summary.contains("of 5000 rows read"),
        "the summary names the added count"
    );
    assert!(
        snap.summary.contains("0 skipped"),
        "the summary names skips"
    );
    assert!(
        snap.summary.contains("2 need a look"),
        "the summary names what needs a look"
    );
    let rec = store.created_load("sp").unwrap();
    assert_eq!(
        rec.floor,
        yt.entry_count(),
        "proven entries match the read floor"
    );
    assert_eq!(rec.plan.len(), n, "the whole plan stays resumable");
    assert!(
        store.created_load("sp#shard1").is_none(),
        "5000 fits one playlist"
    );
    start(&engine);
    wait_idle(&engine).await;
    assert_eq!(
        yt.add_count(),
        n,
        "a retry after a throttle sends nothing twice"
    );
    assert_eq!(
        store.created_load("sp").unwrap().floor,
        yt.entry_count(),
        "the floor stays proven on retry"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn five_thousand_one_plan_shards_into_two_verified_playlists() {
    let n = 5001;
    let (yt, store, engine) = setup(n);
    start(&engine);
    wait_idle(&engine).await;

    assert_eq!(
        yt.add_count(),
        n - 1,
        "every add was sent across both shards"
    );
    let snap = engine.snapshot();
    assert_eq!(snap.done, n, "every row reached a final outcome");
    assert_eq!(snap.counts.added, n);
    assert_eq!(snap.counts.not_sent, 0);
    let first = store.created_load("sp").unwrap();
    let second = store.created_load("sp#shard1").unwrap();
    assert_eq!(
        first.plan.len(),
        5000,
        "the first shard uses the platform cap"
    );
    assert_eq!(first.floor, 5000, "the first shard verified every entry");
    assert!(first.complete);
    assert_eq!(second.plan.len(), 1, "the remainder is its own playlist");
    assert_eq!(second.floor, 1);
    assert!(second.complete);
    assert!(snap.summary.contains("Saved 5001 songs across 2 playlists"));
    assert!(
        snap.summary.contains("1/2"),
        "the summary links the first playlist"
    );
    assert!(
        snap.summary.contains("2/2"),
        "the summary links the second playlist"
    );

    start(&engine);
    wait_idle(&engine).await;
    assert_eq!(
        yt.add_count(),
        n - 1,
        "a retry resumes both shards without resending"
    );
    assert!(store.created_load("sp").unwrap().complete);
    assert!(store.created_load("sp#shard1").unwrap().complete);
}

#[test]
fn production_pacing_numbers_are_one_request_per_second() {
    assert_eq!(ADD_INTERVAL, Duration::from_secs(1));
    assert_eq!(SEARCH_INTERVAL, Duration::from_secs(1));
    assert_eq!(THROTTLE_BACKOFF, Duration::from_secs(60));
    assert_eq!(YT_PLAYLIST_CAP, 5000);
}

struct FakeSpotifyDynamic {
    playlist: Mutex<Playlist>,
}

#[async_trait::async_trait]
impl SpotifyApi for FakeSpotifyDynamic {
    async fn fetch_playlist(&self, _url: &str) -> Result<Playlist> {
        Ok(self.playlist.lock().unwrap().clone())
    }
}

fn setup_dynamic(
    n: usize,
) -> (
    Arc<FakeYt>,
    Arc<FakeStore>,
    Arc<Engine>,
    Arc<FakeSpotifyDynamic>,
) {
    let (playlist, candidates) = fixture(n);
    let yt = FakeYt::new(candidates);
    let store = Arc::new(FakeStore::default());
    let spotify = Arc::new(FakeSpotifyDynamic {
        playlist: Mutex::new(playlist),
    });
    let engine = Engine::new(store.clone(), yt.clone(), spotify.clone());
    engine.set_pace(Duration::ZERO, Duration::ZERO, Duration::ZERO);
    (yt, store, engine, spotify)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skipped_row_does_not_steal_the_next_rows_add() {
    let (playlist, mut candidates) = fixture(3);
    candidates.retain(|_, candidate| candidate.video_id != "vid0");
    let (_yt, _store, engine) = setup_with(playlist, candidates);
    start(&engine);
    wait_idle(&engine).await;

    assert_eq!(engine.rows_page(0, 1)[0].outcome, Outcome::Skipped);
    assert_eq!(engine.rows_page(1, 1)[0].outcome, Outcome::Added);
    assert_eq!(engine.rows_page(2, 1)[0].outcome, Outcome::Added);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_requests_are_paced_one_by_one() {
    let n = 60;
    let (_yt, _store, engine) = setup(n);
    start(&engine);
    wait_idle(&engine).await;

    let report = engine.pace_report();
    assert!(
        report.searches >= (n / 25) as u64 && report.searches <= n as u64,
        "one paced sleep per batched search request, got {} for {} tracks",
        report.searches,
        n
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reads_honour_cooldown_and_pacing() {
    let _guard = page_lock().lock().await;
    let n = 60;
    let (yt, _store, engine) = setup(n);
    engine.set_pace(
        Duration::ZERO,
        Duration::from_millis(1),
        Duration::from_millis(50),
    );
    yt.set_replies(vec![AddReply::Unsure(
        "add answered HTTP 429 — not resending".into(),
    )]);
    Engine::hold_cooldown(Duration::from_millis(20));
    start(&engine);
    wait_idle(&engine).await;

    let report = engine.pace_report();
    assert!(report.reads >= 2, "create and slice reads are paced");
    assert!(
        report.cooldown_waits >= 1,
        "the verify read waited out the throttle cooldown"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grown_existing_record_is_reused_as_first_shard() {
    let (yt, store, engine, spotify) = setup_dynamic(60);
    start(&engine);
    wait_idle(&engine).await;
    let original = store.created_load("sp").unwrap();
    let first_adds = yt.add_count();

    let (grown, more_candidates) = fixture(5001);
    yt.add_candidates(more_candidates);
    *spotify.playlist.lock().unwrap() = grown;
    start(&engine);
    wait_idle(&engine).await;

    let reused = store.created_load("sp").unwrap();
    assert_eq!(reused.playlist_id, original.playlist_id, "no second create");
    assert_eq!(reused.plan.len(), 60, "the old plan stays on its playlist");
    assert!(reused.complete);
    let tail = store.created_load("sp#shard1").unwrap();
    assert_eq!(tail.plan.len(), 4941, "only the tail gets a new playlist");
    assert_eq!(
        yt.add_count() - first_adds,
        4941 - 50,
        "the proven prefix is never re-added"
    );
    assert!(engine.snapshot().summary.contains("across 2 playlists"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shard_two_phase_names_global_row_numbers() {
    let n = 6000;
    let (yt, _store, engine) = setup(n);
    yt.pause_add(4951);
    start(&engine);
    wait_for(|| yt.add_count() >= 4951).await;

    let mid = engine.snapshot();
    assert!(
        mid.phase.contains("adding 4926–5000 of 6000"),
        "phase was {}",
        mid.phase
    );
    yt.release_add();
    wait_idle(&engine).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_error_shows_the_friendly_text() {
    let (yt, _store, engine) = setup(60);
    yt.arm_failure(5, "STATUS_FAILED raw upstream token".into());
    start(&engine);
    wait_idle(&engine).await;

    let error = engine.snapshot().error.unwrap_or_default();
    assert!(error.contains("sign-in has expired"), "error was {}", error);
    assert!(!error.contains("STATUS_FAILED"), "raw upstream text leaked");
}

const FIRST_PAGE: &str = include_str!("fixtures/playlist_page.json");
const SECOND_PAGE: &str = include_str!("fixtures/continuation_page.json");
const LAST_PAGE: &str = r#"{"appendContinuationItemsAction":{"continuationItems":[{"musicResponsiveListItemRenderer":{"playlistItemData":{"videoId":"ddddddddddd"}}}]}}"#;

static PAGE_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

fn page_lock() -> &'static tokio::sync::Mutex<()> {
    PAGE_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn http_reply(status: u16, text: &str, retry_after: Option<u64>) -> HttpReply {
    HttpReply {
        status: StatusCode::from_u16(status).unwrap(),
        text: text.to_string(),
        retry_after,
    }
}

fn page_index(token: &Option<String>) -> usize {
    match token.as_deref() {
        None => 0,
        Some("PAGE2TOKEN") => 1,
        _ => 2,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_playlist_page_is_paced() {
    let _guard = page_lock().lock().await;
    Engine::reset_page_state();
    Engine::set_page_backoff_cap(Duration::from_millis(1));
    let pages = [FIRST_PAGE, SECOND_PAGE, LAST_PAGE];
    let read = collect_paced_pages("PL", |token| {
        let body = pages[page_index(&token)];
        async move { Ok(http_reply(200, body, None)) }
    })
    .await
    .unwrap();

    assert!(read.complete, "the last page ends the read");
    assert!(read.entries.len() >= 3, "entries from all pages are kept");
    assert_eq!(
        Engine::page_report().paces,
        3,
        "three continuation pages cost three paced requests"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_after_on_page_two_cools_off_before_the_retry() {
    let _guard = page_lock().lock().await;
    Engine::reset_page_state();
    Engine::set_page_backoff_cap(Duration::from_millis(30));
    let pages = [FIRST_PAGE, SECOND_PAGE, LAST_PAGE];
    let failed = Arc::new(AtomicBool::new(false));
    let stamps = Arc::new(Mutex::new(Vec::new()));
    let read = {
        let failed = failed.clone();
        let stamps = stamps.clone();
        collect_paced_pages("PL", move |token| {
            let body = pages[page_index(&token)];
            let failed = failed.clone();
            let stamps = stamps.clone();
            async move {
                stamps.lock().unwrap().push(Instant::now());
                if page_index(&token) == 1 && !failed.swap(true, Ordering::SeqCst) {
                    Ok(http_reply(503, "upstream busy", Some(2)))
                } else {
                    Ok(http_reply(200, body, None))
                }
            }
        })
        .await
        .unwrap()
    };

    assert!(read.complete, "the read continued after the 503");
    let report = Engine::page_report();
    assert_eq!(
        report.retry_after, 2,
        "the header value reached the cooldown"
    );
    assert!(report.cooldowns >= 1, "the retry waited out the cooldown");
    let stamps = stamps.lock().unwrap();
    assert!(stamps.len() >= 4, "the failed page was retried");
    assert!(
        stamps[2].duration_since(stamps[1]) >= Duration::from_millis(25),
        "no request started before the cooldown elapsed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn twoxx_json_with_retry_after_still_parses() {
    let _guard = page_lock().lock().await;
    Engine::reset_page_state();
    Engine::set_page_backoff_cap(Duration::from_millis(1));
    let pages = [FIRST_PAGE, SECOND_PAGE, LAST_PAGE];
    let read = collect_paced_pages("PL", |token| {
        let body = pages[page_index(&token)];
        async move { Ok(http_reply(200, body, Some(4))) }
    })
    .await
    .unwrap();

    assert!(
        read.complete,
        "the JSON still parsed with the header present"
    );
    assert!(read.entries.len() >= 3, "all page entries were decoded");
    assert_eq!(
        Engine::page_report().retry_after,
        4,
        "the header was recorded out of band"
    );
}
