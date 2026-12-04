use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use unicode_normalization::UnicodeNormalization;

use crate::matching::{self, Decision};
use crate::model::*;

const CREATE_INLINE_MAX: usize = 50;
const TRANSFER_SLICE: usize = 100;
const SEARCH_BATCH: usize = 25;
const ADD_BATCH: usize = TRANSFER_SLICE;
const SEARCH_WORKERS_START: usize = 4;
const SEARCH_WORKERS_MIN: usize = 1;
const SEARCH_WORKERS_MAX: usize = 10;
const SOFT_SEARCH_MAX: usize = 8;
const SHORT_READ_REASON: &str =
    "not sent - YouTube's playlist read came back short; retry to continue";

/// YouTube playlist cap; a larger plan is split into sequential shards.
pub const YT_PLAYLIST_CAP: usize = 5000;
pub const ADD_INTERVAL: Duration = Duration::from_secs(1);
pub const SEARCH_INTERVAL: Duration = Duration::from_secs(1);
pub const THROTTLE_BACKOFF: Duration = Duration::from_secs(60);

static COOLDOWN: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
static NETWORK_PACING: AtomicBool = AtomicBool::new(false);
static PAGE_PACES: AtomicU64 = AtomicU64::new(0);
static PAGE_COOLDOWNS: AtomicU64 = AtomicU64::new(0);
static LAST_RETRY_AFTER: AtomicU64 = AtomicU64::new(0);
static PAGE_BACKOFF_CAP_NS: AtomicU64 = AtomicU64::new(86_400_000_000_000);
static METRIC_RUN_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageReport {
    pub paces: u64,
    pub cooldowns: u64,
    pub retry_after: u64,
}

/// The real network client turns pacing on; fakes keep runs instant.
pub fn enable_network_pacing() {
    NETWORK_PACING.store(true, Ordering::SeqCst);
}

fn pace_duration(d: Duration) -> Duration {
    if NETWORK_PACING.load(Ordering::SeqCst) {
        d
    } else {
        Duration::ZERO
    }
}

#[derive(Default)]
struct Pace {
    add_ns: AtomicU64,
    search_ns: AtomicU64,
    backoff_ns: AtomicU64,
    add_sleeps: AtomicU64,
    search_sleeps: AtomicU64,
    backoffs: AtomicU64,
    retry_after: AtomicU64,
    read_sleeps: AtomicU64,
    cooldown_waits: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PaceReport {
    pub adds: u64,
    pub searches: u64,
    pub reads: u64,
    pub backoffs: u64,
    pub retry_after: u64,
    pub cooldown_waits: u64,
}

impl Pace {
    fn add(&self) -> Duration {
        Duration::from_nanos(self.add_ns.load(Ordering::SeqCst))
    }
    fn search(&self) -> Duration {
        Duration::from_nanos(self.search_ns.load(Ordering::SeqCst))
    }
    fn backoff(&self) -> Duration {
        Duration::from_nanos(self.backoff_ns.load(Ordering::SeqCst))
    }
}

pub use crate::store::METRIC_LINE_MAX;

/// Pure, locale-free audit line for one search page. `r=1` means Retry-After was applied.
pub fn search_page_metric(
    queries: usize,
    elapsed_ms: u64,
    hits: usize,
    misses: usize,
    cooldowns: u64,
    retry_after: bool,
) -> String {
    format!(
        "page search q={queries} {elapsed_ms}ms hit={hits} miss={misses} cd={cooldowns} r={}",
        u8::from(retry_after)
    )
}

/// Pure audit line for one add batch. `inline=1` is the single create request, `0` is sliced.
pub fn add_batch_metric(count: usize, elapsed_ms: u64, inline: bool) -> String {
    format!(
        "add batch n={count} {elapsed_ms}ms inline={}",
        u8::from(inline)
    )
}

/// Pure cover-outcome line; the run tag is appended by the metric sink.
pub fn cover_metric(outcome: &Result<()>) -> String {
    match outcome {
        Ok(()) => "cover ok".to_string(),
        Err(err) => {
            let tag = match cover_http_status(&err.msg) {
                Some(status) => format!("http={status}"),
                None => format!("kind={}", format!("{:?}", err.kind).to_ascii_lowercase()),
            };
            let reason = collapse_cover_ws(&format!("{tag} {}", err.msg));
            let budget = METRIC_LINE_MAX
                .saturating_sub("cover fail ".len() + " run=18446744073709551615".len());
            let reason: String = reason.chars().take(budget).collect();
            format!("cover fail {reason}")
        }
    }
}

fn cover_http_status(msg: &str) -> Option<u16> {
    msg.match_indices("HTTP ").find_map(|(i, _)| {
        let digits: String = msg[i + 5..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .take(3)
            .collect();
        (digits.len() == 3).then(|| digits.parse().ok()).flatten()
    })
}

fn collapse_cover_ws(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                pending = true;
            }
        } else {
            if pending {
                out.push(' ');
                pending = false;
            }
            out.push(ch);
        }
    }
    out
}

/// Pure completion line. `set=inst` are run-scoped instrumented counters; `pace=` is the
/// cumulative PaceReport in add/search/read/backoff/retry/cooldown order.
pub fn completion_metric(
    wall_ms: u64,
    pages: u64,
    queries: u64,
    hits: u64,
    misses: u64,
    cooldowns: u64,
    add_ms: u64,
    pace: &PaceReport,
) -> String {
    format!(
        "done set=inst wall={wall_ms}ms pages={pages} q={queries} hit={hits} miss={misses} cd={cooldowns} add={add_ms}ms pace={}/{}/{}/{}/{}/{}",
        pace.adds, pace.searches, pace.reads, pace.backoffs, pace.retry_after, pace.cooldown_waits
    )
}

/// Additive stage line for the bench harness; existing metric keys are unchanged.
pub fn stage_metric(
    spotify_ms: u64,
    search_ms: u64,
    rank_ms: u64,
    add_ms: u64,
    requests: u64,
) -> String {
    format!(
        "stage set=inst spotify={spotify_ms}ms search={search_ms}ms rank={rank_ms}ms add={add_ms}ms req={requests}"
    )
}

/// Named state returned when a start arrives while a transfer is already live.
pub const ALREADY_RUNNING: &str = "already running";

type Decider = fn(&Track, &[Candidate]) -> Decision;

#[derive(Clone)]
struct Request {
    url: String,
    title: Option<String>,
    privacy: Privacy,
}

#[derive(Default)]
struct State {
    view: RunView,
    rows: Vec<Row>,
    row_slot: Vec<Option<usize>>,
    plan: Vec<String>,
    counts: Counts,
    version: u64,
    order_ok: bool,
    last: Option<Request>,
    spotify_ids: Vec<String>,
    active_run: u64,
    shard_offset: usize,
    read_evidence: ReadEvidence,
}

#[derive(Clone, Debug, Default)]
struct ReadEvidence {
    complete: bool,
    error: Option<String>,
}

struct Progressive<'a> {
    rec: &'a mut Created,
    entries: &'a mut Vec<String>,
    run_id: u64,
    appended: usize,
    flushed: bool,
}

impl<'a> Progressive<'a> {
    async fn flush(&mut self, engine: &Engine) -> Result<()> {
        let plan = engine.lock().plan.clone();
        let limit = plan.len().min(YT_PLAYLIST_CAP);
        if self.appended >= limit {
            return Ok(());
        }
        let todo: Vec<usize> = (self.appended..limit).collect();
        self.rec.plan = plan.clone();
        let _ = engine
            .send_slices(self.rec, &plan, &todo, self.entries, self.run_id)
            .await?;
        self.appended = limit;
        self.flushed = true;
        Ok(())
    }
}

pub struct Engine {
    store: SharedStore,
    yt: SharedYt,
    spotify: SharedSpotify,
    state: Mutex<State>,
    cancel: AtomicBool,
    short_read: AtomicBool,
    next_run: AtomicU64,
    search_worker_limit: AtomicU64,
    decider: Decider,
    runtime: OnceLock<tokio::runtime::Handle>,
    me: OnceLock<Weak<Engine>>,
    pace: Pace,
    pages: AtomicU64,
    queries: AtomicU64,
    hits: AtomicU64,
    misses: AtomicU64,
    cooldowns: AtomicU64,
    add_ms: AtomicU64,
    spotify_ms: AtomicU64,
    search_net_ms: AtomicU64,
    rank_ms: AtomicU64,
    requests: AtomicU64,
    metric_run: AtomicU64,
}

impl Engine {
    pub fn new(store: SharedStore, yt: SharedYt, spotify: SharedSpotify) -> Arc<Self> {
        Self::build(store, yt, spotify, matching::decide)
    }

    fn build(
        store: SharedStore,
        yt: SharedYt,
        spotify: SharedSpotify,
        decider: Decider,
    ) -> Arc<Self> {
        let engine = Arc::new(Self {
            store,
            yt,
            spotify,
            state: Mutex::new(State::default()),
            cancel: AtomicBool::new(false),
            short_read: AtomicBool::new(false),
            next_run: AtomicU64::new(0),
            search_worker_limit: AtomicU64::new(SEARCH_WORKERS_START as u64),
            decider,
            runtime: OnceLock::new(),
            me: OnceLock::new(),
            pace: Pace {
                add_ns: AtomicU64::new(pace_duration(ADD_INTERVAL).as_nanos() as u64),
                search_ns: AtomicU64::new(pace_duration(SEARCH_INTERVAL).as_nanos() as u64),
                backoff_ns: AtomicU64::new(pace_duration(THROTTLE_BACKOFF).as_nanos() as u64),
                ..Pace::default()
            },
            pages: AtomicU64::new(0),
            queries: AtomicU64::new(0),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            cooldowns: AtomicU64::new(0),
            add_ms: AtomicU64::new(0),
            spotify_ms: AtomicU64::new(0),
            search_net_ms: AtomicU64::new(0),
            rank_ms: AtomicU64::new(0),
            requests: AtomicU64::new(0),
            metric_run: AtomicU64::new(0),
        });
        let _ = engine.me.set(Arc::downgrade(&engine));
        engine
    }

    /// Test seam: the production defaults saturate one request per second.
    pub fn set_pace(&self, add: Duration, search: Duration, backoff: Duration) {
        self.pace
            .add_ns
            .store(add.as_nanos() as u64, Ordering::SeqCst);
        self.pace
            .search_ns
            .store(search.as_nanos() as u64, Ordering::SeqCst);
        self.pace
            .backoff_ns
            .store(backoff.as_nanos() as u64, Ordering::SeqCst);
    }

    /// Test seam: cap a Retry-After cooldown so tests do not wait in real seconds.
    pub fn set_page_backoff_cap(cap: Duration) {
        PAGE_BACKOFF_CAP_NS.store(cap.as_nanos() as u64, Ordering::SeqCst);
    }

    pub fn page_report() -> PageReport {
        PageReport {
            paces: PAGE_PACES.load(Ordering::SeqCst),
            cooldowns: PAGE_COOLDOWNS.load(Ordering::SeqCst),
            retry_after: LAST_RETRY_AFTER.load(Ordering::SeqCst),
        }
    }

    /// Test seam: clear the page counters and cooldown between cases.
    pub fn reset_page_state() {
        PAGE_PACES.store(0, Ordering::SeqCst);
        PAGE_COOLDOWNS.store(0, Ordering::SeqCst);
        LAST_RETRY_AFTER.store(0, Ordering::SeqCst);
        Self::set_cooldown(Duration::ZERO);
    }

    /// One read page request: wait out the app-wide cooldown, then the pacing gap.
    pub async fn pace_page_request() {
        let wait = Self::cooldown_remaining();
        if !wait.is_zero() {
            PAGE_COOLDOWNS.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(wait).await;
        }
        if NETWORK_PACING.load(Ordering::SeqCst) {
            tokio::time::sleep(SEARCH_INTERVAL).await;
        }
        PAGE_PACES.fetch_add(1, Ordering::SeqCst);
    }

    pub fn note_retry_after(secs: u64) {
        LAST_RETRY_AFTER.store(secs, Ordering::SeqCst);
        let cap = Duration::from_nanos(PAGE_BACKOFF_CAP_NS.load(Ordering::SeqCst));
        Self::set_cooldown(Duration::from_secs(secs).min(cap));
    }

    /// Test seam: hold the app-wide cooldown without spending wall time here.
    pub fn hold_cooldown(duration: Duration) {
        Self::set_cooldown(duration);
    }

    pub fn pace_report(&self) -> PaceReport {
        PaceReport {
            adds: self.pace.add_sleeps.load(Ordering::SeqCst),
            searches: self.pace.search_sleeps.load(Ordering::SeqCst),
            reads: self.pace.read_sleeps.load(Ordering::SeqCst),
            backoffs: self.pace.backoffs.load(Ordering::SeqCst),
            retry_after: self.pace.retry_after.load(Ordering::SeqCst),
            cooldown_waits: self.pace.cooldown_waits.load(Ordering::SeqCst),
        }
    }

    fn metric(&self, line: String) {
        let run = self.metric_run.load(Ordering::SeqCst);
        crate::store::metric_log(&format!("{} run={}", line, run));
    }

