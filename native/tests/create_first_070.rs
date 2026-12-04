use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use sp2yt::engine::Engine;
use sp2yt::matching;
use sp2yt::model::*;
use sp2yt::youtube::create_request_body;

const URL: &str = "https://open.spotify.com/playlist/createfirst070";
const N: usize = 60;

#[derive(Default)]
struct State {
    events: Vec<String>,
    entries: Vec<String>,
    batch_replies: VecDeque<Vec<AddReply>>,
    create_reject: Option<String>,
    create_lost: bool,
    create_calls: usize,
    view_checked: bool,
    global_duplicate_batch: Option<usize>,
    batch_calls: usize,
}

struct FakeYt {
    st: Arc<Mutex<State>>,
    lookup: HashMap<String, Candidate>,
    view_ok: Arc<dyn Fn() -> bool + Send + Sync>,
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
        let mut st = self.st.lock().unwrap();
        if !st.view_checked {
            st.view_checked = true;
            assert!(
                (self.view_ok)(),
                "the create id must be published before the first search"
            );
            st.events.push("view_ok".into());
        }
        st.events.push(format!("search:{}", queries.join(",")));
        queries
            .iter()
            .map(|q| Ok(self.lookup.get(q).cloned().into_iter().collect()))
            .collect()
    }
    async fn create_playlist(
        &self,
        title: &str,
        _privacy: Privacy,
        ids: &[String],
    ) -> Result<CreateReply> {
        let mut st = self.st.lock().unwrap();
        st.create_calls += 1;
        st.events.push(format!("create:{}", ids.len()));
        if st.create_lost {
            return Err(AppError::write(
                "the playlist create's reply was lost (timed out) - no second playlist was made",
            ));
        }
        if let Some(msg) = st.create_reject.clone() {
            return Err(AppError::write(msg));
        }
        let body = create_request_body(title, Privacy::Private, ids);
        assert!(
            body.get("videoIds").is_none(),
            "the evidenced empty-create form omits the videoIds key"
        );
        Ok(CreateReply {
            playlist_id: "CF070".into(),
            url: "https://music.youtube.com/playlist?list=CF070".into(),
            title: title.to_string(),
        })
    }
    async fn add_one(&self, _pid: &str, video_id: &str) -> Result<AddReply> {
        self.st
            .lock()
            .unwrap()
            .events
            .push(format!("add_one:{video_id}"));
        Ok(AddReply::Added)
    }
    async fn add_batch(&self, _pid: &str, ids: &[String]) -> Result<Vec<AddReply>> {
        let mut st = self.st.lock().unwrap();
        st.events.push(format!("add:{}", ids.join(",")));
        let replies = st
            .batch_replies
            .pop_front()
            .unwrap_or_else(|| vec![AddReply::Added; ids.len()]);
        if let Some(at) = st.global_duplicate_batch {
            if st.batch_calls == at {
                st.batch_calls += 1;
                let msg = format!("one global duplicate answer for {} ids", ids.len());
                return Ok(vec![AddReply::Unsure(msg); ids.len()]);
            }
        }
        st.batch_calls += 1;
        assert_eq!(replies.len(), ids.len(), "one status per input id");
        for (id, reply) in ids.iter().zip(replies.iter()) {
            if *reply == AddReply::Added {
                st.entries.push(id.clone());
            }
        }
        Ok(replies)
    }
    async fn read_playlist(&self, _pid: &str) -> Result<PlaylistRead> {
        let st = self.st.lock().unwrap();
        Ok(PlaylistRead {
            playlist_id: "CF070".into(),
            title: "fake".into(),
            entries: st.entries.clone(),
            complete: true,
        })
    }
    async fn set_cover(&self, _pid: &str, _cover: &str) -> Result<()> {
        Ok(())
    }
    async fn check_cookie(&self, _cookie: &str) -> Result<()> {
        Ok(())
    }
}

struct FakeSpotify(Playlist);

