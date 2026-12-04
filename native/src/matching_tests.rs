use crate::matching::*;
use crate::model::{Candidate, ErrKind, ExplicitEvidence, Track};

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
        ..Candidate::default()
    }
}

fn cand_explicit(
    id: &str,
    title: &str,
    artist: &str,
    dur: Option<u32>,
    evidence: ExplicitEvidence,
) -> Candidate {
    Candidate {
        explicit: evidence,
        ..cand(id, title, artist, dur)
    }
}

fn matched(d: Decision) -> (Candidate, &'static str) {
    match d {
        Decision::Matched { candidate, label } => (candidate, label),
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
    assert!(version_sig("Neon (Explicit)").is_empty());
    assert!(version_sig("Neon (Clean)").is_empty());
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
    let (c, label) = matched(decide(&source, &ja));
    assert_eq!(c.video_id, "JaJaMatch01");
    assert_eq!(label, "youtube-ranked");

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
    assert!(reason.contains("Ultramarine"));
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
    assert_eq!(label, "title only");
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
    assert_eq!(label, "title only");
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
    assert_eq!(label, "content rating");
    assert_eq!(
        matched(decide(
            &source,
            &[cand("Explicit01", "Neon (Explicit)", "Artist", Some(180))]
        ))
        .0
        .video_id,
        "Explicit01",
        "an explicit equivalent of a plain source is no longer a version conflict"
    );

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
    assert_eq!(label, "title only");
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
        let (got, label) = matched(decide(&t, &[c]));
        assert_eq!(got.video_id, video_id);
        assert_eq!(label, "youtube-ranked");
        ids.push(got.video_id);
    }
    assert_eq!(ids, vec!["JpJpMatch01", "JpRomaji001", "RomajiJa001"]);
}

#[test]
fn provider_ranked_order_wins_over_edition_preference() {
    let source = album_track("Neon", "Artist", "Night Drive (Deluxe Edition)", 180000);
    let cands = [
        cand("StudioFirst001", "Neon", "Artist", Some(180)),
        cand(
            "DeluxeSecond01",
            "Neon",
            "Artist • Night Drive (Deluxe Edition)",
            Some(180),
        ),
    ];
    let (got, _) = matched(decide(&source, &cands));
    assert_eq!(got.video_id, "StudioFirst001");
}

#[test]
fn provider_ranked_blinding_lights_synthetic_official_first() {
    let source = track("Blinding Lights", "The Weeknd", 200000);
    let cands = [
        cand(
            "SynthOfficialBL01",
            "Blinding Lights",
            "The Weeknd • 3:20",
            Some(200),
        ),
        cand(
            "SynthOtherBL001",
            "Blinding Lights",
            "The Weeknd",
            Some(200),
        ),
    ];
    let (got, _) = matched(decide(&source, &cands));
    assert_eq!(got.video_id, "SynthOfficialBL01");
}

#[test]
fn provider_ranked_wrong_artist_first_is_not_selected() {
    let source = track("Neon", "Artist", 180000);
    let cands = [
        cand("CoverFirst0001", "Neon", "Someone Else", Some(180)),
        cand("RightArtist01", "Neon", "Artist", Some(180)),
    ];
    let (got, _) = matched(decide(&source, &cands));
    assert_ne!(got.video_id, "CoverFirst0001");
    assert_eq!(got.video_id, "RightArtist01");

    let (reason, _) = skipped(decide(
        &source,
        &[cand(
            "CoverOnly0001",
            "Neon (Cover)",
            "Someone Else",
            Some(180),
        )],
    ));
    assert!(reason.contains("no confident match"), "{reason}");
}