    fn reset_metrics(&self) {
        for counter in [
            &self.pages,
            &self.queries,
            &self.hits,
            &self.misses,
            &self.cooldowns,
            &self.add_ms,
            &self.spotify_ms,
            &self.search_net_ms,
            &self.rank_ms,
            &self.requests,
        ] {
            counter.store(0, Ordering::SeqCst);
        }
    }

    async fn await_cooldown(&self) {
        let wait = Self::cooldown_remaining();
        if !wait.is_zero() {
            self.pace.cooldown_waits.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(wait).await;
        }
    }

    async fn paced_read(&self) {
        self.await_cooldown().await;
        self.pace.read_sleeps.fetch_add(1, Ordering::SeqCst);
    }

    async fn paced_playlist_read(&self, playlist_id: &str) -> (Vec<String>, bool) {
        self.paced_read().await;
        match self.yt.read_playlist(playlist_id).await {
            Ok(read) => {
                let complete = read.complete;
                let mut st = self.lock();
                st.read_evidence = ReadEvidence {
                    complete,
                    error: None,
                };
                st.version += 1;
                drop(st);
                (read.entries, complete)
            }
            Err(e) => {
                let msg = e.msg.clone();
                let mut st = self.lock();
                st.read_evidence = ReadEvidence {
                    complete: false,
                    error: Some(msg),
                };
                st.version += 1;
                (Vec::new(), false)
            }
        }
    }

    fn unproven_read_reason(&self) -> String {
        let evidence = self.lock().read_evidence.clone();
        match evidence.error {
            Some(msg) => format!(
                "YouTube did not answer the playlist read ({msg}) — this copy was accepted but is not shown; left untouched"
            ),
            None if !evidence.complete => {
                "the playlist read stopped before the end — this accepted copy was not shown; left untouched".to_string()
            }
            None => "accepted, but the last complete read did not show this copy".to_string(),
        }
    }

    fn cooldown_remaining() -> Duration {
        let guard = COOLDOWN
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match *guard {
            Some(until) => until.saturating_duration_since(Instant::now()),
            None => Duration::ZERO,
        }
    }

    fn set_cooldown(duration: Duration) {
        let mut guard = COOLDOWN
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = Some(Instant::now() + duration);
    }

    fn retry_after_secs(msg: &str) -> Option<u64> {
        let lower = msg.to_ascii_lowercase();
        for token in ["retry-after:", "retry after ", "retry_after="] {
            if let Some(i) = lower.find(token) {
                let digits: String = lower[i + token.len()..]
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let Ok(secs) = digits.parse() {
                    return Some(secs);
                }
            }
        }
        None
    }

