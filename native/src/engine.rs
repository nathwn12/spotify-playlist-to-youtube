use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::matching::{self, Decision};
use crate::model::*;

const CREATE_INLINE_MAX: usize = 50;
const TRANSFER_SLICE: usize = 100;
const SEARCH_BATCH: usize = 25;
const SEARCH_WORKERS: usize = 8;
const SOFT_SEARCH_MAX: usize = 8;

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
}

pub struct Engine {
    store: SharedStore,
    yt: SharedYt,
    spotify: SharedSpotify,
    state: Mutex<State>,
    cancel: AtomicBool,
    next_run: AtomicU64,
    decider: Decider,
    runtime: OnceLock<tokio::runtime::Handle>,
    me: OnceLock<Weak<Engine>>,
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
            next_run: AtomicU64::new(0),
            decider,
            runtime: OnceLock::new(),
            me: OnceLock::new(),
        });
        let _ = engine.me.set(Arc::downgrade(&engine));
        engine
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
        let mut st = self.lock();
        if st.view.live {
            return Err(AppError::new(ErrKind::User, ALREADY_RUNNING));
        }
        st.active_run = run_id;
        st.view.live = true;
        st.view.run_id = run_id;
        st.view.error = None;
        st.version += 1;
        st.last = Some(request.clone());
        self.cancel.store(false, Ordering::SeqCst);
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
        if row < st.row_slot.len() {
            st.row_slot[row] = Some(slot);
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

    fn verdict(err: &AppError) -> bool {
        matches!(
            err.kind,
            ErrKind::Write | ErrKind::Auth | ErrKind::Source | ErrKind::User
        )
    }

    fn verdict_text(err: &AppError) -> String {
        format!("{} — expired session or permission refused", err.msg)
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

    async fn search(&self, tracks: &[Track]) {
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
                let queries: Vec<String> = chunk
                    .iter()
                    .map(|(row, stage)| variants[*row][*stage].clone())
                    .collect();
                let replies = self.yt.search_batch(queries, SEARCH_WORKERS).await;
                for (k, (row, stage)) in chunk.iter().enumerate() {
                    let track = &tracks[*row];
                    let mut reason = None;
                    match replies.get(k) {
                        Some(Ok(cands)) if cands.is_empty() => {
                            reason = Some(format!("no ytm result for: {}", variants[*row][*stage]));
                        }
                        Some(Ok(cands)) => match (self.decider)(track, cands) {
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
            let replies = self.yt.search_batch(vec![query], SEARCH_WORKERS).await;
            match replies.first() {
                Some(Ok(cands)) => match (self.decider)(&tracks[row], cands) {
                    Decision::Matched { candidate, .. } if !candidate.video_id.is_empty() => {
                        self.unskip(row);
                        self.accept_match(row, &candidate);
                    }
                    Decision::Skipped { reason, .. } => self.skip_row(row, reason),
                    Decision::Matched { .. } => self.skip_row(row, "a match carried no video id"),
                },
                Some(Err(e)) => self.skip_row(row, e.msg.clone()),
                None => self.skip_row(row, "the second search answered no row"),
            }
        }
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
        let mut before = Self::counts_by_id(entries);
        let mut at = 0;
        while at < todo.len() {
            if self.cancel.load(Ordering::SeqCst) {
                self.mark_not_sent(
                    &todo[at..],
                    "cancelled — resumable, nothing further was sent",
                );
                break;
            }
            let chunk = &todo[at..(at + TRANSFER_SLICE).min(todo.len())];
            self.phase("append");
            rec.floor = rec.floor.max(entries.len());
            self.persist(rec)?;
            let mut accepted: HashMap<String, usize> = HashMap::new();
            let mut stop = false;
            for (k, &slot) in chunk.iter().enumerate() {
                if self.cancel.load(Ordering::SeqCst) {
                    stop = true;
                    self.mark_not_sent(
                        &chunk[k..],
                        "cancelled — resumable, nothing further was sent",
                    );
                    self.mark_not_sent(
                        &todo[(at + chunk.len())..],
                        "cancelled — resumable, nothing further was sent",
                    );
                    break;
                }
                let id = plan[slot].clone();
                let owned = plan.iter().filter(|v| **v == id).count() as u32;
                match self.yt.add_one(&rec.playlist_id, &id).await {
                    Ok(AddReply::Added) => {
                        self.set_slot(slot, Outcome::Added, "");
                        *accepted.entry(id).or_default() += 1;
                    }
                    Ok(AddReply::Duplicate) => {
                        self.set_slot(
                            slot,
                            Outcome::Duplicate,
                            "already on the playlist — a second copy cannot be added",
                        );
                        self.freeze(rec, &id, owned);
                        self.persist(rec)?;
                        stop = true;
                    }
                    Ok(AddReply::Unsure(msg)) => {
                        self.set_error(format!(
                            "write outcome unknown for {} — not re-sent; check the playlist",
                            id
                        ));
                        self.set_slot(slot, Outcome::Unverified, msg);
                        self.freeze(rec, &id, 1);
                        self.persist(rec)?;
                        stop = true;
                    }
                    Err(e) if Self::verdict(&e) => {
                        self.set_error(Self::verdict_text(&e));
                        self.set_slot(slot, Outcome::Refused, Self::verdict_text(&e));
                        self.persist(rec)?;
                        stop = true;
                    }
                    Err(e) => {
                        self.set_slot(slot, Outcome::Unverified, e.msg);
                        self.freeze(rec, &id, 1);
                        self.persist(rec)?;
                        stop = true;
                    }
                    Err(_) => {}
                }
                if stop {
                    self.mark_not_sent(&chunk[(k + 1)..], "stopped before this copy was sent");
                    self.mark_not_sent(
                        &todo[(at + chunk.len())..],
                        "stopped before this copy was sent",
                    );
                    break;
                }
            }
            self.phase("verify");
            match self.yt.read_playlist(&rec.playlist_id).await {
                Ok(read) => {
                    *entries = read.entries;
                    complete = read.complete;
                }
                Err(e) => {
                    complete = false;
                    self.phase("verify");
                    let _ = e;
                }
            }
            rec.floor = rec.floor.max(entries.len());
            if complete {
                let after = Self::counts_by_id(entries);
                for (id, n) in &accepted {
                    let want = before.get(id).copied().unwrap_or(0) + n;
                    if after.get(id).copied().unwrap_or(0) < want {
                        self.freeze(rec, id, (*n) as u32);
                        for &slot in chunk {
                            if plan[slot] == *id
                                && matches!(self.slot_outcome(slot), Some(Outcome::Added))
                            {
                                self.set_slot(
                                    slot,
                                    Outcome::Unverified,
                                    "accepted, but the complete read does not show this copy",
                                );
                            }
                        }
                        stop = true;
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
                before = after;
            } else {
                stop = true;
                self.set_error(
                    "read-back stopped before the end of the playlist — no further slice was sent",
                );
                for &slot in chunk {
                    if matches!(self.slot_outcome(slot), Some(Outcome::Added)) {
                        self.set_slot(
                            slot,
                            Outcome::Unverified,
                            "read-back stopped before the end of the playlist",
                        );
                    }
                }
            }
            self.persist(rec)?;
            if stop {
                self.mark_not_sent(
                    &todo[at..],
                    "no further slice was sent after an unproven step",
                );
                break;
            }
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
    ) -> Result<()> {
        let plan = self.lock().plan.clone();
        let present = Self::attribute(&plan, entries);
        for (slot, landed) in present.iter().enumerate() {
            let current = self.slot_outcome(slot);
            if *landed {
                if !matches!(
                    current,
                    Some(
                        Outcome::Duplicate
                            | Outcome::Refused
                            | Outcome::NotSent
                            | Outcome::Unverified
                    )
                ) {
                    self.set_slot(slot, Outcome::Added, "");
                }
            } else if matches!(current, Some(Outcome::Added)) {
                self.set_slot(
                    slot,
                    Outcome::Unverified,
                    "accepted, but the last complete read did not show this copy",
                );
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
        st.counts.matched = plan.len();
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
            && present.iter().all(|v| *v)
            && rec.unknown.is_empty()
            && st.counts.duplicate == 0
            && st.counts.refused == 0
            && st.counts.not_sent == 0
            && st.counts.unverified == 0;
        rec.complete = complete;
        let mut summary = format!(
            "added {} of {} · matched {} · skipped {} · duplicate {} · refused {} · not sent {} · unverified {}",
            st.counts.added, st.rows.len(), st.counts.matched, st.counts.skipped,
            st.counts.duplicate, st.counts.refused, st.counts.not_sent, st.counts.unverified
        );
        if !st.order_ok && repaired {
            summary.push_str(
                " · order differs from the source (repaired copies were appended at the end)",
            );
        } else if !st.order_ok {
            summary.push_str(" · playlist order differs from the source");
        }
        summary.push_str(if complete {
            " · verified"
        } else {
            " · not verified against a complete read"
        });
        st.view.summary = summary;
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
            let _ = self.yt.set_cover(&rec.playlist_id, url).await;
        }
        self.phase("verify");
        let read = self.yt.read_playlist(&rec.playlist_id).await;
        let (entries, complete) = match read {
            Ok(r) => (r.entries, r.complete),
            Err(_) => (Vec::new(), false),
        };
        if !complete {
            for slot in 0..inline.len() {
                let id = plan[slot].clone();
                self.freeze(&mut rec, &id, 1);
                self.set_slot(
                    slot,
                    Outcome::Unverified,
                    "the create was sent, but no complete read proved it landed",
                );
            }
            self.mark_not_sent(
                &(inline.len()..plan.len()).collect::<Vec<_>>(),
                "read-back after create did not reach the end",
            );
            self.persist(&rec)?;
            self.finalize(&mut rec, &entries, false, false)?;
            return Err(AppError::unknown(format!("playlist created at {} — the read-back after create did not reach the end, so nothing further was sent", rec.url)));
        }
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
        rec.floor = entries.len();
        self.persist(&rec)?;
        if todo.is_empty() {
            return self.finalize(&mut rec, &entries, true, false);
        }
        let mut entries = entries;
        let read_complete = self
            .send_slices(&mut rec, plan, &todo, &mut entries, run_id)
            .await?;
        self.finalize(&mut rec, &entries, read_complete, false)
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
        self.phase("verify");
        let read = self.yt.read_playlist(&rec.playlist_id).await;
        let (entries, complete) = match read {
            Ok(r) => (r.entries, r.complete),
            Err(_) => (Vec::new(), false),
        };
        if !complete {
            for slot in 0..plan.len() {
                if Self::is_frozen(rec, &plan[slot]) {
                    self.set_slot(
                        slot,
                        Outcome::Unverified,
                        "an unproven write is frozen until a complete read answers it",
                    );
                } else {
                    self.set_slot(
                        slot,
                        Outcome::NotSent,
                        "the read-back did not reach the end, so nothing was re-sent",
                    );
                }
            }
            self.finalize(rec, &entries, false, !rec.complete)?;
            return Err(AppError::unknown(format!(
                "playlist at {} — the read-back did not reach the end, so nothing was re-sent",
                rec.url
            )));
        }
        let have = Self::counts_by_id(&entries);
        rec.unknown
            .retain(|(id, need)| have.get(id).copied().unwrap_or(0) < *need as usize);
        let present = Self::attribute(&plan, &entries);
        let mut todo = Vec::new();
        for (slot, landed) in present.iter().enumerate() {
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
        rec.floor = rec.floor.max(entries.len());
        self.persist(rec)?;
        if todo.is_empty() {
            return self.finalize(rec, &entries, true, !rec.complete);
        }
        let mut entries = entries;
        let read_complete = self
            .send_slices(rec, &plan, &todo, &mut entries, run_id)
            .await?;
        self.finalize(rec, &entries, read_complete, true)
    }

    async fn run(self: Arc<Self>, req: Request, run_id: u64) {
        let result = self.run_inner(&req, run_id).await;
        let mut st = self.lock();
        if st.active_run == run_id {
            st.view.live = false;
            st.view.phase = "done".to_string();
            if let Err(e) = &result {
                st.view.error = Some(e.msg.clone());
                for i in 0..st.rows.len() {
                    if matches!(
                        st.rows[i].outcome,
                        Outcome::Pending | Outcome::Searching | Outcome::Matched
                    ) {
                        let outcome = st.rows[i].outcome.clone();
                        Self::count(&mut st.counts, &outcome, -1);
                        st.rows[i].outcome = Outcome::NotSent;
                        st.rows[i].reason = format!("stopped: {}", e.msg);
                        Self::count(&mut st.counts, &Outcome::NotSent, 1);
                        st.view.done += 1;
                    }
                }
                st.view.counts = st.counts;
                if st.view.summary.is_empty() {
                    st.view.summary = format!("stopped: {}", e.msg);
                }
            }
            st.version += 1;
        }
    }

    async fn run_inner(&self, req: &Request, run_id: u64) -> Result<()> {
        self.phase("spotify");
        let playlist = self.spotify.fetch_playlist(&req.url).await?;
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
        let _ = self.search_rows(&playlist.tracks).await;
        let plan = self.lock().plan.clone();
        if plan.is_empty() {
            return Err(AppError::unknown("no videoIds to send — no row met the match evidence bar, so no playlist was created"));
        }
        if self.unreadable(&spotify_id) {
            return Err(AppError::unknown("a record for this playlist could not be read — nothing was created or changed; keep the record and check the playlist by hand"));
        }
        self.lock().spotify_ids.push(spotify_id.clone());
        match self.store.created_load(&spotify_id) {
            Some(mut rec) => self.resume(&mut rec, &plan, &title, run_id).await,
            None => {
                self.create_and_send(
                    &spotify_id,
                    &title,
                    req.privacy,
                    playlist.cover.as_deref(),
                    &plan,
                    run_id,
                )
                .await
            }
        }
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
        let ids = self.lock().spotify_ids.clone();
        if self.lock().view.live {
            return Err(AppError::user("stop the running transfer before resetting"));
        }
        if ids.iter().any(|id| self.unreadable(id)) {
            return Err(AppError::unknown("a record for this playlist could not be read — nothing was cleared; keep the record and check the playlist by hand"));
        }
        for id in &ids {
            if let Some(rec) = self.store.created_load(id) {
                if !rec.unknown.is_empty() {
                    return Err(AppError::unknown("this transfer has unproven writes — do not reset: check the playlist by hand and keep its record"));
                }
            }
        }
        for id in &ids {
            self.store.created_clear(id)?;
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

    #[derive(Default)]
    struct FakeYtState {
        entries: Vec<String>,
        replies: VecDeque<AddReply>,
        add_log: Vec<String>,
        read_flags: VecDeque<bool>,
        hidden: HashSet<String>,
        inline_landed: bool,
        add_calls: usize,
        read_calls: usize,
        batch_sizes: Vec<usize>,
        worker_values: Vec<usize>,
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

        fn adds(&self) -> Vec<String> {
            self.state.lock().unwrap().add_log.clone()
        }

        fn add_count(&self) -> usize {
            self.state.lock().unwrap().add_calls
        }

        fn batches(&self) -> Vec<(usize, usize)> {
            let st = self.state.lock().unwrap();
            st.batch_sizes
                .iter()
                .copied()
                .zip(st.worker_values.iter().copied())
                .collect()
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
            let mut st = self.state.lock().unwrap();
            st.add_calls += 1;
            st.add_log.push(video_id.to_string());
            let reply = st.replies.pop_front().unwrap_or(AddReply::Added);
            if reply == AddReply::Added {
                st.entries.push(video_id.to_string());
            }
            Ok(reply)
        }

        async fn read_playlist(&self, _playlist_id: &str) -> Result<PlaylistRead> {
            Ok(self.read())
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

    fn engine(store: Arc<FakeStore>, yt: Arc<FakeYt>, pl: Playlist) -> Arc<Engine> {
        fn accept(_track: &Track, cands: &[Candidate]) -> Decision {
            match cands.first() {
                Some(c) => Decision::Matched {
                    candidate: c.clone(),
                    score: 1.0,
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
        Engine::build(store, yt, Arc::new(FakeSpotify { playlist: pl }), decider)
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unsure_write_is_recorded_and_never_resent() {
        let yt = FakeYt::with(true);
        yt.set_replies(vec![AddReply::Unsure("HTTP 429".into())]);
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), playlist(60));
        start(&e);
        wait_idle(&e).await;
        let first = yt.adds();
        assert_eq!(first.len(), 1, "one unproven write stops the slice");
        assert_eq!(e.snapshot().counts.unverified, 1);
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
        assert_eq!(second.len(), 9, "only the outstanding copies are sent");
        assert!(
            !second.contains(&first[0]),
            "an unproven copy is never re-sent"
        );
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
    async fn duplicate_reply_is_duplicate_and_not_complete() {
        let yt = FakeYt::with(true);
        yt.set_replies(vec![AddReply::Duplicate]);
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), playlist(60));
        start(&e);
        wait_idle(&e).await;
        assert_eq!(e.snapshot().counts.duplicate, 1);
        assert_eq!(e.snapshot().counts.added, 50);
        assert_eq!(e.snapshot().counts.not_sent, 9);
        let rows = e.rows_page(50, 2);
        assert_eq!(rows[0].outcome, Outcome::Duplicate);
        assert_eq!(rows[1].outcome, Outcome::NotSent);
        let rec = store.created_load("sp").unwrap();
        assert!(
            !rec.complete,
            "a duplicate copy does not count toward complete"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn short_read_stops_sending_and_leaves_not_sent() {
        let yt = FakeYt::with(true);
        yt.set_reads(vec![true, false]);
        let store = Arc::new(FakeStore::default());
        let e = engine(store.clone(), yt.clone(), playlist(170));
        start(&e);
        wait_idle(&e).await;
        assert_eq!(
            yt.add_count(),
            100,
            "no further slice goes out after a short read"
        );
        assert_eq!(e.snapshot().counts.not_sent, 20);
        assert!(!store.created_load("sp").unwrap().complete);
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
        assert_eq!(second.len(), 4, "copies proved present are not added again");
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
        assert_eq!(yt.add_count(), 70);
        assert_eq!(e.snapshot().counts.not_sent, 0);
        assert!(
            e.snapshot().counts.unverified >= 1,
            "a hidden accepted copy is named as unverified"
        );
        assert!(!store.created_load("sp").unwrap().complete);

        let yt2 = FakeYt::with(true);
        let store2 = Arc::new(FakeStore::default());
        let e2 = engine(store2.clone(), yt2.clone(), playlist(60));
        yt2.set_reads(vec![true, false]);
        start(&e2);
        wait_idle(&e2).await;
        assert_eq!(yt2.add_count(), 10, "all copies were added");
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
        assert!(
            yt.batches().iter().all(|(n, w)| *n <= 25 && *w == 8),
            "batches stay at 25 queries / 8 workers"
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
                score: 0.9,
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
}
