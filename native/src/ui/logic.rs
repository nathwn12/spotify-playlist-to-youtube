use std::ops::Range;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rune::{Color, Key, Mods};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::model::{Counts, ErrKind, Outcome, Privacy, Row, RunView, Settings};

pub const FILTERS: [&str; 6] = [
    "All",
    "Added",
    "Matched",
    "Skipped",
    "Duplicate",
    "Attention",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filter(pub usize);

impl Filter {
    pub fn new(index: usize) -> Self {
        Self(index.min(FILTERS.len() - 1))
    }

    pub fn label(self) -> &'static str {
        FILTERS[self.0]
    }

    pub fn matches(self, outcome: &Outcome) -> bool {
        match self.0 {
            1 => *outcome == Outcome::Added,
            2 => *outcome == Outcome::Matched,
            3 => *outcome == Outcome::Skipped,
            4 => *outcome == Outcome::Duplicate,
            5 => matches!(
                outcome,
                Outcome::Refused | Outcome::NotSent | Outcome::Unverified
            ),
            _ => true,
        }
    }

    pub fn count(self, counts: &Counts, row_count: usize) -> usize {
        match self.0 {
            0 => row_count,
            1 => counts.added,
            2 => counts.matched,
            3 => counts.skipped,
            4 => counts.duplicate,
            _ => counts.refused + counts.not_sent + counts.unverified,
        }
    }
}

pub fn filter_counts(counts: &Counts, row_count: usize) -> [usize; 6] {
    let mut out = [0; 6];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = Filter(i).count(counts, row_count);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Proved,
    Waiting,
    Failed,
}

pub fn state_tone(view: &RunView, checking_cookie: bool) -> Tone {
    if view.error.is_some() {
        Tone::Failed
    } else if view.live || checking_cookie || view.summary.is_empty() {
        Tone::Waiting
    } else {
        Tone::Proved
    }
}

pub fn state_label(view: &RunView, checking_cookie: bool) -> String {
    if checking_cookie {
        return "checking cookie…".to_owned();
    }
    if let Some(error) = &view.error {
        return format!("Stopped, {}", truncate(error, 64));
    }
    if view.live {
        let phase = if view.phase.is_empty() {
            "running"
        } else {
            &view.phase
        };
        return format!(
            "{}, {} of {}",
            phase,
            group_digits(view.done),
            group_digits(view.total)
        );
    }
    if !view.summary.is_empty() {
        return view.summary.clone();
    }
    "idle".to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    pub label: String,
    pub link: String,
}

pub fn destination(view: &RunView) -> Destination {
    let value = if !view.playlist_url.trim().is_empty() {
        view.playlist_url.trim()
    } else {
        view.playlist_id.trim()
    };
    let link = if value.starts_with("http://") || value.starts_with("https://") {
        value.to_owned()
    } else {
        String::new()
    };
    Destination {
        label: value.to_owned(),
        link,
    }
}

pub fn destination_display(value: &str) -> String {
    if let Some(start) = value.find("list=") {
        let id = &value[start + "list=".len()..];
        let id = id.split(['&', '#']).next().unwrap_or(id);
        return id.to_owned();
    }
    truncate(value, 48)
}

pub fn group_digits(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let keep = max.saturating_sub(1);
    let end = text
        .char_indices()
        .nth(keep)
        .map(|(i, _)| i)
        .unwrap_or(text.len());
    format!("{}…", &text[..end])
}

pub fn format_progress(done: usize, total: usize) -> String {
    let pct = if total == 0 {
        0
    } else {
        (done.min(total) * 100 / total).min(100)
    };
    format!(
        "{} of {}, {}%",
        group_digits(done.min(total)),
        group_digits(total),
        pct
    )
}

pub fn format_window_title(name: &str, total: usize) -> String {
    let name = name.trim();
    if name.is_empty() {
        "sp2yt".to_owned()
    } else {
        format!("sp2yt - {}, {}", name, group_digits(total))
    }
}

pub fn cookie_payload(text: &str) -> &str {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    match lower.strip_prefix("cookie:") {
        Some(_) => trimmed["cookie:".len()..].trim(),
        None => trimmed,
    }
}

pub fn is_netscape_file(text: &str) -> bool {
    text.contains("# Netscape HTTP Cookie File") || text.contains("#HttpOnly_")
}

pub fn expiry_label(expires_at: i64, now_secs: u64) -> String {
    if expires_at <= 0 {
        return "expiry unknown".to_owned();
    }
    let remaining = expires_at.saturating_sub(now_secs as i64);
    if remaining <= 0 {
        "expired".to_owned()
    } else {
        format!("expires in {} d", remaining / 86_400)
    }
}

pub fn window_bounds(range: &Range<usize>, len: usize) -> Option<Range<usize>> {
    let start = range.start.min(len);
    let end = range.end.min(len);
    (start < end).then_some(start..end)
}

pub fn capped_window_bounds(range: &Range<usize>, len: usize, cap: usize) -> Option<Range<usize>> {
    let start = range.start.min(len);
    let end = range.end.min(len).min(start.saturating_add(cap));
    (start < end).then_some(start..end)
}

pub fn format_failure_row(row: &Row) -> String {
    let title = if row.track.title.is_empty() {
        "untitled"
    } else {
        &row.track.title
    };
    let artist = if row.track.artist.is_empty() {
        "unknown artist"
    } else {
        &row.track.artist
    };
    let reason = if row.reason.is_empty() {
        row.outcome.label()
    } else {
        &row.reason
    };
    format!("{}. {} — {} — {}", row.index + 1, title, artist, reason)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    ScrollDown,
    ScrollUp,
    SelectUp,
    SelectDown,
    Delete,
    Filter(usize),
    FocusLink,
    Start,
    Cancel,
}

pub fn map_key(key: &Key, mods: Mods, typing: bool) -> Option<KeyAction> {
    if mods.cmd || mods.ctrl {
        return (matches!(key, Key::Enter) && !mods.alt).then_some(KeyAction::Start);
    }
    if matches!(key, Key::Escape) {
        return Some(KeyAction::Cancel);
    }
    if typing {
        return None;
    }
    if matches!(key, Key::Enter) {
        return Some(KeyAction::Start);
    }
    if mods.alt {
        let digit = match key {
            Key::Text(text) if text.chars().count() == 1 => text.chars().next(),
            Key::Command(ch) => Some(*ch),
            _ => None,
        };
        return match digit {
            Some('1') => Some(KeyAction::Filter(0)),
            Some('2') => Some(KeyAction::Filter(1)),
            Some('3') => Some(KeyAction::Filter(2)),
            Some('4') => Some(KeyAction::Filter(3)),
            Some('5') => Some(KeyAction::Filter(4)),
            Some('6') => Some(KeyAction::Filter(5)),
            _ => None,
        };
    }
    match key {
        Key::Text(text) => match text.as_str() {
            "j" | "J" => Some(KeyAction::ScrollDown),
            "k" | "K" => Some(KeyAction::ScrollUp),
            "/" => Some(KeyAction::FocusLink),
            _ => None,
        },
        Key::Down => Some(KeyAction::SelectDown),
        Key::Up => Some(KeyAction::SelectUp),
        Key::Delete => Some(KeyAction::Delete),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpotifyLink {
    Playlist(String),
    Album,
    Track,
    Other,
}

pub fn classify_spotify(input: &str) -> SpotifyLink {
    if let Some(id) = parse_spotify_id(input) {
        return SpotifyLink::Playlist(id);
    }
    let lower = input.trim().to_ascii_lowercase();
    if lower.contains("spotify.com/album/") || lower.starts_with("spotify:album:") {
        SpotifyLink::Album
    } else if lower.contains("spotify.com/track/") || lower.starts_with("spotify:track:") {
        SpotifyLink::Track
    } else {
        SpotifyLink::Other
    }
}

const PLAYLIST_ID_LEN: usize = 22;

fn split_glued_playlist_urls(token: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = token;
    loop {
        let path = rest.find("playlist/").map(|pos| (pos, 9));
        let uri = rest.find("spotify:playlist:").map(|pos| (pos, 17));
        let (pos, marker_len) = match (path, uri) {
            (Some(a), Some(b)) => {
                if a.0 <= b.0 {
                    a
                } else {
                    b
                }
            }
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => break,
        };
        let id_start = pos + marker_len;
        let id = &rest[id_start..];
        let complete = id
            .as_bytes()
            .get(..PLAYLIST_ID_LEN)
            .is_some_and(|bytes| bytes.iter().all(u8::is_ascii_alphanumeric));
        let glued = id
            .get(PLAYLIST_ID_LEN..PLAYLIST_ID_LEN + 4)
            .is_some_and(|next| next.eq_ignore_ascii_case("http"));
        if !complete || !glued {
            break;
        }
        let boundary = id_start + PLAYLIST_ID_LEN;
        out.push(&rest[..boundary]);
        rest = &rest[boundary..];
    }
    out.push(rest);
    out
}

pub fn paste_tokens(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|token| !token.is_empty())
        .flat_map(|token| {
            let token = token.trim_matches(|c: char| c == ',' || c == '.' || c == ';');
            split_glued_playlist_urls(token)
        })
        .map(str::to_owned)
        .filter(|token| !token.is_empty())
        .collect()
}

pub fn split_cookie_and_text(text: &str) -> (Option<String>, String) {
    let mut cookie = Vec::new();
    let mut rest = Vec::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        let export_line = lower.contains("youtube.com")
            || lower.contains("# netscape http cookie file")
            || lower.contains("#httponly_")
            || lower.starts_with("cookie:")
            || YT_AUTH_NAMES
                .iter()
                .any(|name| lower.contains(&format!("{name}=")));
        if export_line {
            cookie.push(line);
        } else {
            rest.push(line);
        }
    }
    let export = cookie.join("\n");
    let found = is_cookie_export(&export).then_some(export);
    (found, rest.join("\n"))
}