    async fn paced_sleep(&self, duration: Duration, counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::SeqCst);
        if !duration.is_zero() {
            tokio::time::sleep(duration).await;
        }
    }

    async fn cool_off(&self, msg: &str) {
        let secs = Self::retry_after_secs(msg);
        self.pace
            .retry_after
            .store(secs.unwrap_or(0), Ordering::SeqCst);
        let duration = secs
            .map(|s| Duration::from_secs(s.min(86_400)))
            .unwrap_or_else(|| self.pace.backoff());
        Self::set_cooldown(duration);
        self.paced_sleep(duration, &self.pace.backoffs).await;
    }

    async fn timed_search(&self, queries: Vec<String>) -> Vec<Result<Vec<Candidate>>> {
        let t = Instant::now();
        self.requests.fetch_add(1, Ordering::SeqCst);
        let out = self.yt.search_batch(queries, self.search_workers()).await;
        if out
            .iter()
            .any(|reply| matches!(reply, Err(e) if Self::is_slow_failure(e)))
        {
            self.slow_workers();
        }
        self.search_net_ms
            .fetch_add(t.elapsed().as_millis() as u64, Ordering::SeqCst);
        out
    }

    fn decide(&self, track: &Track, cands: &[Candidate]) -> Decision {
        let t = Instant::now();
        let out = (self.decider)(track, cands);
        self.rank_ms
            .fetch_add(t.elapsed().as_nanos() as u64 / 1_000_000, Ordering::SeqCst);
        out
    }

    fn me(&self) -> Result<Arc<Self>> {
        self.me.get().and_then(Weak::upgrade).ok_or_else(|| {
            AppError::unknown("the transfer engine is not attached to its task runner")
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn unreadable(&self, spotify_id: &str) -> bool {
        self.store
            .log_tail(50)
            .iter()
            .any(|line| line.contains("created_unreadable") && line.contains(spotify_id))
    }

    fn persist(&self, rec: &Created) -> Result<()> {
        self.store.created_save(rec).map_err(|e| {
            AppError::new(
                ErrKind::Unknown,
                format!(
                    "the resume record could not be written to disk: {} — nothing further was sent",
                    e.msg
                ),
            )
        })
    }

    fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    fn claim_start(&self, request: &Request) -> Result<u64> {
        let run_id = self.next_run.fetch_add(1, Ordering::SeqCst) + 1;
        self.search_worker_limit
            .store(SEARCH_WORKERS_START as u64, Ordering::SeqCst);
        let mut st = self.lock();
        if st.view.live {
            return Err(AppError::new(ErrKind::User, ALREADY_RUNNING));
        }
        st.active_run = run_id;
        st.read_evidence = ReadEvidence::default();
        st.view.live = true;
        st.view.run_id = run_id;
        st.view.error = None;
        st.version += 1;
        st.last = Some(request.clone());
        self.cancel.store(false, Ordering::SeqCst);
        self.short_read.store(false, Ordering::SeqCst);
        Ok(run_id)
    }

    fn set_error(&self, msg: impl Into<String>) {
        let mut st = self.lock();
        st.view.error = Some(msg.into());
        st.version += 1;
    }

    fn phase(&self, phase: &str) {
        let mut st = self.lock();
        st.view.phase = phase.to_string();
        st.version += 1;
    }

    fn set_row(&self, row: usize, outcome: Outcome, reason: impl Into<String>) {
        let mut st = self.lock();
        if row >= st.rows.len() {
            return;
        }
        let old = st.rows[row].outcome.clone();
        if old != outcome {
            Self::count(&mut st.counts, &old, -1);
            Self::count(&mut st.counts, &outcome, 1);
            if matches!(
                old,
                Outcome::Pending | Outcome::Searching | Outcome::Matched
            ) && !matches!(
                outcome,
                Outcome::Pending | Outcome::Searching | Outcome::Matched
            ) {
                st.view.done += 1;
            }
        }
        st.rows[row].outcome = outcome;
        st.rows[row].reason = reason.into();
        st.version += 1;
    }

    fn count(counts: &mut Counts, outcome: &Outcome, delta: isize) {
        let n = |v: usize| {
            if delta >= 0 {
                v.saturating_add(delta as usize)
            } else {
                v.saturating_sub((-delta) as usize)
            }
        };
        match outcome {
            Outcome::Added => counts.added = n(counts.added),
            Outcome::Skipped => counts.skipped = n(counts.skipped),
            Outcome::Duplicate => counts.duplicate = n(counts.duplicate),
            Outcome::Refused => counts.refused = n(counts.refused),
            Outcome::NotSent => counts.not_sent = n(counts.not_sent),
            Outcome::Unverified => counts.unverified = n(counts.unverified),
            Outcome::Pending | Outcome::Searching | Outcome::Matched => {}
        }
    }

    fn set_slot(&self, slot: usize, outcome: Outcome, reason: impl Into<String>) {
        let row = self.lock().row_slot.get(slot).copied().flatten();
        if let Some(row) = row {
            self.set_row(row, outcome, reason);
        }
    }

    fn slot_outcome(&self, slot: usize) -> Option<Outcome> {
        let st = self.lock();
        st.row_slot
            .get(slot)
            .copied()
            .flatten()
            .map(|r| st.rows[r].outcome.clone())
    }

    fn accept_match(&self, row: usize, candidate: &Candidate) -> usize {
        let mut st = self.lock();
        let slot = st.plan.len();
        st.plan.push(candidate.video_id.clone());
        if slot < st.row_slot.len() {
            st.row_slot[slot] = Some(row);
        }
        if row < st.rows.len() {
            st.rows[row].outcome = Outcome::Matched;
            st.rows[row].video_id = Some(candidate.video_id.clone());
            st.rows[row].reason.clear();
        }
        st.counts.matched += 1;
        st.version += 1;
        slot
    }

    fn skip_row(&self, row: usize, reason: impl Into<String>) {
        self.set_row(row, Outcome::Skipped, reason);
    }

    fn unskip(&self, row: usize) {
        let mut st = self.lock();
        if row >= st.rows.len() {
            return;
        }
        let old = st.rows[row].outcome.clone();
        Self::count(&mut st.counts, &old, -1);
        st.rows[row].outcome = Outcome::Pending;
        st.version += 1;
    }

    fn mark_rows_not_sent(&self, from: usize, to: usize, reason: &str) {
        for row in from..to {
            if matches!(
                self.lock().rows.get(row).map(|r| r.outcome.clone()),
                Some(Outcome::Pending | Outcome::Searching | Outcome::Matched)
            ) {
                self.set_row(row, Outcome::NotSent, reason);
            }
        }
    }

    fn mark_not_sent(&self, slots: &[usize], reason: &str) {
        for &slot in slots {
            if matches!(
                self.slot_outcome(slot),
                Some(Outcome::Pending | Outcome::Searching | Outcome::Matched)
            ) {
                self.set_slot(slot, Outcome::NotSent, reason);
            }
        }
    }

    fn freeze(&self, rec: &mut Created, id: &str, need: u32) {
        if id.is_empty() || need == 0 {
            return;
        }
        if let Some((_, have)) = rec.unknown.iter_mut().find(|(v, _)| v == id) {
            *have = (*have).max(need);
        } else {
            rec.unknown.push((id.to_string(), need));
        }
    }

    fn is_frozen(rec: &Created, id: &str) -> bool {
        rec.unknown.iter().any(|(v, n)| v == id && *n > 0)
    }

    fn thaw(rec: &mut Created, id: &str) {
        if let Some(at) = rec.unknown.iter().position(|(v, _)| v == id) {
            if rec.unknown[at].1 <= 1 {
                rec.unknown.remove(at);
            } else {
                rec.unknown[at].1 -= 1;
            }
        }
    }

    fn verdict(err: &AppError) -> bool {
        matches!(
            err.kind,
            ErrKind::Write | ErrKind::Auth | ErrKind::Source | ErrKind::User
        )
    }

    fn verdict_text(err: &AppError) -> String {
        match err.kind {
            ErrKind::Auth => "Your YouTube sign-in has expired — sign in again and retry".into(),
            ErrKind::Source => {
                "The YouTube playlist is no longer available — check your library".into()
            }
            ErrKind::User => err.msg.clone(),
            _ => format!(
                "YouTube refused the transfer — check your sign-in and retry ({})",
                err.msg
            ),
        }
    }

    fn needs_a_look(counts: &Counts) -> usize {
        counts.duplicate + counts.refused + counts.not_sent + counts.unverified
    }

    fn summary_line(counts: &Counts, total: usize, note: Option<&str>) -> String {
        let line = format!(
            "added {} · {} need a look · {} skipped · of {} rows read",
            counts.added,
            Self::needs_a_look(counts),
            counts.skipped,
            total
        );
        match note {
            Some(note) if !note.is_empty() => format!("{} · {}", line, note),
            _ => line,
        }
    }

    fn publish(&self, phase: &str, note: Option<&str>) {
        let mut st = self.lock();
        st.view.phase = phase.to_string();
        st.view.counts = st.counts;
        st.view.total = st.rows.len();
        st.view.done = st
            .rows
            .iter()
            .filter(|r| {
                !matches!(
                    r.outcome,
                    Outcome::Pending | Outcome::Searching | Outcome::Matched
                )
            })
            .count();
        st.view.summary = Self::summary_line(&st.counts, st.rows.len(), note);
        st.version += 1;
    }

    fn is_throttle(msg: &str) -> bool {
        let lower = msg.to_ascii_lowercase();
        lower.contains("429")
            || lower.contains("500")
            || lower.contains("503")
            || lower.contains("rate limit")
            || lower.contains("rate_limit_exceeded")
            || lower.contains("resource_exhausted")
            || lower.contains("bot wall")
            || lower.contains("too many requests")
    }

    fn is_slow_failure(err: &AppError) -> bool {
        matches!(err.kind, ErrKind::Throttle | ErrKind::Transient) || Self::is_throttle(&err.msg)
    }

    fn search_workers(&self) -> usize {
        (self.search_worker_limit.load(Ordering::SeqCst) as usize)
            .clamp(SEARCH_WORKERS_MIN, SEARCH_WORKERS_MAX)
    }

    fn slow_workers(&self) {
        let _ = self
            .search_worker_limit
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                let n = n as usize;
                (n > SEARCH_WORKERS_MIN).then(|| (n - 1) as u64)
            });
    }

    fn note_floor(rec: &mut Created, entries: &[String], complete: bool) {
        if complete {
            rec.floor = rec.floor.max(entries.len());
        }
    }

    fn watched_counts(watched: &HashSet<String>, entries: &[String]) -> HashMap<String, usize> {
        let mut out: HashMap<String, usize> = HashMap::new();
        for id in entries {
            if watched.contains(id) {
                *out.entry(id.clone()).or_default() += 1;
            }
        }
        out
    }

    fn counts_by_id(ids: &[String]) -> HashMap<String, usize> {
        let mut out: HashMap<String, usize> = HashMap::new();
        for id in ids {
            *out.entry(id.clone()).or_default() += 1;
        }
        out
    }

    fn attribute(plan: &[String], entries: &[String]) -> Vec<bool> {
        let mut left = Self::counts_by_id(entries);
        plan.iter()
            .map(|id| match left.get_mut(id) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    true
                }
                _ => false,
            })
            .collect()
    }

    fn order_preserved(plan: &[String], entries: &[String]) -> bool {
        let mut at = 0;
        for entry in entries {
            if at < plan.len() && entry == &plan[at] {
                at += 1;
            }
        }
        at == plan.len()
    }

    // A complete read can name an id the plan did not carry; accept it only
    // when a fresh search identifies that id as this track.
    fn identity_text(s: &str) -> String {
        let composed: String = s.nfkc().collect();
        composed
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn identity_proves(track: &Track, cand: &Candidate) -> bool {
        if track.title.trim().is_empty()
            || track.artist.trim().is_empty()
            || cand.video_id.is_empty()
            || cand.title.is_empty()
            || cand.artist.is_empty()
        {
            return false;
        }
        let want_title = Self::identity_text(&track.title);
        let have_title = Self::identity_text(&cand.title);
        if want_title.is_empty() || want_title != have_title {
            return false;
        }
        let want_artist = Self::identity_text(&track.artist);
        let have_artist = Self::identity_text(&cand.artist);
        if want_artist.is_empty() || want_artist != have_artist {
            return false;
        }
        if track.duration_ms == 0 {
            return false;
        }
        let Some(secs) = cand.duration_s else {
            return false;
        };
        if secs == 0 {
            return false;
        }
        let diff = (i64::from(secs) * 1000 - track.duration_ms as i64).abs();
        diff <= 2_000
    }

    fn unique_proofs(mut proofs: Vec<(usize, String)>) -> Vec<(usize, String)> {
        proofs.sort();
        proofs.dedup();
        let mut by_extra: HashMap<String, Vec<usize>> = HashMap::new();
        for (slot, id) in &proofs {
            by_extra.entry(id.clone()).or_default().push(*slot);
        }
        let mut by_slot: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for (id, slots) in by_extra {
            if slots.len() != 1 {
                continue;
            }
            by_slot.entry(slots[0]).or_default().push(id);
        }
        let mut out = Vec::new();
        for (slot, mut ids) in by_slot {
            ids.sort();
            ids.dedup();
            if ids.len() == 1 {
                out.push((slot, ids.remove(0)));
            }
        }
        out
    }

    async fn reconcile(
        &self,
        rec: &mut Created,
        plan: &[String],
        entries: &[String],
    ) -> HashSet<usize> {
        let mut settled = HashSet::new();
        let mut available = Self::counts_by_id(entries);
        let mut missing: Vec<usize> = Vec::new();
        for (slot, id) in plan.iter().enumerate() {
            match available.get_mut(id) {
                Some(n) if *n > 0 => *n -= 1,
                _ => {
                    if matches!(
                        self.slot_outcome(slot),
                        Some(
                            Outcome::Pending
                                | Outcome::Matched
                                | Outcome::Unverified
                                | Outcome::Added
                        )
                    ) {
                        missing.push(slot);
                    }
                }
            }
        }
        if missing.is_empty() {
            return settled;
        }
        let planned: HashSet<&str> = plan.iter().map(String::as_str).collect();
        let extras: Vec<String> = entries
            .iter()
            .filter(|id| !planned.contains(id.as_str()))
            .cloned()
            .collect();
        if extras.is_empty() {
            return settled;
        }
        let pairs: Vec<(usize, Track)> = missing
            .iter()
            .filter_map(|&slot| {
                let st = self.lock();
                let row = st.row_slot.get(slot).copied().flatten()?;
                st.rows.get(row).map(|r| (slot, r.track.clone()))
            })
            .collect();
        let queries: Vec<String> = pairs
            .iter()
            .map(|(_, track)| {
                matching::queries(track)
                    .first()
                    .cloned()
                    .unwrap_or_default()
            })
            .collect();
        let mut proofs: Vec<(usize, String)> = Vec::new();
        for (page, chunk) in queries.chunks(SEARCH_BATCH).enumerate() {
            self.await_cooldown().await;
            self.paced_sleep(self.pace.search(), &self.pace.search_sleeps)
                .await;
            let replies = self.timed_search(chunk.to_vec()).await;
            for (k, reply) in replies.into_iter().enumerate() {
                let Some((slot, track)) = pairs.get(page * SEARCH_BATCH + k) else {
                    continue;
                };
                let Ok(cands) = reply else {
                    continue;
                };
                for cand in cands {
                    if extras.contains(&cand.video_id) && Self::identity_proves(track, &cand) {
                        proofs.push((*slot, cand.video_id.clone()));
                    }
                }
            }
        }
        for (slot, _) in Self::unique_proofs(proofs) {
            Self::thaw(rec, &plan[slot]);
            self.set_slot(slot, Outcome::Added, "");
            settled.insert(slot);
        }
        settled
    }

    pub async fn search_rows(&self, tracks: &[Track]) -> Vec<Row> {
        {
            let mut st = self.lock();
            st.rows = tracks
                .iter()
                .enumerate()
                .map(|(index, track)| Row {
                    index,
                    track: track.clone(),
                    outcome: Outcome::Pending,
                    video_id: None,
                    reason: String::new(),
                })
                .collect();
            st.row_slot = vec![None; st.rows.len()];
            st.plan.clear();
            st.counts = Counts::default();
            st.view.total = tracks.len();
            st.version += 1;
        }
        let _ = self.search(tracks).await;
        self.lock().rows.clone()
    }

    async fn search(&self, tracks: &[Track]) -> Result<()> {
        self.search_inner(tracks, None).await
    }

    async fn search_inner(
        &self,
        tracks: &[Track],
        mut progressive: Option<&mut Progressive<'_>>,
    ) -> Result<()> {
        self.phase("search");
        let variants: Vec<Vec<String>> = tracks.iter().map(matching::queries).collect();
        let mut pending: Vec<(usize, usize)> = Vec::new();
        for (row, queries) in variants.iter().enumerate() {
            if queries.is_empty() {
                self.skip_row(row, "no search query variant for this row");
            } else {
                pending.push((row, 0));
            }
        }
        let mut transport_failures: Vec<usize> = Vec::new();
        while !pending.is_empty() {
            let mut next: Vec<(usize, usize)> = Vec::new();
            for chunk in pending.chunks(SEARCH_BATCH) {
                let page_start = Instant::now();
                let cd_before = self.pace.cooldown_waits.load(Ordering::SeqCst);
                let mut retry_after_applied = false;
                self.await_cooldown().await;
                self.paced_sleep(self.pace.search(), &self.pace.search_sleeps)
                    .await;
                let queries: Vec<String> = chunk
                    .iter()
                    .map(|(row, stage)| variants[*row][*stage].clone())
                    .collect();
                let query_count = queries.len();
                let hits_before = crate::youtube::search_cache_hits();
                let replies = self.timed_search(queries).await;
                let hits = crate::youtube::search_cache_hits()
                    .saturating_sub(hits_before)
                    .min(query_count as u64) as usize;
                for (k, (row, stage)) in chunk.iter().enumerate() {
                    let track = &tracks[*row];
                    let mut reason = None;
                    match replies.get(k) {
                        Some(Ok(cands)) if cands.is_empty() => {
                            reason = Some(format!("no ytm result for: {}", variants[*row][*stage]));
                        }
                        Some(Ok(cands)) => match self.decide(track, cands) {
                            Decision::Matched { candidate, .. }
                                if !candidate.video_id.is_empty() =>
                            {
                                self.unskip(*row);
                                self.accept_match(*row, &candidate);
                                continue;
                            }
                            Decision::Skipped { reason: why, .. } => reason = Some(why),
                            Decision::Matched { .. } => {
                                reason = Some("a match carried no video id".to_string())
                            }
                        },
                        Some(Err(e)) => {
                            if e.kind == ErrKind::Throttle {
                                retry_after_applied |= Self::retry_after_secs(&e.msg).is_some();
                                self.cool_off(&e.msg).await;
                            }
                            reason = Some(e.msg.clone());
                            if !transport_failures.contains(row) {
                                transport_failures.push(*row);
                            }
                        }
                        None => {
                            reason = Some("the search batch answered no row".to_string());
                            if !transport_failures.contains(row) {
                                transport_failures.push(*row);
                            }
                        }
                    }
                    let why = reason.unwrap_or_default();
                    self.skip_row(*row, why);
                    if *stage + 1 < variants[*row].len() {
                        next.push((*row, *stage + 1));
                    }
                }
                let elapsed_ms = page_start.elapsed().as_millis() as u64;
                let cooldowns = self.pace.cooldown_waits.load(Ordering::SeqCst) - cd_before;
                let misses = query_count - hits;
                self.pages.fetch_add(1, Ordering::SeqCst);
                self.queries.fetch_add(query_count as u64, Ordering::SeqCst);
                self.hits.fetch_add(hits as u64, Ordering::SeqCst);
                self.misses.fetch_add(misses as u64, Ordering::SeqCst);
                self.cooldowns.fetch_add(cooldowns, Ordering::SeqCst);
                self.metric(search_page_metric(
                    query_count,
                    elapsed_ms,
                    hits,
                    misses,
                    cooldowns,
                    retry_after_applied,
                ));
                if let Some(p) = progressive.as_deref_mut() {
                    if self.short_read.load(Ordering::SeqCst) {
                        continue;
                    }
                    let have = self.lock().plan.len();
                    if have > p.appended && (!p.flushed || have - p.appended >= TRANSFER_SLICE) {
                        p.flush(self).await?;
                        self.phase("search");
                    }
                }
            }
            pending = next;
        }
        for row in transport_failures.into_iter().take(SOFT_SEARCH_MAX) {
            if !matches!(
                self.lock().rows.get(row).map(|r| r.outcome.clone()),
                Some(Outcome::Skipped)
            ) {
                continue;
            }
            let Some(query) = variants[row].first().cloned() else {
                continue;
            };
            self.paced_sleep(self.pace.search(), &self.pace.search_sleeps)
                .await;
            let replies = self.timed_search(vec![query]).await;
            match replies.first() {
                Some(Ok(cands)) => match self.decide(&tracks[row], cands) {
                    Decision::Matched { candidate, .. } if !candidate.video_id.is_empty() => {
                        self.unskip(row);
                        self.accept_match(row, &candidate);
                    }
                    Decision::Skipped { reason, .. } => self.skip_row(row, reason),
                    Decision::Matched { .. } => self.skip_row(row, "a match carried no video id"),
                },
                Some(Err(e)) => {
                    if e.kind == ErrKind::Throttle {
                        self.cool_off(&e.msg).await;
                    }
                    self.skip_row(row, e.msg.clone());
                }
                None => self.skip_row(row, "the second search answered no row"),
            }
        }
        if let Some(p) = progressive.as_deref_mut() {
            p.flush(self).await?;
        }
        Ok(())
    }

    async fn send_slices(
        &self,
        rec: &mut Created,
        plan: &[String],
        todo: &[usize],
        entries: &mut Vec<String>,
        run_id: u64,
    ) -> Result<bool> {
        let mut complete = true;
        let mut watched: HashSet<String> = rec.unknown.iter().map(|(id, _)| id.clone()).collect();
        let mut seen = Self::watched_counts(&watched, entries);
        let mut at = 0;
        let total = self.lock().view.total;
        let mut throttle_wait = Duration::from_millis(1);
        while at < todo.len() {
            if self.short_read.load(Ordering::SeqCst) {
                self.mark_not_sent(&todo[at..], SHORT_READ_REASON);
                break;
            }
            if self.cancel.load(Ordering::SeqCst) {
                self.mark_not_sent(
                    &todo[at..],
                    "cancelled — your progress is saved; pick up where you left off",
                );
                self.publish(
                    "done",
                    Some("cancelled — your progress is saved; press retry to continue from here"),
                );
                break;
            }
            let chunk = &todo[at..(at + TRANSFER_SLICE).min(todo.len())];
            let shard_offset = self.lock().shard_offset;
            let first = shard_offset + chunk[0] + 1;
            let last = shard_offset + chunk[chunk.len() - 1] + 1;
            let add_phase = format!("adding {}–{} of {}", first, last, total);
            self.phase(&add_phase);
            let before = seen.clone();
            let counted_at = entries.len();
            self.persist(rec)?;
            let mut accepted: HashMap<String, usize> = HashMap::new();
            let mut terminal: Option<AppError> = None;
            let ids: Vec<String> = chunk.iter().map(|&slot| plan[slot].clone()).collect();
            for id in &ids {
                watched.insert(id.clone());
            }
            let mut attempted: usize = 0;
            let mut failed_from: Option<usize> = None;
            if self.cancel.load(Ordering::SeqCst) {
                self.mark_not_sent(
                    &todo[at..],
                    "cancelled — your progress is saved; pick up where you left off",
                );
            } else {
                for (part, group) in ids.chunks(ADD_BATCH).enumerate() {
                    if terminal.is_some() || self.cancel.load(Ordering::SeqCst) {
                        break;
                    }
                    attempted += group.len();
                    self.await_cooldown().await;
                    self.paced_sleep(self.pace.add(), &self.pace.add_sleeps)
                        .await;
                    self.requests.fetch_add(1, Ordering::SeqCst);
                    let batch_start = Instant::now();
                    let mut part_replies = match self.yt.add_batch(&rec.playlist_id, group).await {
                        Ok(r) => r,
                        Err(e) => {
                            terminal = Some(e);
                            failed_from = Some(part * ADD_BATCH);
                            vec![AddReply::Added; group.len()]
                        }
                    };
                    let elapsed_ms = batch_start.elapsed().as_millis() as u64;
                    self.add_ms.fetch_add(elapsed_ms, Ordering::SeqCst);
                    self.metric(add_batch_metric(group.len(), elapsed_ms, false));
                    part_replies.resize(
                        group.len(),
                        AddReply::Unsure("the append batch carried no status".into()),
                    );
                    let first = part * ADD_BATCH;
                    for (k, (&slot, id)) in chunk[first..first + group.len()]
                        .iter()
                        .zip(group.iter())
                        .enumerate()
                    {
                        if terminal.is_some() {
                            break;
                        }
                        let owned = plan.iter().filter(|v| *v == id).count() as u32;
                        match part_replies[k].clone() {
                            AddReply::Added => {
                                self.set_slot(slot, Outcome::Added, "");
                                *accepted.entry(id.clone()).or_default() += 1;
                            }
                            AddReply::Duplicate => {
                                self.set_slot(
                                    slot,
                                    Outcome::Duplicate,
                                    "already on your YouTube playlist — this copy was skipped",
                                );
                                self.freeze(rec, id, owned);
                                self.persist(rec)?;
                            }
                            AddReply::Unsure(msg) => {
                                if Self::is_throttle(&msg) {
                                    self.cool_off(&msg).await;
                                    throttle_wait =
                                        (throttle_wait * 2).min(Duration::from_millis(20));
                                }
                                self.set_slot(
                                    slot,
                                    Outcome::Unverified,
                                    format!(
                                        "YouTube did not confirm this copy — it was left untouched: {}",
                                        msg
                                    ),
                                );
                                self.freeze(rec, id, 1);
                                self.persist(rec)?;
                            }
                        }
                    }
                }
            }
            if let Some(e) = terminal.clone() {
                let why = if Self::verdict(&e) {
                    Self::verdict_text(&e)
                } else {
                    format!(
                        "YouTube did not answer for this copy — it was left untouched: {}",
                        e.msg
                    )
                };
                if Self::verdict(&e) {
                    self.set_error(why.clone());
                }
                for &slot in &chunk[failed_from.unwrap_or(0)..] {
                    if Self::verdict(&e) {
                        self.set_slot(slot, Outcome::Refused, why.clone());
                    } else {
                        self.set_slot(slot, Outcome::Unverified, why.clone());
                        let id = plan[slot].clone();
                        self.freeze(rec, &id, 1);
                    }
                }
                self.persist(rec)?;
            }
            self.publish(&add_phase, None);
            if let Some(e) = terminal {
                self.mark_not_sent(
                    &todo[(at + attempted)..],
                    "stopped because YouTube refused the transfer — your progress is saved",
                );
                self.publish(
                    "done",
                    Some("stopped — your progress is saved; press retry to continue from here"),
                );
                return Err(e);
            }
            if self.cancel.load(Ordering::SeqCst) {
                self.mark_not_sent(
                    &todo[(at + attempted)..],
                    "cancelled — your progress is saved; pick up where you left off",
                );
                self.publish(
                    "done",
                    Some("cancelled — your progress is saved; press retry to continue from here"),
                );
                break;
            }
            self.phase("checking what YouTube saved");
            let (read_entries, read_complete) = self.paced_playlist_read(&rec.playlist_id).await;
            *entries = read_entries;
            complete = read_complete;
            Self::note_floor(rec, entries, complete);
            if !complete {
                self.short_read.store(true, Ordering::SeqCst);
                let rows = self.lock().rows.len();
                self.mark_rows_not_sent(0, rows, SHORT_READ_REASON);
                self.mark_not_sent(&todo[(at + attempted)..], SHORT_READ_REASON);
                rec.complete = false;
                self.persist(rec)?;
                self.publish(
                    "done",
                    Some("stopped - YouTube's playlist read came back short; press retry to continue"),
                );
                return Ok(false);
            }
            if entries.len() >= counted_at {
                for id in &entries[counted_at..] {
                    if watched.contains(id) {
                        *seen.entry(id.clone()).or_default() += 1;
                    }
                }
            } else {
                seen = Self::watched_counts(&watched, entries);
            }
            if complete {
                let after = &seen;
                for (id, n) in &accepted {
                    let want = before.get(id).copied().unwrap_or(0) + n;
                    if after.get(id).copied().unwrap_or(0) < want {
                        let gained = after
                            .get(id)
                            .copied()
                            .unwrap_or(0)
                            .saturating_sub(before.get(id).copied().unwrap_or(0));
                        self.freeze(rec, id, (*n).saturating_sub(gained) as u32);
                        for &slot in chunk {
                            if plan[slot] == *id
                                && matches!(self.slot_outcome(slot), Some(Outcome::Added))
                            {
                                self.set_slot(
                                    slot,
                                    Outcome::Unverified,
                                    "YouTube saved this copy but did not show it — left untouched",
                                );
                            }
                        }
                    }
                }
                rec.unknown
                    .retain(|(id, need)| after.get(id).copied().unwrap_or(0) < *need as usize);
                for &slot in chunk {
                    if !matches!(self.slot_outcome(slot), Some(Outcome::Unverified)) {
                        continue;
                    }
                    let id = &plan[slot];
                    if !Self::is_frozen(rec, id) && after.get(id).copied().unwrap_or(0) > 0 {
                        self.set_slot(slot, Outcome::Added, "");
                    }
                }
            }
            self.persist(rec)?;
            let note = if complete {
                format!(
                    "YouTube saved {} of {} so far — checking is up to date",
                    entries.len(),
                    total
                )
            } else {
                format!(
                    "YouTube saved {} of {} so far — still adding",
                    entries.len(),
                    total
                )
            };
            self.publish("checking what YouTube saved", Some(&note));
            watched.retain(|id| Self::is_frozen(rec, id));
            seen.retain(|id, _| watched.contains(id));
            at += chunk.len();
        }
        let _ = run_id;
        Ok(complete)
    }

    fn finalize(
        &self,
        rec: &mut Created,
        entries: &[String],
        read_complete: bool,
        repaired: bool,
        settled: &HashSet<usize>,
    ) -> Result<()> {
        let plan = self.lock().plan.clone();
        let present = Self::attribute(&plan, entries);
        for (slot, landed) in present.iter().enumerate() {
            let current = self.slot_outcome(slot);
            if *landed || settled.contains(&slot) {
                let cleared_by_proof =
                    settled.contains(&slot) && matches!(current, Some(Outcome::Unverified));
                let proved_by_read = *landed && !Self::is_frozen(rec, &plan[slot]);
                if cleared_by_proof
                    || proved_by_read
                    || !matches!(
                        current,
                        Some(
                            Outcome::Duplicate
                                | Outcome::Refused
                                | Outcome::NotSent
                                | Outcome::Unverified
                        )
                    )
                {
                    self.set_slot(slot, Outcome::Added, "");
                }
            } else if matches!(current, Some(Outcome::Added)) {
                self.set_slot(slot, Outcome::Unverified, self.unproven_read_reason());
                let id = plan[slot].clone();
                self.freeze(rec, &id, 1);
            }
        }
        let mut st = self.lock();
        st.counts = Counts::default();
        for i in 0..st.rows.len() {
            let outcome = st.rows[i].outcome.clone();
            Self::count(&mut st.counts, &outcome, 1);
        }
        st.counts.matched = st.rows.iter().filter(|r| r.video_id.is_some()).count();
        st.view.done = st
            .rows
            .iter()
            .filter(|r| {
                !matches!(
                    r.outcome,
                    Outcome::Pending | Outcome::Searching | Outcome::Matched
                )
            })
            .count();
        st.view.counts = st.counts;
        st.view.total = st.rows.len();
        st.order_ok = Self::order_preserved(&plan, entries);
        let complete = read_complete
            && present
                .iter()
                .enumerate()
                .all(|(slot, v)| *v || settled.contains(&slot))
            && rec.unknown.is_empty()
            && st.counts.duplicate == 0
            && st.counts.refused == 0
            && st.counts.not_sent == 0
            && st.counts.unverified == 0;
        rec.complete = complete;
        let needs = Self::needs_a_look(&st.counts);
        let mut note = if needs > 0 {
            format!("open details for the {} that need a look", needs)
        } else if complete {
            "every copy was checked".to_string()
        } else {
            "YouTube did not show the whole playlist on the last check".to_string()
        };
        if !st.order_ok {
            note.push_str(if repaired {
                " — the new copies were added at the end, so the order differs"
            } else {
                " — the order differs from the source"
            });
        }
        st.view.summary = Self::summary_line(&st.counts, st.rows.len(), Some(&note));
        st.version += 1;
        drop(st);
        self.persist(rec)
    }

    async fn create_and_send(
        &self,
        spotify_id: &str,
        title: &str,
        privacy: Privacy,
        cover: Option<&str>,
        plan: &[String],
        run_id: u64,
    ) -> Result<()> {
        let mut rec = Created {
            spotify_id: spotify_id.to_string(),
            playlist_id: String::new(),
            url: String::new(),
            title: title.to_string(),
            plan: plan.to_vec(),
            unknown: Vec::new(),
            floor: 0,
            complete: false,
            created_at: now(),
        };
        self.phase("create");
        self.persist(&rec)?;
        let inline = &plan[..plan.len().min(CREATE_INLINE_MAX)];
        let create_start = Instant::now();
        let reply = self.yt.create_playlist(title, privacy, inline).await.map_err(|e| {
            if Self::verdict(&e) {
                AppError::new(ErrKind::Write, Self::verdict_text(&e))
            } else {
                AppError::new(
                    ErrKind::Unknown,
                    format!("the create reply was lost ({}), so no second playlist was made — check your library by hand", e.msg),
                )
            }
        })?;
        if reply.playlist_id.is_empty() {
            return Err(AppError::unknown("the create reply carried no playlist id, so nothing further was sent — check your library by hand"));
        }
        if !inline.is_empty() {
            let elapsed_ms = create_start.elapsed().as_millis() as u64;
            self.add_ms.fetch_add(elapsed_ms, Ordering::SeqCst);
            self.metric(add_batch_metric(inline.len(), elapsed_ms, true));
        }
        rec.playlist_id = reply.playlist_id;
        rec.url = if reply.url.is_empty() {
            format!(
                "https://music.youtube.com/playlist?list={}",
                rec.playlist_id
            )
        } else {
            reply.url
        };
        rec.title = if reply.title.is_empty() {
            title.to_string()
        } else {
            reply.title
        };
        self.persist(&rec)?;
        {
            let mut st = self.lock();
            st.view.playlist_id = rec.playlist_id.clone();
            st.view.playlist_url = rec.url.clone();
            st.view.title = rec.title.clone();
        }
        if let Some(url) = cover {
            let outcome = self.yt.set_cover(&rec.playlist_id, url).await;
            self.metric(cover_metric(&outcome));
        }
        self.phase("checking what YouTube saved");
        let (entries, complete) = self.paced_playlist_read(&rec.playlist_id).await;
        let total = self.lock().view.total;
        let note = if complete {
            format!(
                "YouTube saved {} of {} so far — checking is up to date",
                entries.len(),
                total
            )
        } else {
            format!(
                "YouTube saved {} of {} so far — still adding",
                entries.len(),
                total
            )
        };
        let present = Self::attribute(plan, &entries);
        let mut todo = Vec::new();
        for (slot, landed) in present.iter().enumerate() {
            if *landed {
                self.set_slot(slot, Outcome::Added, "");
                continue;
            }
            if slot < inline.len() {
                let id = plan[slot].clone();
                self.freeze(&mut rec, &id, 1);
                self.set_slot(
                    slot,
                    Outcome::Unverified,
                    "the create carried this copy, but no complete read named it",
                );
            } else {
                todo.push(slot);
            }
        }
        Self::note_floor(&mut rec, &entries, complete);
        self.persist(&rec)?;
        self.publish("checking what YouTube saved", Some(&note));
        if todo.is_empty() {
            self.phase("checking what YouTube saved");
            let (again, again_complete) = self.paced_playlist_read(&rec.playlist_id).await;
            Self::note_floor(&mut rec, &again, again_complete);
            self.persist(&rec)?;
            let settled = if again_complete {
                self.reconcile(&mut rec, plan, &again).await
            } else {
                HashSet::new()
            };
            return self.finalize(&mut rec, &again, again_complete, false, &settled);
        }
        let mut entries = entries;
        let read_complete = self
            .send_slices(&mut rec, plan, &todo, &mut entries, run_id)
            .await?;
        let settled = if read_complete {
            self.reconcile(&mut rec, plan, &entries).await
        } else {
            HashSet::new()
        };
        self.finalize(&mut rec, &entries, read_complete, false, &settled)
    }

    async fn resume(
        &self,
        rec: &mut Created,
        fresh_plan: &[String],
        title: &str,
        run_id: u64,
    ) -> Result<()> {
        if rec.playlist_id.is_empty() {
            return Err(AppError::unknown("an earlier create for this playlist has no playlist id, so no second playlist was created — check your library by hand"));
        }
        let plan = if rec.complete {
            if rec.plan.is_empty() {
                fresh_plan.to_vec()
            } else {
                rec.plan.clone()
            }
        } else {
            if rec.plan.is_empty() {
                return Err(AppError::unknown("the resume record does not name its plan, so nothing was sent — check the playlist by hand"));
            }
            if rec.plan.as_slice() != fresh_plan {
                return Err(AppError::unknown("this run's matches differ from the saved plan, so nothing was sent — resume uses the plan on disk"));
            }
            rec.plan.clone()
        };
        {
            let mut st = self.lock();
            st.view.playlist_id = rec.playlist_id.clone();
            st.view.playlist_url = rec.url.clone();
            st.view.title = title.to_string();
        }
        self.phase("checking what YouTube saved");
        let (entries, complete) = self.paced_playlist_read(&rec.playlist_id).await;
        let total = self.lock().view.total;
        let note = if complete {
            format!(
                "YouTube saved {} of {} so far — checking is up to date",
                entries.len(),
                total
            )
        } else {
            format!(
                "YouTube saved {} of {} so far — still adding",
                entries.len(),
                total
            )
        };
        let mut settled = if complete {
            self.reconcile(rec, &plan, &entries).await
        } else {
            HashSet::new()
        };
        let have = Self::counts_by_id(&entries);
        rec.unknown
            .retain(|(id, need)| have.get(id).copied().unwrap_or(0) < *need as usize);
        let present = Self::attribute(&plan, &entries);
        let mut todo = Vec::new();
        for (slot, landed) in present.iter().enumerate() {
            if settled.contains(&slot) {
                continue;
            }
            if *landed && !Self::is_frozen(rec, &plan[slot]) {
                self.set_slot(slot, Outcome::Added, "");
            } else if Self::is_frozen(rec, &plan[slot]) {
                self.set_slot(
                    slot,
                    Outcome::Unverified,
                    "an unproven write is frozen until a complete read answers it",
                );
            } else {
                todo.push(slot);
            }
        }
        Self::note_floor(rec, &entries, complete);
        self.persist(rec)?;
        self.publish("checking what YouTube saved", Some(&note));
        if todo.is_empty() {
            return self.finalize(rec, &entries, complete, !rec.complete, &settled);
        }
        let mut entries = entries;
        let read_complete = self
            .send_slices(rec, &plan, &todo, &mut entries, run_id)
            .await?;
        if read_complete {
            settled.extend(self.reconcile(rec, &plan, &entries).await);
        }
        self.finalize(rec, &entries, read_complete, true, &settled)
    }

    async fn run(self: Arc<Self>, req: Request, run_id: u64) {
        self.reset_metrics();
        let seq = METRIC_RUN_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        self.metric_run.store(seq, Ordering::SeqCst);
        let started = Instant::now();
        let result = self.run_inner(&req, run_id).await;
        let wall_ms = started.elapsed().as_millis() as u64;
        let mut st = self.lock();
        if st.active_run == run_id {
            st.view.live = false;
            st.view.phase = "done".to_string();
            if let Err(e) = &result {
                let shown = if matches!(
                    e.kind,
                    ErrKind::Auth | ErrKind::Write | ErrKind::Source | ErrKind::User
                ) {
                    Self::verdict_text(e)
                } else {
                    e.msg.clone()
                };
                st.view.error = Some(shown.clone());
                for i in 0..st.rows.len() {
                    if matches!(
                        st.rows[i].outcome,
                        Outcome::Pending | Outcome::Searching | Outcome::Matched
                    ) {
                        let outcome = st.rows[i].outcome.clone();
                        Self::count(&mut st.counts, &outcome, -1);
                        st.rows[i].outcome = Outcome::NotSent;
                        st.rows[i].reason = format!("stopped: {}", shown);
                        Self::count(&mut st.counts, &Outcome::NotSent, 1);
                        st.view.done += 1;
                    }
                }
                st.view.counts = st.counts;
                if st.view.summary.is_empty() {
                    st.view.summary = format!("stopped: {}", shown);
                }
            }
            st.version += 1;
        }
        drop(st);
        let pace = self.pace_report();
        self.metric(completion_metric(
            wall_ms,
            self.pages.load(Ordering::SeqCst),
            self.queries.load(Ordering::SeqCst),
            self.hits.load(Ordering::SeqCst),
            self.misses.load(Ordering::SeqCst),
            self.cooldowns.load(Ordering::SeqCst),
            self.add_ms.load(Ordering::SeqCst),
            &pace,
        ));
        self.metric(stage_metric(
            self.spotify_ms.load(Ordering::SeqCst),
            self.search_net_ms.load(Ordering::SeqCst),
            self.rank_ms.load(Ordering::SeqCst),
            self.add_ms.load(Ordering::SeqCst),
            self.requests.load(Ordering::SeqCst),
        ));
    }

    async fn create_first_run(
        &self,
        spotify_id: &str,
        title: &str,
        privacy: Privacy,
        cover: Option<&str>,
        tracks: &[Track],
        run_id: u64,
    ) -> Result<()> {
        self.phase("create");
        let mut rec = Created {
            spotify_id: spotify_id.to_string(),
            playlist_id: String::new(),
            url: String::new(),
            title: title.to_string(),
            plan: Vec::new(),
            unknown: Vec::new(),
            floor: 0,
            complete: false,
            created_at: now(),
        };
        self.persist(&rec)?;
        {
            let mut st = self.lock();
            st.rows = tracks
                .iter()
                .enumerate()
                .map(|(index, track)| Row {
                    index,
                    track: track.clone(),
                    outcome: Outcome::Pending,
                    video_id: None,
                    reason: String::new(),
                })
                .collect();
            st.row_slot = vec![None; tracks.len()];
            st.plan.clear();
            st.counts = Counts::default();
            st.view.total = tracks.len();
            st.version += 1;
        }
        self.requests.fetch_add(1, Ordering::SeqCst);
        let reply = self.yt.create_playlist(title, privacy, &[]).await.map_err(|e| {
            if e.msg.contains("reply was lost")
                || matches!(e.kind, ErrKind::Transient | ErrKind::Throttle | ErrKind::Unknown)
            {
                AppError::new(
                    ErrKind::Unknown,
                    format!(
                        "the playlist create's outcome is ambiguous — no second create was attempted: {}",
                        e.msg
                    ),
                )
            } else if Self::verdict(&e) {
                AppError::new(ErrKind::Write, Self::verdict_text(&e))
            } else {
                AppError::new(
                    ErrKind::Unknown,
                    format!(
                        "the create reply was lost ({}), so no second playlist was made — check your library by hand",
                        e.msg
                    ),
                )
            }
        })?;
        if reply.playlist_id.is_empty() {
            return Err(AppError::write(
                "the create reply carried no playlist id, so no second playlist was made — check your library by hand",
            ));
        }
        rec.playlist_id = reply.playlist_id;
        rec.url = if reply.url.is_empty() {
            format!(
                "https://music.youtube.com/playlist?list={}",
                rec.playlist_id
            )
        } else {
            reply.url
        };
        rec.title = if reply.title.is_empty() {
            title.to_string()
        } else {
            reply.title
        };
        self.persist(&rec)?;
        {
            let mut st = self.lock();
            st.view.playlist_id = rec.playlist_id.clone();
            st.view.playlist_url = rec.url.clone();
            st.view.title = rec.title.clone();
        }
        if let Some(url) = cover {
            let outcome = self.yt.set_cover(&rec.playlist_id, url).await;
            self.metric(cover_metric(&outcome));
        }
        let mut entries: Vec<String> = Vec::new();
        {
            let mut progressive = Progressive {
                rec: &mut rec,
                entries: &mut entries,
                run_id,
                appended: 0,
                flushed: false,
            };
            self.search_inner(tracks, Some(&mut progressive)).await?;
        }
        if self.short_read.load(Ordering::SeqCst) {
            let rows = self.lock().rows.len();
            self.mark_rows_not_sent(0, rows, SHORT_READ_REASON);
        }
        let plan = self.lock().plan.clone();
        rec.plan = plan[..YT_PLAYLIST_CAP.min(plan.len())].to_vec();
        self.lock().spotify_ids.push(spotify_id.to_string());
        let count = plan.len().div_ceil(YT_PLAYLIST_CAP);
        if count > 1 {
            rec.title = format!("{} 1/{}", title, count);
            self.lock().view.title = rec.title.clone();
            self.persist(&rec)?;
        }
        let saved_row_slot = self.lock().row_slot.clone();
        let mut links: Vec<String> = Vec::new();
        for i in 1..count {
            let start = i * YT_PLAYLIST_CAP;
            let end = (start + YT_PLAYLIST_CAP).min(plan.len());
            let key = format!("{}#shard{}", spotify_id, i);
            let shard_title = format!("{} {}/{}", title, i + 1, count);
            self.lock().spotify_ids.push(key.clone());
            {
                let mut st = self.lock();
                st.plan = plan[start..end].to_vec();
                st.shard_offset = start;
                for slot in 0..(end - start) {
                    st.row_slot[slot] = Some(start + slot);
                }
            }
            self.create_and_send(&key, &shard_title, privacy, None, &plan[start..end], run_id)
                .await?;
            if let Some(shard) = self.store.created_load(&key) {
                links.push(format!("{} — {}", shard.title, shard.url));
            }
        }
        {
            let primary_end = YT_PLAYLIST_CAP.min(plan.len());
            let mut st = self.lock();
            st.plan = plan[..primary_end].to_vec();
            st.shard_offset = 0;
            st.row_slot = saved_row_slot;
        }
        self.phase("checking what YouTube saved");
        self.requests.fetch_add(1, Ordering::SeqCst);
        let (again, again_complete) = self.paced_playlist_read(&rec.playlist_id).await;
        Self::note_floor(&mut rec, &again, again_complete);
        let settled = if again_complete {
            self.reconcile(&mut rec, &plan, &again).await
        } else {
            HashSet::new()
        };
        self.finalize(&mut rec, &again, again_complete, false, &settled)?;
        if count > 1 {
            links.insert(0, format!("{} — {}", rec.title, rec.url));
            let mut st = self.lock();
            st.view.summary = format!(
                "Saved {} songs across {} playlists: {} · {}",
                plan.len(),
                count,
                links.join("; "),
                st.view.summary
            );
            st.version += 1;
        }
        Ok(())
    }

    async fn run_inner(&self, req: &Request, run_id: u64) -> Result<()> {
        self.phase("spotify");
        let spotify_start = Instant::now();
        self.requests.fetch_add(1, Ordering::SeqCst);
        let playlist = self.spotify.fetch_playlist(&req.url).await?;
        self.spotify_ms
            .fetch_add(spotify_start.elapsed().as_millis() as u64, Ordering::SeqCst);
        if playlist.tracks.is_empty() {
            return Err(AppError::user(
                "this Spotify playlist is empty — nothing was created or sent",
            ));
        }
        if playlist.total == 0 || playlist.tracks.len() < playlist.total {
            return Err(AppError::source(format!(
                "the Spotify read ended with {} tracks against a declared total of {} — nothing was created or sent",
                playlist.tracks.len(), playlist.total
            )));
        }
        let spotify_id = {
            let id = playlist.id.trim();
            if !id.is_empty() {
                id.to_string()
            } else {
                let s = req
                    .url
                    .split('?')
                    .next()
                    .unwrap_or(&req.url)
                    .trim_end_matches('/');
                match s.find("/playlist/") {
                    Some(p) => s[p + "/playlist/".len()..].to_string(),
                    None => s.rsplit('/').next().unwrap_or("").to_string(),
                }
            }
        };
        if spotify_id.is_empty() {
            return Err(AppError::user(
                "the Spotify link named no playlist id — nothing was created or sent",
            ));
        }
        let title = req
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| {
                if playlist.name.trim().is_empty() {
                    "Spotify playlist".to_string()
                } else {
                    playlist.name.clone()
                }
            });
        {
            let mut st = self.lock();
            st.view = RunView {
                run_id,
                live: true,
                phase: "search".to_string(),
                title: title.clone(),
                total: playlist.tracks.len(),
                ..RunView::default()
            };
            st.version += 1;
        }
        if self.unreadable(&spotify_id) {
            return Err(AppError::unknown("a record for this playlist could not be read — nothing was created or changed; keep the record and check the playlist by hand"));
        }
        if let Some(pending) = self.store.created_load(&spotify_id) {
            if pending.playlist_id.is_empty() {
                return Err(AppError::new(
                    ErrKind::Unknown,
                    "an earlier create for this playlist has no confirmed playlist id — no second create was attempted; check your library by hand",
                ));
            }
        }
        if self.store.created_load(&spotify_id).is_none() {
            return self
                .create_first_run(
                    &spotify_id,
                    &title,
                    req.privacy,
                    playlist.cover.as_deref(),
                    &playlist.tracks,
                    run_id,
                )
                .await;
        }
        let _ = self.search_rows(&playlist.tracks).await;
        let plan = self.lock().plan.clone();
        let preserved = self
            .store
            .created_load(&spotify_id)
            .filter(|rec| {
                !rec.plan.is_empty()
                    && rec.plan.len() <= plan.len()
                    && rec.plan.as_slice() == &plan[..rec.plan.len()]
            })
            .map(|rec| rec.plan.len())
            .unwrap_or(0);
        let shard_specs: Vec<(String, usize, usize, String, usize)> = if preserved > 0 {
            let tail = plan.len() - preserved;
            let count = tail.div_ceil(YT_PLAYLIST_CAP);
            let mut specs = vec![(spotify_id.clone(), 0, preserved, title.clone(), 0)];
            for i in 0..count {
                let start = preserved + i * YT_PLAYLIST_CAP;
                specs.push((
                    format!("{}#shard{}", spotify_id, i + 1),
                    start,
                    (start + YT_PLAYLIST_CAP).min(plan.len()),
                    format!("{} {}/{}", title, i + 2, count + 1),
                    start,
                ));
            }
            specs
        } else {
            let count = plan.len().div_ceil(YT_PLAYLIST_CAP);
            (0..count)
                .map(|i| {
                    let start = i * YT_PLAYLIST_CAP;
                    (
                        format!("{}#shard{}", spotify_id, i + 1),
                        start,
                        (start + YT_PLAYLIST_CAP).min(plan.len()),
                        format!("{} {}/{}", title, i + 1, count),
                        start,
                    )
                })
                .collect()
        };
        self.lock()
            .spotify_ids
            .extend(shard_specs.iter().map(|spec| spec.0.clone()));
        let mut links: Vec<String> = Vec::new();
        for (key, start, end, shard_title, offset) in shard_specs.iter() {
            let start = *start;
            let end = *end;
            if self.cancel.load(Ordering::SeqCst) {
                self.mark_rows_not_sent(
                    start,
                    plan.len(),
                    "cancelled — your progress is saved; press retry to continue from here",
                );
                break;
            }
            let part = &plan[start..end];
            {
                let mut st = self.lock();
                st.plan = part.to_vec();
                st.shard_offset = *offset;
                if *offset > 0 {
                    for slot in 0..part.len() {
                        st.row_slot[slot] = Some(start + slot);
                    }
                }
            }
            let shard_title = shard_title.clone();
            let result = match self.store.created_load(key) {
                Some(mut rec) => self.resume(&mut rec, part, &shard_title, run_id).await,
                None => {
                    self.create_and_send(key, &shard_title, req.privacy, None, part, run_id)
                        .await
                }
            };
            match result {
                Ok(()) => {
                    if let Some(rec) = self.store.created_load(key) {
                        links.push(format!("{} — {}", rec.title, rec.url));
                    }
                }
                Err(e) => {
                    self.mark_rows_not_sent(
                        end,
                        plan.len(),
                        "stopped before this playlist was made — your progress is saved; press retry to continue",
                    );
                    return Err(e);
                }
            }
        }
        if shard_specs.len() > 1 {
            let mut st = self.lock();
            st.view.summary = format!(
                "Saved {} songs across {} playlists: {} · {}",
                plan.len(),
                shard_specs.len(),
                links.join("; "),
                st.view.summary
            );
            st.version += 1;
        }
        Ok(())
    }
    fn reset_inner(&self, force: bool) -> Result<()> {
        let ids = self.lock().spotify_ids.clone();
        if self.lock().view.live {
            return Err(AppError::user("stop the running transfer before resetting"));
        }
        if ids.iter().any(|id| self.unreadable(id)) {
            return Err(AppError::unknown("a record for this playlist could not be read — nothing was cleared; keep the record and check the playlist by hand"));
        }
        if !force {
            for id in &ids {
                if let Some(rec) = self.store.created_load(id) {
                    if !rec.unknown.is_empty() {
                        return Err(AppError::unknown(format!(
                            "{} unproven writes — the resume record is kept; check the playlist by hand",
                            rec.unknown.len()
                        )));
                    }
                }
            }
        }
        for id in &ids {
            if let Some(rec) = self.store.created_load(id) {
                if rec.unknown.is_empty() {
                    self.store.created_clear(id)?;
                }
            }
        }
        let mut st = self.lock();
        st.rows.clear();
        st.row_slot.clear();
        st.plan.clear();
        st.counts = Counts::default();
        st.view = RunView::default();
        st.version += 1;
        Ok(())
    }

    pub fn order_ok(&self) -> bool {
        self.lock().order_ok
    }
}

