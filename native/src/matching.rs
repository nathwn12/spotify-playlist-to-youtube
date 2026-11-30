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
    ascii_fold, casefold, edition_sig, fold, has_cjk, has_kana, has_latin, normalize, romanize_ja,
    scripts_cross, seq_ratio, sig_label, version_sig,
};

use std::collections::BTreeSet;

use crate::model::{Candidate, ErrKind, Track};

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Matched {
        candidate: Candidate,
        score: f32,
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

fn matched(s: &Scored<'_>) -> Decision {
    Decision::Matched {
        candidate: s.cand.clone(),
        score: s.score as f32,
        label: matching_score::evidence_label(s),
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

const PLAIN_FORBIDDEN: &[&str] = &[
    "slowed",
    "sped up",
    "nightcore",
    "reverb",
    "8d",
    "bass boosted",
];

pub fn decide(track: &Track, cands: &[Candidate]) -> Decision {
    let query = format!("{} {}", track.title.trim(), track.artist.trim())
        .trim()
        .to_string();
    let want_sig = version_sig(&track.title);
    let pool: Vec<&Candidate> = if !want_sig.is_empty() {
        let matching: Vec<&Candidate> = cands
            .iter()
            .filter(|c| version_sig(&c.title) == want_sig)
            .collect();
        if matching.is_empty() {
            return skip(
                format!(
                    "no confident match (version mismatch: want '{}', found [{}]) for: {}",
                    sig_label(&want_sig),
                    found_labels(&cands.iter().collect::<Vec<_>>()),
                    query
                ),
                "version mismatch",
            );
        }
        matching
    } else {
        let plain: Vec<&Candidate> = cands
            .iter()
            .filter(|c| {
                let sig = version_sig(&c.title);
                !PLAIN_FORBIDDEN.iter().any(|tag| sig.contains(tag))
            })
            .collect();
        if plain.is_empty() && !cands.is_empty() {
            let refs: Vec<&Candidate> = cands.iter().collect();
            return skip(
                format!(
                    "no confident match (only {} versions found) for: {}",
                    found_labels(&refs),
                    query
                ),
                "only versioned",
            );
        }
        plain
    };

    let mut scored = matching_score::scores(track, pool.iter().copied());
    scored.retain(|s| !s.cand.title.is_empty());
    if scored.is_empty() {
        return skip(format!("no ytm result for: {}", query), "no match");
    }
    matching_score::prefer_edition(&mut scored, &track.album);
    let best = scored[0].clone();
    let second = scored.get(1).map(|s| s.score).unwrap_or(-1.0);

    if matching_score::supported(&best)
        && (best.score >= 0.85
            || (best.score >= 0.60 && (scored.len() == 1 || best.score - second >= 0.08)))
    {
        return matched(&best);
    }

    if has_cjk(&track.title) || scored.iter().any(|s| has_cjk(&s.cand.title)) {
        let mut aligned = matching_score::aligned(track, pool.iter().copied());
        aligned.retain(|s| !s.cand.title.is_empty());
        if let Some(top) = aligned.first() {
            let margin = top.score - aligned.get(1).map(|s| s.score).unwrap_or(0.0);
            if matching_score::supported(top)
                && top.score >= 0.72
                && top.t >= 0.45
                && (aligned.len() == 1 || margin >= 0.10)
            {
                return matched(top);
            }
            if scripts_cross(&track.title, &top.cand.title) {
                return skip(
                    format!(
                        "no confident match (cross-script, not identified: best aligned {:.2} '{}' | '{}' - the rank-1 fallback is refused, not guessed) for: {}",
                        top.score, top.cand.title, top.cand.artist, query
                    ),
                    "cross-script",
                );
            }
        }
    }

    if !matching_score::supported(&best) {
        return skip(
            format!(
                "no confident match (title only - no artist agreement and no usable duration reading: '{}' | '{}' [{}], similarity {:.2}) for: {}",
                best.cand.title, best.cand.artist, best.cand.video_id, best.score, query
            ),
            "title only",
        );
    }
    skip(
        format!(
            "no confident match (best {:.2}: '{}' | '{}' [{}], runner-up {:.2}) for: {}",
            best.score, best.cand.title, best.cand.artist, best.cand.video_id, second, query
        ),
        "low confidence",
    )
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