#[test]
fn provider_ranked_live_remix_conflict_is_refused() {
    let source = track("Neon", "Artist", 180000);
    let conflicting = [
        cand("LiveFirst0001", "Neon (Live)", "Artist", Some(180)),
        cand("RemixSecond01", "Neon (Remix)", "Artist", Some(180)),
    ];
    let (reason, _) = skipped(decide(&source, &conflicting));
    assert!(reason.contains("no confident match"), "{reason}");

    let with_studio = [
        cand("LiveFirst0002", "Neon (Live)", "Artist", Some(180)),
        cand("StudioSecond1", "Neon", "Artist", Some(180)),
    ];
    assert_eq!(
        matched(decide(&source, &with_studio)).0.video_id,
        "StudioSecond1"
    );
}

#[test]
fn provider_ranked_benign_suffix_not_discarded() {
    let source = track("Blinding Lights", "The Weeknd", 200000);
    for (id, title) in [
        ("SynthAudioBL01", "Blinding Lights (Official Audio)"),
        ("SynthRemasterBL", "Blinding Lights (Remastered 2011)"),
    ] {
        let (got, _) = matched(decide(&source, &[cand(id, title, "The Weeknd", Some(200))]));
        assert_eq!(got.video_id, id, "{title}");
    }
}

#[test]
fn provider_ranked_missing_artist_or_ambiguity_is_not_confident() {
    let source = track("Neon", "Artist", 180000);
    let (reason, _) = skipped(decide(
        &source,
        &[cand("NoArtist0001", "Neon", "", Some(180))],
    ));
    assert!(reason.contains("no confident match"), "{reason}");

    let ambiguous = [
        cand("AmbNight0001", "Neon Nights", "Artist", Some(190)),
        cand("AmbDays0001", "Neon Days", "Artist", Some(190)),
    ];
    let (reason, _) = skipped(decide(&source, &ambiguous));
    assert!(reason.contains("no confident match"), "{reason}");
}

#[test]
fn provider_ranked_candidate_without_video_id_not_accepted() {
    let source = track("Neon", "Artist", 180000);
    let with_id = [
        cand("", "Neon", "Artist", Some(180)),
        cand("WithId00001", "Neon", "Artist", Some(180)),
    ];
    assert_eq!(matched(decide(&source, &with_id)).0.video_id, "WithId00001");

    let (reason, _) = skipped(decide(&source, &[cand("", "Neon", "Artist", Some(180))]));
    assert!(reason.contains("no confident match"), "{reason}");
}

#[test]
fn provider_ranked_generic_artist_token_is_not_a_credit() {
    let source = track("Neon", "DJ X", 180000);
    let cands = [
        cand("DjY000001", "Neon", "DJ Y", Some(180)),
        cand("DjX000001", "Neon", "DJ X", Some(180)),
    ];
    assert_eq!(matched(decide(&source, &cands)).0.video_id, "DjX000001");
    let (reason, label) = skipped(decide(
        &source,
        &[cand("DjY000002", "Neon", "DJ Y", Some(180))],
    ));
    assert!(reason.contains("no confident match"), "{reason}");
    assert_eq!(label, "title only");
}

#[test]
fn provider_ranked_artist_spelling_variant_is_accepted() {
    let source = track("Blinding Lights", "The Weeknd", 200000);
    let cands = [cand("Weeknd001", "Blinding Lights", "Weeknd", Some(200))];
    assert_eq!(matched(decide(&source, &cands)).0.video_id, "Weeknd001");
    let short = track("Blinding Lights", "Weeknd", 200000);
    let full = [cand(
        "TheWeeknd01",
        "Blinding Lights",
        "The Weeknd",
        Some(200),
    )];
    assert_eq!(matched(decide(&short, &full)).0.video_id, "TheWeeknd01");
}

#[test]
fn provider_ranked_first_valid_result_wins_after_reorder() {
    let source = track("Neon", "Artist", 180000);
    let first = cand("RankedFirst01", "Neon", "Artist", Some(180));
    let second = cand("RankedSecond1", "Neon", "Artist • 4:21", Some(180));
    assert_eq!(
        matched(decide(&source, &[first.clone(), second.clone()]))
            .0
            .video_id,
        "RankedFirst01"
    );
    assert_eq!(
        matched(decide(&source, &[second, first])).0.video_id,
        "RankedSecond1"
    );
}

