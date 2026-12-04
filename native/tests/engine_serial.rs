use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sp2yt::engine::{Engine, ALREADY_RUNNING};
use sp2yt::matching;
use sp2yt::model::*;
use tokio::sync::Semaphore;

const URL: &str = "https://open.spotify.com/playlist/sp";

#[derive(Default)]
struct YtState {
    entries: Vec<String>,
    add_log: Vec<String>,
    create_calls: usize,
    add_calls: usize,
}

struct FakeYt {
    state: Mutex<YtState>,
    candidates: HashMap<String, Candidate>,
    cancel_at: AtomicUsize,
    cancel_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    fired: AtomicBool,
}

impl FakeYt {
    fn new(candidates: HashMap<String, Candidate>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(YtState::default()),
            candidates,
            cancel_at: AtomicUsize::new(usize::MAX),
            cancel_hook: Mutex::new(None),
            fired: AtomicBool::new(false),
        })
    }

    fn arm_cancel(&self, after_adds: usize, hook: Arc<dyn Fn() + Send + Sync>) {
        *self.cancel_hook.lock().unwrap() = Some(hook);
        self.cancel_at.store(after_adds, Ordering::SeqCst);
    }

    fn create_calls(&self) -> usize {
        self.state.lock().unwrap().create_calls
    }

    fn add_count(&self) -> usize {
        self.state.lock().unwrap().add_calls
    }

    fn add_log(&self) -> Vec<String> {
        self.state.lock().unwrap().add_log.clone()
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
        st.entries.extend(ids.iter().cloned());
        Ok(CreateReply {
            playlist_id: "PL".into(),
            url: "https://music.youtube.com/playlist?list=PL".into(),
            title: title.to_string(),
        })
    }

    async fn add_one(&self, _playlist_id: &str, video_id: &str) -> Result<AddReply> {
        let (count, hook) = {
            let mut st = self.state.lock().unwrap();
            st.add_calls += 1;
            st.add_log.push(video_id.to_string());
            st.entries.push(video_id.to_string());
            (st.add_calls, self.cancel_hook.lock().unwrap().clone())
        };
        if count == self.cancel_at.load(Ordering::SeqCst)
            && !self.fired.swap(true, Ordering::SeqCst)
        {
            if let Some(hook) = hook {
                hook();
            }
        }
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
        Ok(PlaylistRead {
            playlist_id: "PL".into(),
            title: "fake".into(),
            entries: self.state.lock().unwrap().entries.clone(),
            complete: true,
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
    gate: Arc<Semaphore>,
}

#[async_trait::async_trait]
impl SpotifyApi for FakeSpotify {
    async fn fetch_playlist(&self, _url: &str) -> Result<Playlist> {
        let _permit = self.gate.clone().acquire_owned().await.unwrap();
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

async fn wait_idle(engine: &Engine) {
    for _ in 0..5000 {
        if !engine.snapshot().live {
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("transfer did not finish");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn second_start_while_running_is_refused_without_duplication_or_panic() {
    let n = 60;
    let (playlist, candidates) = fixture(n);
    let gate = Arc::new(Semaphore::new(0));
    let yt = FakeYt::new(candidates);
    let spotify = Arc::new(FakeSpotify {
        playlist,
        gate: gate.clone(),
    });
    let engine = Engine::new(Arc::new(FakeStore::default()), yt.clone(), spotify);

    let first = engine
        .start(URL.into(), None, Privacy::Private)
        .expect("first start is accepted");
    assert!(
        engine.snapshot().live,
        "first start claims the running state"
    );

    let second = engine.start(URL.into(), None, Privacy::Private);
    let err = match second {
        Ok(id) => panic!("second start was accepted as run {id} while run {first} was live"),
        Err(err) => err,
    };
    assert_eq!(err.msg, ALREADY_RUNNING, "refusal names the state");
    assert_eq!(
        engine.snapshot().run_id,
        first,
        "refusal does not replace the run id"
    );
    assert_eq!(yt.create_calls(), 0, "refused start created no transfer");

    gate.add_permits(16);
    wait_idle(&engine).await;

    assert_eq!(yt.create_calls(), 1, "one create, not two competing runs");
    assert_eq!(engine.row_count(), n, "no duplicate rows");
    assert_eq!(yt.add_log().len(), n, "one set of batched adds, not two");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_flag_stops_further_sends() {
    let n = 60;
    let (playlist, candidates) = fixture(n);
    let gate = Arc::new(Semaphore::new(0));
    let yt = FakeYt::new(candidates);
    let spotify = Arc::new(FakeSpotify {
        playlist,
        gate: gate.clone(),
    });
    let engine = Engine::new(Arc::new(FakeStore::default()), yt.clone(), spotify);

    let run_id = engine
        .start(URL.into(), None, Privacy::Private)
        .expect("first start is accepted");
    engine.cancel(run_id);

    let second = engine.start(URL.into(), None, Privacy::Private);
    assert!(
        second.is_err(),
        "a restart attempt cannot clear the cancel flag"
    );

    gate.add_permits(16);
    wait_idle(&engine).await;

    assert_eq!(yt.add_count(), 0, "no slice was sent after cancel");
    let tail = engine.rows_page(0, n);
    assert!(
        tail.iter().all(|r| r.outcome == Outcome::NotSent),
        "every unsent copy is marked not sent"
    );
}

#[test]
fn start_from_a_thread_with_no_ambient_runtime_is_accepted() {
    let n = 4;
    let (playlist, candidates) = fixture(n);
    let gate = Arc::new(Semaphore::new(0));
    let yt = FakeYt::new(candidates);
    let spotify = Arc::new(FakeSpotify {
        playlist,
        gate: gate.clone(),
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    let engine = Engine::new(Arc::new(FakeStore::default()), yt.clone(), spotify);
    engine.set_runtime(rt.handle().clone());

    let started = std::thread::spawn({
        let engine = engine.clone();
        move || engine.start(URL.into(), None, Privacy::Private)
    })
    .join()
    .expect("the start thread does not panic");

    let run_id =
        started.expect("a start from a thread with no ambient runtime is accepted once attached");
    assert_eq!(engine.snapshot().run_id, run_id, "the run is claimed");
    assert!(engine.snapshot().live, "the run is live");
}
