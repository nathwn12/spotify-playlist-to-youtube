use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use sp2yt::engine::Engine;
use sp2yt::matching;
use sp2yt::model::*;

const URL: &str = "https://open.spotify.com/playlist/sp070accounting";
const DETECTED: usize = 27;
const PLANNED: usize = 26;
const CONFIRMED: usize = 24;
const REPEAT_ID: &str = "vrepeat0001";
const UNSURE_ID: &str = "vunsure0001";
const DUP_ID: &str = "vdup000001";
const READ_ERROR: &str = "playlist read answered HTTP 503";

#[derive(Default)]
struct YtState {
    entries: Vec<String>,
    add_log: Vec<String>,
    reads: usize,
    read_error_from: Option<usize>,
    partial_from: Option<usize>,
    hide: HashSet<String>,
    create_reject: bool,
    create_hook: Option<Arc<dyn Fn() + Send + Sync>>,
}

struct FakeYt {
    state: Mutex<YtState>,
    lookup: HashMap<String, Candidate>,
    replies: HashMap<String, AddReply>,
}

impl FakeYt {
    fn add_count(&self) -> usize {
        self.state.lock().unwrap().add_log.len()
    }

    fn add_log(&self) -> Vec<String> {
        self.state.lock().unwrap().add_log.clone()
    }

    fn entries(&self) -> Vec<String> {
        self.state.lock().unwrap().entries.clone()
    }
}

#[async_trait]
impl YtApi for FakeYt {
    async fn search(&self, query: &str) -> Result<Vec<Candidate>> {
        Ok(self.lookup.get(query).cloned().into_iter().collect())
    }

    async fn search_batch(
        &self,
        queries: Vec<String>,
        _workers: usize,
    ) -> Vec<Result<Vec<Candidate>>> {
        queries
            .into_iter()
            .map(|q| Ok(self.lookup.get(&q).cloned().into_iter().collect()))
            .collect()
    }

    async fn create_playlist(
        &self,
        title: &str,
        _privacy: Privacy,
        _ids: &[String],
    ) -> Result<CreateReply> {
        let hook = {
            let mut st = self.state.lock().unwrap();
            if st.create_reject {
                return Err(AppError::write("YouTube refused the create (HTTP 403)"));
            }
            st.entries.clear();
            st.create_hook.clone()
        };
        if let Some(hook) = hook {
            hook();
        }
        Ok(CreateReply {
            playlist_id: "PLL".into(),
            url: "https://music.youtube.com/playlist?list=PLL".into(),
            title: title.to_string(),
        })
    }

