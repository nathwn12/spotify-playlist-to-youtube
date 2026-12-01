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

fn jaccard(a: &str, b: &str) -> f64 {
    let aw: Vec<&str> = a.split_whitespace().collect();
    let bw: Vec<&str> = b.split_whitespace().collect();
    if aw.is_empty() || bw.is_empty() {
        return 0.0;
    }
    let mut unique_a: Vec<&str> = Vec::new();
    for w in &aw {
        if !unique_a.contains(w) {
            unique_a.push(w);
        }
    }
    let mut count = 0;
    for w in &unique_a {
        if bw.contains(w) {
            count += 1;
        }
    }
    let mut union: Vec<&str> = unique_a.clone();
    for w in &bw {
        if !union.contains(w) {
            union.push(w);
        }
    }
    count as f64 / union.len() as f64
}

pub fn title_score(want: &str, cand: &str) -> f64 {
    let wn = normalize(want);
    let cn = normalize(cand);
    if wn.is_empty() || cn.is_empty() {
        return 0.0;
    }
    let bonus = if wn.contains(&cn) || cn.contains(&wn) {
        0.2
    } else {
        0.0
    };
    (jaccard(&wn, &cn) + bonus).min(1.0)
}

pub fn artist_score(want: &str, cand: &str) -> f64 {
    let wn = normalize(want);
    let cn = normalize(cand);
    let wa: Vec<&str> = wn.split_whitespace().collect();
    let ca: Vec<&str> = cn.split_whitespace().collect();
    if wa.is_empty() || ca.is_empty() {
        return 0.0;
    }
    let mut unique_wa: Vec<&str> = Vec::new();
    for w in &wa {
        if !unique_wa.contains(w) {
            unique_wa.push(w);
        }
    }
    let count = unique_wa.iter().filter(|w| ca.contains(w)).count();
    count as f64 / unique_wa.len() as f64
}

pub fn strip_artist_prefix(title: &str, artist: &str) -> String {
    let t = title.trim();
    let a = fold(artist);
    if t.is_empty() || a.is_empty() {
        return t.to_string();
    }
    for sep in [" - ", " – ", " — ", "|", ":", "•"] {
        if let Some(pos) = t.find(sep) {
            let head = &t[..pos];
            let rest = t[pos + sep.len()..].trim();
            if !rest.is_empty() && fold(head).starts_with(&a) {
                return rest.to_string();
            }
        }
    }
    t.to_string()
}

pub fn title_aligned(want_title: &str, want_artist: &str, cand_title: &str) -> f64 {
    let ct = strip_artist_prefix(cand_title, want_artist);
    let wn = fold(want_title);
    let cn = fold(&ct);
    if wn.is_empty() || cn.is_empty() {
        return 0.0;
    }
    let mut best = jaccard(&wn, &cn);
    let (short, long) = if wn.len() <= cn.len() {
        (&wn, &cn)
    } else {
        (&cn, &wn)
    };
    if short.len() >= 4 && long.contains(short.as_str()) {
        best = best.max((jaccard(&wn, &cn) + 0.2).min(1.0));
    }
    if has_cjk(&wn) || has_cjk(&cn) {
        best = best.max(seq_ratio(&wn, &cn));
    }
    if has_kana(want_title) || has_kana(&ct) {
        let wr = fold(&romanize_ja(want_title));
        let cr = fold(&romanize_ja(&ct));
        best = best.max(seq_ratio(&wr, &cr));
    }
    best.min(1.0)
}

pub fn artist_aligned(want: &str, cand: &str) -> f64 {
    let wa = fold(want);
    let ca = fold(cand);
    if wa.is_empty() || ca.is_empty() {
        return 0.0;
    }
    let mut want_words: Vec<&str> = Vec::new();
    for w in wa.split_whitespace() {
        if !want_words.contains(&w) {
            want_words.push(w);
        }
    }
    let ca_words: Vec<&str> = ca.split_whitespace().collect();
    let count = want_words
        .iter()
        .filter(|&&w| ca_words.contains(&w))
        .count();
    let mut best = count as f64 / want_words.len() as f64;
    if has_kana(want) || has_kana(cand) {
        best = best.max(seq_ratio(
            &fold(&romanize_ja(want)),
            &fold(&romanize_ja(cand)),
        ));
    }
    best.min(1.0)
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
    sorted(
        cands
            .into_iter()
            .map(|cand| {
                let t = title_score(&track.title, &cand.title);
                let a = artist_score(&track.artist, &cand.artist);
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
    sorted(
        cands
            .into_iter()
            .map(|cand| {
                let t = title_aligned(&track.title, &track.artist, &cand.title);
                let a = artist_aligned(&track.artist, &cand.artist);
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
