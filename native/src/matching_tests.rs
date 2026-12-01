use crate::matching::*;
use crate::model::{Candidate, ErrKind, Track};

fn track(title: &str, artist: &str, ms: u64) -> Track {
    Track {
        title: title.to_string(),
        artist: artist.to_string(),
        album: String::new(),
        duration_ms: ms,
    }
}

fn album_track(title: &str, artist: &str, album: &str, ms: u64) -> Track {
    Track {
        title: title.to_string(),
        artist: artist.to_string(),
        album: album.to_string(),
        duration_ms: ms,
    }
}

fn cand(id: &str, title: &str, artist: &str, dur: Option<u32>) -> Candidate {
    Candidate {
        video_id: id.to_string(),
        title: title.to_string(),
        artist: artist.to_string(),
        album: String::new(),
        duration_s: dur,
    }
}

fn matched(d: Decision) -> (Candidate, f32, &'static str) {
    match d {
        Decision::Matched {
            candidate,
            score,
            label,
        } => (candidate, score, label),
        Decision::Skipped { reason, label } => panic!("expected match, got {label}: {reason}"),
    }
}

fn skipped(d: Decision) -> (String, &'static str) {
    match d {
        Decision::Skipped { reason, label } => (reason, label),
        Decision::Matched { candidate, .. } => panic!("expected skip, got {}", candidate.video_id),
    }
}

#[test]
fn fold_matches_python() {
    assert_eq!(fold("夜に駆ける (Official Video)"), "夜に駆ける");
    assert_eq!(fold("ＡＢＣ！"), "abc");
    assert_eq!(fold("夜に駆ける！"), "夜に駆ける");
    assert_eq!(fold("Lemon feat. 米津玄師"), "lemon");
    assert_eq!(fold("Yoru ni Kakeru [Remastered 2024]"), "yoru ni kakeru");
    assert_eq!(fold("Song - Slowed + Reverb"), "song");
    assert_eq!(fold("ＡＢＣ_ＤＥＦ"), "abc def");
}

#[test]
fn normalize_matches_python() {
    assert_eq!(normalize("ＡＢＣ！"), "abc");
    assert_eq!(normalize("Lemon feat. 米津玄師"), "lemon");
    assert_eq!(
        normalize("Yoru ni Kakeru [Remastered 2024]"),
        "yoru ni kakeru"
    );
    assert_eq!(normalize("Hello (Live at Wembley)"), "hello");
    assert_eq!(normalize("夜に駆ける"), "");
    assert_eq!(normalize("SPED UP  Song"), "");
    assert_eq!(normalize("Song (Sped Up)"), "song");
}

#[test]
fn script_detection_and_crossing() {
    assert!(has_cjk("夜に駆ける"));
    assert!(!has_cjk("Yoru ni Kakeru"));
    assert!(!has_latin("夜に駆ける"));
    assert!(has_latin("Yoru ni Kakeru"));
    assert!(scripts_cross("夜に駆ける", "Yoru ni Kakeru"));
    assert!(scripts_cross("Yoru ni Kakeru", "夜に駆ける"));
    assert!(!scripts_cross("夜に駆ける", "群青"));
    assert!(!scripts_cross("Lemon", "Lemon (Live)"));
}

#[test]
fn romanize_matches_python() {
    assert_eq!(romanize_ja("すし"), "sushi");
    assert_eq!(romanize_ja("がっこう"), "gakkou");
    assert_eq!(romanize_ja("きょう"), "kyou");
    assert_eq!(romanize_ja("しゃしん"), "shashin");
    assert_eq!(romanize_ja("コーヒー"), "koohii");
    assert_eq!(romanize_ja("ティー"), "tii");
    assert_eq!(romanize_ja("ヴァイオリン"), "vaiorin");
    assert_eq!(romanize_ja("ん"), "n");
    assert_eq!(romanize_ja("夜に駆ける"), "夜ni駆keru");
    assert_eq!(romanize_ja("キャッシュ"), "kyasshu");
}