#[async_trait]
impl SpotifyApi for FakeSpotify {
    async fn fetch_playlist(&self, _url: &str) -> Result<Playlist> {
        Ok(self.0.clone())
    }
}

#[derive(Default)]
struct FakeStore(Mutex<HashMap<String, Created>>);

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
    fn created_load(&self, id: &str) -> Option<Created> {
        self.0.lock().unwrap().get(id).cloned()
    }
    fn created_save(&self, c: &Created) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .insert(c.spotify_id.clone(), c.clone());
        Ok(())
    }
    fn created_clear(&self, id: &str) -> Result<()> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
    fn search_cache_get(&self, _key: &str) -> Option<Vec<Candidate>> {
        None
    }
    fn search_cache_put(&self, _key: &str, _c: &[Candidate]) -> Result<()> {
        Ok(())
    }
    fn log(&self, _e: &str, _d: &str) {}
    fn log_tail(&self, _n: usize) -> Vec<String> {
        Vec::new()
    }
}

fn playlist(n: usize) -> Playlist {
    Playlist {
        id: "cf070".into(),
        name: "create first".into(),
        cover: None,
        total: n,
        tracks: (0..n)
            .map(|i| Track {
                title: format!("first song {i:04}"),
                artist: format!("first artist {i:04}"),
                album: String::new(),
                duration_ms: 180_000,
            })
            .collect(),
    }
}

fn setup() -> (Arc<Mutex<State>>, Arc<FakeStore>, Arc<Engine>) {
    let pl = playlist(N);
    let mut lookup = HashMap::new();
    for (i, t) in pl.tracks.iter().enumerate() {
        let q = matching::queries(t)[0].clone();
        lookup.insert(
            q,
            Candidate {
                video_id: format!("v{i:04}"),
                title: t.title.clone(),
                artist: t.artist.clone(),
                album: String::new(),
                duration_s: Some(180),
                ..Candidate::default()
            },
        );
    }
    let view: Arc<Mutex<Option<Arc<Engine>>>> = Arc::new(Mutex::new(None));
    let view_for_check = view.clone();
    let check: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
        view_for_check
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|e| e.snapshot().playlist_id == "CF070")
    });
    let yt = Arc::new(FakeYt {
        st: Arc::new(Mutex::new(State::default())),
        lookup,
        view_ok: check,
    });
    let store = Arc::new(FakeStore::default());
    let engine = Engine::new(store.clone(), yt.clone(), Arc::new(FakeSpotify(pl)));
    engine.set_pace(Duration::ZERO, Duration::ZERO, Duration::ZERO);
    *view.lock().unwrap() = Some(engine.clone());
    (yt.st.clone(), store, engine)
}

