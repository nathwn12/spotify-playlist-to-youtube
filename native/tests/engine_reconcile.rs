use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sp2yt::engine::Engine;
use sp2yt::matching;
use sp2yt::model::*;

const URL: &str = "https://open.spotify.com/playlist/sp";
const TRACKS: usize = 47;
const SKIPPED: usize = 0;
const RENAMED: usize = 13;

#[derive(Default)]
struct YtState {
    entries: Vec<String>,
    reads: usize,
    adds: usize,
}

struct FakeYt {
    state: Mutex<YtState>,
    candidates: HashMap<String, Vec<Candidate>>,
    renames: HashMap<String, String>,
}

impl FakeYt {
    fn read_count(&self) -> usize {
        self.state.lock().unwrap().reads
    }
    fn add_count(&self) -> usize {
        self.state.lock().unwrap().adds
    }
}

#[async_trait::async_trait]
impl YtApi for FakeYt {
    async fn search(&self, query: &str) -> Result<Vec<Candidate>> {
        Ok(self.candidates.get(query).cloned().unwrap_or_default())
    }

    async fn search_batch(
        &self,
        queries: Vec<String>,
        _workers: usize,
    ) -> Vec<Result<Vec<Candidate>>> {
        queries
            .into_iter()
            .map(|q| Ok(self.candidates.get(&q).cloned().unwrap_or_default()))
            .collect()
    }

    async fn create_playlist(
        &self,
        title: &str,
        _privacy: Privacy,
        ids: &[String],
    ) -> Result<CreateReply> {
        let mut st = self.state.lock().unwrap();
        let mut entries: Vec<String> = ids
            .iter()
            .map(|id| self.renames.get(id).cloned().unwrap_or_else(|| id.clone()))
            .collect();
        if let Some(first) = entries.first().cloned() {
            entries.push(first);
        }
        st.entries = entries;
        Ok(CreateReply {
            playlist_id: "PL".into(),
            url: "https://music.youtube.com/playlist?list=PL".into(),
            title: title.to_string(),
        })
    }

    async fn add_one(&self, _playlist_id: &str, _video_id: &str) -> Result<AddReply> {
        self.state.lock().unwrap().adds += 1;
        Ok(AddReply::Added)
    }

