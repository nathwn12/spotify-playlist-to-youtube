#![allow(dead_code)]

#[path = "matching_score.rs"]
mod matching_score;
#[cfg(test)]
#[path = "matching_tests.rs"]
mod matching_tests;
#[path = "matching_text.rs"]
mod matching_text;

#[allow(unused_imports)]
pub use matching_score::{
    aligned, artist_aligned, artist_score, duration_score, evidence_label, parse_duration,
    prefer_edition, round3, scores, strip_artist_prefix, title_aligned, title_score, Scored,
};
#[allow(unused_imports)]
pub use matching_text::{
    ascii_fold, casefold, content_rating, edition_sig, fold, has_cjk, has_kana, has_latin,
    normalize, romanize_ja, scripts_cross, seq_ratio, sig_label, version_sig,
};

use std::collections::BTreeSet;

use crate::model::{Candidate, ErrKind, ExplicitEvidence, Track};

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Matched {
        candidate: Candidate,
        label: &'static str,
    },
    Skipped {
        reason: String,
        label: &'static str,
    },
}

fn skip(reason: String, label: &'static str) -> Decision {
    Decision::Skipped { reason, label }
}

fn matched(cand: &Candidate) -> Decision {
    Decision::Matched {
        candidate: cand.clone(),
        label: "youtube-ranked",
    }
}

pub fn queries(track: &Track) -> Vec<String> {
    let title = track.title.trim();
    let artist = track.artist.trim();
    let album = track.album.trim();
    let mut out = vec![
        format!("{} {}", title, artist).trim().to_string(),
        title.to_string(),
        format!("{} - {}", artist, title).trim().to_string(),
    ];
    let romaji = romanize_ja(title).trim().to_string();
    if !romaji.is_empty() && romaji != title && !has_cjk(&romaji) {
        out.push(format!("{} {}", romaji, artist).trim().to_string());
        out.push(romaji);
    }
    if !album.is_empty() {
        out.push(format!("{} {} {}", title, artist, album).trim().to_string());
        out.push(format!("{} {}", title, album).trim().to_string());
    }
    let mut seen = BTreeSet::new();
    out.into_iter()
        .filter(|q| !q.is_empty() && seen.insert(q.clone()))
        .collect()
}

fn found_labels(cands: &[&Candidate]) -> String {
    let labels: BTreeSet<String> = cands
        .iter()
        .filter(|c| !c.title.is_empty())
        .map(|c| sig_label(&version_sig(&c.title)))
        .collect();
    let mut it = labels.iter().take(6);
    let mut out = it.next().cloned().unwrap_or_else(|| "none".to_string());
    for label in it {
        out.push_str(", ");
        out.push_str(label);
    }
    out
}

const GENERIC_ARTIST_TOKENS: &[&str] = &[
    "dj",
    "mc",
    "the",
    "and",
    "feat",
    "ft",
    "featuring",
    "official",
    "audio",
    "video",
    "music",
    "topic",
    "channel",
    "records",
    "recordings",
    "vevo",
];