#[test]
fn provider_ranked_ambiguous_first_result_defers_to_identity() {
    let source = track("Neon", "Artist", 180000);
    let cands = [
        cand("AmbFirst0001", "Neon Nights", "Artist", Some(190)),
        cand("ExactSecond01", "Neon", "Artist", Some(180)),
    ];
    assert_eq!(matched(decide(&source, &cands)).0.video_id, "ExactSecond01");
}

#[test]
fn provider_ranked_duration_tiebreak_prefers_closer_recording() {
    let source = track("Neon", "Artist", 202000);
    let cands = [
        cand("LongVideo001", "Neon", "Artist", Some(257)),
        cand("SongCut00001", "Neon", "Artist", Some(202)),
    ];
    assert_eq!(
        matched(decide(&source, &cands)).0.video_id,
        "SongCut00001",
        "provisional 10s / half-delta tie-break, not a same-recording guarantee"
    );
    assert_eq!(
        queries(&source),
        vec!["Neon Artist", "Neon", "Artist - Neon"],
        "duration must not add a query"
    );
}

#[test]
fn provider_ranked_duration_tiebreak_lone_long_candidate_still_matches() {
    let source = track("Neon", "Artist", 202000);
    let cands = [cand("LongVideo002", "Neon", "Artist", Some(257))];
    assert_eq!(
        matched(decide(&source, &cands)).0.video_id,
        "LongVideo002",
        "duration never rejects on its own"
    );
}

#[test]
fn provider_ranked_duration_tiebreak_tiny_offset_keeps_provider_order() {
    let source = track("Neon", "Artist", 202000);
    let cands = [
        cand("OffsetFirst01", "Neon", "Artist", Some(203)),
        cand("ExactSecond02", "Neon", "Artist", Some(202)),
    ];
    assert_eq!(
        matched(decide(&source, &cands)).0.video_id,
        "OffsetFirst01",
        "1s is metadata noise, not a reason to churn provider order"
    );
}

#[test]
fn provider_ranked_duration_tiebreak_missing_duration_keeps_provider_order() {
    let source = track("Neon", "Artist", 202000);
    let first_missing = [
        cand("NoDur000001", "Neon", "Artist", None),
        cand("ExactSecond03", "Neon", "Artist", Some(202)),
    ];
    assert_eq!(
        matched(decide(&source, &first_missing)).0.video_id,
        "NoDur000001",
        "absent top duration preserves provider order"
    );
    let later_missing = [
        cand("LongWithDur1", "Neon", "Artist", Some(257)),
        cand("NoDurLater01", "Neon", "Artist", None),
    ];
    assert_eq!(
        matched(decide(&source, &later_missing)).0.video_id,
        "LongWithDur1",
        "a candidate without duration cannot win the tie-break"
    );
}

#[test]
fn provider_ranked_duration_tiebreak_never_overrides_wrong_artist() {
    let source = track("Neon", "Artist", 202000);
    let cands = [
        cand("RightArtist1", "Neon", "Artist", Some(257)),
        cand("WrongArtist1", "Neon", "Someone Else", Some(202)),
    ];
    assert_eq!(
        matched(decide(&source, &cands)).0.video_id,
        "RightArtist1",
        "only identity-compatible candidates enter the duration tie-break"
    );
}

#[test]
fn reviewer_exact_title_named_live_is_accepted() {
    let source = track("Live", "Artist", 180000);
    let cands = [cand("ExactLive01", "Live", "Artist", Some(180))];
    assert_eq!(matched(decide(&source, &cands)).0.video_id, "ExactLive01");
    let (_, label) = skipped(decide(
        &source,
        &[cand("OtherLiveVer01", "Live (Remix)", "Artist", Some(180))],
    ));
    assert_eq!(label, "version mismatch");
}

