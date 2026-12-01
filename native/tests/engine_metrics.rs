use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use sp2yt::engine::{
    add_batch_metric, completion_metric, cover_metric, search_page_metric, PaceReport,
    METRIC_LINE_MAX,
};
use sp2yt::model::{AppError, Candidate, Created, Result, Settings, Store};
use sp2yt::store::SqliteStore;
use sp2yt::youtube::{search_cache_hits, search_cached};

fn pace() -> PaceReport {
    PaceReport {
        adds: 3,
        searches: 12,
        reads: 4,
        backoffs: 0,
        retry_after: 1,
        cooldown_waits: 2,
    }
}

#[test]
fn search_page_line_is_exact() {
    assert_eq!(
        search_page_metric(8, 1240, 6, 2, 0, false),
        "page search q=8 1240ms hit=6 miss=2 cd=0 r=0"
    );
    assert_eq!(
        search_page_metric(1, 3, 0, 1, 1, true),
        "page search q=1 3ms hit=0 miss=1 cd=1 r=1"
    );
}

#[test]
fn add_batch_line_is_exact() {
    assert_eq!(
        add_batch_metric(100, 990, false),
        "add batch n=100 990ms inline=0"
    );
    assert_eq!(
        add_batch_metric(50, 12, true),
        "add batch n=50 12ms inline=1"
    );
}

#[test]
fn completion_line_uses_one_instrumented_counter_set() {
    assert_eq!(
        completion_metric(4820, 12, 12, 9, 3, 2, 990, &pace()),
        "done set=inst wall=4820ms pages=12 q=12 hit=9 miss=3 cd=2 add=990ms pace=3/12/4/0/1/2"
    );
}

#[test]
fn cover_success_line_is_exact() {
    assert_eq!(cover_metric(&Ok(())), "cover ok");
}

#[test]
fn cover_failure_line_is_exact_with_status_and_body() {
    let err =
        AppError::write(r#"cover attach was refused HTTP 403: {"error":"thumbnail not allowed"}"#);
    assert_eq!(
        cover_metric(&Err(err)),
        r#"cover fail http=403 cover attach was refused HTTP 403: {"error":"thumbnail not allowed"}"#
    );
}

#[test]
fn cover_failure_falls_back_to_err_kind() {
    assert_eq!(
        cover_metric(&Err(AppError::parse("cover upload carried no blob id"))),
        "cover fail kind=parse cover upload carried no blob id"
    );
    assert_eq!(
        cover_metric(&Err(AppError::transient("timed out\n\twhile\twaiting"))),
        "cover fail kind=transient timed out while waiting"
    );
}

#[test]
fn cover_failure_collapses_whitespace_and_caps_the_whole_line() {
    let body = format!("HTTP 500 refused: {}", "line one\n\tline two ".repeat(40));
    let line = cover_metric(&Err(AppError::write(body)));
    assert!(line.starts_with("cover fail http=500 HTTP 500 refused: line one line two "));
    assert!(!line.contains('\n') && !line.contains('\t') && !line.contains("  "));
    assert!(
        line.chars().count() + " run=18446744073709551615".len() <= METRIC_LINE_MAX,
        "the run tag must survive the {METRIC_LINE_MAX}-char cap: {line}"
    );
}

#[test]
fn every_metric_line_fits_the_file_budget() {
    for line in [
        search_page_metric(8, 1240, 6, 2, 0, false),
        add_batch_metric(100, 990, false),
        completion_metric(4820, 12, 12, 9, 3, 2, 990, &pace()),
        cover_metric(&Ok(())),
    ] {
        assert!(
            line.chars().count() <= METRIC_LINE_MAX,
            "{line} exceeds {METRIC_LINE_MAX}"
        );
    }
}

#[test]
fn absent_counters_print_as_zero_not_none() {
    let page = search_page_metric(0, 0, 0, 0, 0, false);
    assert_eq!(page, "page search q=0 0ms hit=0 miss=0 cd=0 r=0");
    let batch = add_batch_metric(0, 0, false);
    assert_eq!(batch, "add batch n=0 0ms inline=0");
    let done = completion_metric(0, 0, 0, 0, 0, 0, 0, &PaceReport::default());
    assert_eq!(
        done,
        "done set=inst wall=0ms pages=0 q=0 hit=0 miss=0 cd=0 add=0ms pace=0/0/0/0/0/0"
    );
    for line in [page, batch, done] {
        assert!(!line.contains("None"), "{line} leaked an absent value");
        assert!(
            line.bytes().all(|b| b.is_ascii()),
            "{line} depends on locale or unicode numerals"
        );
    }
}

#[derive(Default)]
struct CountingStore {
    gets: AtomicUsize,
    hit: bool,
}

impl CountingStore {
    fn new(hit: bool) -> Self {
        Self {
            gets: AtomicUsize::new(0),
            hit,
        }
    }
}

impl Store for CountingStore {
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
    fn created_load(&self, _spotify_id: &str) -> Option<Created> {
        None
    }
    fn created_save(&self, _c: &Created) -> Result<()> {
        Ok(())
    }
    fn created_clear(&self, _spotify_id: &str) -> Result<()> {
        Ok(())
    }
    fn search_cache_get(&self, _key: &str) -> Option<Vec<Candidate>> {
        self.gets.fetch_add(1, Ordering::SeqCst);
        if self.hit {
            Some(vec![Candidate::default()])
        } else {
            None
        }
    }
    fn search_cache_put(&self, _key: &str, _cands: &[Candidate]) -> Result<()> {
        Ok(())
    }
    fn log(&self, _event: &str, _detail: &str) {}
    fn log_tail(&self, _n: usize) -> Vec<String> {
        Vec::new()
    }
}

#[test]
fn cache_lookup_happens_once_on_both_hit_and_miss() {
    let before = search_cache_hits();
    let hit = CountingStore::new(true);
    assert!(search_cached(&hit, "song one").is_some());
    assert_eq!(hit.gets.load(Ordering::SeqCst), 1, "one get on a hit");
    assert_eq!(search_cache_hits(), before + 1, "the hit is reported");

    let miss = CountingStore::new(false);
    let before = search_cache_hits();
    assert!(search_cached(&miss, "song two").is_none());
    assert_eq!(miss.gets.load(Ordering::SeqCst), 1, "one get on a miss");
    assert_eq!(
        search_cache_hits(),
        before,
        "a miss is not counted as a hit"
    );
}

#[test]
fn file_metrics_never_add_an_audit_row() {
    let dir = std::env::temp_dir().join(format!(
        "sp2yt-metric-file-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let store: Arc<SqliteStore> = SqliteStore::open_in(&dir).unwrap();
    let line = "page search q=1 3ms hit=0 miss=1 cd=0 r=0 run=1";
    sp2yt::store::metric_log(line);
    let tail = store.log_tail(50);
    assert!(
        !tail.iter().any(|row| row.contains("page search")),
        "a metric must not enter the audit table: {tail:?}"
    );
    let file = std::fs::read_to_string(dir.join("native.log")).unwrap_or_default();
    assert!(
        file.lines()
            .any(|row| row.contains(" metric ") && row.ends_with(line)),
        "the metric must be in native.log: {file:?}"
    );
    assert!(
        file.lines()
            .filter(|row| row.contains(" metric "))
            .all(|row| row.len() <= METRIC_LINE_MAX + 32),
        "metric file lines stay short: {file:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