fn artist_tokens(s: &str) -> Vec<String> {
    let primary = s
        .split(|c| c == '•' || c == '|')
        .find(|part| !part.trim().is_empty())
        .unwrap_or(s);
    fold(primary)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

fn substantive_token(t: &str) -> bool {
    t.chars().count() >= 2
        && !t.chars().all(|c| c.is_ascii_digit())
        && !GENERIC_ARTIST_TOKENS.contains(&t)
}

fn credit_confirms(haystack: &[String], needle: &[String]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    let substantial = needle.len() >= 2 || needle.first().is_some_and(|t| substantive_token(t));
    substantial
        && haystack
            .windows(needle.len())
            .enumerate()
            .any(|(at, window)| {
                window == needle
                    && haystack[..at].iter().all(|t| !substantive_token(t))
                    && haystack[at + needle.len()..]
                        .iter()
                        .all(|t| !substantive_token(t))
            })
}

fn credit_parts(s: &str) -> Vec<&str> {
    s.split(|c| matches!(c, '•' | '|' | ','))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect()
}

fn credit_keys(s: &str) -> Vec<Vec<String>> {
    credit_parts(s)
        .iter()
        .map(|part| artist_tokens(part))
        .filter(|key| !key.is_empty() && (key.len() >= 2 || substantive_token(&key[0])))
        .collect()
}

fn exact_credit_match(want: &str, cand: &str) -> bool {
    let w = credit_keys(want);
    let c = credit_keys(cand);
    !w.is_empty()
        && !c.is_empty()
        && (w.iter().all(|key| c.contains(key)) || c.iter().all(|key| w.contains(key)))
}

fn artist_confirms(want: &str, cand: &str) -> bool {
    let w = artist_tokens(want);
    let c = artist_tokens(cand);
    if w.is_empty() || c.is_empty() {
        return false;
    }
    exact_credit_match(want, cand) || credit_confirms(&w, &c) || credit_confirms(&c, &w)
}

fn core_title(title: &str, artist: &str) -> String {
    fold(&strip_artist_prefix(title, artist))
}

fn title_corresponds(track: &Track, cand: &Candidate) -> bool {
    let want = core_title(&track.title, &track.artist);
    let got = core_title(&cand.title, &track.artist);
    if want.is_empty() || got.is_empty() {
        return false;
    }
    if want == got {
        return true;
    }
    if scripts_cross(&track.title, &cand.title) || has_kana(&track.title) || has_kana(&cand.title) {
        let wr = fold(&romanize_ja(&want));
        let cr = fold(&romanize_ja(&got));
        return !wr.is_empty() && !cr.is_empty() && seq_ratio(&wr, &cr) >= 0.6;
    }
    false
}

struct Rejection {
    reason: String,
    label: &'static str,
}

fn reject(track: &Track, cand: &Candidate) -> Option<Rejection> {
    let query = || {
        format!("{} {}", track.title.trim(), track.artist.trim())
            .trim()
            .to_string()
    };
    let details = || format!("'{}' | '{}' [{}]", cand.title, cand.artist, cand.video_id);
    if cand.video_id.trim().is_empty() {
        return Some(Rejection {
            reason: format!(
                "no confident match (candidate {} has no video id) for: {}",
                details(),
                query()
            ),
            label: "no id",
        });
    }
    if cand.title.trim().is_empty() {
        return Some(Rejection {
            reason: format!(
                "no confident match (candidate {} has no title) for: {}",
                details(),
                query()
            ),
            label: "no title",
        });
    }
    if !title_corresponds(track, cand) {
        let cross = scripts_cross(&track.title, &cand.title);
        return Some(Rejection {
            reason: format!(
                "no confident match ({}: candidate {} does not correspond to '{}') for: {}",
                if cross {
                    "cross-script, not identified"
                } else {
                    "title identity not established"
                },
                details(),
                track.title,
                query()
            ),
            label: if cross {
                "cross-script"
            } else {
                "low confidence"
            },
        });
    }
    if !artist_confirms(&track.artist, &cand.artist) {
        return Some(Rejection {
            reason: format!(
                "no confident match (title only - artist not identified: candidate {}; no artist similarity with '{}') for: {}",
                details(),
                track.artist,
                query()
            ),
            label: "title only",
        });
    }
    if rating_conflict(source_rating(track), candidate_rating(cand)) {
        return Some(Rejection {
            reason: format!(
                "no confident match (content rating conflict: candidate {} does not agree with '{}') for: {}",
                details(),
                track.title,
                query()
            ),
            label: "content rating",
        });
    }
    None
}

const DURATION_TIE_BREAK_MIN_MS: u64 = 10_000;

fn duration_delta_ms(track: &Track, cand: &Candidate) -> Option<u64> {
    if track.duration_ms == 0 {
        return None;
    }
    let secs = cand.duration_s?;
    if secs == 0 {
        return None;
    }
    Some((i64::from(secs) * 1000 - track.duration_ms as i64).unsigned_abs())
}

fn closer_duration<'a>(track: &Track, cands: &[&'a Candidate]) -> Option<&'a Candidate> {
    let top = duration_delta_ms(track, *cands.first()?)?;
    let best = cands
        .iter()
        .filter_map(|c| duration_delta_ms(track, c).map(|d| (d, *c)))
        .min_by_key(|(d, _)| *d)?;
    if top.saturating_sub(best.0) >= DURATION_TIE_BREAK_MIN_MS && best.0.saturating_mul(2) <= top {
        Some(best.1)
    } else {
        None
    }
}

fn source_rating(track: &Track) -> ExplicitEvidence {
    content_rating(&track.title)
}

fn candidate_rating(cand: &Candidate) -> ExplicitEvidence {
    match cand.explicit {
        ExplicitEvidence::Unknown => content_rating(&cand.title),
        known => known,
    }
}

fn rating_conflict(want: ExplicitEvidence, got: ExplicitEvidence) -> bool {
    matches!(
        (want, got),
        (ExplicitEvidence::Clean, ExplicitEvidence::Explicit)
            | (ExplicitEvidence::Explicit, ExplicitEvidence::Clean)
    )
}

fn prefer_explicit<'a>(
    track: &Track,
    cands: &[&'a Candidate],
    ranked: &'a Candidate,
) -> &'a Candidate {
    if source_rating(track) == ExplicitEvidence::Clean
        || candidate_rating(ranked) == ExplicitEvidence::Explicit
    {
        return ranked;
    }
    let ranked_delta = duration_delta_ms(track, ranked);
    for cand in cands {
        if candidate_rating(cand) != ExplicitEvidence::Explicit {
            continue;
        }
        if let (Some(have), Some(want)) = (ranked_delta, duration_delta_ms(track, cand)) {
            if have.abs_diff(want) > DURATION_TIE_BREAK_MIN_MS {
                continue;
            }
        }
        return cand;
    }
    ranked
}