    async fn read_playlist(&self, _playlist_id: &str) -> Result<PlaylistRead> {
        let mut st = self.state.lock().unwrap();
        st.reads += 1;
        Ok(PlaylistRead {
            playlist_id: "PL".into(),
            title: "fake".into(),
            entries: st.entries.clone(),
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

fn setup(ghost: bool) -> (Arc<FakeYt>, Arc<FakeStore>, Arc<Engine>) {
    let tracks: Vec<Track> = (0..TRACKS)
        .map(|i| Track {
            title: format!("Track {i}"),
            artist: "Test Artist".into(),
            album: "Test Album".into(),
            duration_ms: 180_000,
        })
        .collect();
    let mut candidates: HashMap<String, Vec<Candidate>> = HashMap::new();
    let mut renames: HashMap<String, String> = HashMap::new();
    for i in SKIPPED + 1..TRACKS {
        let planned = format!("vid{i:08}");
        let mut cands = vec![Candidate {
            video_id: planned.clone(),
            title: tracks[i].title.clone(),
            artist: tracks[i].artist.clone(),
            album: tracks[i].album.clone(),
            duration_s: Some(180),
        }];
        if i <= RENAMED {
            let alternate = if ghost {
                format!("ghost{i:06}")
            } else {
                format!("alt{i:08}")
            };
            renames.insert(planned.clone(), alternate.clone());
            if !ghost {
                cands.push(Candidate {
                    video_id: alternate,
                    title: tracks[i].title.clone(),
                    artist: tracks[i].artist.clone(),
                    album: tracks[i].album.clone(),
                    duration_s: Some(175),
                });
            }
        }
        for query in matching::queries(&tracks[i]) {
            candidates.insert(query, cands.clone());
        }
    }
    let yt = Arc::new(FakeYt {
        state: Mutex::new(YtState::default()),
        candidates,
        renames,
    });
    let store = Arc::new(FakeStore::default());
    let playlist = Playlist {
        id: "sp".into(),
        name: "Recorded list".into(),
        cover: None,
        total: TRACKS,
        tracks,
    };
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inline_read_reconciles_renamed_tracks_and_completes() {
    let (yt, store, engine) = setup(false);
    start(&engine);
    wait_idle(&engine).await;

    let rec = store.created_load("sp").unwrap();
    let snap = engine.snapshot();
    assert_eq!(rec.plan.len(), 46, "one row had no candidate");
    assert_eq!(rec.floor, 47, "the read saw all 47 entries");
    assert!(
        rec.unknown.is_empty(),
        "tracks present under a different id are not unknown: {:?}",
        rec.unknown
    );
    assert!(rec.complete, "a complete read proved every intended copy");
    assert_eq!(snap.counts.unverified, 0, "no copy is left unverified");
    assert_eq!(snap.counts.added, 46, "every planned copy landed");
    assert_eq!(yt.add_count(), 0, "the whole plan travelled inline");
    assert!(
        snap.summary.contains("added 46 of 47"),
        "the summary names the true added count: {}",
        snap.summary
    );
    assert!(
        !snap.summary.contains("needs a look 13"),
        "the 13 reconciled tracks are no longer reported: {}",
        snap.summary
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_after_reconciliation_sends_nothing_twice() {
    let (yt, store, engine) = setup(false);
    start(&engine);
    wait_idle(&engine).await;
    assert!(store.created_load("sp").unwrap().complete);
    let reads = yt.read_count();

    start(&engine);
    wait_idle(&engine).await;

    assert_eq!(
        yt.add_count(),
        0,
        "a retry never re-adds a reconciled track"
    );
    assert!(
        yt.read_count() > reads,
        "the retry checked the playlist again"
    );
    let rec = store.created_load("sp").unwrap();
    assert!(rec.unknown.is_empty(), "the cleared doubts stay cleared");
    assert!(rec.complete, "the retry stays complete");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inline_path_rereads_before_it_decides() {
    let (yt, store, engine) = setup(false);
    start(&engine);
    wait_idle(&engine).await;
    assert!(
        yt.read_count() >= 2,
        "one create read is not trusted; got {} reads",
        yt.read_count()
    );
    assert!(store.created_load("sp").unwrap().complete);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn absent_tracks_stay_unknown_when_no_identity_matches() {
    let (yt, store, engine) = setup(true);
    start(&engine);
    wait_idle(&engine).await;

    let rec = store.created_load("sp").unwrap();
    let snap = engine.snapshot();
    assert_eq!(
        rec.unknown.len(),
        13,
        "a read under unrelated ids proves nothing"
    );
    assert!(rec.unknown.iter().all(|(_, need)| *need == 1));
    assert!(!rec.complete, "an unresolved doubt is not complete");
    assert_eq!(snap.counts.unverified, 13);
    assert!(
        snap.summary.contains("needs a look 13"),
        "the honest unknown is still named: {}",
        snap.summary
    );
    let _ = yt;
}

#[test]
fn created_record_keeps_its_original_field_set_and_legacy_records_load() {
    let legacy = r#"{"spotify_id":"sp","playlist_id":"PL","url":"u","title":"t","plan":["a","b"],"unknown":[["a",1]],"floor":2,"complete":false,"created_at":123}"#;
    let c: Created = serde_json::from_str(legacy).unwrap();
    assert_eq!(c.spotify_id, "sp");
    assert_eq!(c.plan, vec!["a", "b"]);
    assert_eq!(c.unknown, vec![("a".to_string(), 1)]);
    assert_eq!(c.floor, 2);
    assert!(!c.complete);
    assert_eq!(c.created_at, 123);

    let value = serde_json::to_value(&c).unwrap();
    let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
    assert_eq!(
        keys.len(),
        9,
        "no identity map was added to created.json: {keys:?}"
    );
    for key in [
        "spotify_id",
        "playlist_id",
        "url",
        "title",
        "plan",
        "unknown",
        "floor",
        "complete",
        "created_at",
    ] {
        assert!(
            keys.contains(&&key.to_string()),
            "missing legacy field {key}"
        );
    }
}
