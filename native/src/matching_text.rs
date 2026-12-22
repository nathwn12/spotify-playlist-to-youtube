
use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

use unicode_normalization::UnicodeNormalization;

use crate::model::ExplicitEvidence;

pub fn casefold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            'ß' | 'ẞ' => out.push_str("ss"),
            'ς' => out.push('σ'),
            'ﬀ' => out.push_str("ff"),
            'ﬁ' => out.push_str("fi"),
            'ﬂ' => out.push_str("fl"),
            'ﬃ' => out.push_str("ffi"),
            'ﬄ' => out.push_str("ffl"),
            'ﬅ' | 'ﬆ' => out.push_str("st"),
            'ŉ' => out.push_str("ʼn"),
            'İ' => out.push_str("i\u{307}"),
            _ => out.extend(c.to_lowercase()),
        }
    }
    out
}

pub fn ascii_fold(s: &str) -> String {
    s.nfkd().filter(|c| c.is_ascii()).collect()
}

fn collapse_ws(s: &str) -> String {
    let mut words = s.split_whitespace();
    let mut out = words.next().unwrap_or_default().to_owned();
    for word in words {
        out.push(' ');
        out.push_str(word);
    }
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn match_literal(chars: &[char], at: usize, word: &str) -> Option<usize> {
    if at > chars.len() {
        return None;
    }
    let mut end = at;
    for c in word.chars() {
        if end >= chars.len() || chars[end] != c {
            return None;
        }
        end += 1;
    }
    Some(end)
}

fn word_at(chars: &[char], at: usize, word: &str, suffix: bool) -> Option<usize> {
    let mut end = match_literal(chars, at, word)?;
    if suffix {
        while end < chars.len() && is_word(chars[end]) {
            end += 1;
        }
    } else if end < chars.len() && is_word(chars[end]) {
        return None;
    }
    Some(end)
}

fn spaced_at(chars: &[char], at: usize, first: &str, second: &str, suffix: bool) -> Option<usize> {
    let mut end = word_at(chars, at, first, false)?;
    while end < chars.len() && chars[end] == ' ' {
        end += 1;
    }
    word_at(chars, end, second, suffix)
}

const SIMPLE_TAILS: &[&str] = &[
    "official",
    "slowed",
    "super",
    "ultra",
    "remix",
    "reverb",
    "nightcore",
    "instrumental",
    "karaoke",
    "acoustic",
    "live",
    "edit",
    "extended",
    "demo",
    "cover",
    "audio",
    "visualizer",
];
const SUFFIX_TAILS: &[&str] = &["remaster", "lyric", "alternat"];

fn tail_start(s: &str) -> Option<usize> {
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    for i in 0..n {
        if i > 0 && is_word(chars[i - 1]) {
            continue;
        }
        for word in ["featuring", "feat", "ft"] {
            if let Some(mut end) = word_at(&chars, i, word, false) {
                if end < n && chars[end] == '.' {
                    end += 1;
                }
                if end >= n || !is_word(chars[end]) {
                    return Some(i);
                }
            }
        }
        for word in SIMPLE_TAILS {
            if word_at(&chars, i, word, false).is_some() {
                return Some(i);
            }
        }
        for word in SUFFIX_TAILS {
            if word_at(&chars, i, word, true).is_some() {
                return Some(i);
            }
        }
        for (first, joined) in [("sped", "spedup"), ("speed", "speedup")] {
            if spaced_at(&chars, i, first, "up", false).is_some()
                || word_at(&chars, i, joined, false).is_some()
            {
                return Some(i);
            }
        }
        if spaced_at(&chars, i, "8", "d", false).is_some()
            || word_at(&chars, i, "8d", false).is_some()
        {
            return Some(i);
        }
        if spaced_at(&chars, i, "bass", "boost", true).is_some()
            || word_at(&chars, i, "bassboost", true).is_some()
        {
            return Some(i);
        }
    }
    None
}

fn is_bare_tail(s: &str) -> bool {
    let folded = casefold(&ascii_fold(s));
    let words: Vec<&str> = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words.len() == 1
        && (SIMPLE_TAILS.contains(&words[0])
            || SUFFIX_TAILS.iter().any(|tail| words[0].starts_with(tail)))
}

fn truncate_tail(s: &str) -> String {
    if is_bare_tail(s) {
        return s.to_string();
    }
    match tail_start(s) {
        Some(i) => s.chars().take(i).collect(),
        None => s.to_string(),
    }
}

fn strip_pairs(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let close = match chars[i] {
            '(' => Some(')'),
            '[' => Some(']'),
            '【' => Some('】'),
            _ => None,
        };
        if let Some(close) = close {
            if let Some(rel) = chars[i + 1..].iter().position(|&c| c == close) {
                i += rel + 2;
                out.push(' ');
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn strip_mixed_brackets(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '(' || chars[i] == '[' {
            if let Some(rel) = chars[i + 1..].iter().position(|&c| c == ')' || c == ']') {
                i += rel + 2;
                out.push(' ');
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn sanitize_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else {
            out.push(' ');
        }
    }
    collapse_ws(&out)
}

pub fn fold(s: &str) -> String {
    let nfkc: String = s.nfkc().collect();
    let folded = casefold(&nfkc);
    let stripped = strip_pairs(&folded);
    let trimmed = truncate_tail(&stripped);
    let mut out = String::with_capacity(trimmed.len());
    for c in trimmed.chars() {
        if c == '_' || !c.is_alphanumeric() {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    collapse_ws(&out)
}

pub fn normalize(s: &str) -> String {
    let folded = ascii_fold(&s.to_lowercase());
    let stripped = strip_mixed_brackets(&folded);
    let trimmed = truncate_tail(&stripped);
    sanitize_ascii(&trimmed)
}

fn version_zones(title: &str) -> String {
    let chars: Vec<char> = title.chars().collect();
    let mut zones: Vec<String> = Vec::new();
    for (open, close) in [('(', ')'), ('[', ']')] {
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == open {
                if let Some(rel) = chars[i + 1..].iter().position(|&c| c == close) {
                    zones.push(chars[i + 1..i + 1 + rel].iter().collect());
                    i += rel + 2;
                    continue;
                }
            }
            i += 1;
        }
    }
    let mut parts: Vec<String> = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        if matches!(chars[i], '-' | '–' | '—')
            && i > 0
            && chars[i - 1].is_whitespace()
            && i + 1 < chars.len()
            && chars[i + 1].is_whitespace()
        {
            let mut end = i;
            while end > start && chars[end - 1].is_whitespace() {
                end -= 1;
            }
            parts.push(chars[start..end].iter().collect());
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            start = j;
            i = j;
        } else {
            i += 1;
        }
    }
    if parts.is_empty() {
        return zones.join(" ");
    }
    parts.push(chars[start..].iter().collect());
    zones.extend(parts.into_iter().skip(1));
    zones.join(" ")
}

fn has_word(words: &[&str], word: &str) -> bool {
    words.iter().any(|&w| w == word)
}

fn has_prefix(words: &[&str], prefix: &str) -> bool {
    words.iter().any(|w| w.starts_with(prefix))
}

fn has_pair(words: &[&str], first: &str, second: &str, second_prefix: bool) -> bool {
    words.windows(2).any(|p| {
        p[0] == first
            && if second_prefix {
                p[1].starts_with(second)
            } else {
                p[1] == second
            }
    })
}

const VERSION_WORDS: &[&str] = &[
    "slowed",
    "super",
    "ultra",
    "reverb",
    "nightcore",
    "instrumental",
    "karaoke",
    "acoustic",
    "live",
    "remix",
    "edit",
    "extended",
    "demo",
    "cover",
];

const EXPLICIT_WORDS: &[&str] = &["explicit", "clean"];

fn featured_credit(title: &str) -> Option<String> {
    let nfkc: String = title.nfkc().collect();
    let folded = casefold(&nfkc);
    let words: Vec<String> = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let at = words
        .iter()
        .position(|w| w == "feat" || w == "featuring" || w == "ft")?;
    let credit: Vec<&str> = words[at + 1..]
        .iter()
        .map(String::as_str)
        .take_while(|w| !has_word(VERSION_WORDS, w) && !has_word(EXPLICIT_WORDS, w))
        .take(4)
        .collect();
    if credit.is_empty() {
        None
    } else {
        Some(credit.join(" "))
    }
}

pub fn version_sig(title: &str) -> BTreeSet<String> {
    let zones = sanitize_ascii(&ascii_fold(&version_zones(title).to_lowercase()));
    let z = if zones.is_empty() {
        sanitize_ascii(&ascii_fold(&title.to_lowercase()))
    } else {
        zones.clone()
    };
    let words: Vec<&str> = z.split_whitespace().collect();
    let mut sig = BTreeSet::new();
    if has_pair(&words, "sped", "up", false)
        || has_pair(&words, "speed", "up", false)
        || has_word(&words, "spedup")
        || has_word(&words, "speedup")
    {
        sig.insert("sped up".to_string());
    }
    for tag in VERSION_WORDS {
        if has_word(&words, tag) {
            sig.insert((*tag).to_string());
        }
    }
    if has_word(&words, "8d") || has_pair(&words, "8", "d", false) {
        sig.insert("8d".to_string());
    }
    if has_pair(&words, "bass", "boost", true) || has_prefix(&words, "bassboost") {
        sig.insert("bass boosted".to_string());
    }
    if has_prefix(&words, "alternat") {
        sig.insert("alternative".to_string());
    }
    if let Some(credit) = featured_credit(title) {
        sig.insert(format!("feat:{credit}"));
    }
    sig
}

pub fn content_rating(title: &str) -> ExplicitEvidence {
    let zones = sanitize_ascii(&ascii_fold(&version_zones(title).to_lowercase()));
    let words: Vec<&str> = zones.split_whitespace().collect();
    if has_word(&words, "explicit") {
        ExplicitEvidence::Explicit
    } else if has_word(&words, "clean") {
        ExplicitEvidence::Clean
    } else {
        ExplicitEvidence::Unknown
    }
}

pub fn sig_label(sig: &BTreeSet<String>) -> String {
    if sig.is_empty() {
        "plain".to_string()
    } else {
        sig.iter().map(String::as_str).collect::<Vec<_>>().join("+")
    }
}

pub fn edition_sig(s: &str) -> BTreeSet<&'static str> {
    let folded = ascii_fold(&casefold(s));
    let mut words: Vec<&str> = folded
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words.sort_unstable();
    let mut sig = BTreeSet::new();
    if words.binary_search(&"deluxe").is_ok() {
        sig.insert("deluxe");
    }
    if words.binary_search(&"expanded").is_ok() {
        sig.insert("expanded");
    }
    if words.binary_search(&"anniversary").is_ok() {
        sig.insert("anniversary");
    }
    if words.binary_search(&"remaster").is_ok() || words.binary_search(&"remastered").is_ok() {
        sig.insert("remaster");
    }
    if words.binary_search(&"single").is_ok() {
        sig.insert("single");
    }
    if words.binary_search(&"ep").is_ok() {
        sig.insert("ep");
    }
    if ["bonus", "collector", "collectors", "special", "reissue"]
        .iter()
        .any(|w| words.binary_search(w).is_ok())
    {
        sig.insert("bonus");
    }
    sig
}

pub fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(c as u32,
            0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0xac00..=0xd7af)
    })
}

pub fn has_latin(s: &str) -> bool {
    s.chars()
        .any(|c| c.is_ascii_uppercase() || c.is_ascii_lowercase())
}

pub fn has_kana(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c as u32, 0x3041..=0x3096 | 0x30a1..=0x30fa))
}

