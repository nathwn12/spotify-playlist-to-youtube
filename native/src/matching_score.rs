use super::matching_text::{fold, has_cjk, has_kana, normalize, romanize_ja, seq_ratio};
use crate::model::{Candidate, Track};

#[derive(Clone, Debug)]
pub struct Scored<'a> {
    pub cand: &'a Candidate,
    pub t: f64,
    pub a: f64,
    pub d: Option<f64>,
    pub score: f64,
}

pub fn round3(x: f64) -> f64 {
    let scaled = x * 1000.0;
    let floor = scaled.floor();
    let frac = scaled - floor;
    let n = if frac > 0.5 {
        floor + 1.0
    } else if frac < 0.5 {
        floor
    } else if (floor as i64) % 2 == 0 {
        floor
    } else {
        floor + 1.0
    };
    n / 1000.0
}

pub fn parse_duration(s: &str) -> Option<u32> {
    let chars: Vec<char> = s.trim().chars().collect();
    let n = chars.len();
    let boundary = |i: usize| i == n || !(chars[i].is_alphanumeric() || chars[i] == '_');
    for start in 0..n {
        if !chars[start].is_ascii_digit() {
            continue;
        }
        if start > 0 && (chars[start - 1].is_alphanumeric() || chars[start - 1] == '_') {
            continue;
        }
        let mut i = start;
        while i < n && chars[i].is_ascii_digit() {
            i += 1;
        }
        if i >= n || chars[i] != ':' {
            continue;
        }
        let m_start = i + 1;
        let mut j = m_start;
        while j < n && chars[j].is_ascii_digit() {
            j += 1;
        }
        if j == m_start {
            continue;
        }
        if j < n && chars[j] == ':' {
            let s_start = j + 1;
            let mut k = s_start;
            while k < n && chars[k].is_ascii_digit() {
                k += 1;
            }
            if k - s_start != 2 || j - m_start > 2 || !boundary(k) {
                continue;
            }
            let hours: u32 = chars[start..i].iter().collect::<String>().parse().ok()?;
            let minutes: u32 = chars[m_start..j].iter().collect::<String>().parse().ok()?;
            let seconds: u32 = chars[s_start..k].iter().collect::<String>().parse().ok()?;
            if minutes < 60 && seconds < 60 {
                return Some(hours * 3600 + minutes * 60 + seconds);
            }
        } else if i - start <= 2 && j - m_start == 2 && boundary(j) {
            let minutes: u32 = chars[start..i].iter().collect::<String>().parse().ok()?;
            let seconds: u32 = chars[m_start..j].iter().collect::<String>().parse().ok()?;
            if minutes < 60 && seconds < 60 {
                return Some(minutes * 60 + seconds);
            }
        }
    }
    None
}

pub fn duration_score(want_ms: u64, cand_s: Option<u32>) -> Option<f64> {
    if want_ms == 0 {
        return None;
    }
    let cs = cand_s?;
    let diff = (cs as i64 * 1000 - want_ms as i64).unsigned_abs() as f64 / 1000.0;
    if diff <= 3.0 {
        Some(1.0)
    } else if diff <= 8.0 {
        Some(0.5)
    } else {
        Some(0.0)
    }
}

fn unique_words(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in s.split_whitespace() {
        if !out.iter().any(|u| u == w) {
            out.push(w.to_string());
        }
    }
    out
}

fn jaccard_words(unique_a: &[String], b: &str) -> f64 {
    let bw: Vec<&str> = b.split_whitespace().collect();
    if unique_a.is_empty() || bw.is_empty() {
        return 0.0;
    }
    let count = unique_a
        .iter()
        .filter(|w| bw.contains(&w.as_str()))
        .count();
    let mut union: Vec<&str> = unique_a.iter().map(String::as_str).collect();
    for w in &bw {
        if !union.contains(w) {
            union.push(w);
        }
    }
    count as f64 / union.len() as f64
}

// Want-side normalization hoisted out of the per-candidate loop.
struct NormWant {
    text: String,
    unique: Vec<String>,
}

fn norm_want(want: &str) -> NormWant {
    let text = normalize(want);
    let unique = unique_words(&text);
    NormWant { text, unique }
}