impl TransferControl for Engine {
    fn set_runtime(&self, handle: tokio::runtime::Handle) {
        let _ = self.runtime.set(handle);
    }

    fn start(&self, url: String, title: Option<String>, privacy: Privacy) -> Result<u64> {
        if url.trim().is_empty() {
            return Err(AppError::user("a Spotify playlist link is required"));
        }
        let engine = self.me()?;
        let handle = self
            .runtime
            .get()
            .cloned()
            .or_else(|| tokio::runtime::Handle::try_current().ok())
            .ok_or_else(|| {
                AppError::unknown(
                    "the transfer could not start because no task runner was attached — restart sp2yt",
                )
            })?;
        let request = Request {
            url,
            title,
            privacy,
        };
        let run_id = self.claim_start(&request)?;
        handle.spawn(async move { engine.run(request, run_id).await });
        Ok(run_id)
    }

    fn cancel(&self, run_id: u64) {
        if self.lock().active_run == run_id {
            self.request_cancel();
        }
    }

    fn retry_now(&self, run_id: u64) {
        let st = self.lock();
        if st.active_run != run_id || st.view.live {
            return;
        }
        let Some(request) = st.last.clone() else {
            return;
        };
        drop(st);
        let _ = self.start(request.url, request.title, request.privacy);
    }