pub fn parse_spotify_id(input: &str) -> Option<String> {
    const MARKER: &str = "playlist/";
    let text = input.trim();
    if !text.to_ascii_lowercase().contains("spotify") {
        return None;
    }
    let rest = if let Some(id) = text.strip_prefix("spotify:playlist:") {
        id
    } else if let Some(pos) = text.find(MARKER) {
        &text[pos + MARKER.len()..]
    } else {
        return None;
    };
    let id: String = rest
        .chars()
        .take(PLAYLIST_ID_LEN + 1)
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    (id.len() == PLAYLIST_ID_LEN).then_some(id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QueueStatus {
    Queued,
    Reading,
    Searching,
    Adding,
    Done,
    Attention,
    Failed,
    Cancelled,
    Interrupted,
}

impl QueueStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Reading => "Reading",
            Self::Searching => "Searching",
            Self::Adding => "Adding",
            Self::Done => "Done",
            Self::Attention => "Attention",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled, resumable",
            Self::Interrupted => "Interrupted, resumable",
        }
    }

    pub fn chip(self) -> (&'static str, ChipTone) {
        match self {
            Self::Done => ("Done", ChipTone::Green),
            Self::Attention | Self::Searching | Self::Adding | Self::Reading => {
                ("Attention", ChipTone::Amber)
            }
            Self::Failed => ("Failed", ChipTone::Red),
            Self::Queued | Self::Cancelled | Self::Interrupted => (self.label(), ChipTone::Neutral),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipTone {
    Green,
    Amber,
    Red,
    Neutral,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueueItem {
    pub url: String,
    pub id: String,
    pub name: String,
    pub cover: Option<String>,
    pub total: usize,
    pub status: QueueStatus,
    pub summary: String,
    pub attention: usize,
    pub ready: bool,
    pub resumable: bool,
    #[serde(skip)]
    pub preview_tracks: Vec<(String, String)>,
}

fn returning_seen() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Persisted {
    pub version: u32,
    pub queue: Vec<QueueItem>,
    pub advanced: bool,
    pub width: u32,
    pub height: u32,
    pub window_custom: bool,
    #[serde(default = "returning_seen")]
    pub seen: bool,
}

pub const PERSIST_VERSION: u32 = 1;

pub fn window_size_for(
    width: u32,
    height: u32,
    custom: bool,
    monitor: Option<(u32, u32)>,
) -> (u32, u32) {
    if !custom {
        return super::DEFAULT_SIZE;
    }
    let min = super::MIN_SIZE;
    let max = monitor.unwrap_or((3840, 2160));
    (
        width.clamp(min.0, max.0.max(min.0)),
        height.clamp(min.1, max.1.max(min.1)),
    )
}

/// Whether an observed window size moved more than 4px from the size the
/// window was requested at (the old egui resize threshold).
pub fn window_size_differs(requested: (u32, u32), observed: (u32, u32)) -> bool {
    requested.0.abs_diff(observed.0) > 4 || requested.1.abs_diff(observed.1) > 4
}

/// Fold an observed window size into `(user_resized, effective_size)`. A
/// size within 4px of the requested size changes nothing, so a restored
/// custom size survives a save with no resize; anything further marks the
/// window custom and becomes the effective size.
pub fn track_window_size(
    requested: (u32, u32),
    observed: (u32, u32),
    user_resized: bool,
    current: (u32, u32),
) -> (bool, (u32, u32)) {
    if window_size_differs(requested, observed) {
        (true, observed)
    } else {
        (user_resized, current)
    }
}

pub fn blank_persisted() -> Persisted {
    Persisted {
        version: PERSIST_VERSION,
        queue: Vec::new(),
        advanced: false,
        width: super::DEFAULT_SIZE.0,
        height: super::DEFAULT_SIZE.1,
        window_custom: false,
        seen: false,
    }
}

pub fn opens_settings_on_start(_saved: &Persisted, _settings: &Settings) -> bool {
    // Owner call: the settings sheet (Connect YouTube Music) auto-opens on
    // every startup so connection state is front-and-center. Closing it
    // in-session still works; the next launch opens it again.
    true
}

pub fn enqueue(
    queue: &mut Vec<QueueItem>,
    url: &str,
    name: &str,
    total: usize,
) -> std::result::Result<usize, &'static str> {
    let id = parse_spotify_id(url).ok_or("Paste a public Spotify playlist link")?;
    if queue.iter().any(|item| item.id == id) {
        return Err("Already queued");
    }
    queue.push(QueueItem {
        url: url.trim().to_owned(),
        id,
        name: name.to_owned(),
        cover: None,
        total,
        status: QueueStatus::Queued,
        summary: String::new(),
        attention: 0,
        ready: false,
        resumable: false,
        preview_tracks: Vec::new(),
    });
    Ok(queue.len() - 1)
}

pub fn remove_at(queue: &mut Vec<QueueItem>, index: usize) -> bool {
    if index < queue.len() {
        queue.remove(index);
        true
    } else {
        false
    }
}

pub fn move_selection(selected: Option<usize>, len: usize, delta: isize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let current = selected.unwrap_or(0) as isize;
    Some(current.saturating_add(delta).clamp(0, len as isize - 1) as usize)
}

pub fn next_queued(queue: &[QueueItem]) -> Option<usize> {
    queue
        .iter()
        .position(|item| item.status == QueueStatus::Queued)
}

pub fn restore(persisted: &Persisted) -> Persisted {
    let mut out = persisted.clone();
    for item in &mut out.queue {
        let (status, resumable) = restore_status(item.status);
        item.status = status;
        item.resumable = resumable;
        item.summary.clear();
        item.attention = 0;
        item.ready = false;
        item.preview_tracks.clear();
    }
    out.version = PERSIST_VERSION;
    out
}

pub fn persistence_roundtrip(persisted: &Persisted) -> serde_json::Result<Persisted> {
    let text = serde_json::to_string(persisted)?;
    serde_json::from_str(&text)
}

pub fn percent(done: usize, total: usize) -> usize {
    if total == 0 {
        0
    } else {
        (done.min(total) * 100 / total).min(100)
    }
}

pub fn live_phase(view: &RunView) -> String {
    let phase = view.phase.to_ascii_lowercase();
    if phase.contains("read") {
        "reading".to_owned()
    } else if phase.contains("search") {
        format!("searching {}%", percent(view.done, view.total))
    } else if phase.contains("add") {
        format!("adding {}%", percent(view.done, view.total))
    } else if view.live {
        "transferring".to_owned()
    } else {
        "finished".to_owned()
    }
}

pub fn retained_status_label(status: QueueStatus) -> &'static str {
    match status {
        QueueStatus::Done => "done",
        QueueStatus::Attention => "needs attention",
        QueueStatus::Failed => "failed",
        QueueStatus::Cancelled => "cancelled",
        QueueStatus::Interrupted => "interrupted",
        QueueStatus::Queued => "queued",
        QueueStatus::Reading => "reading",
        QueueStatus::Searching => "searching",
        QueueStatus::Adding => "adding",
    }
}

pub fn filter_counts_of(rows: &[Row]) -> (usize, usize, usize) {
    let added = rows
        .iter()
        .filter(|row| row.outcome == Outcome::Added)
        .count();
    let skipped = rows
        .iter()
        .filter(|row| row.outcome == Outcome::Skipped)
        .count();
    let attention = rows
        .iter()
        .filter(|row| {
            matches!(
                row.outcome,
                Outcome::Refused | Outcome::NotSent | Outcome::Unverified
            )
        })
        .count();
    (added, skipped, attention)
}

pub fn preview_footer_counts(queue: &[QueueItem]) -> (usize, usize) {
    let total = queue
        .iter()
        .map(|item| {
            if item.preview_tracks.is_empty() {
                item.total
            } else {
                item.preview_tracks.len()
            }
        })
        .sum();
    (0, total)
}

pub fn elapsed_label(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!(
            "{}h {:02}m {:02}s",
            seconds / 3600,
            (seconds / 60) % 60,
            seconds % 60
        )
    }
}