fn title_score_prep(w: &NormWant, cand: &str) -> f64 {
    let cn = normalize(cand);
    if w.text.is_empty() || cn.is_empty() {
        return 0.0;
    }
    let bonus = if w.text.contains(&cn) || cn.contains(w.text.as_str()) {
        0.2
    } else {
        0.0
    };
    (jaccard_words(&w.unique, &cn) + bonus).min(1.0)
}

pub fn title_score(want: &str, cand: &str) -> f64 {
    title_score_prep(&norm_want(want), cand)
}

fn artist_score_prep(w: &NormWant, cand: &str) -> f64 {
    let cn = normalize(cand);
    let ca: Vec<&str> = cn.split_whitespace().collect();
    if w.unique.is_empty() || ca.is_empty() {
        return 0.0;
    }
    let count = w
        .unique
        .iter()
        .filter(|x| ca.contains(&x.as_str()))
        .count();
    count as f64 / w.unique.len() as f64
}

pub fn artist_score(want: &str, cand: &str) -> f64 {
    artist_score_prep(&norm_want(want), cand)
}

fn strip_artist_prefix_folded(title: &str, a: &str) -> String {
    let t = title.trim();
    if t.is_empty() || a.is_empty() {
        return t.to_string();
    }
    for sep in [" - ", " – ", " — ", "|", ":", "•"] {
        if let Some(pos) = t.find(sep) {
            let head = &t[..pos];
            let rest = t[pos + sep.len()..].trim();
            if !rest.is_empty() && fold(head).starts_with(a) {
                return rest.to_string();
            }
        }
    }
    t.to_string()
}

pub fn strip_artist_prefix(title: &str, artist: &str) -> String {
    let a = fold(artist);
    strip_artist_prefix_folded(title, &a)
}

// Want-side fold/romanize hoisted out of the per-candidate loop.
struct TitleWant {
    folded: String,
    unique: Vec<String>,
    artist_folded: String,
    has_cjk: bool,
    has_kana: bool,
    romanized: String,
}

impl TitleWant {
    fn new(want_title: &str, want_artist: &str) -> Self {
        let folded = fold(want_title);
        let unique = unique_words(&folded);
        TitleWant {
            has_cjk: has_cjk(&folded),
            has_kana: has_kana(want_title),
            romanized: fold(&romanize_ja(want_title)),
            artist_folded: fold(want_artist),
            folded,
            unique,
        }
    }
}

fn title_aligned_prep(w: &TitleWant, cand_title: &str) -> f64 {
    let ct = strip_artist_prefix_folded(cand_title, &w.artist_folded);
    let cn = fold(&ct);
    if w.folded.is_empty() || cn.is_empty() {
        return 0.0;
    }
    let mut best = jaccard_words(&w.unique, &cn);
    let (short, long) = if w.folded.len() <= cn.len() {
        (w.folded.as_str(), cn.as_str())
    } else {
        (cn.as_str(), w.folded.as_str())
    };
    if short.len() >= 4 && long.contains(short) {
        best = best.max((best + 0.2).min(1.0));
    }
    if w.has_cjk || has_cjk(&cn) {
        best = best.max(seq_ratio(&w.folded, &cn));
    }
    if w.has_kana || has_kana(&ct) {
        let cr = fold(&romanize_ja(&ct));
        best = best.max(seq_ratio(&w.romanized, &cr));
    }
    best.min(1.0)
}

pub fn title_aligned(want_title: &str, want_artist: &str, cand_title: &str) -> f64 {
    title_aligned_prep(&TitleWant::new(want_title, want_artist), cand_title)
}

struct ArtistWant {
    folded: String,
    unique: Vec<String>,
    has_kana: bool,
    romanized: String,
}

impl ArtistWant {
    fn new(want: &str) -> Self {
        let folded = fold(want);
        let unique = unique_words(&folded);
        ArtistWant {
            has_kana: has_kana(want),
            romanized: fold(&romanize_ja(want)),
            folded,
            unique,
        }
    }
}