    fn snapshot(&self) -> RunView {
        self.lock().view.clone()
    }

    fn rows_page(&self, start: usize, len: usize) -> Vec<Row> {
        let st = self.lock();
        st.rows.iter().skip(start).take(len).cloned().collect()
    }

    fn row_count(&self) -> usize {
        self.lock().rows.len()
    }

    fn rows_version(&self) -> u64 {
        self.lock().version
    }

    fn reset(&self) -> Result<()> {
        self.reset_inner(false)
    }

    fn discard_run(&self) -> Result<()> {
        self.reset_inner(true)
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashSet, VecDeque};
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    static METRIC_CAPTURE_LOCK: Mutex<()> = Mutex::new(());

    #[derive(Default)]
    struct FakeYtState {
        entries: Vec<String>,
        replies: VecDeque<AddReply>,
        add_log: Vec<String>,
        read_flags: VecDeque<bool>,
        hidden: HashSet<String>,
        inline_landed: bool,
        add_calls: usize,
        create_calls: usize,
        read_calls: usize,
        batch_sizes: Vec<usize>,
        worker_values: Vec<usize>,
        cover_fail: Option<AppError>,
        empty_queries: HashSet<String>,
    }

    #[derive(Default)]
    struct FakeYt {
        state: Mutex<FakeYtState>,
    }