pub fn scripts_cross(want: &str, cand: &str) -> bool {
    (has_cjk(want) && has_latin(cand)) || (has_latin(want) && has_cjk(cand))
}

const KANA_BASE: &[(&str, &str)] = &[
    ("あ", "a"),
    ("い", "i"),
    ("う", "u"),
    ("え", "e"),
    ("お", "o"),
    ("か", "ka"),
    ("き", "ki"),
    ("く", "ku"),
    ("け", "ke"),
    ("こ", "ko"),
    ("が", "ga"),
    ("ぎ", "gi"),
    ("ぐ", "gu"),
    ("げ", "ge"),
    ("ご", "go"),
    ("さ", "sa"),
    ("し", "shi"),
    ("す", "su"),
    ("せ", "se"),
    ("そ", "so"),
    ("ざ", "za"),
    ("じ", "ji"),
    ("ず", "zu"),
    ("ぜ", "ze"),
    ("ぞ", "zo"),
    ("た", "ta"),
    ("ち", "chi"),
    ("つ", "tsu"),
    ("て", "te"),
    ("と", "to"),
    ("だ", "da"),
    ("ぢ", "ji"),
    ("づ", "zu"),
    ("で", "de"),
    ("ど", "do"),
    ("な", "na"),
    ("に", "ni"),
    ("ぬ", "nu"),
    ("ね", "ne"),
    ("の", "no"),
    ("は", "ha"),
    ("ひ", "hi"),
    ("ふ", "fu"),
    ("へ", "he"),
    ("ほ", "ho"),
    ("ば", "ba"),
    ("び", "bi"),
    ("ぶ", "bu"),
    ("べ", "be"),
    ("ぼ", "bo"),
    ("ぱ", "pa"),
    ("ぴ", "pi"),
    ("ぷ", "pu"),
    ("ぺ", "pe"),
    ("ぽ", "po"),
    ("ま", "ma"),
    ("み", "mi"),
    ("む", "mu"),
    ("め", "me"),
    ("も", "mo"),
    ("や", "ya"),
    ("ゆ", "yu"),
    ("よ", "yo"),
    ("ら", "ra"),
    ("り", "ri"),
    ("る", "ru"),
    ("れ", "re"),
    ("ろ", "ro"),
    ("わ", "wa"),
    ("を", "o"),
    ("ん", "n"),
    ("ゔ", "vu"),
    ("ゐ", "wi"),
    ("ゑ", "we"),
    ("きゃ", "kya"),
    ("きゅ", "kyu"),
    ("きょ", "kyo"),
    ("ぎゃ", "gya"),
    ("ぎゅ", "gyu"),
    ("ぎょ", "gyo"),
    ("しゃ", "sha"),
    ("しゅ", "shu"),
    ("しょ", "sho"),
    ("じゃ", "ja"),
    ("じゅ", "ju"),
    ("じょ", "jo"),
    ("ちゃ", "cha"),
    ("ちゅ", "chu"),
    ("ちょ", "cho"),
    ("にゃ", "nya"),
    ("にゅ", "nyu"),
    ("にょ", "nyo"),
    ("ひゃ", "hya"),
    ("ひゅ", "hyu"),
    ("ひょ", "hyo"),
    ("びゃ", "bya"),
    ("びゅ", "byu"),
    ("びょ", "byo"),
    ("ぴゃ", "pya"),
    ("ぴゅ", "pyu"),
    ("ぴょ", "pyo"),
    ("みゃ", "mya"),
    ("みゅ", "myu"),
    ("みょ", "myo"),
    ("りゃ", "rya"),
    ("りゅ", "ryu"),
    ("りょ", "ryo"),
    ("てぃ", "ti"),
    ("でぃ", "di"),
    ("とぅ", "tu"),
    ("どぅ", "du"),
    ("ふぁ", "fa"),
    ("ふぃ", "fi"),
    ("ふぇ", "fe"),
    ("ふぉ", "fo"),
    ("ゔぁ", "va"),
    ("ゔぃ", "vi"),
    ("ゔぇ", "ve"),
    ("ゔぉ", "vo"),
    ("しぇ", "she"),
    ("じぇ", "je"),
    ("ちぇ", "che"),
    ("いぇ", "ye"),
    ("うぃ", "wi"),
    ("うぇ", "we"),
    ("うぉ", "wo"),
    ("つぁ", "tsa"),
    ("つぃ", "tsi"),
    ("つぇ", "tse"),
    ("つぉ", "tso"),
    ("すぃ", "si"),
    ("ずぃ", "zi"),
    ("くぁ", "kwa"),
    ("ぐぁ", "gwa"),
];