#[test]
fn aligned_title_and_artist() {
    assert!(title_aligned("夜に駆ける", "YOASOBI", "YOASOBI - 夜に駆ける") >= 0.90);
    assert!(title_aligned("夜に駆ける", "YOASOBI", "Yoru ni Kakeru") >= 0.45);
    assert!(title_aligned("Yoru ni Kakeru", "YOASOBI", "夜に駆ける") >= 0.45);
    assert!(title_aligned("夜に駆ける", "YOASOBI", "群青") <= 0.40);
    assert!(title_aligned("群青", "YOASOBI", "Ultramarine") <= 0.40);
    assert_eq!(
        strip_artist_prefix("YOASOBI - 夜に駆ける", "YOASOBI"),
        "夜に駆ける"
    );
    assert_eq!(strip_artist_prefix("夜に駆ける", "YOASOBI"), "夜に駆ける");
    assert!(artist_aligned("YOASOBI", "YOASOBI • 4:21") >= 0.90);
    assert_eq!(seq_ratio("abc", "abc"), 1.0);
    assert_eq!(seq_ratio("abc", "xyz"), 0.0);
    assert!((seq_ratio(&("a".repeat(250) + "b"), &("a".repeat(250) + "c")) - 0.996).abs() < 0.001);
    assert_eq!(fold("Straße"), "strasse");
}

#[test]
fn query_variants_and_album_order() {
    assert_eq!(
        queries(&track("Yoru ni Kakeru", "YOASOBI", 0)),
        vec![
            "Yoru ni Kakeru YOASOBI",
            "Yoru ni Kakeru",
            "YOASOBI - Yoru ni Kakeru"
        ]
    );
    let kana = queries(&track("アイドル", "YOASOBI", 0));
    assert_eq!(
        &kana[..3],
        &["アイドル YOASOBI", "アイドル", "YOASOBI - アイドル"]
    );
    assert!(kana.contains(&"aidoru YOASOBI".to_string()));
    assert!(kana.contains(&"aidoru".to_string()));
    assert_eq!(kana.len(), 5);
    assert_eq!(queries(&track("夜に駆ける", "YOASOBI", 0)).len(), 3);
    let mut with_album = album_track("Neon", "Artist", "Night Drive (Deluxe)", 0);
    let plain = queries(&track("Neon", "Artist", 0));
    assert_eq!(queries(&with_album)[..3], plain[..]);
    assert_eq!(
        queries(&with_album)[3..],
        [
            "Neon Artist Night Drive (Deluxe)",
            "Neon Night Drive (Deluxe)"
        ]
    );
    with_album.title = "Neon".to_string();
    with_album.artist = "Neon".to_string();
    assert_eq!(queries(&with_album).len(), 5);
}

#[test]
fn version_signatures_and_edition_signatures() {
    let rows = [
        "Song - Slowed + Reverb",
        "Song - Super Slowed + Reverb",
        "Song - Slowed",
        "Song - Reverb",
        "Song",
    ];
    let sigs: Vec<String> = rows.iter().map(|t| sig_label(&version_sig(t))).collect();
    assert_eq!(sigs[0], "reverb+slowed");
    assert_eq!(sigs[1], "reverb+slowed+super");
    assert_eq!(sigs[2], "slowed");
    assert_eq!(sigs[3], "reverb");
    assert_eq!(sigs[4], "plain");
    let mut unique = sigs.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), rows.len());
    assert_eq!(
        sig_label(&version_sig(
            "MONTAGEM RENICHT MIX - Alternative Version Ultra Slowed"
        )),
        "alternative+slowed+ultra"
    );
    for (label, want) in [
        ("Night Drive (Deluxe Edition)", "deluxe"),
        ("Neon (Single)", "single"),
        ("Neon - EP", "ep"),
        ("Night Drive (Remastered 2011)", "remaster"),
    ] {
        let sig = edition_sig(label);
        assert_eq!(sig.len(), 1, "{}", label);
        assert!(sig.contains(want), "{}", label);
    }
    assert!(edition_sig("Night Drive").is_empty());
    assert!(edition_sig("Night Drive (Bonus Collector's Special Reissue)").contains("bonus"));
}