    impl FakeYt {
        fn with(inline_landed: bool) -> Arc<Self> {
            Arc::new(Self {
                state: Mutex::new(FakeYtState {
                    inline_landed,
                    ..FakeYtState::default()
                }),
            })
        }

        fn set_entries(&self, ids: Vec<String>) {
            self.state.lock().unwrap().entries = ids;
        }

        fn set_replies(&self, replies: Vec<AddReply>) {
            self.state.lock().unwrap().replies = replies.into();
        }

        fn set_reads(&self, flags: Vec<bool>) {
            self.state.lock().unwrap().read_flags = flags.into();
        }

        fn hide(&self, id: String) {
            self.state.lock().unwrap().hidden.insert(id);
        }

        fn set_cover_error(&self, err: AppError) {
            self.state.lock().unwrap().cover_fail = Some(err);
        }

        fn adds(&self) -> Vec<String> {
            self.state.lock().unwrap().add_log.clone()
        }

        fn add_count(&self) -> usize {
            self.state.lock().unwrap().add_calls
        }

        fn create_count(&self) -> usize {
            self.state.lock().unwrap().create_calls
        }

        fn batches(&self) -> Vec<(usize, usize)> {
            let st = self.state.lock().unwrap();
            st.batch_sizes
                .iter()
                .copied()
                .zip(st.worker_values.iter().copied())
                .collect()
        }

        fn apply_add(&self, video_id: &str) -> Result<AddReply> {
            let mut st = self.state.lock().unwrap();
            st.add_calls += 1;
            st.add_log.push(video_id.to_string());
            let reply = st.replies.pop_front().unwrap_or(AddReply::Added);
            if reply == AddReply::Added {
                st.entries.push(video_id.to_string());
            }
            Ok(reply)
        }

        fn read(&self) -> PlaylistRead {
            let mut st = self.state.lock().unwrap();
            st.read_calls += 1;
            let complete = st.read_flags.pop_front().unwrap_or(true);
            let mut entries = st.entries.clone();
            if !complete && !entries.is_empty() {
                entries.pop();
            }
            if !st.hidden.is_empty() {
                entries.retain(|v| !st.hidden.contains(v));
            }
            PlaylistRead {
                playlist_id: "PL".into(),
                title: "fake".into(),
                entries,
                complete,
            }
        }
    }

    #[async_trait::async_trait]
    impl YtApi for FakeYt {
        async fn search(&self, query: &str) -> Result<Vec<Candidate>> {
            Ok(vec![Candidate {
                video_id: query.to_string(),
                title: query.to_string(),
                ..Candidate::default()
            }])
        }