#[test]
fn reviewer_short_artist_credit_does_not_match_longer_name() {
    let source = track("Neon", "Peppers", 180000);
    let cands = [cand(
        "FullName0001",
        "Neon",
        "Red Hot Chili Peppers",
        Some(180),
    )];
    let (reason, label) = skipped(decide(&source, &cands));
    assert!(reason.contains("no confident match"), "{reason}");
    assert_eq!(label, "title only");

    let weeknd = [cand("Weeknd001", "Neon", "Weeknd", Some(180))];
    assert_eq!(
        matched(decide(&track("Neon", "The Weeknd", 180000), &weeknd))
            .0
            .video_id,
        "Weeknd001"
    );
    let feat = track("Neon (feat. Guest A)", "Artist", 180000);
    let ft = [cand("FtSame001", "Neon ft. Guest A", "Artist", Some(180))];
    assert_eq!(matched(decide(&feat, &ft)).0.video_id, "FtSame001");
}

#[test]
fn reviewer_version_diagnosis_does_not_blame_wrong_artist() {
    let source = track("Neon (Live)", "Artist", 180000);
    let cands = [
        cand("PlainWrongArtist", "Neon", "Someone Else", Some(180)),
        cand("LiveWrongArtist", "Neon (Live)", "Someone Else", Some(180)),
    ];
    let (reason, label) = skipped(decide(&source, &cands));
    assert!(reason.contains("no confident match"), "{reason}");
    assert_eq!(label, "title only");
}

#[test]
fn explicit_preference_uses_badge_within_duration_band() {
    let source = track("Neon", "Artist", 180000);
    let cands = [
        cand("UnknownFirst1", "Neon", "Artist", Some(180)),
        cand_explicit(
            "ExplicitLater",
            "Neon",
            "Artist",
            Some(181),
            ExplicitEvidence::Explicit,
        ),
    ];
    assert_eq!(
        matched(decide(&source, &cands)).0.video_id,
        "ExplicitLater",
        "provisional explicit preference is a tie-break inside the duration band"
    );
    let tagged = [
        cand("UnknownFirst2", "Neon", "Artist", Some(180)),
        cand("TaggedLater01", "Neon (Explicit)", "Artist", Some(180)),
    ];
    assert_eq!(
        matched(decide(&source, &tagged)).0.video_id,
        "TaggedLater01"
    );
}

#[test]
fn explicit_preference_missing_evidence_keeps_provider_order() {
    let source = track("Neon", "Artist", 180000);
    let cands = [
        cand("UnknownFirst1", "Neon", "Artist", Some(180)),
        cand("UnknownLater1", "Neon", "Artist", Some(180)),
    ];
    assert_eq!(matched(decide(&source, &cands)).0.video_id, "UnknownFirst1");
    let missing_duration = [
        cand("NoDurFirst01", "Neon", "Artist", None),
        cand_explicit(
            "ExplicitLater",
            "Neon",
            "Artist",
            Some(180),
            ExplicitEvidence::Explicit,
        ),
    ];
    assert_eq!(
        matched(decide(&source, &missing_duration)).0.video_id,
        "ExplicitLater",
        "absent duration is neutral, so positive explicit evidence wins"
    );
}

#[test]
fn explicit_preference_clean_source_never_uses_explicit() {
    let source = track("Neon (Clean)", "Artist", 180000);
    let cands = [
        cand("UnknownFirst1", "Neon", "Artist", Some(180)),
        cand_explicit(
            "ExplicitLater",
            "Neon",
            "Artist",
            Some(180),
            ExplicitEvidence::Explicit,
        ),
    ];
    assert_eq!(matched(decide(&source, &cands)).0.video_id, "UnknownFirst1");
    let (reason, label) = skipped(decide(
        &source,
        &[cand_explicit(
            "ExplicitOnly01",
            "Neon",
            "Artist",
            Some(180),
            ExplicitEvidence::Explicit,
        )],
    ));
    assert!(reason.contains("no confident match"), "{reason}");
    assert_eq!(label, "content rating");
}

