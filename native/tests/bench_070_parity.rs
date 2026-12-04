use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use sha1::{Digest, Sha1};
use sp2yt::engine::Engine;
use sp2yt::matching;
use sp2yt::model::*;

const URL: &str = "https://open.spotify.com/playlist/bench070";
const N: usize = 2000;

#[derive(Default)]
struct Counters {
    spotify: AtomicUsize,
    searches: AtomicUsize,
    adds: AtomicUsize,
    reads: AtomicUsize,
    workers: AtomicUsize,
    spotify_ns: AtomicU64,
    search_ns: AtomicU64,
    add_ns: AtomicU64,
}

struct FakeYt {
    c: Arc<Counters>,
    lookup: HashMap<String, (usize, Candidate)>,
    entries: Mutex<Vec<String>>,
    creates: Mutex<Vec<usize>>,
    slices: Mutex<Vec<usize>>,
    since_read: AtomicUsize,
}

#[async_trait]
impl YtApi for FakeYt {
    async fn search(&self, query: &str) -> Result<Vec<Candidate>> {
        Ok(self
            .lookup
            .get(query)
            .map(|(_, c)| vec![c.clone()])
            .unwrap_or_default())
    }
    async fn search_batch(
        &self,
        queries: Vec<String>,
        workers: usize,
    ) -> Vec<Result<Vec<Candidate>>> {
        self.c.searches.fetch_add(1, Ordering::SeqCst);
        self.c.workers.fetch_max(workers, Ordering::SeqCst);
        let t = Instant::now();
        let out = queries
            .iter()
            .map(|q| {
                Ok(self
                    .lookup
                    .get(q)
                    .map(|(_, c)| vec![c.clone()])
                    .unwrap_or_default())
            })
            .collect();
        self.c
            .search_ns
            .fetch_add(t.elapsed().as_nanos() as u64, Ordering::SeqCst);
        out
    }
    async fn create_playlist(
        &self,
        title: &str,
        _privacy: Privacy,
        ids: &[String],
    ) -> Result<CreateReply> {
        self.creates.lock().unwrap().push(ids.len());
        let mut entries = self.entries.lock().unwrap();
        for id in ids {
            if !id.is_empty() {
                entries.push(id.clone());
            }
        }
        drop(entries);
        Ok(CreateReply {
            playlist_id: "BENCH070".into(),
            url: "https://music.youtube.com/playlist?list=BENCH070".into(),
            title: title.to_string(),
        })
    }
    async fn add_one(&self, _playlist_id: &str, video_id: &str) -> Result<AddReply> {
        let t = Instant::now();
        self.c.adds.fetch_add(1, Ordering::SeqCst);
        self.since_read.fetch_add(1, Ordering::SeqCst);
        self.entries.lock().unwrap().push(video_id.to_string());
        self.c
            .add_ns
            .fetch_add(t.elapsed().as_nanos() as u64, Ordering::SeqCst);
        Ok(AddReply::Added)
    }
    async fn read_playlist(&self, _playlist_id: &str) -> Result<PlaylistRead> {
        self.c.reads.fetch_add(1, Ordering::SeqCst);
        self.slices
            .lock()
            .unwrap()
            .push(self.since_read.swap(0, Ordering::SeqCst));
        Ok(PlaylistRead {
            playlist_id: "BENCH070".into(),
            title: "bench".into(),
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

struct FakeSpotify {
    pl: Playlist,
    c: Arc<Counters>,
}

#[async_trait]
impl SpotifyApi for FakeSpotify {
    async fn fetch_playlist(&self, _url: &str) -> Result<Playlist> {
        let t = Instant::now();
        self.c.spotify.fetch_add(1, Ordering::SeqCst);
        let out = self.pl.clone();
        self.c
            .spotify_ns
            .fetch_add(t.elapsed().as_nanos() as u64, Ordering::SeqCst);
        Ok(out)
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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}
fn digest(text: &str) -> String {
    hex(Sha1::digest(text.as_bytes()).as_slice())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bench_070_parity() {
    let tracks: Vec<Track> = (0..N)
        .map(|i| Track {
            title: format!("bench song {i:04}"),
            artist: format!("bench artist {i:04}"),
            album: String::new(),
            duration_ms: 180_000,
        })
        .collect();
    let mut fixture = String::new();
    let mut lookup: HashMap<String, (usize, Candidate)> = HashMap::new();
    for (i, t) in tracks.iter().enumerate() {
        fixture.push_str(&format!(
            "{}|{}|{}
",
            t.title, t.artist, t.duration_ms
        ));
        let cand = Candidate {
            video_id: format!("v{i:04}"),
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: String::new(),
            duration_s: Some(180),
            ..Candidate::default()
        };
        for q in matching::queries(t) {
            lookup.entry(q).or_insert((i, cand.clone()));
        }
    }
    let mut inputs = String::new();
    let mut keys: Vec<_> = lookup.keys().collect();
    keys.sort();
    for q in keys {
        inputs.push_str(q);
        inputs.push('\n');
    }

    let c = Arc::new(Counters::default());
    let yt = Arc::new(FakeYt {
        c: c.clone(),
        lookup,
        entries: Mutex::new(Vec::new()),
        creates: Mutex::new(Vec::new()),
        slices: Mutex::new(Vec::new()),
        since_read: AtomicUsize::new(0),
    });
    let spotify = Arc::new(FakeSpotify {
        pl: Playlist {
            id: "bench070".into(),
            name: "bench 070".into(),
            cover: None,
            total: N,
            tracks: tracks.clone(),
        },
        c: c.clone(),
    });
    let store = Arc::new(FakeStore::default());
    let engine = Engine::new(store.clone(), yt.clone(), spotify);
    engine.set_pace(Duration::ZERO, Duration::ZERO, Duration::ZERO);
    engine
        .start(URL.into(), None, Privacy::Private)
        .expect("bench start");
    for _ in 0..100_000 {
        if !engine.snapshot().live {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert!(!engine.snapshot().live, "the bench transfer must finish");
    let creates = yt.creates.lock().unwrap().clone();
    let slices = yt.slices.lock().unwrap().clone();
    let inline_copies: usize = creates.iter().sum();
    let append_copies = c.adds.load(Ordering::SeqCst);
    assert_eq!(
        inline_copies + append_copies,
        N,
        "create-inline copies plus observed appends equal the fixture"
    );
    assert_eq!(
        store.created_load("bench070").unwrap().plan.len(),
        N,
        "the created record plans every copy"
    );
    assert!(
        creates.iter().all(|n| *n <= 50),
        "create carries at most 50 inline ids"
    );
    assert!(
        !slices.is_empty() && slices.iter().all(|n| *n <= 100),
        "no append slice exceeds 100 ids"
    );

    let rank_start = Instant::now();
    for (i, t) in tracks.iter().enumerate() {
        let cand = Candidate {
            video_id: format!("v{i:04}"),
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: String::new(),
            duration_s: Some(180),
            ..Candidate::default()
        };
        assert!(matches!(
            matching::decide(t, &[cand]),
            matching::Decision::Matched { .. }
        ));
    }
    let rank_ns = rank_start.elapsed().as_nanos() as u64;

    let snap = engine.snapshot();
    let mut ordered = 0usize;
    for i in 0..N.min(engine.row_count()) {
        if engine.rows_page(i, 1)[0].video_id.as_deref() == Some(format!("v{i:04}").as_str()) {
            ordered += 1;
        }
    }
    assert_eq!(ordered, N, "every id is exact and in source order");
    assert_eq!(snap.counts.skipped, 0, "quality parity: nothing skipped");
    assert_eq!(snap.counts.added, N, "every copy was read back and added");
    assert!(
        store.created_load("bench070").unwrap().complete,
        "a complete read proved every copy"
    );
    for i in 0..engine.row_count() {
        let row = engine.rows_page(i, 1).remove(0);
        if row.outcome != Outcome::Added {
            assert!(
                !row.reason.trim().is_empty(),
                "row {i} ended {:?} without a reason",
                row.outcome
            );
        }
    }
    assert!(
        c.reads.load(Ordering::SeqCst) > 0,
        "playlist reads happened"
    );

    if std::env::var("SP2YT_BENCH").ok().as_deref() != Some("070") {
        return;
    }
    let secs = |ns: u64| format!("{:.6}", ns as f64 / 1_000_000_000.0);
    println!("bench fixture {}", digest(&fixture));
    println!("bench inputs {}", digest(&inputs));
    println!(
        "bench pacing concurrency={} delay_ms=0 retries=0",
        c.workers.load(Ordering::SeqCst).max(1)
    );
    println!(
        "bench stage spotify_read {}s",
        secs(c.spotify_ns.load(Ordering::SeqCst))
    );
    println!(
        "bench stage search {}s",
        secs(c.search_ns.load(Ordering::SeqCst))
    );
    println!("bench stage local_rank {}s", secs(rank_ns));
    println!("bench stage add {}s", secs(c.add_ns.load(Ordering::SeqCst)));
    println!(
        "bench request spotify_read {}",
        c.spotify.load(Ordering::SeqCst)
    );
    println!("bench request search {}", c.searches.load(Ordering::SeqCst));
    println!("bench request add_items {}", c.adds.load(Ordering::SeqCst));
    println!(
        "bench request read_playlist {}",
        c.reads.load(Ordering::SeqCst)
    );
    println!("bench identity video_id_ordered {ordered}/{N}");
}