        async fn search_batch(
            &self,
            queries: Vec<String>,
            workers: usize,
        ) -> Vec<Result<Vec<Candidate>>> {
            let mut st = self.state.lock().unwrap();
            st.batch_sizes.push(queries.len());
            st.worker_values.push(workers);
            queries
                .into_iter()
                .map(|q| {
                    if st.empty_queries.contains(&q) {
                        Ok(Vec::new())
                    } else {
                        Ok(vec![Candidate {
                            video_id: q.clone(),
                            title: q,
                            ..Candidate::default()
                        }])
                    }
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
            if st.inline_landed {
                st.entries.extend(ids.iter().cloned());
            }
            Ok(CreateReply {
                playlist_id: "PL".into(),
                url: "https://music.youtube.com/playlist?list=PL".into(),
                title: title.to_string(),
            })
        }

        async fn add_one(&self, _playlist_id: &str, video_id: &str) -> Result<AddReply> {
            self.apply_add(video_id)
        }

        async fn add_batch(&self, _playlist_id: &str, ids: &[String]) -> Result<Vec<AddReply>> {
            let mut out = Vec::with_capacity(ids.len());
            for id in ids {
                out.push(self.apply_add(id)?);
            }
            Ok(out)
        }

        async fn read_playlist(&self, _playlist_id: &str) -> Result<PlaylistRead> {
            Ok(self.read())
        }

        async fn set_cover(&self, _playlist_id: &str, _cover: &str) -> Result<()> {
            match self.state.lock().unwrap().cover_fail.clone() {
                Some(err) => Err(err),
                None => Ok(()),
            }
        }

        async fn check_cookie(&self, _cookie: &str) -> Result<()> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeStore {
        created: Mutex<HashMap<String, Created>>,
        logs: Mutex<Vec<String>>,
        cache_gets: AtomicUsize,
    }

    impl FakeStore {
        fn logs(&self) -> Vec<String> {
            self.logs.lock().unwrap().clone()
        }

        fn cache_gets(&self) -> usize {
            self.cache_gets.load(Ordering::SeqCst)
        }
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
            self.cache_gets.fetch_add(1, Ordering::SeqCst);
            None
        }
        fn search_cache_put(&self, _key: &str, _c: &[Candidate]) -> Result<()> {
            Ok(())
        }
        fn log(&self, event: &str, detail: &str) {
            self.logs
                .lock()
                .unwrap()
                .push(format!("{} {}", event, detail));
        }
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

    fn playlist(n: usize) -> Playlist {
        let tracks = (0..n)
            .map(|i| Track {
                title: format!("song{i}"),
                artist: String::new(),
                album: String::new(),
                duration_ms: 180_000,
            })
            .collect();
        Playlist {
            id: "sp".into(),
            name: "Fake list".into(),
            cover: None,
            total: n,
            tracks,
        }
    }

    fn playlist_with_cover(n: usize) -> Playlist {
        let mut pl = playlist(n);
        pl.cover = Some("https://img.example/cover.jpg".into());
        pl
    }

    fn engine(store: Arc<FakeStore>, yt: Arc<FakeYt>, pl: Playlist) -> Arc<Engine> {
        fn accept(_track: &Track, cands: &[Candidate]) -> Decision {
            match cands.first() {
                Some(c) => Decision::Matched {
                    candidate: c.clone(),
                    label: "test",
                },
                None => Decision::Skipped {
                    reason: "no candidate".into(),
                    label: "test",
                },
            }
        }
        engine_with_decider(store, yt, pl, accept)
    }

    fn engine_with_decider(
        store: Arc<FakeStore>,
        yt: Arc<FakeYt>,
        pl: Playlist,
        decider: Decider,
    ) -> Arc<Engine> {
        let engine = Engine::build(store, yt, Arc::new(FakeSpotify { playlist: pl }), decider);
        engine.set_pace(Duration::ZERO, Duration::ZERO, Duration::ZERO);
        engine
    }

    async fn wait_idle(engine: &Engine) {
        for _ in 0..2500 {
            if !engine.snapshot().live {
                return;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        panic!("the transfer did not finish");
    }

    fn start(engine: &Engine) -> u64 {
        engine
            .start(
                "https://open.spotify.com/playlist/sp".into(),
                None,
                Privacy::Private,
            )
            .unwrap()
    }

    #[test]
    fn identity_proof_is_exact_on_version_artist_and_duration() {
        let track = Track {
            title: "Echoes".into(),
            artist: "Pink Floyd".into(),
            album: String::new(),
            duration_ms: 180_000,
        };
        let cand = Candidate {
            video_id: "x".into(),
            title: "Echoes".into(),
            artist: "Pink Floyd".into(),
            album: String::new(),
            duration_s: Some(180),
            ..Candidate::default()
        };
        assert!(Engine::identity_proves(&track, &cand));
        let mut other = cand.clone();
        other.title = "Echoes (Remastered)".into();
        assert!(
            !Engine::identity_proves(&track, &other),
            "version tags must match"
        );
        let mut other = cand.clone();
        other.artist = "Pink".into();
        assert!(
            !Engine::identity_proves(&track, &other),
            "artist must be equal"
        );
        let mut other = cand.clone();
        other.duration_s = Some(183);
        assert!(
            !Engine::identity_proves(&track, &other),
            "duration window is two seconds"
        );
        let mut other = cand.clone();
        other.duration_s = None;
        assert!(
            !Engine::identity_proves(&track, &other),
            "a missing candidate duration is not proof"
        );
        let mut other = cand.clone();
        other.duration_s = Some(0);
        assert!(
            !Engine::identity_proves(&track, &other),
            "zero is absent, not zero seconds"
        );
        let mut other = cand.clone();
        other.duration_s = Some(179);
        assert!(Engine::identity_proves(&track, &other));
        let mut no_duration = track.clone();
        no_duration.duration_ms = 0;
        assert!(
            !Engine::identity_proves(&no_duration, &cand),
            "a missing source duration is not proof"
        );
        let cjk = Track {
            title: "日本".into(),
            ..track.clone()
        };
        let mut other = cand;
        other.title = "花".into();
        assert!(
            !Engine::identity_proves(&cjk, &other),
            "different titles must not match"
        );
    }

    #[test]
    fn identity_text_preserves_distinct_non_ascii() {
        assert_eq!(Engine::identity_text("Café"), Engine::identity_text("Café"));
        assert_eq!(Engine::identity_text("Ｔ"), Engine::identity_text("T"));
        assert_ne!(
            Engine::identity_text("Björk"),
            Engine::identity_text("Bjork")
        );
        assert_ne!(Engine::identity_text("Café"), Engine::identity_text("Cafe"));
        assert_ne!(
            Engine::identity_text("Straße"),
            Engine::identity_text("Strasse")
        );
        assert_ne!(
            Engine::identity_text("🎵 Echoes"),
            Engine::identity_text("Echoes")
        );
    }

    #[test]
    fn a_shared_extra_or_a_shared_doubt_proves_nothing() {
        let p = |slot: usize, id: &str| (slot, id.to_string());
        assert_eq!(
            Engine::unique_proofs(vec![p(0, "x"), p(1, "y")]),
            vec![p(0, "x"), p(1, "y")]
        );
        assert!(
            Engine::unique_proofs(vec![p(0, "x"), p(1, "x")]).is_empty(),
            "one extra claimable by two doubts clears neither"
        );
        assert!(
            Engine::unique_proofs(vec![p(0, "x"), p(0, "y")]).is_empty(),
            "one doubt claimable by two extras clears neither"
        );
    }

    #[test]
    fn retry_after_header_is_honoured_and_throttle_signals_are_recognised() {
        assert_eq!(
            Engine::retry_after_secs("add answered HTTP 429 Retry-After: 17"),
            Some(17)
        );
        assert_eq!(Engine::retry_after_secs("Retry-After: unknown"), None);
        assert!(Engine::is_throttle(
            "add answered HTTP 429 — not resending (Retry-After: 5)"
        ));
        assert!(Engine::is_throttle("RATE_LIMIT_EXCEEDED"));
        assert!(Engine::is_throttle("bot wall"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsure_write_is_recorded_and_never_resent() {
        let yt = FakeYt::with(true);
        yt.set_replies(vec![AddReply::Unsure("HTTP 429".into())]);
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), playlist(60));
        start(&e);
        wait_idle(&e).await;
        let first = yt.adds();
        assert_eq!(first.len(), 60, "an unproven copy does not stop the run");
        assert_eq!(e.snapshot().counts.unverified, 1);
        assert_eq!(e.snapshot().counts.not_sent, 0);
        let rec = store.created_load("sp").unwrap();
        assert_eq!(
            rec.unknown.len(),
            1,
            "the doubt is on disk with multiplicity"
        );
        assert_eq!(rec.unknown[0].1, 1);
        assert!(!rec.complete);
        yt.set_replies(Vec::new());
        start(&e);
        wait_idle(&e).await;
        let all = yt.adds();
        let second = &all[first.len()..];
        assert!(second.is_empty(), "the outstanding copy is never re-sent");
        assert!(
            store
                .created_load("sp")
                .unwrap()
                .unknown
                .iter()
                .any(|(v, _)| v == &first[0]),
            "the doubt survives a complete read that does not answer it"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn discard_run_keeps_uncertain_record_and_readds_resume_it() {
        let yt = FakeYt::with(true);
        yt.set_replies(vec![AddReply::Unsure("connection closed".into())]);
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), playlist(10));
        start(&e);
        wait_idle(&e).await;
        let first = store.created_load("sp").unwrap();
        assert_eq!(
            first.unknown.len(),
            1,
            "the run leaves an unproven write on disk"
        );
        assert_eq!(yt.create_count(), 1, "the first run creates one destination");
        let fingerprint = |r: &Created| {
            (
                r.spotify_id.clone(),
                r.playlist_id.clone(),
                r.url.clone(),
                r.title.clone(),
                r.plan.clone(),
                r.unknown.clone(),
                r.floor,
                r.complete,
                r.created_at,
            )
        };

        e.discard_run().unwrap();

        assert_eq!(e.row_count(), 0, "the transient ledger is cleared");
        let retained = store
            .created_load("sp")
            .expect("the resume record survives a confirmed discard");
        assert_eq!(
            fingerprint(&retained),
            fingerprint(&first),
            "discarding keeps the exact persisted record"
        );

        yt.set_replies(Vec::new());
        start(&e);
        wait_idle(&e).await;
        let resumed = e.snapshot();
        assert!(
            resumed.error.is_none(),
            "the resumed run finishes without error: {resumed:?}"
        );
        assert_eq!(
            resumed.phase,
            "done",
            "the resumed run reaches the terminal phase"
        );
        assert_eq!(
            resumed.counts.unverified,
            1,
            "resume surfaces the frozen write: {:?}",
            resumed.counts
        );
        assert_eq!(
            resumed.counts.added,
            9,
            "resume attributes the copies already present: {:?}",
            resumed.counts
        );
        assert_eq!(
            yt.create_count(),
            1,
            "re-adding the same Spotify id resumes the retained record, no second destination"
        );
    }

    #[derive(Default)]
    struct UnreadableStore {
        audit: Mutex<Vec<String>>,
        clears: AtomicUsize,
    }

    impl Store for UnreadableStore {
        fn settings(&self) -> Settings {
            Settings::default()
        }
        fn save_settings(&self, _: &Settings) -> Result<()> {
            Ok(())
        }
        fn vault_get(&self, _: &str) -> Option<String> {
            None
        }
        fn vault_set(&self, _: &str, _: &str, _: &str) -> Result<()> {
            Ok(())
        }
        fn vault_remove(&self, _: &str) -> Result<()> {
            Ok(())
        }
        fn created_load(&self, spotify_id: &str) -> Option<Created> {
            self.audit
                .lock()
                .unwrap()
                .push(format!("created_unreadable {spotify_id} bytes=9"));
            None
        }
        fn created_save(&self, _: &Created) -> Result<()> {
            Ok(())
        }
        fn created_clear(&self, _: &str) -> Result<()> {
            self.clears.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn search_cache_get(&self, _: &str) -> Option<Vec<Candidate>> {
            None
        }
        fn search_cache_put(&self, _: &str, _: &[Candidate]) -> Result<()> {
            Ok(())
        }
        fn log(&self, event: &str, detail: &str) {
            self.audit
                .lock()
                .unwrap()
                .push(format!("{event} {detail}"));
        }
        fn log_tail(&self, n: usize) -> Vec<String> {
            let audit = self.audit.lock().unwrap();
            audit.iter().rev().take(n).cloned().collect()
        }
    }

    #[test]
    fn reset_keeps_record_that_cannot_be_read() {
        let store = Arc::new(UnreadableStore::default());
        let e = Engine::new(
            store.clone(),
            FakeYt::with(false),
            Arc::new(FakeSpotify {
                playlist: playlist(1),
            }),
        );
        e.lock().spotify_ids.push("sp".into());
        assert!(
            store.log_tail(50).is_empty(),
            "no unreadable marker is visible before reset"
        );

        e.reset().unwrap();

        assert_eq!(
            store.clears.load(Ordering::SeqCst),
            0,
            "reset must not delete a record whose JSON cannot be read"
        );
        assert!(
            store
                .log_tail(50)
                .iter()
                .any(|line| line.contains("created_unreadable") && line.contains("sp")),
            "reset re-reads the record and writes a marker before deciding"
        );
    }

    #[test]
    fn reset_preserves_corrupt_record_after_marker_ages_out() {
        use crate::store::SqliteStore;
        use rusqlite::{params, Connection};

        let dir = std::env::temp_dir().join(format!(
            "sp2yt-reset-corrupt-{}-{}",
            std::process::id(),
            now()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let store = SqliteStore::open_in(&dir).unwrap();

        {
            let db = Connection::open(dir.join("native.db")).unwrap();
            db.execute(
                "INSERT INTO created(spotify_id,json,at) VALUES('aged','{not json',0)",
                [],
            )
            .unwrap();
        }
        assert!(store.created_load("aged").is_none());
        {
            let db = Connection::open(dir.join("native.db")).unwrap();
            for i in 0..60 {
                db.execute(
                    "INSERT INTO audit(ts,event,detail) VALUES(?1,'noise',?2)",
                    params![i, format!("line {i}")],
                )
                .unwrap();
            }
        }
        assert!(
            !store
                .log_tail(50)
                .iter()
                .any(|line| line.contains("created_unreadable")),
            "the unreadable marker has aged out of the 50-line tail"
        );

        let e = Engine::new(
            store,
            FakeYt::with(false),
            Arc::new(FakeSpotify {
                playlist: playlist(1),
            }),
        );
        e.lock().spotify_ids.push("aged".into());

        e.reset().unwrap();

        let db = Connection::open(dir.join("native.db")).unwrap();
        let raw: String = db
            .query_row(
                "SELECT json FROM created WHERE spotify_id='aged'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(raw, "{not json");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discard_run_preserves_corrupt_record_after_marker_ages_out() {
        use crate::store::SqliteStore;
        use rusqlite::{params, Connection};

        let dir = std::env::temp_dir().join(format!(
            "sp2yt-discard-corrupt-{}-{}",
            std::process::id(),
            now()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let store = SqliteStore::open_in(&dir).unwrap();
        let clean = r#"{"spotify_id":"clean","playlist_id":"PLclean","url":"u","title":"t","plan":[],"unknown":[],"floor":0,"complete":false,"created_at":0}"#;

        {
            let db = Connection::open(dir.join("native.db")).unwrap();
            db.execute(
                "INSERT INTO created(spotify_id,json,at) VALUES('aged','{not json',0)",
                [],
            )
            .unwrap();
            db.execute(
                "INSERT INTO created(spotify_id,json,at) VALUES('clean',?1,0)",
                params![clean],
            )
            .unwrap();
        }
        assert!(store.created_load("aged").is_none());
        assert!(store.created_load("clean").is_some());
        {
            let db = Connection::open(dir.join("native.db")).unwrap();
            for i in 0..60 {
                db.execute(
                    "INSERT INTO audit(ts,event,detail) VALUES(?1,'noise',?2)",
                    params![i, format!("line {i}")],
                )
                .unwrap();
            }
        }
        assert!(
            !store
                .log_tail(50)
                .iter()
                .any(|line| line.contains("created_unreadable")),
            "the unreadable marker has aged out of the 50-line tail"
        );

        let e = Engine::new(
            store,
            FakeYt::with(false),
            Arc::new(FakeSpotify {
                playlist: playlist(1),
            }),
        );
        e.lock().spotify_ids.push("aged".into());
        e.lock().spotify_ids.push("clean".into());

        e.discard_run().unwrap();

        {
            let db = Connection::open(dir.join("native.db")).unwrap();
            let raw: String = db
                .query_row(
                    "SELECT json FROM created WHERE spotify_id='aged'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(
                raw, "{not json",
                "forced discard must keep an unreadable recovery record"
            );
            let clean_rows: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM created WHERE spotify_id='clean'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(
                clean_rows, 0,
                "forced discard still clears a readable recovery record"
            );
        }
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn duplicate_reply_is_duplicate_and_not_complete() {
        let yt = FakeYt::with(true);
        yt.set_replies(vec![AddReply::Duplicate]);
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), playlist(60));
        start(&e);
        wait_idle(&e).await;
        assert_eq!(e.snapshot().counts.duplicate, 1);
        assert_eq!(e.snapshot().counts.added, 59);
        assert_eq!(e.snapshot().counts.not_sent, 0);
        let rows = e.rows_page(0, 2);
        assert_eq!(rows[0].outcome, Outcome::Duplicate);
        assert_eq!(rows[1].outcome, Outcome::Added);
        let rec = store.created_load("sp").unwrap();
        assert!(
            !rec.complete,
            "a duplicate copy does not count toward complete"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn short_read_stops_before_the_next_slice() {
        let yt = FakeYt::with(true);
        yt.set_reads(vec![true, false]);
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), playlist(170));
        start(&e);
        wait_idle(&e).await;
        assert_eq!(
            yt.add_count(),
            125,
            "a short read stops before the next slice is sent"
        );
        assert_eq!(e.snapshot().counts.not_sent, 170 - 125);
        assert!(e.snapshot().error.is_none(), "a short read is not an error");
        assert!(
            !store.created_load("sp").unwrap().complete,
            "a short read never marks the transfer complete"
        );
        assert!(
            e.rows_page(125, 1)[0]
                .reason
                .contains("playlist read came back short"),
            "the unsent row carries the retryable reason"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resume_sends_only_outstanding_copies() {
        let yt = FakeYt::with(true);
        yt.set_replies(vec![AddReply::Unsure("connection closed".into())]);
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), playlist(60));
        start(&e);
        wait_idle(&e).await;
        let first = yt.adds();
        let rec = store.created_load("sp").unwrap();
        let mut have: Vec<String> = rec.plan.iter().take(50).cloned().collect();
        have.extend(rec.plan.iter().skip(51).take(5).cloned());
        yt.set_entries(have);
        yt.set_replies(Vec::new());
        start(&e);
        wait_idle(&e).await;
        let all = yt.adds();
        let second = &all[first.len()..];
        assert_eq!(second.len(), 5, "copies proved present are not added again");
        assert!(
            !second.contains(&first[0]),
            "the frozen id is never re-sent"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn complete_needs_the_end_of_the_read_and_every_copy() {
        let pl = playlist(120);
        let slice_id = matching::queries(&pl.tracks[50])[0].clone();
        let yt = FakeYt::with(true);
        yt.hide(slice_id);
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), pl);
        start(&e);
        wait_idle(&e).await;
        assert_eq!(yt.add_count(), 120);
        assert_eq!(e.snapshot().counts.not_sent, 0);
        assert!(
            e.snapshot().counts.unverified >= 1,
            "a hidden accepted copy is named as unverified"
        );
        assert!(!store.created_load("sp").unwrap().complete);

        let yt2 = FakeYt::with(true);
        let store2 = Arc::new(FakeStore::default());
        let e2 = engine(store2.clone(), yt2.clone(), playlist(60));
        yt2.set_reads(vec![true, true, false]);
        start(&e2);
        wait_idle(&e2).await;
        assert_eq!(yt2.add_count(), 60, "all copies were added");
        assert!(
            !store2.created_load("sp").unwrap().complete,
            "a short final read cannot prove complete"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn five_thousand_rows_stream_counts_and_keep_repeats() {
        let mut pl = playlist(5000);
        for i in (0..5000).step_by(500) {
            pl.tracks[i].title = "repeated".into();
            pl.tracks[i].artist.clear();
        }
        let yt = FakeYt::with(true);
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), pl);
        let t = Instant::now();
        start(&e);
        wait_idle(&e).await;
        let elapsed = t.elapsed();
        println!("5000-row run: {:?}", elapsed);
        assert!(
            elapsed < Duration::from_secs(5),
            "5000 rows took {:?}",
            elapsed
        );
        let snap = e.snapshot();
        assert_eq!(e.row_count(), 5000);
        assert_eq!(snap.counts.matched, 5000);
        assert_eq!(snap.counts.added, 5000);
        assert_eq!(snap.counts.skipped, 0);
        assert_eq!(snap.counts.not_sent, 0);
        assert!(
            e.rows_version() > 0,
            "the ledger is published incrementally"
        );
        let batches = yt.batches();
        assert!(!batches.is_empty());
        assert!(
            batches.iter().all(|(n, _)| *n >= 1 && *n <= 25),
            "search batches stay within the documented 25-item cap"
        );
        assert!(
            batches.iter().all(|(_, w)| *w >= 1 && *w <= 10),
            "in-flight workers stay within the protocol 1..=10 clamp"
        );
        assert_eq!(
            batches.first().map(|b| b.0),
            Some(25),
            "a full wave uses the whole 25-item batch"
        );
        assert_eq!(
            batches.first().map(|b| b.1),
            Some(4),
            "an accepted run starts at four workers"
        );
        assert!(
            batches.iter().any(|(n, _)| *n > 1),
            "search is batched, not one query per request"
        );
        let rec = store.created_load("sp").unwrap();
        assert_eq!(rec.plan.len(), 5000);
        let mut freq: HashMap<&String, usize> = HashMap::new();
        for id in &rec.plan {
            *freq.entry(id).or_default() += 1;
        }
        assert!(freq.values().any(|n| *n >= 10), "repeats are not deduped");
        assert!(rec.complete);
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn staged_variants_stop_at_the_first_confident_match() {
        let pl = playlist(1);
        let variants = matching::queries(&pl.tracks[0]);
        assert!(
            variants.len() >= 2,
            "this row must have more than one variant"
        );
        let yt = FakeYt::with(true);
        yt.state
            .lock()
            .unwrap()
            .empty_queries
            .insert(variants[0].clone());
        let store = Arc::new(FakeStore::default());
        let e = engine(store, yt.clone(), pl.clone());
        let tracks: Vec<Track> = pl.tracks.clone();
        let rows = e.search_rows(&tracks).await;
        assert_eq!(
            yt.batches().len(),
            2,
            "only the empty first variant advances"
        );
        assert_eq!(rows[0].outcome, Outcome::Matched);
        assert_eq!(rows[0].video_id.as_deref(), Some(variants[1].as_str()));
    }

    static SKIP_CALLS: AtomicUsize = AtomicUsize::new(0);

    fn skip_then_match(_track: &Track, cands: &[Candidate]) -> Decision {
        if SKIP_CALLS.fetch_add(1, Ordering::SeqCst) == 0 {
            Decision::Skipped {
                reason: "no confident match yet".into(),
                label: "test",
            }
        } else {
            Decision::Matched {
                candidate: cands[0].clone(),
                label: "test",
            }
        }
    }

    fn always_skip(_track: &Track, _cands: &[Candidate]) -> Decision {
        Decision::Skipped {
            reason: "last verdict".into(),
            label: "test",
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_skip_advances_and_exhaustion_keeps_the_last_reason() {
        let pl = playlist(1);
        let variants = matching::queries(&pl.tracks[0]).len();
        SKIP_CALLS.store(0, Ordering::SeqCst);
        let yt = FakeYt::with(true);
        let store = Arc::new(FakeStore::default());
        let e = engine_with_decider(store, yt.clone(), pl.clone(), skip_then_match);
        let rows = e.search_rows(&pl.tracks).await;
        assert_eq!(yt.batches().len(), 2, "an evidence skip is not final");
        assert_eq!(rows[0].outcome, Outcome::Matched);

        let yt2 = FakeYt::with(true);
        let e2 = engine_with_decider(
            Arc::new(FakeStore::default()),
            yt2.clone(),
            pl.clone(),
            always_skip,
        );
        let rows2 = e2.search_rows(&pl.tracks).await;
        assert_eq!(yt2.batches().len(), variants, "all variants are tried");
        assert_eq!(rows2[0].outcome, Outcome::Skipped);
        assert_eq!(rows2[0].reason, "last verdict");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn metrics_emit_one_file_line_per_search_page_and_add_batch() {
        let _guard = METRIC_CAPTURE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::store::capture_metrics(true);
        let yt = FakeYt::with(true);
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), playlist(2));
        start(&e);
        wait_idle(&e).await;
        let captured = crate::store::captured_metrics();
        crate::store::capture_metrics(false);
        let tag = format!("run={}", e.metric_run.load(Ordering::SeqCst));
        let pages: Vec<&String> = captured
            .iter()
            .filter(|line| line.starts_with("metric page search ") && line.contains(&tag))
            .collect();
        let batches: Vec<&String> = captured
            .iter()
            .filter(|line| line.starts_with("metric add batch ") && line.contains(&tag))
            .collect();
        let done: Vec<&String> = captured
            .iter()
            .filter(|line| line.starts_with("metric done ") && line.contains(&tag))
            .collect();
        assert_eq!(
            pages.len(),
            1,
            "one file line per batched search page: {captured:?}"
        );
        assert_eq!(
            batches.len(),
            1,
            "one file line per paced append batch: {captured:?}"
        );
        assert_eq!(done.len(), 1, "one completion line: {captured:?}");
        assert!(
            pages
                .iter()
                .all(|line| line.contains("q=2 ") && line.contains(" hit=0 miss=2 cd=0 r=0")),
            "page lines carry the counters for both rows: {pages:?}"
        );
        assert!(
            batches
                .iter()
                .all(|line| line.contains("n=2 ") && line.contains(" inline=0")),
            "create-first paced append batches: {batches:?}"
        );
        assert!(
            store.logs().is_empty(),
            "metrics must not reach the audit log: {:?}",
            store.logs()
        );
        assert!(
            pages
                .iter()
                .chain(batches.iter())
                .chain(done.iter())
                .all(|line| line.len() <= METRIC_LINE_MAX),
            "metric lines fit the file budget"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn engine_makes_no_extra_search_cache_reads() {
        let yt = FakeYt::with(true);
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), playlist(2));
        start(&e);
        wait_idle(&e).await;
        assert_eq!(
            store.cache_gets(),
            0,
            "the client's own lookup reports cache hits; the engine must not probe"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cover_failure_logs_one_line_and_transfer_still_completes() {
        let _guard = METRIC_CAPTURE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::store::capture_metrics(true);
        let yt = FakeYt::with(true);
        yt.set_cover_error(AppError::write(
            "cover attach was refused HTTP 403:\n\t{\"error\":\"thumbnail not allowed\"}",
        ));
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), playlist_with_cover(2));
        start(&e);
        wait_idle(&e).await;
        let captured = crate::store::captured_metrics();
        crate::store::capture_metrics(false);
        let run = e.metric_run.load(Ordering::SeqCst);
        let expected = format!(
            r#"metric cover fail http=403 cover attach was refused HTTP 403: {{"error":"thumbnail not allowed"}} run={run}"#
        );
        let covers: Vec<&String> = captured
            .iter()
            .filter(|line| line.starts_with("metric cover "))
            .collect();
        assert_eq!(
            covers,
            vec![&expected],
            "exactly one cover line: {captured:?}"
        );
        assert_eq!(e.snapshot().counts.added, 2, "transfer still completes");
        assert!(
            e.snapshot().error.is_none(),
            "cover error does not fail the run"
        );
        assert!(
            !store.logs().iter().any(|line| line.contains("cover")),
            "cover line must not enter the audit table: {:?}",
            store.logs()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cover_success_logs_one_line() {
        let _guard = METRIC_CAPTURE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::store::capture_metrics(true);
        let yt = FakeYt::with(true);
        let store = Arc::new(FakeStore::default());
        let e = engine(store, yt, playlist_with_cover(2));
        start(&e);
        wait_idle(&e).await;
        let captured = crate::store::captured_metrics();
        crate::store::capture_metrics(false);
        let run = e.metric_run.load(Ordering::SeqCst);
        let expected = format!("metric cover ok run={run}");
        let covers: Vec<&String> = captured
            .iter()
            .filter(|line| line.starts_with("metric cover "))
            .collect();
        assert_eq!(
            covers,
            vec![&expected],
            "exactly one cover line: {captured:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn no_cover_logs_nothing() {
        let _guard = METRIC_CAPTURE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::store::capture_metrics(true);
        let yt = FakeYt::with(true);
        let store = Arc::new(FakeStore::default());
        let e = engine(store, yt, playlist(2));
        start(&e);
        wait_idle(&e).await;
        let captured = crate::store::captured_metrics();
        crate::store::capture_metrics(false);
        assert!(
            !captured
                .iter()
                .any(|line| line.starts_with("metric cover ")),
            "no cover means no cover metric: {captured:?}"
        );
    }
}
