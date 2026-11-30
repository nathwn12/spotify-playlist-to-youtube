//! Live, keyless acceptance: real Spotify read + real YouTube Music search
//! through the engine's production path, no cookie, no write. Ignored by default.
//!
//! Run: cargo test --test live_parity -- --ignored --nocapture

use std::sync::Arc;
use std::time::Instant;

use sp2yt::engine::Engine;
use sp2yt::model::{Outcome, Playlist, SpotifyApi, Track};
use sp2yt::{spotify, store, youtube};

const PLAYLIST: &str = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M";
const ROWS: usize = 25;

const BASELINE_IDS: [&str; 25] = [
    "8g25GeJgxgs",
    "ljAH6jNaApU",
    "JWxoRY7AFSw",
    "h-zuG75Ds-w",
    "DPEodkHzH-s",
    "a4tdS3IB294",
    "BVR3k32x9h0",
    "cmzCwz4NkOA",
    "B452TVVco2Q",
    "MX7FSAnRPug",
    "-YOpbOA8-5o",
    "jiC-FwD3KwY",
    "fO_Z9W1OEfs",
    "xukbqwRuN5w",
    "fsGjRf-N71I",
    "mh4AQkw4Jjc",
    "V-uIp-WuD60",
    "lFQdcPTTzSg",
    "UnuEzP1rDLY",
    "9KcnxA36s04",
    "nyNm-dVBMoo",
    "oQfWa3WQXqg",
    "0lI_KzhfIBk",
    "vOfyxPRunFM",
    "3triLkS0nq4",
];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "hits open.spotify.com and music.youtube.com"]
async fn keyless_read_and_search_matches_the_python_baseline() {
    let dir = std::env::temp_dir().join(format!("sp2yt-live-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    std::env::set_var("APPDATA", dir.to_string_lossy().to_string());

    let st = store::open().expect("store");
    let sp = Arc::new(spotify::SpotifyClient::new());
    let yt = Arc::new(youtube::Client::new(st.clone()));
    let engine = Engine::new(st, yt, sp.clone());

    let t0 = Instant::now();
    let pl: Playlist = sp.fetch_playlist(PLAYLIST).await.expect("spotify read");
    let read_s = t0.elapsed().as_secs_f64();
    assert_eq!(pl.tracks.len(), pl.total, "short read must be refused");

    let tracks: Vec<Track> = pl.tracks.iter().take(ROWS).cloned().collect();
    let t1 = Instant::now();
    let rows = engine.search_rows(&tracks).await;
    let search_s = t1.elapsed().as_secs_f64();
    assert_eq!(rows.len(), ROWS);

    let got = rows
        .iter()
        .filter(|r| r.outcome == Outcome::Matched)
        .count();
    let same = rows
        .iter()
        .zip(BASELINE_IDS.iter())
        .filter(|(r, b)| r.video_id.as_deref() == Some(**b))
        .count();
    println!("spotify read {read_s:.2}s  search {search_s:.2}s  matched {got}/{ROWS}  same-id {same}/{ROWS}");
    for (i, r) in rows.iter().enumerate() {
        println!(
            "  {:>2} {} {} {}",
            i + 1,
            r.video_id.as_deref().unwrap_or("-"),
            r.outcome.label(),
            tracks[i].title
        );
    }

    assert!(
        got >= 24,
        "match rate {got}/{ROWS} fell below the 24/25 floor"
    );
    assert!(
        search_s < 3.0,
        "search {search_s:.2}s missed the 3s floor (python 19.5s)"
    );
}