#[test]
fn explicit_preference_explicit_source_keeps_explicit_and_refuses_clean() {
    let source = track("Neon (Explicit)", "Artist", 180000);
    let cands = [
        cand("UnknownFirst1", "Neon", "Artist", Some(180)),
        cand_explicit(
            "ExplicitLater",
            "Neon",
            "Artist",
            Some(180),
            ExplicitEvidence::Explicit,
        ),
    ];
    assert_eq!(matched(decide(&source, &cands)).0.video_id, "ExplicitLater");
    let (_, label) = skipped(decide(
        &source,
        &[cand("CleanOnly0001", "Neon (Clean)", "Artist", Some(180))],
    ));
    assert_eq!(label, "content rating");
}

#[test]
fn explicit_preference_badge_wins_over_contradictory_clean_title() {
    let source = track("Neon", "Artist", 180000);
    let contradictory = [cand_explicit(
        "BadgeExplicit01",
        "Neon (Clean)",
        "Artist",
        Some(180),
        ExplicitEvidence::Explicit,
    )];
    assert_eq!(
        matched(decide(&source, &contradictory)).0.video_id,
        "BadgeExplicit01"
    );
    let clean_source = track("Neon (Clean)", "Artist", 180000);
    let (_, label) = skipped(decide(&clean_source, &contradictory));
    assert_eq!(label, "content rating");
}

#[test]
fn explicit_preference_does_not_override_duration_gap() {
    let source = track("Neon", "Artist", 202000);
    let cands = [
        cand("CloseUnknown01", "Neon", "Artist", Some(202)),
        cand_explicit(
            "FarExplicit01",
            "Neon",
            "Artist",
            Some(257),
            ExplicitEvidence::Explicit,
        ),
    ];
    assert_eq!(
        matched(decide(&source, &cands)).0.video_id,
        "CloseUnknown01",
        "explicit badge alone cannot discard a clearly closer duration top"
    );
}

#[test]
fn explicit_preference_never_overrides_identity_or_version_guards() {
    let source = track("Neon", "Artist", 180000);
    let wrong_artist = [
        cand("RightFirst0001", "Neon", "Artist", Some(180)),
        cand_explicit(
            "ExplicitWrong1",
            "Neon",
            "Someone Else",
            Some(180),
            ExplicitEvidence::Explicit,
        ),
    ];
    assert_eq!(
        matched(decide(&source, &wrong_artist)).0.video_id,
        "RightFirst0001"
    );
    let live = [
        cand("PlainFirst0001", "Neon", "Artist", Some(180)),
        cand_explicit(
            "ExplicitLive01",
            "Neon (Live)",
            "Artist",
            Some(180),
            ExplicitEvidence::Explicit,
        ),
    ];
    assert_eq!(matched(decide(&source, &live)).0.video_id, "PlainFirst0001");
}

#[test]
fn explicit_preference_missing_duration_is_neutral() {
    let source = track("Neon", "Artist", 180000);
    let unknown_top = [
        cand("NoDurFirst01", "Neon", "Artist", None),
        cand_explicit(
            "ExplicitLater01",
            "Neon",
            "Artist",
            Some(180),
            ExplicitEvidence::Explicit,
        ),
    ];
    assert_eq!(
        matched(decide(&source, &unknown_top)).0.video_id,
        "ExplicitLater01",
        "plain untagged source and unknown top without duration must not hide positive evidence"
    );

    let reverse_missing = [
        cand("KnownFirst0001", "Neon", "Artist", Some(180)),
        cand_explicit(
            "ExplicitNoDur1",
            "Neon",
            "Artist",
            None,
            ExplicitEvidence::Explicit,
        ),
    ];
    assert_eq!(
        matched(decide(&source, &reverse_missing)).0.video_id,
        "ExplicitNoDur1",
        "the flagged candidate missing duration stays eligible"
    );

    let both_missing = [
        cand("NoDurFirst02", "Neon", "Artist", None),
        cand_explicit(
            "ExplicitNoDur2",
            "Neon",
            "Artist",
            None,
            ExplicitEvidence::Explicit,
        ),
    ];
    assert_eq!(
        matched(decide(&source, &both_missing)).0.video_id,
        "ExplicitNoDur2",
        "neither side has a duration, so rating decides"
    );

    let no_evidence = [
        cand("NoDurFirst03", "Neon", "Artist", None),
        cand("NoDurLater03", "Neon", "Artist", None),
    ];
    assert_eq!(
        matched(decide(&source, &no_evidence)).0.video_id,
        "NoDurFirst03",
        "absence of evidence keeps provider order"
    );
}