    async fn add_one(&self, _playlist_id: &str, video_id: &str) -> Result<AddReply> {
        let reply = self
            .replies
            .get(video_id)
            .cloned()
            .unwrap_or(AddReply::Added);
        let mut st = self.state.lock().unwrap();
        st.add_log.push(video_id.to_string());
        if reply == AddReply::Added {
            st.entries.push(video_id.to_string());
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

    async fn read_playlist(&self, _playlist_id: &str) -> Result<PlaylistRead> {
        let mut st = self.state.lock().unwrap();
        st.reads += 1;
        if st.read_error_from.is_some_and(|at| st.reads >= at) {
            return Err(AppError::transient(READ_ERROR));
        }
        let complete = !st.partial_from.is_some_and(|at| st.reads >= at);
        let mut entries = st.entries.clone();
        entries.retain(|id| !st.hide.contains(id));
        Ok(PlaylistRead {
            playlist_id: "PLL".into(),
            title: "fake".into(),
            entries,
            complete,
        })
    }

    async fn set_cover(&self, _playlist_id: &str, _cover: &str) -> Result<()> {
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
    fn search_cache_put(&self, _key: &str, _c: &[Candidate]) -> Result<()> {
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

#[async_trait]
impl SpotifyApi for FakeSpotify {
    async fn fetch_playlist(&self, _url: &str) -> Result<Playlist> {
        Ok(self.playlist.clone())
    }
}

fn planned_id(i: usize) -> String {
    if i < 2 {
        REPEAT_ID.to_string()
    } else if i == 24 {
        UNSURE_ID.to_string()
    } else if i == 25 {
        DUP_ID.to_string()
    } else {
        format!("vid{i:08}")
    }
}

fn setup(
    read_error_from: Option<usize>,
    partial_from: Option<usize>,
    hide: Option<&str>,
    create_reject: bool,
) -> (Arc<FakeYt>, Arc<FakeStore>, Arc<Engine>) {
    let tracks: Vec<Track> = (0..DETECTED)
        .map(|i| Track {
            title: format!("Ledger song {i:02}"),
            artist: format!("Ledger artist {i:02}"),
            album: String::new(),
            duration_ms: 180_000,
        })
        .collect();
    let mut lookup = HashMap::new();
    for (i, track) in tracks.iter().enumerate().take(PLANNED) {
        let candidate = Candidate {
            video_id: planned_id(i),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: String::new(),
            duration_s: Some(180),
            ..Candidate::default()
        };
        for query in matching::queries(track) {
            lookup.insert(query, candidate.clone());
        }
    }
    let mut replies = HashMap::new();
    replies.insert(DUP_ID.to_string(), AddReply::Duplicate);
    replies.insert(
        UNSURE_ID.to_string(),
        AddReply::Unsure("the append reply was lost (timed out)".into()),
    );
    let yt = Arc::new(FakeYt {
        state: Mutex::new(YtState {
            read_error_from,
            partial_from,
            hide: hide.into_iter().map(str::to_string).collect(),
            create_reject,
            ..YtState::default()
        }),
        lookup,
        replies,
    });
    let store = Arc::new(FakeStore::default());
    let engine = Engine::new(
        store.clone(),
        yt.clone(),
        Arc::new(FakeSpotify {
            playlist: Playlist {
                id: "sp".into(),
                name: "Ledger list".into(),
                cover: None,
                total: DETECTED,
                tracks,
            },
        }),
    );
    engine.set_pace(Duration::ZERO, Duration::ZERO, Duration::ZERO);
    (yt, store, engine)
}

fn start(engine: &Engine) -> u64 {
    engine
        .start(URL.into(), None, Privacy::Private)
        .expect("a fresh run starts")
}

async fn wait_idle(engine: &Engine) {
    for _ in 0..20_000 {
        if !engine.snapshot().live {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("transfer did not finish");
}

fn ids_in(entries: &[String], id: &str) -> usize {
    entries.iter().filter(|v| *v == id).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mixed_twenty_seven_rows_count_only_confirmed_copies() {
    let (yt, store, engine) = setup(None, None, None, false);
    start(&engine);
    wait_idle(&engine).await;

    let rec = store.created_load("sp").expect("the record is persisted");
    let expected_plan: Vec<String> = (0..PLANNED).map(planned_id).collect();
    assert_eq!(rec.plan, expected_plan, "one undetected row gets no slot");
    assert_eq!(
        ids_in(&rec.plan, REPEAT_ID),
        2,
        "repeat copies stay distinct"
    );

    let entries = yt.entries();
    let expected_entries: Vec<String> = expected_plan
        .iter()
        .filter(|id| *id != DUP_ID && *id != UNSURE_ID)
        .cloned()
        .collect();
    assert_eq!(
        entries, expected_entries,
        "the destination holds the confirmed multiset in order"
    );
    assert_eq!(
        entries.len(),
        CONFIRMED,
        "only accepted copies are in the playlist"
    );
    assert_eq!(
        ids_in(&entries, REPEAT_ID),
        2,
        "both copies of the repeat landed"
    );
    assert_eq!(
        ids_in(&entries, DUP_ID),
        0,
        "the duplicate was not added again"
    );
    assert_eq!(
        ids_in(&entries, UNSURE_ID),
        0,
        "the unproven copy was not added"
    );
    assert_eq!(
        yt.add_log(),
        expected_plan,
        "each planned copy was sent once"
    );
    assert_eq!(
        rec.floor, CONFIRMED,
        "the floor counts confirmed entries only"
    );

    let mut unknown = rec.unknown.clone();
    unknown.sort();
    assert_eq!(
        unknown,
        vec![(DUP_ID.to_string(), 1), (UNSURE_ID.to_string(), 1)],
        "the two unconfirmed dispositions are on disk by id"
    );
    assert!(
        !rec.complete,
        "a duplicate and an unproven copy are not complete"
    );

    let snap = engine.snapshot();
    assert_eq!(snap.counts.added, CONFIRMED);
    assert_eq!(snap.counts.skipped, 1);
    assert_eq!(snap.counts.duplicate, 1);
    assert_eq!(snap.counts.unverified, 1);
    assert_eq!(snap.counts.not_sent, 0);
    assert_eq!(snap.counts.refused, 0);
    assert_eq!(
        snap.done, DETECTED,
        "all detected rows reached a terminal state"
    );
    assert!(
        snap.summary.contains(&format!(
            "added {CONFIRMED} · 2 need a look · 1 skipped · of {DETECTED} rows read"
        )),
        "the summary reports adds, not terminal rows: {}",
        snap.summary
    );
    assert!(snap.summary.contains("2 need a look"), "{}", snap.summary);
    assert!(
        !snap.summary.contains(&format!("added {DETECTED} ·")),
        "{}",
        snap.summary
    );

    let rows = engine.rows_page(0, DETECTED);
    assert_eq!(rows.len(), DETECTED);
    for row in &rows {
        assert!(
            !matches!(
                row.outcome,
                Outcome::Pending | Outcome::Searching | Outcome::Matched
            ),
            "row {} is terminal: {:?}",
            row.index,
            row.outcome
        );
        if row.outcome != Outcome::Added {
            assert!(
                !row.reason.trim().is_empty(),
                "row {} ended {:?} without an explanation",
                row.index,
                row.outcome
            );
        }
    }
    assert!(engine.rows_page(26, 1)[0].reason.contains("no ytm result"));
    assert!(rows.iter().any(|r| r.outcome == Outcome::Duplicate
        && r.reason.contains("already on your YouTube playlist")));
    assert!(rows
        .iter()
        .any(|r| r.outcome == Outcome::Unverified && r.reason.contains("did not confirm")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_playlist_read_names_the_failure_on_every_unproved_copy() {
    let (yt, store, engine) = setup(Some(1), None, None, false);
    start(&engine);
    wait_idle(&engine).await;

    let rec = store
        .created_load("sp")
        .expect("the record survives a failed read");
    let snap = engine.snapshot();
    assert!(!rec.complete, "a failed read cannot publish completeness");
    assert_eq!(snap.counts.added, 0, "nothing is confirmed without a read");
    assert_eq!(
        snap.counts.unverified,
        CONFIRMED + 1,
        "all 25 sent copies are unproven"
    );
    assert_eq!(snap.counts.duplicate, 0, "the last id was never sent");
    assert_eq!(snap.counts.not_sent, 1, "the unsent id is named");
    assert_eq!(snap.counts.skipped, 1);
    assert_eq!(
        snap.done, DETECTED,
        "every row still has a terminal outcome"
    );
    assert_eq!(
        yt.add_log().len(),
        25,
        "a failed read stops before the last id is sent"
    );
    assert!(
        engine.rows_page(25, 1)[0]
            .reason
            .contains("playlist read came back short"),
        "the unsent row carries the retryable reason"
    );

    let all_rows = engine.rows_page(0, DETECTED);
    let explained: Vec<&Row> = all_rows
        .iter()
        .filter(|r| r.reason.contains(READ_ERROR))
        .collect();
    assert_eq!(
        explained.len(),
        CONFIRMED,
        "every accepted copy names the read that could not answer it"
    );
    for row in explained {
        assert_eq!(row.outcome, Outcome::Unverified);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn partial_read_names_the_check_that_could_not_answer() {
    let (yt, store, engine) = setup(None, Some(1), Some(REPEAT_ID), false);
    start(&engine);
    wait_idle(&engine).await;

    let rec = store
        .created_load("sp")
        .expect("the record survives a partial read");
    let snap = engine.snapshot();
    assert!(!rec.complete, "a read that stops short cannot be complete");
    assert_eq!(snap.counts.added, CONFIRMED - 2);
    assert_eq!(snap.counts.unverified, 3);
    assert_eq!(snap.done, DETECTED);
    assert_eq!(
        snap.counts.not_sent, 1,
        "the last id is not sent after a partial read"
    );
    assert_eq!(
        yt.add_log().len(),
        25,
        "a partial read stops before the last id is sent"
    );
    assert!(
        engine.rows_page(25, 1)[0]
            .reason
            .contains("playlist read came back short"),
        "the unsent row carries the retryable reason"
    );

    let all_rows = engine.rows_page(0, DETECTED);
    let hidden: Vec<&Row> = all_rows
        .iter()
        .filter(|r| r.video_id.as_deref() == Some(REPEAT_ID) && r.outcome == Outcome::Unverified)
        .collect();
    assert_eq!(hidden.len(), 2, "both hidden copies are named");
    for row in hidden {
        assert!(
            row.reason.contains("read stopped before the end"),
            "the reason names the incomplete check: '{}'",
            row.reason
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fatal_create_and_cancel_stay_distinct_from_a_partial_outcome() {
    let (yt, store, engine) = setup(None, None, None, true);
    start(&engine);
    wait_idle(&engine).await;
    let snap = engine.snapshot();
    assert!(snap.error.is_some(), "a refused create is run-fatal");
    assert_eq!(snap.counts.not_sent, DETECTED);
    assert_eq!(snap.counts.added, 0);
    assert!(engine.rows_page(0, 1)[0].reason.contains("stopped:"));
    assert!(!store.created_load("sp").unwrap().complete);
    assert_eq!(yt.add_count(), 0, "a refused create sends nothing");

    let (yt, store, engine) = setup(None, None, None, false);
    {
        let e = engine.clone();
        yt.state.lock().unwrap().create_hook = Some(Arc::new(move || {
            let run_id = e.snapshot().run_id;
            e.cancel(run_id);
        }));
    }
    start(&engine);
    wait_idle(&engine).await;
    let snap = engine.snapshot();
    let rec = store.created_load("sp").unwrap();
    assert!(
        yt.add_count() < PLANNED,
        "cancel stopped the remaining sends"
    );
    assert!(snap.error.is_none(), "a cancel is not a fatal error");
    assert!(snap.counts.not_sent > 0, "the unsent rows are named");
    assert_eq!(snap.counts.refused, 0, "a cancel is not a refusal");
    assert!(!rec.complete, "a cancel is never complete");
    assert!(
        snap.counts.added
            + snap.counts.not_sent
            + snap.counts.duplicate
            + snap.counts.unverified
            + snap.counts.skipped
            == DETECTED,
        "terminal outcomes partition the detected rows"
    );
}