pub fn decide(track: &Track, cands: &[Candidate]) -> Decision {
    let query = format!("{} {}", track.title.trim(), track.artist.trim())
        .trim()
        .to_string();
    let want_sig = version_sig(&track.title);
    let mut versioned: Vec<&Candidate> = Vec::new();
    let mut compatible: Vec<&Candidate> = Vec::new();
    let mut first_rejection: Option<Rejection> = None;
    for cand in cands {
        let sig = version_sig(&cand.title);
        let version_ok = if want_sig.is_empty() {
            sig.is_empty()
        } else {
            sig == want_sig
        };
        if !version_ok {
            versioned.push(cand);
            continue;
        }
        if let Some(rej) = reject(track, cand) {
            if first_rejection.is_none() {
                first_rejection = Some(rej);
            }
            continue;
        }
        compatible.push(cand);
    }
    if let Some(ranked) =
        closer_duration(track, &compatible).or_else(|| compatible.first().copied())
    {
        return matched(prefer_explicit(track, &compatible, ranked));
    }
    if let Some(rej) = first_rejection {
        return skip(rej.reason, rej.label);
    }
    if !versioned.is_empty() {
        let found = found_labels(&versioned);
        if want_sig.is_empty() {
            return skip(
                format!(
                    "no confident match (only {} versions found) for: {}",
                    found, query
                ),
                "only versioned",
            );
        }
        return skip(
            format!(
                "no confident match (version mismatch: want '{}', found [{}]) for: {}",
                sig_label(&want_sig),
                found,
                query
            ),
            "version mismatch",
        );
    }
    skip(format!("no ytm result for: {}", query), "no match")
}

const TRANSPORT_HINTS: &[&str] = &[
    "timed out",
    "timeout",
    "urlerror",
    "connection",
    "reset by peer",
    "temporary failure",
    "gaierror",
    "unreachable",
    "dns",
    "429",
    "500",
    "502",
    "503",
    "504",
];

pub fn is_transport_text(s: &str) -> bool {
    let low = s.to_lowercase();
    TRANSPORT_HINTS.iter().any(|h| low.contains(h))
}

pub fn is_retryable_skip(text: &str) -> bool {
    let low = text.to_lowercase();
    if low.is_empty() || low.contains("no confident match") || low.contains("no ytm result") {
        return false;
    }
    is_transport_text(&low)
}

pub fn is_fatal_skip(text: &str) -> bool {
    let low = text.to_lowercase();
    if !low.contains("httperror") && !low.contains("forbidden") && !low.contains("unauthorized") {
        return false;
    }
    ["400", "401", "403", "404"]
        .iter()
        .any(|code| low.contains(code))
}

pub fn classify_search_error(msg: &str) -> ErrKind {
    let m = msg.to_lowercase();
    if m.contains("not a spotify") {
        return ErrKind::User;
    }
    if m.contains("nothing landed")
        || m.contains("did not land")
        || m.contains("add failed")
        || m.contains("add rejected")
        || m.contains("cannot be read")
        || m.contains("not a playlist record")
        || m.contains("returned no id")
        || m.contains("did not accept the create")
        || m.contains("cannot tell whether")
        || m.contains("resume record")
        || m.contains("created.json")
    {
        return ErrKind::Write;
    }
    if m.contains("does not name the copies")
        || m.contains("not the plan they belong to")
        || m.contains("older version of the app")
    {
        return ErrKind::User;
    }
    if is_fatal_skip(&m) && (m.contains("401") || m.contains("403")) {
        return ErrKind::Auth;
    }
    if is_fatal_skip(&m) && (m.contains("400") || m.contains("404")) {
        return ErrKind::Write;
    }
    if m.contains("401")
        || m.contains("unauthorized")
        || m.contains("sapisid")
        || m.contains("login")
    {
        return ErrKind::Auth;
    }
    if m.contains("429") || m.contains("rate") || m.contains("quota") || m.contains("too many") {
        return ErrKind::Throttle;
    }
    if m.contains("timed out")
        || m.contains("timeout")
        || m.contains("urlerror")
        || m.contains("connection")
    {
        return ErrKind::Transient;
    }
    if is_transport_text(&m) {
        return ErrKind::Transient;
    }
    if m.contains("embed parse") || m.contains("no ytm result") {
        return ErrKind::Parse;
    }
    if m.contains("partial playlist")
        || m.contains("full track list")
        || m.contains("declared total")
    {
        return ErrKind::Source;
    }
    ErrKind::Unknown
}

pub fn is_retryable(err: ErrKind) -> bool {
    matches!(err, ErrKind::Throttle | ErrKind::Transient)
}