fn artist_aligned_prep(w: &ArtistWant, cand: &str) -> f64 {
    let ca = fold(cand);
    if w.folded.is_empty() || ca.is_empty() {
        return 0.0;
    }
    let ca_words: Vec<&str> = ca.split_whitespace().collect();
    let count = w
        .unique
        .iter()
        .filter(|x| ca_words.contains(&x.as_str()))
        .count();
    let mut best = count as f64 / w.unique.len() as f64;
    if w.has_kana || has_kana(cand) {
        let cr = fold(&romanize_ja(cand));
        best = best.max(seq_ratio(&w.romanized, &cr));
    }
    best.min(1.0)
}

pub fn artist_aligned(want: &str, cand: &str) -> f64 {
    artist_aligned_prep(&ArtistWant::new(want), cand)
}

fn combined(t: f64, a: f64, d: Option<f64>) -> f64 {
    match d {
        Some(d) => 0.55 * t + 0.30 * a + 0.15 * d,
        None => 0.7 * t + 0.3 * a,
    }
}

fn sorted(mut out: Vec<Scored<'_>>) -> Vec<Scored<'_>> {
    out.sort_by(|x, y| {
        y.score
            .partial_cmp(&x.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

pub fn scores<'a, I: IntoIterator<Item = &'a Candidate>>(
    track: &Track,
    cands: I,
) -> Vec<Scored<'a>> {
    let want_title = norm_want(&track.title);
    let want_artist = norm_want(&track.artist);
    sorted(
        cands
            .into_iter()
            .map(|cand| {
                let t = title_score_prep(&want_title, &cand.title);
                let a = artist_score_prep(&want_artist, &cand.artist);
                let d = duration_score(track.duration_ms, cand.duration_s);
                let score = combined(t, a, d);
                Scored {
                    cand,
                    t: round3(t),
                    a: round3(a),
                    d: d.map(round3),
                    score: round3(score),
                }
            })
            .collect(),
    )
}

pub fn aligned<'a, I: IntoIterator<Item = &'a Candidate>>(
    track: &Track,
    cands: I,
) -> Vec<Scored<'a>> {
    let want_title = TitleWant::new(&track.title, &track.artist);
    let want_artist = ArtistWant::new(&track.artist);
    sorted(
        cands
            .into_iter()
            .map(|cand| {
                let t = title_aligned_prep(&want_title, &cand.title);
                let a = artist_aligned_prep(&want_artist, &cand.artist);
                let d = duration_score(track.duration_ms, cand.duration_s).map(round3);
                let score = if let Some(d) = d.filter(|_| a > 0.0) {
                    0.55 * t + 0.30 * a + 0.15 * d
                } else if a > 0.0 {
                    0.70 * t + 0.30 * a
                } else if let Some(d) = d {
                    0.55 * t + 0.45 * d
                } else {
                    t
                };
                Scored {
                    cand,
                    t: round3(t),
                    a: round3(a),
                    d,
                    score: round3(score),
                }
            })
            .collect(),
    )
}

pub const ARTIST_AGREEMENT_MIN: f64 = 0.5;

pub fn supported(s: &Scored<'_>) -> bool {
    s.a >= ARTIST_AGREEMENT_MIN
}

pub fn evidence_label(s: &Scored<'_>) -> &'static str {
    match (s.a > 0.0, s.d.is_some_and(|d| d > 0.0)) {
        (true, true) => "title+artist+duration",
        (true, false) => "title+artist",
        (false, true) => "title+duration",
        (false, false) => "title only",
    }
}

pub fn prefer_edition(scored: &mut Vec<Scored<'_>>, album: &str) {
    let want = super::matching_text::edition_sig(album);
    if want.is_empty() || scored.len() < 2 {
        return;
    }
    let top = scored[0].score;
    let near = scored
        .iter()
        .position(|c| top - c.score > 0.05)
        .unwrap_or(scored.len());
    if near < 2 {
        return;
    }
    let chosen = (0..near).find(|&i| {
        let text = format!("{} {}", scored[i].cand.title, scored[i].cand.artist);
        super::matching_text::edition_sig(&text) == want
    });
    if let Some(i) = chosen {
        let pick = scored.remove(i);
        scored.insert(0, pick);
    }
}