#[test]
fn explicit_preference_missing_duration_respects_known_clean_source() {
    let clean = track("Neon (Clean)", "Artist", 180000);
    let cands = [
        cand("NoDurFirst04", "Neon", "Artist", None),
        cand_explicit(
            "ExplicitLater04",
            "Neon",
            "Artist",
            None,
            ExplicitEvidence::Explicit,
        ),
    ];
    assert_eq!(
        matched(decide(&clean, &cands)).0.video_id,
        "NoDurFirst04",
        "a known clean source never switches to explicit, even without durations"
    );
    let only = [cand_explicit(
        "ExplicitOnly04",
        "Neon",
        "Artist",
        None,
        ExplicitEvidence::Explicit,
    )];
    let (reason, label) = skipped(decide(&clean, &only));
    assert!(reason.contains("no confident match"), "{reason}");
    assert_eq!(label, "content rating");
}

#[test]
fn multi_credit_source_matches_exact_credit_not_substring() {
    let source = track("Neon", "Alpha Sound, Beta Sound", 180000);
    for (id, credit) in [
        ("PrimaryCredit01", "Alpha Sound"),
        ("SecondCredit01", "Beta Sound"),
    ] {
        let (got, _) = matched(decide(&source, &[cand(id, "Neon", credit, Some(180))]));
        assert_eq!(got.video_id, id, "{credit}");
    }

    let single = track("Neon", "Alpha Sound", 180000);
    let (got, _) = matched(decide(
        &single,
        &[cand(
            "CandidateDuo01",
            "Neon",
            "Alpha Sound, Beta Sound",
            Some(180),
        )],
    ));
    assert_eq!(got.video_id, "CandidateDuo01");

    let (reason, label) = skipped(decide(
        &source,
        &[cand("UnrelatedCredit1", "Neon", "Gamma Sound", Some(180))],
    ));
    assert!(reason.contains("no confident match"), "{reason}");
    assert_eq!(label, "title only");

    let (reason, label) = skipped(decide(
        &source,
        &[cand(
            "SharedOnlyCredit1",
            "Neon",
            "Alpha Sound, Gamma Sound",
            Some(180),
        )],
    ));
    assert!(
        reason.contains("no confident match"),
        "one shared credit must not prove a different second credit: {reason}"
    );
    assert_eq!(label, "title only");

    let (got, _) = matched(decide(
        &single,
        &[cand(
            "AlbumSeparator01",
            "Neon",
            "Alpha Sound • Night Drive (Deluxe Edition)",
            Some(180),
        )],
    ));
    assert_eq!(got.video_id, "AlbumSeparator01");

    let (got, _) = matched(decide(
        &single,
        &[cand(
            "FeatureCredit01",
            "Neon",
            "Alpha Sound, Guest Feature",
            Some(180),
        )],
    ));
    assert_eq!(got.video_id, "FeatureCredit01");

    let (got, _) = matched(decide(
        &source,
        &[cand(
            "DuoPlusFeature1",
            "Neon",
            "Alpha Sound, Beta Sound, Guest Feature",
            Some(180),
        )],
    ));
    assert_eq!(got.video_id, "DuoPlusFeature1");

    let peppers = track("Neon", "Peppers", 180000);
    let (reason, label) = skipped(decide(
        &peppers,
        &[cand(
            "FullName0001",
            "Neon",
            "Red Hot Chili Peppers",
            Some(180),
        )],
    ));
    assert!(reason.contains("no confident match"), "{reason}");
    assert_eq!(label, "title only");
}