#[test]
fn edition_is_a_near_tie_widening_only() {
    let cands = [
        cand("ALBUMCUT001", "Neon", "Artist • Night Drive", Some(180)),
        cand(
            "DELUXECUT01",
            "Neon",
            "Artist • Night Drive (Deluxe Edition)",
            Some(180),
        ),
    ];
    let t = track("Neon", "Artist", 180000);
    let scored = scores(&t, cands.iter());
    assert!((scored[0].score - scored[1].score).abs() <= 0.05);
    let mut want_deluxe = scored.clone();
    prefer_edition(&mut want_deluxe, "Night Drive (Deluxe Edition)");
    assert_eq!(want_deluxe[0].cand.video_id, "DELUXECUT01");
    let mut want_album = scored.clone();
    prefer_edition(&mut want_album, "Night Drive");
    assert_eq!(want_album[0].cand.video_id, "ALBUMCUT001");
    let mut no_album = scored.clone();
    prefer_edition(&mut no_album, "");
    assert_eq!(no_album[0].cand.video_id, scored[0].cand.video_id);
    let refused = [
        cand("ALBUMCUT001", "Neon", "Artist • Night Drive", Some(180)),
        cand("DELUXECUT01", "Neon", "Artist • Deluxe", Some(599)),
    ];
    let mut gap = vec![
        Scored {
            cand: &refused[0],
            t: 1.0,
            a: 1.0,
            d: Some(1.0),
            score: 0.95,
        },
        Scored {
            cand: &refused[1],
            t: 1.0,
            a: 0.5,
            d: Some(0.0),
            score: 0.55,
        },
    ];
    prefer_edition(&mut gap, "Night Drive (Deluxe)");
    assert_eq!(gap[0].cand.video_id, "ALBUMCUT001");
}

#[test]
fn duration_parsing_and_scoring() {
    assert_eq!(parse_duration("3:45"), Some(225));
    assert_eq!(parse_duration("1:02:03"), Some(3723));
    assert_eq!(parse_duration("YOASOBI • 4:21"), Some(261));
    assert_eq!(parse_duration("9:59"), Some(599));
    assert_eq!(parse_duration("3:45 • extra"), Some(225));
    assert_eq!(parse_duration("4:215"), None);
    assert_eq!(parse_duration("abc"), None);
    assert_eq!(duration_score(180000, Some(180)), Some(1.0));
    assert_eq!(duration_score(180000, Some(186)), Some(0.5));
    assert_eq!(duration_score(180000, Some(201)), Some(0.0));
    assert_eq!(duration_score(0, Some(180)), None);
    assert_eq!(duration_score(180000, None), None);
}

#[test]
fn title_artist_scores_and_repeats() {
    assert_eq!(title_score("Hello", "Hello"), 1.0);
    assert!(title_score("Hello", "Hello There") >= 0.7);
    assert_eq!(title_score("Hello", "Goodbye"), 0.0);
    assert!((artist_score("DJ X, MC Y", "DJ X") - 0.5).abs() < 0.01);
    assert_eq!(artist_score("Adele", "Curator"), 0.0);
    let t = track("Neon", "Artist", 180000);
    let repeats = [
        cand("SAMEID01", "Neon", "Artist", Some(180)),
        cand("SAMEID01", "Neon", "Artist", Some(180)),
        cand("OTHERID1", "Neon", "Artist", Some(180)),
    ];
    assert_eq!(scores(&t, repeats.iter()).len(), 3);
    assert_eq!(matched(decide(&t, &repeats)).0.video_id, "SAMEID01");
}