struct KanaTable {
    single: HashMap<char, &'static str>,
    pair: HashMap<(char, char), &'static str>,
}

static KANA: OnceLock<KanaTable> = OnceLock::new();

fn kana_table() -> &'static KanaTable {
    KANA.get_or_init(|| {
        let mut single = HashMap::new();
        let mut pair = HashMap::new();
        for &(key, value) in KANA_BASE {
            let chars: Vec<char> = key.chars().collect();
            if chars.len() == 1 {
                single.insert(chars[0], value);
            } else {
                pair.insert((chars[0], chars[1]), value);
            }
            let kata: Vec<char> = chars
                .iter()
                .map(|&c| {
                    if (0x3041..=0x3096).contains(&(c as u32)) {
                        char::from_u32(c as u32 + 0x60).unwrap_or(c)
                    } else {
                        c
                    }
                })
                .collect();
            if kata.len() == 1 {
                single.insert(kata[0], value);
            } else {
                pair.insert((kata[0], kata[1]), value);
            }
        }
        KanaTable { single, pair }
    })
}

pub fn romanize_ja(s: &str) -> String {
    let nfkc: String = s.nfkc().collect();
    let chars: Vec<char> = nfkc.chars().collect();
    let table = kana_table();
    let mut out = String::with_capacity(nfkc.len() * 2);
    let mut i = 0;
    while i < chars.len() {
        if i + 1 < chars.len() {
            if let Some(&value) = table.pair.get(&(chars[i], chars[i + 1])) {
                out.push_str(value);
                i += 2;
                continue;
            }
        }
        let ch = chars[i];
        if ch == 'っ' || ch == 'ッ' {
            let next = if i + 2 < chars.len() {
                table.pair.get(&(chars[i + 1], chars[i + 2])).copied()
            } else {
                None
            }
            .or_else(|| {
                if i + 1 < chars.len() {
                    table.single.get(&chars[i + 1]).copied()
                } else {
                    None
                }
            })
            .unwrap_or("");
            if let Some(first) = next.chars().next() {
                if next.starts_with("ch") {
                    out.push('t');
                } else if !"aiueo".contains(first) {
                    out.push(first);
                }
            }
            i += 1;
            continue;
        }
        if ch == 'ー' {
            if let Some(last) = out.chars().last() {
                if "aiueo".contains(last) {
                    out.push(last);
                }
            }
            i += 1;
            continue;
        }
        if let Some(&value) = table.single.get(&ch) {
            out.push_str(value);
        } else {
            out.push(ch);
        }
        i += 1;
    }
    out
}