async fn wait_idle(e: &Engine) {
    for _ in 0..10_000 {
        if !e.snapshot().live {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("run did not finish");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_then_first_search_then_first_append_then_remaining_searches() {
    let (state, store, engine) = setup();
    engine.start(URL.into(), None, Privacy::Private).unwrap();
    wait_idle(&engine).await;
    let ev = state.lock().unwrap().events.clone();
    assert_eq!(ev[0], "create:0", "create is first and carries no ids");
    assert_eq!(ev[1], "view_ok", "its id is published before any search");
    let first_search = ev.iter().position(|e| e.starts_with("search:")).unwrap();
    let first_add = ev.iter().position(|e| e.starts_with("add:")).unwrap();
    assert!(first_search < first_add, "search precedes append");
    let after = ev[first_add + 1..].iter().any(|e| e.starts_with("search:"));
    assert!(after, "the remaining searches run after the first append");
    let want: Vec<String> = (0..25).map(|i| format!("v{i:04}")).collect();
    let got = ev[first_add].strip_prefix("add:").unwrap().to_string();
    assert_eq!(
        got,
        want.join(","),
        "first append ids are exact and ordered"
    );
    assert!(
        !ev.iter().any(|e| e.starts_with("add_one:")),
        "appends use the batched method"
    );
    let snap = engine.snapshot();
    assert_eq!(snap.counts.added, N);
    assert_eq!(snap.counts.skipped, 0);
    let rec = store.0.lock().unwrap().get("cf070").cloned().unwrap();
    assert_eq!(rec.playlist_id, "CF070");
    assert_eq!(rec.plan.len(), N);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_create_rejection_has_no_second_create_and_no_search() {
    let (state, _store, engine) = setup();
    state.lock().unwrap().create_reject = Some("YouTube refused the create HTTP 403".into());
    engine.start(URL.into(), None, Privacy::Private).unwrap();
    wait_idle(&engine).await;
    let st = state.lock().unwrap();
    assert_eq!(st.create_calls, 1, "no second or blind create");
    assert_eq!(st.events, vec!["create:0".to_string()]);
    let err = engine.snapshot().error.clone().unwrap_or_default();
    assert!(
        err.contains("HTTP 403"),
        "the verdict text must surface: {err}"
    );
    engine.start(URL.into(), None, Privacy::Private).unwrap();
    wait_idle(&engine).await;
    assert_eq!(st.create_calls, 1, "a rejected create is never replayed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsure_batch_is_frozen_durably_and_never_sent_twice() {
    let (state, store, engine) = setup();
    let mut replies = vec![AddReply::Added; 25];
    replies[0] = AddReply::Unsure("HTTP 429 — not resending".into());
    state.lock().unwrap().batch_replies.push_back(replies);
    engine.start(URL.into(), None, Privacy::Private).unwrap();
    wait_idle(&engine).await;
    let first: Vec<String> = state.lock().unwrap().events.clone();
    let frozen = "v0000";
    let rec = store.0.lock().unwrap().get("cf070").cloned().unwrap();
    assert!(
        rec.unknown.iter().any(|(id, _)| id == frozen),
        "the ambiguity is on disk"
    );
    state.lock().unwrap().events.clear();
    engine.start(URL.into(), None, Privacy::Private).unwrap();
    wait_idle(&engine).await;
    let second = state.lock().unwrap().events.clone();
    assert!(
        !second.iter().any(|e| e.contains(frozen)),
        "the frozen id is never sent again: {second:?}"
    );
    assert!(
        first.iter().any(|e| e.starts_with("add:")),
        "the first run did append"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lost_create_reply_is_an_ambiguous_terminal_state_and_never_replayed() {
    let (state, _store, engine) = setup();
    state.lock().unwrap().create_lost = true;
    engine.start(URL.into(), None, Privacy::Private).unwrap();
    wait_idle(&engine).await;
    let first_error = engine.snapshot().error.clone().unwrap_or_default();
    assert!(
        first_error.contains("reply was lost"),
        "error was {first_error}"
    );
    state.lock().unwrap().events.clear();
    engine.start(URL.into(), None, Privacy::Private).unwrap();
    wait_idle(&engine).await;
    let st = state.lock().unwrap();
    assert_eq!(st.create_calls, 1, "a lost create is never replayed");
    assert_eq!(
        st.events,
        Vec::<String>::new(),
        "no create, search or append after the ambiguity"
    );
    assert!(engine.snapshot().error.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_global_duplicate_answer_never_skips_the_remaining_ids() {
    let (state, _store, engine) = setup();
    state.lock().unwrap().global_duplicate_batch = Some(1);
    engine.start(URL.into(), None, Privacy::Private).unwrap();
    wait_idle(&engine).await;
    let snap = engine.snapshot();
    assert_eq!(
        snap.counts.duplicate, 0,
        "a global duplicate is not many skips"
    );
    assert_eq!(snap.counts.skipped, 0);
    let st = state.lock().unwrap();
    let later = st
        .events
        .iter()
        .filter(|e| e.starts_with("add:"))
        .nth(1)
        .unwrap();
    let ids: Vec<&str> = later.strip_prefix("add:").unwrap().split(',').collect();
    assert_eq!(
        ids.len(),
        35,
        "the later append batch carries the remaining ids"
    );
    assert_eq!(
        snap.counts.unverified, 35,
        "every id needs attention, none was skipped"
    );
}