#[test]
fn pick_best_ladder() {
    let ja = [cand(
        "JaJaMatch01",
        "夜に駆ける",
        "YOASOBI • 4:21",
        Some(261),
    )];
    let source = track("夜に駆ける", "YOASOBI", 261000);
    let (c, s, label) = matched(decide(&source, &ja));
    assert_eq!(c.video_id, "JaJaMatch01");
    assert!(s > 0.70);
    assert_eq!(label, "title+artist+duration");

    let romaji = [cand(
        "JpRomaji001",
        "Yoru ni Kakeru",
        "YOASOBI • 4:21",
        Some(261),
    )];
    assert_eq!(matched(decide(&source, &romaji)).0.video_id, "JpRomaji001");
    let latin = track("Yoru ni Kakeru", "YOASOBI", 261000);
    assert_eq!(matched(decide(&latin, &ja)).0.video_id, "JaJaMatch01");

    let (reason, label) = skipped(decide(
        &source,
        &[cand("OtherSong1", "群青", "YOASOBI • 4:08", Some(248))],
    ));
    assert!(reason.contains("no confident match"));
    assert_eq!(label, "low confidence");

    let (reason, label) = skipped(decide(
        &track("Song", "Artist", 180000),
        &[cand("Slowed00001", "Song - Slowed", "Artist", Some(280))],
    ));
    assert!(reason.contains("versions found"));
    assert_eq!(label, "only versioned");

    let (reason, label) = skipped(decide(
        &track("Song - Slowed", "Artist", 180000),
        &[cand("Plain0001", "Song", "Artist", Some(180))],
    ));
    assert!(reason.contains("version mismatch"));
    assert_eq!(label, "version mismatch");

    let (reason, label) = skipped(decide(
        &track("群青", "YOASOBI", 261000),
        &[cand("BestGuess01", "Ultramarine", "YOASOBI", None)],
    ));
    assert!(reason.contains("not identified"));
    assert!(reason.contains("rank-1 fallback is refused"));
    assert_eq!(label, "cross-script");

    let near = [
        cand("LatinNearA1", "Hello There", "Adele", None),
        cand("LatinNearB1", "Hello Again", "Adele", None),
    ];
    let (_, label) = skipped(decide(&track("Hello", "Adele", 0), &near));
    assert_eq!(label, "low confidence");
}

#[test]
fn title_only_is_not_a_match() {
    let title = "Automotivo da Sequência Intercelestial 5.0 Slowed";
    let source = track(title, "DJ X", 0);
    let (reason, label) = skipped(decide(
        &source,
        &[cand("Curator0001", title, "Some Curator", None)],
    ));
    assert_eq!(label, "title only");
    assert!(reason.contains("title only"));
    assert!(reason.contains("similarity"));
    assert!(!reason.to_lowercase().contains("probab"));

    assert_eq!(
        matched(decide(
            &track(title, "DJ X, MC Y", 0),
            &[cand("MultiArtist", title, "DJ X", None)]
        ))
        .0
        .video_id,
        "MultiArtist"
    );
    assert_eq!(
        matched(decide(
            &source,
            &[cand("RealArtist1", title, "DJ X • Topic", None)]
        ))
        .0
        .video_id,
        "RealArtist1"
    );
    let (_, label) = skipped(decide(
        &track("Hello", "Adele", 295000),
        &[cand("DurOnly0001", "Hello", "Curator", Some(295))],
    ));
    assert_eq!(label, "low confidence");
}

#[test]
fn album_word_in_title_does_not_steal_the_match() {
    let source = Track {
        title: "Neon".to_string(),
        artist: "Artist".to_string(),
        album: "Night Drive (Deluxe)".to_string(),
        duration_ms: 180000,
    };
    let cands = [
        cand("AlbumSteal1", "Night Drive (Deluxe)", "Artist", Some(180)),
        cand("RightCut01", "Neon", "Artist", Some(180)),
    ];
    assert_eq!(matched(decide(&source, &cands)).0.video_id, "RightCut01");
    assert!(queries(&source)
        .iter()
        .any(|q| q.contains("Night Drive (Deluxe)")));
}

