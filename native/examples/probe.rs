use sp2yt::model::YtApi;
use sp2yt::{store, youtube};

#[tokio::main]
async fn main() {
    let dir = std::env::temp_dir().join(format!("sp2yt-probe-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    std::env::set_var("APPDATA", dir.to_string_lossy().to_string());
    let st = store::open().expect("store");
    let yt = youtube::Client::new(st);
    match yt.search("Babydoll Jamie Miller").await {
        Ok(c) => println!("ok {} candidates", c.len()),
        Err(e) => println!("ERR kind={:?} msg={}", e.kind, e.msg),
    }
    let batch = yt
        .search_batch(vec!["Babydoll Jamie Miller".into(), "Babydoll".into()], 2)
        .await;
    for (i, r) in batch.iter().enumerate() {
        match r {
            Ok(c) => println!("batch{i}: ok {} cands", c.len()),
            Err(e) => println!("batch{i}: ERR {:?} {}", e.kind, e.msg),
        }
    }
}