pub fn live_counts(view: &RunView) -> (usize, usize, usize) {
    let counts = view.counts;
    (
        counts.added,
        counts.skipped,
        counts.refused + counts.not_sent + counts.unverified,
    )
}

pub fn status_from_view(view: &RunView) -> QueueStatus {
    if view.error.is_some() {
        QueueStatus::Failed
    } else if view.live {
        let phase = view.phase.to_ascii_lowercase();
        if phase.contains("read") {
            QueueStatus::Reading
        } else if phase.contains("search") {
            QueueStatus::Searching
        } else {
            QueueStatus::Adding
        }
    } else if live_counts(view).2 > 0 {
        QueueStatus::Attention
    } else {
        QueueStatus::Done
    }
}

pub fn outcome_glyph(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Added | Outcome::Matched => "✓",
        Outcome::Duplicate => "=",
        Outcome::Skipped | Outcome::NotSent => "-",
        Outcome::Refused => "×",
        Outcome::Unverified => "!",
        Outcome::Pending => "·",
        Outcome::Searching => "…",
    }
}

fn rgb_to_hsl([r, g, b]: [u8; 3]) -> (f32, f32, f32) {
    let r = r as f32 / 255.0;
    let g = g as f32 / 255.0;
    let b = b as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let lightness = (max + min) / 2.0;
    let delta = max - min;
    if delta == 0.0 {
        return (0.0, 0.0, lightness);
    }
    let saturation = delta / (1.0 - (2.0 * lightness - 1.0).abs());
    let hue = if max == r {
        ((g - b) / delta) % 6.0
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    ((hue * 60.0 + 360.0) % 360.0, saturation, lightness)
}

fn hsl_to_rgb(hue: f32, saturation: f32, lightness: f32) -> [u8; 3] {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = chroma * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
    let m = lightness - chroma / 2.0;
    let (r, g, b) = match (hue / 60.0) as u32 % 6 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    [
        ((r + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

pub fn accent_from_pixels(rgba: &[u8], width: usize, height: usize) -> [u8; 3] {
    if width == 0 || height == 0 {
        return [0xD8, 0xB2, 0x6A];
    }
    let mut sums = [0u32; 3];
    for y in 0..8 {
        for x in 0..8 {
            let px = (x * width / 8).min(width - 1);
            let py = (y * height / 8).min(height - 1);
            let offset = (py * width + px) * 4;
            if offset + 2 < rgba.len() {
                sums[0] += rgba[offset] as u32;
                sums[1] += rgba[offset + 1] as u32;
                sums[2] += rgba[offset + 2] as u32;
            }
        }
    }
    let average = [
        (sums[0] / 64) as u8,
        (sums[1] / 64) as u8,
        (sums[2] / 64) as u8,
    ];
    let (hue, saturation, lightness) = rgb_to_hsl(average);
    if saturation < 0.05 {
        return [0xD8, 0xB2, 0x6A];
    }
    hsl_to_rgb(
        hue,
        (saturation * 1.35).max(0.35).min(1.0),
        lightness.clamp(0.45, 0.62),
    )
}

pub fn lerp_rgb(from: [u8; 3], to: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| -> u8 {
        (a as f32 + (b as f32 - a as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [
        mix(from[0], to[0]),
        mix(from[1], to[1]),
        mix(from[2], to[2]),
    ]
}

pub fn lerp_t(elapsed_ms: u128, duration_ms: u128) -> f32 {
    if duration_ms == 0 {
        return 1.0;
    }
    (elapsed_ms as f32 / duration_ms as f32).clamp(0.0, 1.0)
}

pub fn is_cookie_paste(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("sapisid=")
        || lower.contains("__secure-3psid=")
        || lower.starts_with("cookie:")
        || lower.contains("# netscape http cookie file")
        || lower.contains("#httponly_")
        || (lower.contains("\t") && lower.contains("youtube.com"))
}

pub fn prefetch_target(queue: &[QueueItem], active: Option<usize>) -> Option<usize> {
    let from = active? + 1;
    queue
        .iter()
        .enumerate()
        .skip(from)
        .find(|(_, item)| item.status == QueueStatus::Queued && !item.ready)
        .map(|(index, _)| index)
}

pub fn restore_status(status: QueueStatus) -> (QueueStatus, bool) {
    match status {
        QueueStatus::Reading | QueueStatus::Searching | QueueStatus::Adding => {
            (QueueStatus::Interrupted, true)
        }
        QueueStatus::Cancelled => (QueueStatus::Cancelled, true),
        other => (other, false),
    }
}

pub fn can_remove(index: usize, active: Option<usize>) -> bool {
    active != Some(index)
}

pub fn can_transfer(connected: bool, count: usize, running: bool) -> bool {
    connected && count > 0 && !running
}

pub fn elide_to_width<F>(text: &str, max_width: f32, ellipsis: &str, measure: F) -> String
where
    F: Fn(&str) -> f32,
{
    if measure(text) <= max_width {
        return text.to_owned();
    }
    let budget = (max_width - measure(ellipsis)).max(0.0);
    let mut end = 0;
    for (index, ch) in text.char_indices() {
        let candidate = index + ch.len_utf8();
        if measure(&text[..candidate]) > budget {
            break;
        }
        end = candidate;
    }
    let mut shown = String::from(&text[..end]);
    shown.push_str(ellipsis);
    shown
}

pub fn cover_initial(name: &str) -> char {
    name.chars().next().unwrap_or('♪')
}

pub fn cover_is_ready(cover: Option<&str>, has_texture: bool) -> bool {
    has_texture && cover.is_some_and(|url| !url.trim().is_empty())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearQueue {
    Disabled,
    Confirm,
    Clear,
}

pub fn clear_queue_decision(queue_empty: bool, running: bool, confirming: bool) -> ClearQueue {
    if queue_empty {
        ClearQueue::Disabled
    } else if running && !confirming {
        ClearQueue::Confirm
    } else {
        ClearQueue::Clear
    }
}

pub fn error_sentence(kind: ErrKind, msg: &str) -> String {
    let detail = truncate(msg, 60);
    let action = match kind {
        ErrKind::Auth => "Choose a newer cookie export.",
        ErrKind::Throttle => "Will retry in 60 seconds.",
        ErrKind::Transient => "Retried once and kept its row.",
        ErrKind::Parse => "Upstream shape changed - nothing was guessed.",
        ErrKind::Source => "Check that the playlist is public.",
        ErrKind::User => "Fix the link and try again.",
        ErrKind::Write => "The write was refused - check the cookie and the playlist limit.",
        ErrKind::Unknown => "No cause established - check the audit tail.",
    };
    format!("{}, {}", detail, action)
}

pub fn classify_run_error(msg: &str) -> ErrKind {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("429")
        || lower.contains("rate limit")
        || lower.contains("rate_limit_exceeded")
        || lower.contains("resource_exhausted")
        || lower.contains("too many requests")
        || lower.contains("bot wall")
    {
        ErrKind::Throttle
    } else if lower.contains("cookie")
        || lower.contains("401")
        || lower.contains("403")
        || lower.contains("unauthorized")
        || lower.contains("expired")
        || lower.contains("sign in")
        || lower.contains("sign-in")
    {
        ErrKind::Auth
    } else {
        ErrKind::Unknown
    }
}

pub fn short_failure_label(row: &Row) -> String {
    if !matches!(
        row.outcome,
        Outcome::Skipped | Outcome::Refused | Outcome::NotSent | Outcome::Unverified
    ) {
        return String::new();
    }
    let head = row.reason.split(" (").next().unwrap_or_default().trim();
    truncate(head, 28)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinishTone {
    Done,
    Attention,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinishHint {
    pub text: String,
    pub tone: FinishTone,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RunProof {
    pub complete: bool,
    pub matched: usize,
    pub needs: usize,
}

pub fn terminal_status(status: QueueStatus) -> bool {
    matches!(
        status,
        QueueStatus::Done | QueueStatus::Attention | QueueStatus::Failed
    )
}

pub fn finish_hint(
    queue_terminal: bool,
    proofs: &[RunProof],
    done: usize,
    total: usize,
    fatal: bool,
) -> Option<FinishHint> {
    if fatal || !queue_terminal || proofs.is_empty() || total == 0 || done < total {
        return None;
    }
    let matched: usize = proofs.iter().map(|proof| proof.matched).sum();
    let needs: usize = proofs.iter().map(|proof| proof.needs).sum();
    if proofs.iter().all(|proof| proof.complete) {
        Some(FinishHint {
            text: format!(
                "Finished · {} of {} added",
                group_digits(done),
                group_digits(total)
            ),
            tone: FinishTone::Done,
        })
    } else {
        Some(FinishHint {
            text: format!(
                "Finished · {} matched · {} need a look",
                group_digits(matched),
                group_digits(needs)
            ),
            tone: FinishTone::Attention,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HintTone {
    Muted,
    Done,
    Attention,
}

pub fn hint_tone(finish: Option<&FinishHint>, attention: usize) -> HintTone {
    match finish.map(|claim| claim.tone) {
        Some(FinishTone::Done) => HintTone::Done,
        Some(FinishTone::Attention) => HintTone::Attention,
        None if attention > 0 => HintTone::Attention,
        None => HintTone::Muted,
    }
}

pub fn hint_for(
    connected: bool,
    queue_empty: bool,
    attention: usize,
    resumed: Option<(usize, usize)>,
    finish: Option<FinishHint>,
) -> Option<String> {
    if !connected {
        Some("Connect YouTube Music to transfer".to_owned())
    } else if queue_empty {
        Some(MSG_QUEUE_HINT.to_owned())
    } else if let Some(finish) = finish {
        Some(finish.text)
    } else if attention > 0 {
        Some(format!("{} tracks need a look - open details", attention))
    } else {
        resumed.map(|(done, total)| {
            format!("resumed {} of {}", group_digits(done), group_digits(total))
        })
    }
}


const YT_AUTH_NAMES: [&str; 8] = [
    "SAPISID",
    "__Secure-3PAPISID",
    "__Secure-1PAPISID",
    "__Secure-3PSID",
    "SID",
    "HSID",
    "SSID",
    "APISID",
];

fn is_auth_name(name: &str) -> bool {
    YT_AUTH_NAMES
        .iter()
        .any(|known| name.eq_ignore_ascii_case(known))
}

fn masked_tail(value: &str) -> String {
    let chars: Vec<char> = value.trim().chars().collect();
    if chars.len() < 8 {
        return "…".to_owned();
    }
    let start = chars.len() - 4;
    format!("…{}", chars[start..].iter().collect::<String>())
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(&item))
    {
        list.push(item);
    }
}

fn push_auth(list: &mut Vec<(String, String)>, name: &str, value: &str) {
    let name = name.to_owned();
    if let Some(entry) = list
        .iter_mut()
        .find(|(existing, _)| existing.eq_ignore_ascii_case(&name))
    {
        entry.1 = masked_tail(value);
    } else {
        list.push((name, masked_tail(value)));
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CookieSummary {
    pub cookies: usize,
    pub domains: Vec<String>,
    pub auth: Vec<(String, String)>,
}

impl CookieSummary {
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![format!("{} cookies", self.cookies)];
        if !self.domains.is_empty() {
            out.push(format!("domains: {}", self.domains.join(", ")));
        }
        if !self.auth.is_empty() {
            let names: Vec<String> = self
                .auth
                .iter()
                .map(|(name, tail)| format!("{name}={tail}"))
                .collect();
            out.push(format!("auth: {}", names.join(", ")));
        }
        out
    }

    pub fn auth_names(&self) -> Vec<String> {
        self.auth.iter().map(|(name, _)| name.clone()).collect()
    }

    pub fn count_domain(&self) -> String {
        let domain = self
            .domains
            .first()
            .cloned()
            .unwrap_or_else(|| "cookie header".to_owned());
        format!("{} cookies, {}", self.cookies, domain)
    }

    pub fn banner(&self) -> String {
        let base = self.count_domain();
        match self.auth_names().first() {
            Some(name) => format!("{base}, {name}"),
            None => base,
        }
    }
}

pub fn cookie_summary(text: &str) -> CookieSummary {
    let mut out = CookieSummary::default();
    let lower = text.to_ascii_lowercase();
    let netscape = lower.contains("# netscape http cookie file")
        || lower.contains("#httponly_")
        || text.contains('\t');
    if netscape {
        for line in text.lines() {
            let mut line = line.trim();
            if let Some(rest) = line.strip_prefix("#HttpOnly_") {
                line = rest.trim();
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line
                .split(|c: char| c == '\t' || c.is_whitespace())
                .filter(|part| !part.is_empty())
                .collect();
            if fields.len() < 7 {
                continue;
            }
            out.cookies += 1;
            push_unique(&mut out.domains, fields[0].to_owned());
            if is_auth_name(fields[5]) {
                push_auth(&mut out.auth, fields[5], fields[6]);
            }
        }
    } else {
        let mut body = text.trim();
        if body.len() >= 7 && body[..7].eq_ignore_ascii_case("cookie:") {
            body = body[7..].trim();
        }
        for pair in body.split(';') {
            if let Some((name, value)) = pair.split_once('=') {
                let name = name.trim();
                if name.is_empty() {
                    continue;
                }
                out.cookies += 1;
                if is_auth_name(name) {
                    push_auth(&mut out.auth, name, value.trim());
                }
            }
        }
    }
    out
}

pub fn is_cookie_export(text: &str) -> bool {
    let normalized = crate::store::normalize_cookie(text);
    let pairs: Vec<(&str, &str)> = normalized
        .split(';')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (name.trim(), value.trim()))
        .filter(|(name, value)| !name.is_empty() && !value.is_empty())
        .collect();
    pairs.len() >= 2 || pairs.iter().any(|(name, _)| is_auth_name(name))
}

pub fn is_actionable_paste(text: &str) -> bool {
    let (cookie, rest) = split_cookie_and_text(text);
    cookie.is_some()
        || paste_tokens(&rest)
            .iter()
            .any(|token| !matches!(classify_spotify(token), SpotifyLink::Other))
}

pub fn export_expiry(text: &str) -> i64 {
    let mut earliest = 0;
    for line in text.lines() {
        let mut line = line.trim();
        if let Some(rest) = line.strip_prefix("#HttpOnly_") {
            line = rest.trim();
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = if line.contains('\t') {
            line.split('\t').collect()
        } else {
            line.split_whitespace().collect()
        };
        if let Some(expiry) = fields
            .get(4)
            .and_then(|field| field.trim().parse::<i64>().ok())
        {
            if expiry > 0 && (earliest == 0 || expiry < earliest) {
                earliest = expiry;
            }
        }
    }
    earliest
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CookieState {
    Empty,
    Checking,
    Working,
    Stale,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CookiePasteDecision {
    Adopt(String),
    Keep(String),
}

pub fn decide_cookie_paste(
    state: CookieState,
    saved_payload: &str,
    saved_expires_at: i64,
    pasted: &str,
    now: i64,
) -> CookiePasteDecision {
    let pasted_payload = cookie_payload(pasted);
    let pasted_expiry = export_expiry(pasted);
    if pasted_expiry > 0 && pasted_expiry <= now {
        return CookiePasteDecision::Keep(MSG_COOKIE_EXPIRED.to_owned());
    }
    match state {
        CookieState::Empty => CookiePasteDecision::Adopt(adopted_clipboard_line(&clock_label())),
        CookieState::Stale => CookiePasteDecision::Adopt(MSG_STALE_COOKIE_REPLACED.to_owned()),
        CookieState::Checking => CookiePasteDecision::Keep(MSG_ALREADY_SAVED.to_owned()),
        CookieState::Working => {
            if !saved_payload.is_empty() && saved_payload == pasted_payload {
                CookiePasteDecision::Keep(MSG_ALREADY_SAVED.to_owned())
            } else if saved_expires_at > 0 && pasted_expiry > 0 && pasted_expiry <= saved_expires_at
            {
                CookiePasteDecision::Keep(MSG_COOKIE_OLDER.to_owned())
            } else {
                CookiePasteDecision::Adopt(newest_cookie_line("the clipboard", &clock_label()))
            }
        }
    }
}

pub fn cookie_fingerprint(text: &str) -> String {
    let digest = Sha1::digest(text.as_bytes());
    digest
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClipboardOffer {
    pub hash: String,
    pub raw: String,
    pub summary: CookieSummary,
    pub source: String,
}

pub fn make_offer(
    last_hash: Option<&str>,
    text: Option<&str>,
    source: &str,
) -> Option<ClipboardOffer> {
    let text = text?;
    if !is_cookie_export(text) {
        return None;
    }
    let hash = cookie_fingerprint(text);
    if last_hash == Some(hash.as_str()) {
        return None;
    }
    Some(ClipboardOffer {
        hash,
        raw: text.to_owned(),
        summary: cookie_summary(text),
        source: source.to_owned(),
    })
}

pub fn offer_line(summary: &CookieSummary) -> String {
    format!("Cookie export on the clipboard: {}", summary.count_domain())
}

pub fn connection_banner(summary: &CookieSummary) -> String {
    format!("Connected — {}", summary.banner())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionTone {
    Accent,
    Muted,
    Warn,
}

pub fn connection_chip(
    verified: bool,
    checking: bool,
    expired: bool,
    failed: bool,
) -> (&'static str, ConnectionTone) {
    if expired {
        ("Cookie expired", ConnectionTone::Warn)
    } else if failed {
        ("Cookie refused", ConnectionTone::Warn)
    } else if verified {
        ("Connected", ConnectionTone::Accent)
    } else if checking {
        ("Checking", ConnectionTone::Muted)
    } else {
        ("Not connected", ConnectionTone::Muted)
    }
}

pub fn sheet_title(verified: bool) -> &'static str {
    if verified {
        "Connected"
    } else {
        "Connect YouTube Music"
    }
}

pub fn scan_report(found: bool) -> String {
    let searched = "looked in Desktop, Downloads";
    if found {
        searched.to_owned()
    } else {
        format!("{searched}: no cookie export found")
    }
}

pub fn clock_label() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() % 86_400)
        .unwrap_or(0);
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    )
}

pub const MSG_ALREADY_SAVED: &str =
    "That cookie is already saved. Paste a fresh export only if transfers fail.";
pub const MSG_NOT_SPOTIFY: &str = "That is not a Spotify link or a cookie";
pub const MSG_TRACK_LINK: &str = "That is a track link — I queue playlists";
pub const MSG_ALBUM_LINK: &str = "That is an album link — I queue playlists";
pub const MSG_CLIPBOARD_EMPTY: &str = "Clipboard is empty";
pub const MSG_CLIPBOARD_NO_TEXT: &str = "Copy a Spotify link or a cookie export";
pub const MSG_QUEUE_HINT: &str = "Press Ctrl+V anywhere to add a Spotify playlist";
pub const MSG_LINK_HINT: &str = "Paste Spotify link";
pub const MSG_FOOTER_LEGEND: &str = "Ctrl+V adds · Enter commits · Esc closes";
pub const MSG_SPOTIFY_OFFLINE: &str = "Could not reach Spotify — will retry";
pub const MSG_COOKIE_GONE: &str = "Cookie file is gone — choose a newer cookie file";
pub const MSG_COOKIE_EXPIRED: &str = "Cookie expired — choose a newer cookie file";
pub const MSG_COOKIE_REFUSED: &str = "Cookie refused — choose a newer cookie file";
pub const MSG_COOKIE_OLDER: &str =
    "That cookie export is older than the one already saved. Export a fresh cookie from YouTube Music, then paste it again.";
pub const MSG_STALE_COOKIE_REPLACED: &str =
    "Your old cookie had expired, so I replaced it with the fresh one from the clipboard. Try your transfer again.";
pub const MSG_ALREADY_DONE: &str = "That playlist is already done";

pub fn already_queued_line(skipped: usize) -> String {
    format!("Already queued ({skipped} skipped)")
}

pub fn queued_line(count: usize) -> String {
    format!(
        "Queued {count} playlist{}",
        if count == 1 { "" } else { "s" }
    )
}

pub fn newest_cookie_line(source: &str, checked: &str) -> String {
    format!("Newest cookie from {source} · checked {checked}")
}

pub fn adopted_clipboard_line(checked: &str) -> String {
    format!("adopted from the clipboard · checked {checked}")
}

pub fn user_strings() -> Vec<String> {
    let mut out: Vec<String> = [
        MSG_ALREADY_SAVED,
        MSG_NOT_SPOTIFY,
        MSG_TRACK_LINK,
        MSG_ALBUM_LINK,
        MSG_CLIPBOARD_EMPTY,
        MSG_CLIPBOARD_NO_TEXT,
        MSG_QUEUE_HINT,
        MSG_LINK_HINT,
        MSG_FOOTER_LEGEND,
        MSG_SPOTIFY_OFFLINE,
        MSG_COOKIE_GONE,
        MSG_COOKIE_EXPIRED,
        MSG_COOKIE_REFUSED,
        MSG_COOKIE_OLDER,
        MSG_STALE_COOKIE_REPLACED,
        MSG_ALREADY_DONE,
    ]
    .iter()
    .map(|line| (*line).to_owned())
    .collect();
    out.push(already_queued_line(2));
    out.push(queued_line(1));
    out.push(newest_cookie_line("Desktop", "12:00:00"));
    out.push(adopted_clipboard_line("12:00:00"));
    out
}

#[derive(Clone, Debug)]
pub struct StyleChoice {
    pub fill: Color,
    pub ink: Color,
    pub label: String,
}

pub fn privacy_choice(selected: bool, privacy: Privacy, accent: [u8; 3]) -> StyleChoice {
    let name = privacy.label();
    if selected {
        StyleChoice {
            fill: Color::srgb_u8(accent[0], accent[1], accent[2]),
            ink: Color::srgb_u8(0x10, 0x11, 0x14),
            label: format!("✓ {name}"),
        }
    } else {
        StyleChoice {
            fill: Color::srgb_u8(0x1C, 0x1F, 0x24),
            ink: Color::srgb_u8(0xE9, 0xEA, 0xEC),
            label: name.to_owned(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct CookieCandidate {
    pub source: String,
    pub raw: String,
    pub mtime: i64,
    pub expires_at: i64,
}

pub fn newest_cookie(candidates: &[CookieCandidate]) -> Option<&CookieCandidate> {
    candidates
        .iter()
        .filter(|candidate| is_cookie_export(&candidate.raw))
        .filter(|candidate| candidate.expires_at == 0 || candidate.expires_at > now_secs())
        .max_by_key(|candidate| candidate.mtime)
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Outcome, Track};

    fn counts() -> Counts {
        Counts {
            added: 100,
            matched: 20,
            skipped: 7,
            duplicate: 3,
            refused: 2,
            not_sent: 1,
            unverified: 4,
        }
    }

    #[test]
    fn elapsed_label_scales_seconds_minutes_and_hours() {
        assert_eq!(elapsed_label(Duration::from_secs(0)), "0s");
        assert_eq!(elapsed_label(Duration::from_secs(59)), "59s");
        assert_eq!(elapsed_label(Duration::from_secs(60)), "1m 00s");
        assert_eq!(elapsed_label(Duration::from_secs(3_661)), "1h 01m 01s");
    }

    #[test]
    fn result_counts_come_from_rows_not_the_live_view() {
        let rows = vec![
            Row {
                outcome: Outcome::Added,
                ..Row::default()
            },
            Row {
                outcome: Outcome::Skipped,
                ..Row::default()
            },
            Row {
                outcome: Outcome::Refused,
                ..Row::default()
            },
            Row {
                outcome: Outcome::NotSent,
                ..Row::default()
            },
            Row {
                outcome: Outcome::Unverified,
                ..Row::default()
            },
        ];
        assert_eq!(filter_counts_of(&rows), (1, 1, 3));
    }

    #[test]
    fn preview_footer_counts_rows_not_playlists() {
        fn item(total: usize, preview_tracks: Vec<(String, String)>) -> QueueItem {
            QueueItem {
                url: String::new(),
                id: String::new(),
                name: String::new(),
                cover: None,
                total,
                status: QueueStatus::Queued,
                summary: String::new(),
                attention: 0,
                ready: false,
                resumable: false,
                preview_tracks,
            }
        }
        assert_eq!(preview_footer_counts(&[]), (0, 0));
        let previewed = item(
            50,
            (0..50)
                .map(|i| (format!("Song {i}"), "Artist".to_owned()))
                .collect(),
        );
        assert_eq!(preview_footer_counts(&[previewed]), (0, 50));
        assert_eq!(preview_footer_counts(&[item(12, Vec::new())]), (0, 12));
        let second = item(3, vec![("Only".to_owned(), "One".to_owned())]);
        assert_eq!(
            preview_footer_counts(&[item(12, Vec::new()), second]),
            (0, 13)
        );
    }

    #[test]
    fn filter_counts_cover_every_outcome_without_double_counting() {
        let c = counts();
        assert_eq!(filter_counts(&c, 137), [137, 100, 20, 7, 3, 7]);
        assert_eq!(Filter::new(5).label(), "Attention");
        assert!(Filter(5).matches(&Outcome::Refused));
        assert!(Filter(5).matches(&Outcome::NotSent));
        assert!(Filter(5).matches(&Outcome::Unverified));
        assert!(!Filter(5).matches(&Outcome::Skipped));
        assert!(Filter(0).matches(&Outcome::Pending));
        assert!(Filter::new(99).label() == "Attention");
    }

    #[test]
    fn progress_and_title_format_use_grouped_numbers() {
        assert_eq!(group_digits(5000), "5 000");
        assert_eq!(group_digits(0), "0");
        assert_eq!(format_progress(1234, 5000), "1 234 of 5 000, 24%");
        assert_eq!(format_progress(5000, 5000), "5 000 of 5 000, 100%");
        assert_eq!(format_progress(0, 0), "0 of 0, 0%");
        assert_eq!(format_progress(9, 0), "0 of 0, 0%");
        assert_eq!(
            format_window_title("  Mixtape  ", 5000),
            "sp2yt - Mixtape, 5 000"
        );
        assert_eq!(format_window_title("", 0), "sp2yt");
    }

    #[test]
    fn state_pill_tells_terminal_truth() {
        let mut view = RunView::default();
        assert_eq!(state_tone(&view, false), Tone::Waiting);
        assert_eq!(state_label(&view, false), "idle");
        view.live = true;
        view.phase = "adding".to_owned();
        view.done = 12;
        view.total = 100;
        assert_eq!(state_tone(&view, false), Tone::Waiting);
        assert_eq!(state_label(&view, false), "adding, 12 of 100");
        view.live = false;
        view.summary = "added 100 of 100".to_owned();
        assert_eq!(state_tone(&view, false), Tone::Proved);
        assert_eq!(state_label(&view, false), "added 100 of 100");
        view.error = Some("cookie expired".to_owned());
        assert_eq!(state_tone(&view, false), Tone::Failed);
        assert_eq!(state_label(&view, false), "Stopped, cookie expired");
        assert_eq!(state_tone(&view, true), Tone::Failed);
        view.error = None;
        view.summary.clear();
        assert_eq!(state_tone(&view, true), Tone::Waiting);
    }

    #[test]
    fn paste_handoff_accepts_file_text_and_header_value() {
        let file = "# Netscape HTTP Cookie File
.youtube.com	TRUE	/	TRUE	0	SID	abc
";
        assert_eq!(cookie_payload(file), file.trim_end());
        assert!(is_netscape_file(file));
        assert_eq!(
            cookie_payload("  Cookie: SID=abc; HSID=def  "),
            "SID=abc; HSID=def"
        );
        assert_eq!(cookie_payload(" SID=abc; HSID=def "), "SID=abc; HSID=def");
        assert_eq!(cookie_payload("   "), "");
        assert!(!is_netscape_file("SID=abc"));
    }

    #[test]
    fn long_labels_are_ellipsized() {
        assert_eq!(truncate("ABCDE", 5), "ABCDE");
        assert_eq!(truncate("ABCDEFGH", 5), "ABCD…");
        assert_eq!(truncate("YouTube Music", 8), "YouTube…");
    }

    #[test]
    fn window_size_restore_uses_design_size_without_a_drag() {
        assert_eq!(
            window_size_for(1107, 844, false, None),
            crate::ui::DEFAULT_SIZE
        );
        assert_eq!(window_size_for(1107, 844, true, None), (1107, 844));
        assert_eq!(
            window_size_for(100, 100, true, Some((1920, 1080))),
            crate::ui::MIN_SIZE
        );
        assert_eq!(
            window_size_for(3000, 2000, true, Some((1920, 1080))),
            (1920, 1080)
        );
    }

    #[test]
    fn window_resize_needs_more_than_four_px() {
        assert!(!window_size_differs((1024, 720), (1028, 724)));
        assert!(window_size_differs((1024, 720), (1029, 720)));
        assert!(window_size_differs((1024, 720), (1024, 725)));
    }

    #[test]
    fn restored_custom_size_survives_tracking_without_resize() {
        let restored = (1400, 900);
        assert_eq!(
            track_window_size(restored, restored, true, restored),
            (true, restored)
        );
        assert_eq!(
            track_window_size(restored, (1402, 898), true, restored),
            (true, restored)
        );
        assert_eq!(
            track_window_size(restored, (1600, 900), true, restored),
            (true, (1600, 900))
        );
        assert_eq!(
            track_window_size((1024, 720), (1024, 720), false, (1024, 720)),
            (false, (1024, 720))
        );
    }

    #[test]
    fn detected_cookie_expiry_is_labeled_without_a_value() {
        assert_eq!(expiry_label(0, 1_700_000_000), "expiry unknown");
        assert_eq!(expiry_label(1_700_000_000, 1_700_000_000), "expired");
        assert_eq!(
            expiry_label(1_700_000_000 + 3 * 86_400, 1_700_000_000),
            "expires in 3 d"
        );
    }

    #[test]
    fn five_thousand_rows_render_one_visible_page() {
        let range = 4980..5020;
        assert_eq!(window_bounds(&range, 5000), Some(4980..5000));
        assert_eq!(window_bounds(&(0..40), 5000), Some(0..40));
        assert_eq!(window_bounds(&(2500..2540), 5000), Some(2500..2540));
        assert_eq!(window_bounds(&(5000..5040), 5000), None);
        let visible = window_bounds(&range, 5000).unwrap();
        assert_eq!(visible.len(), 20);
        assert_eq!(visible.end - visible.start, 20);
        assert_eq!(window_bounds(&(10..10), 5000), None);
    }

    #[test]
    fn keyboard_mapping_table() {
        let none = Mods::NONE;
        let alt = Mods::ALT;
        let ctrl = Mods::CMD;
        let text = |s: &str| Key::Text(s.to_owned());
        assert_eq!(map_key(&text("j"), none, false), Some(KeyAction::ScrollDown));
        assert_eq!(map_key(&text("k"), none, false), Some(KeyAction::ScrollUp));
        assert_eq!(
            map_key(&Key::Down, none, false),
            Some(KeyAction::SelectDown)
        );
        assert_eq!(map_key(&Key::Up, none, false), Some(KeyAction::SelectUp));
        assert_eq!(
            map_key(&Key::Delete, none, false),
            Some(KeyAction::Delete)
        );
        for (digit, index) in [("1", 0), ("2", 1), ("3", 2), ("4", 3), ("5", 4), ("6", 5)] {
            assert_eq!(
                map_key(&text(digit), alt, false),
                Some(KeyAction::Filter(index))
            );
        }
        assert_eq!(map_key(&text("/"), none, false), Some(KeyAction::FocusLink));
        assert_eq!(map_key(&Key::Enter, ctrl, false), Some(KeyAction::Start));
        assert_eq!(map_key(&Key::Enter, ctrl, true), Some(KeyAction::Start));
        assert_eq!(map_key(&Key::Escape, none, false), Some(KeyAction::Cancel));
        assert_eq!(map_key(&Key::Escape, none, true), Some(KeyAction::Cancel));
        assert_eq!(map_key(&text("j"), none, true), None);
        assert_eq!(map_key(&text("/"), none, true), None);
        assert_eq!(map_key(&Key::Enter, none, false), Some(KeyAction::Start));
        assert_eq!(map_key(&Key::Enter, none, true), None);
        assert_eq!(map_key(&text("j"), alt, false), None);
        assert_eq!(map_key(&text("7"), alt, false), None);
        assert_eq!(map_key(&text("k"), ctrl, false), None);
    }

    #[test]
    fn failure_lines_are_paste_ready() {
        let row = Row {
            index: 11,
            track: Track {
                title: "Song".to_owned(),
                artist: "Artist".to_owned(),
                ..Default::default()
            },
            outcome: Outcome::Skipped,
            video_id: None,
            reason: "no confident match".to_owned(),
        };
        assert_eq!(
            format_failure_row(&row),
            "12. Song — Artist — no confident match"
        );
        let bare = Row {
            index: 0,
            outcome: Outcome::Refused,
            ..Default::default()
        };
        assert_eq!(
            format_failure_row(&bare),
            "1. untitled — unknown artist — refused"
        );
    }

    #[test]
    fn playlist_ids_are_extracted_from_both_link_forms() {
        let id = "37i9dQZF1DXcBWIGoYBM5M";
        assert_eq!(
            parse_spotify_id(&format!("https://open.spotify.com/playlist/{id}?si=abc")).as_deref(),
            Some(id)
        );
        assert_eq!(
            parse_spotify_id(&format!("spotify:playlist:{id}")).as_deref(),
            Some(id)
        );
        assert_eq!(
            parse_spotify_id("https://youtube.com/playlist?list=x"),
            None
        );
        assert_eq!(
            parse_spotify_id("https://open.spotify.com/playlist/short"),
            None
        );
    }

    #[test]
    fn glued_playlist_urls_yield_two_ids() {
        let pasted = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5Mhttps://open.spotify.com/playlist/1ctCML7ECg03c0UlvTb0qs?si=abc123";
        let mut queue = Vec::new();
        let ids: Vec<String> = paste_tokens(pasted)
            .iter()
            .filter_map(|token| match classify_spotify(token) {
                SpotifyLink::Playlist(id) => {
                    enqueue(&mut queue, token, "x", 0).expect("glued link queues");
                    Some(id)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            ids,
            vec![
                "37i9dQZF1DXcBWIGoYBM5M".to_owned(),
                "1ctCML7ECg03c0UlvTb0qs".to_owned()
            ]
        );
        assert_eq!(
            queue
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ids.iter().map(String::as_str).collect::<Vec<_>>()
        );
    }

    #[test]
    fn several_paste_separators_yield_every_id_in_order() {
        let first = "37i9dQZF1DXcBWIGoYBM5M";
        let second = "1ctCML7ECg03c0UlvTb0qs";
        let third = "37i9dQZF1DXcBWIGoYBM5N";
        let pasted = format!(
            "https://open.spotify.com/playlist/{first}https://open.spotify.com/playlist/{second}?si=1\nhttps://open.spotify.com/playlist/{third}, https://open.spotify.com/playlist/{first}?si=2"
        );
        let mut queue = Vec::new();
        let mut ids = Vec::new();
        for token in paste_tokens(&pasted) {
            let Some(id) = parse_spotify_id(&token) else {
                continue;
            };
            if enqueue(&mut queue, &token, "x", 0).is_ok() {
                ids.push(id);
            }
        }
        assert_eq!(
            ids,
            vec![first.to_owned(), second.to_owned(), third.to_owned()]
        );
    }

    #[test]
    fn one_url_with_share_query_pastes_once() {
        let link = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc123";
        let tokens = paste_tokens(&format!("{link} {link}"));
        assert_eq!(tokens, vec![link.to_owned(), link.to_owned()]);
        let mut queue = Vec::new();
        let added = tokens
            .iter()
            .filter(|token| enqueue(&mut queue, token, "x", 0).is_ok())
            .count();
        assert_eq!(added, 1);
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].id, "37i9dQZF1DXcBWIGoYBM5M");
    }

    #[test]
    fn other_link_kinds_keep_their_explanations() {
        let id = "37i9dQZF1DXcBWIGoYBM5M";
        assert_eq!(
            classify_spotify(&format!("https://open.spotify.com/album/{id}")),
            SpotifyLink::Album
        );
        assert_eq!(
            classify_spotify(&format!("https://open.spotify.com/track/{id}")),
            SpotifyLink::Track
        );
        assert_eq!(classify_spotify("just some words"), SpotifyLink::Other);
        let (cookie, rest) = split_cookie_and_text(&format!(
            "Cookie: SAPISID=abc; domain=youtube.com\nhttps://open.spotify.com/playlist/{id}"
        ));
        assert!(
            cookie.is_some(),
            "cookie paste must still classify as a cookie"
        );
        assert_eq!(parse_spotify_id(&rest).as_deref(), Some(id));
    }

    #[test]
    fn queue_add_remove_and_dedupe() {
        let mut queue = Vec::new();
        let first = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M";
        let second = "spotify:playlist:37i9dQZF1DXcBWIGoYBM5N";
        assert_eq!(enqueue(&mut queue, first, "Today", 100), Ok(0));
        assert_eq!(enqueue(&mut queue, second, "Other", 20), Ok(1));
        assert_eq!(
            enqueue(&mut queue, first, "Again", 100),
            Err("Already queued")
        );
        assert_eq!(
            enqueue(&mut queue, "not a link", "Bad", 0),
            Err("Paste a public Spotify playlist link")
        );
        assert_eq!(queue.len(), 2);
        assert!(remove_at(&mut queue, 0));
        assert_eq!(queue[0].name, "Other");
        assert!(!remove_at(&mut queue, 9));
        assert_eq!(move_selection(Some(0), 2, -1), Some(0));
        assert_eq!(move_selection(Some(0), 2, 1), Some(1));
        assert_eq!(move_selection(Some(1), 2, 1), Some(1));
        assert_eq!(move_selection(None, 0, 1), None);
    }

    #[test]
    fn status_chips_carry_only_the_protocol_tones() {
        assert_eq!(QueueStatus::Done.chip(), ("Done", ChipTone::Green));
        assert_eq!(
            QueueStatus::Attention.chip(),
            ("Attention", ChipTone::Amber)
        );
        assert_eq!(
            QueueStatus::Searching.chip(),
            ("Attention", ChipTone::Amber)
        );
        assert_eq!(QueueStatus::Failed.chip(), ("Failed", ChipTone::Red));
        assert_eq!(QueueStatus::Queued.chip(), ("Queued", ChipTone::Neutral));
        assert_eq!(
            QueueStatus::Cancelled.chip(),
            ("Cancelled, resumable", ChipTone::Neutral)
        );
    }

    #[test]
    fn sequential_advance_picks_only_queued_items() {
        let mut queue = Vec::new();
        for suffix in ["M", "N", "P"] {
            enqueue(
                &mut queue,
                &format!("spotify:playlist:37i9dQZF1DXcBWIGoYBM5{suffix}"),
                "x",
                1,
            )
            .unwrap();
        }
        assert_eq!(next_queued(&queue), Some(0));
        queue[0].status = QueueStatus::Done;
        assert_eq!(next_queued(&queue), Some(1));
        queue[1].status = QueueStatus::Failed;
        assert_eq!(next_queued(&queue), Some(2));
        queue[2].status = QueueStatus::Cancelled;
        assert_eq!(next_queued(&queue), None);
    }

    #[test]
    fn persistence_roundtrip_restores_queue_without_fake_results() {
        let mut queue = Vec::new();
        enqueue(
            &mut queue,
            "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M",
            "Today",
            100,
        )
        .unwrap();
        queue[0].status = QueueStatus::Done;
        queue[0].summary = "added 100 of 100".to_owned();
        queue[0].attention = 3;
        let saved = Persisted {
            version: PERSIST_VERSION,
            queue: queue.clone(),
            advanced: true,
            width: 900,
            height: 800,
            window_custom: true,
            seen: true,
        };
        let loaded = persistence_roundtrip(&saved).unwrap();
        assert_eq!(loaded, saved);
        let restored = restore(&loaded);
        assert_eq!(restored.queue[0].status, QueueStatus::Done);
        assert!(restored.queue[0].summary.is_empty());
        assert_eq!(restored.queue[0].attention, 0);
        assert!(restored.advanced);
        assert_eq!((restored.width, restored.height), (900, 800));
        assert!(restored.window_custom);
    }

    #[test]
    fn live_strip_math_reports_phase_counts_and_progress() {
        let mut view = RunView::default();
        view.live = true;
        view.phase = "reading playlist".to_owned();
        assert_eq!(live_phase(&view), "reading");
        assert_eq!(status_from_view(&view), QueueStatus::Reading);
        view.phase = "searching".to_owned();
        view.done = 42;
        view.total = 100;
        assert_eq!(live_phase(&view), "searching 42%");
        assert_eq!(percent(view.done, view.total), 42);
        assert_eq!(status_from_view(&view), QueueStatus::Searching);
        view.phase = "adding".to_owned();
        view.counts.added = 61;
        view.counts.skipped = 4;
        view.counts.unverified = 2;
        assert_eq!(live_phase(&view), "adding 42%");
        assert_eq!(live_counts(&view), (61, 4, 2));
        assert_eq!(status_from_view(&view), QueueStatus::Adding);
        view.live = false;
        view.summary = "added 100 of 100".to_owned();
        assert_eq!(status_from_view(&view), QueueStatus::Attention);
        view.counts.unverified = 0;
        assert_eq!(status_from_view(&view), QueueStatus::Done);
        view.error = Some("cookie expired".to_owned());
        assert_eq!(status_from_view(&view), QueueStatus::Failed);
    }

    #[test]
    fn accent_extraction_boosts_saturation_and_clamps_lightness() {
        let rgb = accent_from_pixels(&[40, 60, 80, 255], 1, 1);
        assert!(rgb[2] > rgb[0]);
        assert!(rgb[0] >= 60 && rgb[0] <= 190);
        let dark = accent_from_pixels(&[0, 0, 0, 255], 1, 1);
        assert_eq!(dark, [0xD8, 0xB2, 0x6A]);
        let bright = accent_from_pixels(&[255, 255, 255, 255], 1, 1);
        assert_eq!(bright, [0xD8, 0xB2, 0x6A]);
    }

    #[test]
    fn accent_lerp_is_bounded_and_time_driven() {
        assert_eq!(lerp_t(0, 300), 0.0);
        assert_eq!(lerp_t(150, 300), 0.5);
        assert_eq!(lerp_t(900, 300), 1.0);
        assert_eq!(lerp_rgb([0, 0, 0], [100, 200, 50], 0.0), [0, 0, 0]);
        assert_eq!(lerp_rgb([0, 0, 0], [100, 200, 50], 1.0), [100, 200, 50]);
        assert_eq!(lerp_rgb([0, 0, 0], [100, 200, 50], 0.5), [50, 100, 25]);
    }

    #[test]
    fn outcome_glyphs_are_single_characters() {
        assert_eq!(outcome_glyph(&Outcome::Added), "✓");
        assert_eq!(outcome_glyph(&Outcome::Duplicate), "=");
        assert_eq!(outcome_glyph(&Outcome::Refused), "×");
        assert_eq!(outcome_glyph(&Outcome::Unverified), "!");
        assert_eq!(outcome_glyph(&Outcome::Searching), "…");
    }

    #[test]
    fn smart_paste_routes_cookie_text() {
        assert!(is_cookie_paste("SAPISID=abc; SID=xyz"));
        assert!(is_cookie_paste(
            "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/"
        ));
        assert!(is_cookie_paste("Cookie: SAPISID=abc"));
        assert!(!is_cookie_paste(
            "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"
        ));
        assert!(!is_cookie_paste("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M"));
    }

    #[test]
    fn prefetch_target_is_one_ahead_and_never_past_queue() {
        let mut queue = Vec::new();
        for suffix in ["M", "N", "P"] {
            enqueue(
                &mut queue,
                &format!("spotify:playlist:37i9dQZF1DXcBWIGoYBM5{suffix}"),
                "x",
                1,
            )
            .unwrap();
        }
        assert_eq!(prefetch_target(&queue, Some(0)), Some(1));
        queue[1].ready = true;
        assert_eq!(prefetch_target(&queue, Some(0)), Some(2));
        assert_eq!(prefetch_target(&queue, Some(2)), None);
        assert_eq!(prefetch_target(&queue, None), None);
    }

    #[test]
    fn interrupts_restore_as_resumable_never_done() {
        assert_eq!(
            restore_status(QueueStatus::Reading),
            (QueueStatus::Interrupted, true)
        );
        assert_eq!(
            restore_status(QueueStatus::Searching),
            (QueueStatus::Interrupted, true)
        );
        assert_eq!(
            restore_status(QueueStatus::Adding),
            (QueueStatus::Interrupted, true)
        );
        assert_eq!(
            restore_status(QueueStatus::Cancelled),
            (QueueStatus::Cancelled, true)
        );
        assert_eq!(
            restore_status(QueueStatus::Done),
            (QueueStatus::Done, false)
        );
        assert_eq!(
            restore_status(QueueStatus::Failed),
            (QueueStatus::Failed, false)
        );
    }

    #[test]
    fn error_kinds_map_to_sentences_with_an_action() {
        let kinds = [
            ErrKind::Auth,
            ErrKind::Throttle,
            ErrKind::Transient,
            ErrKind::Parse,
            ErrKind::Source,
            ErrKind::User,
            ErrKind::Write,
            ErrKind::Unknown,
        ];
        for kind in kinds {
            let sentence = error_sentence(kind, "upstream said no");
            assert!(sentence.contains(','), "{:?}: {}", kind, sentence);
            assert!(sentence.ends_with('.'), "{:?}: {}", kind, sentence);
            assert!(!sentence.contains("AppError"), "{}", sentence);
        }
        assert!(error_sentence(ErrKind::Auth, "cookie expired").contains("newer cookie"));
        assert!(error_sentence(ErrKind::Source, "page short").contains("public"));
        let cookie_sentence = error_sentence(
            ErrKind::Auth,
            "cookie rejected: no login cookie for this site; found 2 cookies",
        );
        assert!(
            cookie_sentence.contains("Choose a newer cookie export."),
            "{cookie_sentence}"
        );
        assert!(
            !cookie_sentence.contains("Fix the link"),
            "cookie errors must not carry link guidance: {cookie_sentence}"
        );
        let link_sentence =
            error_sentence(ErrKind::User, "That is not a Spotify playlist link");
        assert!(
            link_sentence.contains("Fix the link and try again."),
            "{link_sentence}"
        );
        assert!(
            !link_sentence.contains("newer cookie"),
            "link errors must not carry cookie guidance: {link_sentence}"
        );
        assert_eq!(
            classify_run_error("add answered HTTP 429 — not resending"),
            ErrKind::Throttle
        );
        assert_eq!(
            classify_run_error("cookie check failed: HTTP 401"),
            ErrKind::Auth
        );
        assert_eq!(classify_run_error("something else broke"), ErrKind::Unknown);
        let skipped = Row {
            index: 0,
            outcome: Outcome::Skipped,
            reason: "no confident match (title only - artist not identified) for: Song".to_owned(),
            ..Default::default()
        };
        assert_eq!(short_failure_label(&skipped), "no confident match");
        let added = Row {
            index: 0,
            outcome: Outcome::Added,
            reason: "no confident match (title only)".to_owned(),
            ..Default::default()
        };
        assert_eq!(short_failure_label(&added), "");
    }

    #[test]
    fn guard_rails_matrix() {
        assert!(!can_remove(0, Some(0)));
        assert!(can_remove(1, Some(0)));
        assert!(can_remove(0, None));
        assert!(!can_transfer(false, 1, false));
        assert!(!can_transfer(true, 0, false));
        assert!(!can_transfer(true, 1, true));
        assert!(can_transfer(true, 1, false));
    }

    #[test]
    fn only_one_hint_is_shown_in_priority_order() {
        assert_eq!(
            hint_for(false, true, 3, Some((812, 2500)), None).as_deref(),
            Some("Connect YouTube Music to transfer")
        );
        assert_eq!(
            hint_for(true, true, 3, Some((812, 2500)), None).as_deref(),
            Some(MSG_QUEUE_HINT)
        );
        assert_eq!(
            hint_for(true, false, 3, Some((812, 2500)), None).as_deref(),
            Some("3 tracks need a look - open details")
        );
        assert_eq!(
            hint_for(true, false, 0, Some((812, 2500)), None).as_deref(),
            Some("resumed 812 of 2 500")
        );
        assert_eq!(hint_for(true, false, 0, None, None), None);
    }

    #[test]
    fn finish_claim_needs_terminal_rows_and_complete_proofs() {
        let proven = [RunProof {
            complete: true,
            matched: 47,
            needs: 0,
        }];
        assert_eq!(
            finish_hint(true, &proven, 47, 47, false),
            Some(FinishHint {
                text: "Finished · 47 of 47 added".to_owned(),
                tone: FinishTone::Done,
            })
        );

        let unproven = [RunProof {
            complete: false,
            matched: 34,
            needs: 13,
        }];
        assert_eq!(
            finish_hint(true, &unproven, 47, 47, false),
            Some(FinishHint {
                text: "Finished · 34 matched · 13 need a look".to_owned(),
                tone: FinishTone::Attention,
            })
        );
        assert_eq!(finish_hint(false, &proven, 47, 47, false), None);
        assert_eq!(finish_hint(true, &[], 47, 47, false), None);
        assert_eq!(finish_hint(true, &proven, 46, 47, false), None);
        assert!(!terminal_status(QueueStatus::Queued));
        assert!(terminal_status(QueueStatus::Done));
    }

    #[test]
    fn attention_hint_keeps_attention_tone_without_a_finish_proof() {
        assert_eq!(hint_tone(None, 3), HintTone::Attention);
        assert_eq!(hint_tone(None, 0), HintTone::Muted);
        let done = FinishHint {
            text: String::new(),
            tone: FinishTone::Done,
        };
        assert_eq!(hint_tone(Some(&done), 3), HintTone::Done);
        let unsure = FinishHint {
            text: String::new(),
            tone: FinishTone::Attention,
        };
        assert_eq!(hint_tone(Some(&unsure), 0), HintTone::Attention);
    }

    #[test]
    fn finish_claim_refuses_a_stale_proof_after_a_fatal_error() {
        let stale_complete = [RunProof {
            complete: true,
            matched: 47,
            needs: 0,
        }];
        assert_eq!(
            finish_hint(true, &stale_complete, 47, 47, true),
            None,
            "a fatal rerun must not inherit an earlier complete record"
        );
        assert_eq!(
            finish_hint(true, &stale_complete, 47, 47, false),
            Some(FinishHint {
                text: "Finished · 47 of 47 added".to_owned(),
                tone: FinishTone::Done,
            })
        );
    }

    #[test]
    fn finished_hint_wins_over_attention() {
        let done = FinishHint {
            text: "Finished · 47 of 47 added".to_owned(),
            tone: FinishTone::Done,
        };
        assert_eq!(
            hint_for(true, false, 13, None, Some(done)).as_deref(),
            Some("Finished · 47 of 47 added")
        );
        let unsure = FinishHint {
            text: "Finished · 34 matched · 13 need a look".to_owned(),
            tone: FinishTone::Attention,
        };
        assert_eq!(
            hint_for(true, false, 13, None, Some(unsure)).as_deref(),
            Some("Finished · 34 matched · 13 need a look")
        );
    }

    #[test]
    fn elision_is_measured_not_counted() {
        let wide = |piece: &str| piece.chars().count() as f32 * 10.0;
        assert_eq!(elide_to_width("WWWWWWWWWW", 95.0, "…", wide), "WWWWWWWW…");
        assert_eq!(elide_to_width("WW", 100.0, "…", wide), "WW");
        assert_eq!(elide_to_width("WWWWWWWWWW", 15.0, "…", wide), "…");
    }

    #[test]
    fn clear_queue_decision_matrix() {
        use ClearQueue::*;
        assert_eq!(clear_queue_decision(true, false, false), Disabled);
        assert_eq!(clear_queue_decision(true, true, true), Disabled);
        assert_eq!(clear_queue_decision(false, true, false), Confirm);
        assert_eq!(clear_queue_decision(false, true, true), Clear);
        assert_eq!(clear_queue_decision(false, false, false), Clear);
    }

    #[test]
    fn cover_guard_needs_a_url_and_a_texture() {
        assert!(!cover_is_ready(None, true));
        assert!(!cover_is_ready(Some("  "), true));
        assert!(!cover_is_ready(Some("https://x/y"), false));
        assert!(cover_is_ready(Some("https://x/y"), true));
        assert_eq!(cover_initial(""), '♪');
        assert_eq!(cover_initial("Kept"), 'K');
    }
}