fn b2j(a: &[char], b: &[char]) -> HashMap<char, Vec<usize>> {
    let mut map: HashMap<char, Vec<usize>> = HashMap::new();
    for (j, &ch) in b.iter().enumerate() {
        map.entry(ch).or_default().push(j);
    }
    if b.len() >= 200 {
        let cutoff = b.len() / 100 + 1;
        map.retain(|_, v| v.len() <= cutoff);
    }
    let _ = a;
    map
}

fn longest_match(
    a: &[char],
    b: &[char],
    map: &HashMap<char, Vec<usize>>,
    a_lo: usize,
    a_hi: usize,
    b_lo: usize,
    b_hi: usize,
) -> (usize, usize, usize) {
    let mut best_i = a_lo;
    let mut best_j = b_lo;
    let mut best_size = 0;
    let mut prev: HashMap<usize, usize> = HashMap::new();
    for i in a_lo..a_hi {
        let mut next: HashMap<usize, usize> = HashMap::new();
        if let Some(indices) = map.get(&a[i]) {
            for &j in indices {
                if j < b_lo {
                    continue;
                }
                if j >= b_hi {
                    break;
                }
                let k = if j > 0 {
                    prev.get(&(j - 1)).copied().unwrap_or(0)
                } else {
                    0
                } + 1;
                next.insert(j, k);
                if k > best_size {
                    best_i = i + 1 - k;
                    best_j = j + 1 - k;
                    best_size = k;
                }
            }
        }
        prev = next;
    }
    while best_i > a_lo && best_j > b_lo && a[best_i - 1] == b[best_j - 1] {
        best_i -= 1;
        best_j -= 1;
        best_size += 1;
    }
    while best_i + best_size < a_hi
        && best_j + best_size < b_hi
        && a[best_i + best_size] == b[best_j + best_size]
    {
        best_size += 1;
    }
    (best_i, best_j, best_size)
}

pub fn seq_ratio(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().filter(|c| *c != ' ').collect();
    let b: Vec<char> = b.chars().filter(|c| *c != ' ').collect();
    let total = a.len() + b.len();
    if total == 0 {
        return 1.0;
    }
    let map = b2j(&a, &b);
    let mut stack = vec![(0, a.len(), 0, b.len())];
    let mut matched = 0;
    while let Some((a_lo, a_hi, b_lo, b_hi)) = stack.pop() {
        let (i, j, size) = longest_match(&a, &b, &map, a_lo, a_hi, b_lo, b_hi);
        if size == 0 {
            continue;
        }
        matched += size;
        if a_lo < i && b_lo < j {
            stack.push((a_lo, i, b_lo, j));
        }
        if i + size < a_hi && j + size < b_hi {
            stack.push((i + size, a_hi, j + size, b_hi));
        }
    }
    2.0 * matched as f64 / total as f64
}