#[test]
fn wrong_artist_and_wrong_duration_are_refused() {
    let source = track("Neon", "Artist", 180000);
    let (_, label) = skipped(decide(
        &source,
        &[cand("WrongArtist1", "Neon", "Someone Else", None)],
    ));
    assert_eq!(label, "title only");
    let (_, label) = skipped(decide(
        &source,
        &[cand("WrongArtist2", "Neon", "Someone Else", Some(200))],
    ));
    assert_eq!(label, "title only");
    let two_wrong = [
        cand("WrongArtist3", "Neon", "Someone Else", Some(186)),
        cand("WrongArtist4", "Neon", "Another Person", Some(186)),
    ];
    let (_, label) = skipped(decide(&source, &two_wrong));
    assert_eq!(label, "low confidence");
    let hello = track("Hello", "Adele", 180000);
    assert_eq!(duration_score(180000, Some(599)), Some(0.0));
    let (_, label) = skipped(decide(
        &hello,
        &[cand("BadDur0001", "Hello", "Curator", Some(599))],
    ));
    assert_eq!(label, "title only");
    assert_eq!(
        matched(decide(
            &hello,
            &[cand("GoodArtist1", "Hello", "Adele", Some(599))]
        ))
        .0
        .video_id,
        "GoodArtist1"
    );
}

#[test]
fn version_and_artist_variants_never_copy() {
    let source = track("Neon", "Artist", 180000);
    for (tag, id) in [
        ("karaoke", "Karaoke001"),
        ("instrumental", "Instrum01"),
        ("acoustic", "Acoustic01"),
        ("extended", "Extended01"),
        ("demo", "Demo00001"),
        ("cover", "Cover00001"),
        ("live", "Live000001"),
        ("remix", "Remix00001"),
    ] {
        let title = format!("Neon ({tag})");
        let (reason, label) = skipped(decide(&source, &[cand(id, &title, "Artist", Some(180))]));
        assert!(
            reason.contains("no confident match"),
            "{tag}: {reason} ({label})"
        );
    }

    let explicit = track("Neon (Explicit)", "Artist", 180000);
    let (_, label) = skipped(decide(
        &explicit,
        &[cand("Clean0001", "Neon (Clean)", "Artist", Some(180))],
    ));
    assert_eq!(label, "version mismatch");
    let (_, label) = skipped(decide(
        &source,
        &[cand("Explicit01", "Neon (Explicit)", "Artist", Some(180))],
    ));
    assert_eq!(label, "only versioned");

    let featuring = track("Neon (feat. Guest A)", "Artist", 180000);
    let (_, label) = skipped(decide(
        &featuring,
        &[cand("FtGuest001", "Neon ft. Guest B", "Artist", Some(180))],
    ));
    assert_eq!(label, "version mismatch");
    assert_eq!(
        matched(decide(
            &featuring,
            &[cand("FtSame001", "Neon ft. Guest A", "Artist", Some(180))],
        ))
        .0
        .video_id,
        "FtSame001"
    );

    let (reason, label) = skipped(decide(
        &source,
        &[cand("WrongArtist", "Neon", "Someone Else", Some(180))],
    ));
    assert!(reason.contains("no confident match"), "{reason}");
    assert_eq!(label, "low confidence");
}

#[test]
fn search_error_policy() {
    for (msg, want) in [
        ("URLError: timed out", ErrKind::Transient),
        ("HTTP 429 Too Many Requests", ErrKind::Throttle),
        (
            "HTTPError: HTTP 500 Internal Server Error",
            ErrKind::Transient,
        ),
        ("ConnectionResetError: reset by peer", ErrKind::Transient),
        ("HTTP 401 Unauthorized", ErrKind::Auth),
        ("HTTPError: HTTP 403 Forbidden", ErrKind::Auth),
        ("HTTPError: HTTP 404 Not Found", ErrKind::Write),
        ("sapisid expired", ErrKind::Auth),
        ("embed parse failed", ErrKind::Parse),
        ("no ytm result for: Hello", ErrKind::Parse),
        ("partial playlist: declared total mismatch", ErrKind::Source),
        ("That is not a Spotify link", ErrKind::User),
        ("nothing landed", ErrKind::Write),
        ("mysterious upstream change", ErrKind::Unknown),
    ] {
        assert_eq!(classify_search_error(msg), want, "{}", msg);
    }
    assert!(is_retryable(ErrKind::Throttle));
    assert!(is_retryable(ErrKind::Transient));
    assert!(!is_retryable(ErrKind::Auth));
    assert!(!is_retryable(ErrKind::Write));
    assert!(!is_retryable(ErrKind::Parse));
    assert!(is_retryable_skip("URLError: timed out"));
    assert!(is_retryable_skip("HTTPError: HTTP 429"));
    assert!(!is_retryable_skip(
        "RuntimeError: no confident match (best 0.20)"
    ));
    assert!(!is_retryable_skip("RuntimeError: no ytm result for: X"));
    assert!(is_fatal_skip("HTTPError: HTTP 404 Not Found"));
    assert!(!is_fatal_skip("HTTPError: HTTP 500"));
}

const FIXTURE_SLICE: &str = r#"[
  {"source":{"title":"夜に駆ける","artist":"YOASOBI","duration_ms":261000},
   "card":{"title":{"runs":[{"text":"夜に駆ける","navigationEndpoint":{"watchEndpoint":{"videoId":"JpJpMatch01"}}}]},"subtitle":{"runs":[{"text":"YOASOBI • 4:21"}]}}},
  {"source":{"title":"夜に駆ける","artist":"YOASOBI","duration_ms":261000},
   "card":{"title":{"runs":[{"text":"Yoru ni Kakeru","navigationEndpoint":{"watchEndpoint":{"videoId":"JpRomaji001"}}}]},"subtitle":{"runs":[{"text":"YOASOBI • 4:21"}]}}},
  {"source":{"title":"Yoru ni Kakeru","artist":"YOASOBI","duration_ms":261000},
   "card":{"title":{"runs":[{"text":"夜に駆ける","navigationEndpoint":{"watchEndpoint":{"videoId":"RomajiJa001"}}}]},"subtitle":{"runs":[{"text":"YOASOBI • 4:21"}]}}}
]"#;

#[test]
fn fixture_slice_three_cross_script_cards() {
    let rows: serde_json::Value =
        serde_json::from_str(FIXTURE_SLICE).expect("fixture slice parses");
    let mut ids = Vec::new();
    for row in rows.as_array().expect("array") {
        let source = &row["source"];
        let card = &row["card"];
        let title = card["title"]["runs"][0]["text"].as_str().expect("title");
        let video_id = card["title"]["runs"][0]["navigationEndpoint"]["watchEndpoint"]["videoId"]
            .as_str()
            .expect("videoId");
        let subtitle = card["subtitle"]["runs"][0]["text"]
            .as_str()
            .expect("subtitle");
        let t = track(
            source["title"].as_str().expect("source title"),
            source["artist"].as_str().expect("source artist"),
            source["duration_ms"].as_u64().expect("duration_ms"),
        );
        let c = cand(video_id, title, subtitle, parse_duration(subtitle));
        assert_eq!(c.duration_s, Some(261));
        let (got, score, label) = matched(decide(&t, &[c]));
        assert_eq!(got.video_id, video_id);
        assert!(score > 0.70);
        assert_eq!(label, "title+artist+duration");
        ids.push(got.video_id);
    }
    assert_eq!(ids, vec!["JpJpMatch01", "JpRomaji001", "RomajiJa001"]);
}
