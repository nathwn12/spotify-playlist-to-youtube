//! Cover-upload contract: target selection, commit verdict, image guard, and
//! the bounded 409 retry of the commit. No network and no image decoding.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::StatusCode;
use sp2yt::model::AppError;
use sp2yt::youtube::{
    cover_commit_ok, cover_commit_with_retry, cover_image_type, cover_upload_target, HttpReply,
};

const START: &str = "https://music.youtube.com/playlist_image_upload/playlist_custom_thumbnail";
const DIRECT: &str = "https://upload.example.com/bh/direct?x=1";

fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
    let mut h = HeaderMap::new();
    for (name, value) in pairs {
        h.insert(*name, HeaderValue::from_str(value).unwrap());
    }
    h
}

#[test]
fn upload_target_uses_direct_url_verbatim_and_prefers_it() {
    let both = headers(&[
        ("x-goog-upload-url", DIRECT),
        ("x-guploader-uploadid", "id-should-not-win"),
    ]);
    assert_eq!(cover_upload_target(START, &both).as_deref(), Some(DIRECT));
    let direct = headers(&[("x-goog-upload-url", DIRECT)]);
    assert_eq!(cover_upload_target(START, &direct).as_deref(), Some(DIRECT));
}

#[test]
fn upload_target_reposts_the_same_path_with_upload_id_and_protocol() {
    let lower = headers(&[("x-guploader-uploadid", "abc123")]);
    assert_eq!(
        cover_upload_target(START, &lower).as_deref(),
        Some("https://music.youtube.com/playlist_image_upload/playlist_custom_thumbnail?upload_id=abc123&upload_protocol=resumable")
    );
    let mixed = headers(&[("X-Goog-Upload-Id", "xyz789")]);
    assert_eq!(
        cover_upload_target(START, &mixed).as_deref(),
        Some("https://music.youtube.com/playlist_image_upload/playlist_custom_thumbnail?upload_id=xyz789&upload_protocol=resumable")
    );
    let query = "https://music.youtube.com/playlist_image_upload/playlist_custom_thumbnail?foo=bar";
    assert_eq!(
        cover_upload_target(query, &lower).as_deref(),
        Some("https://music.youtube.com/playlist_image_upload/playlist_custom_thumbnail?foo=bar&upload_id=abc123&upload_protocol=resumable")
    );
}

#[test]
fn upload_target_percent_encodes_the_upload_id() {
    let odd = headers(&[("x-guploader-uploadid", "a b/c?d=e")]);
    assert_eq!(
        cover_upload_target(START, &odd).as_deref(),
        Some("https://music.youtube.com/playlist_image_upload/playlist_custom_thumbnail?upload_id=a%20b%2Fc%3Fd%3De&upload_protocol=resumable")
    );
    let unreserved = headers(&[("x-guploader-uploadid", "id~-.abc_09")]);
    assert_eq!(
        cover_upload_target(START, &unreserved).as_deref(),
        Some("https://music.youtube.com/playlist_image_upload/playlist_custom_thumbnail?upload_id=id~-.abc_09&upload_protocol=resumable")
    );
}

#[test]
fn upload_target_rejects_missing_or_empty_headers() {
    assert_eq!(cover_upload_target(START, &HeaderMap::new()), None);
    let empty = headers(&[
        ("x-goog-upload-url", "   "),
        ("x-guploader-uploadid", ""),
        ("X-Goog-Upload-Id", ""),
    ]);
    assert_eq!(cover_upload_target(START, &empty), None);
}

#[test]
fn commit_verdict_accepts_exact_success_in_all_three_locations() {
    assert!(cover_commit_ok(r#"{"status":"STATUS_SUCCEEDED"}"#));
    assert!(cover_commit_ok(
        r#"{"actionResult":{"status":"STATUS_SUCCEEDED"}}"#
    ));
    assert!(cover_commit_ok(
        r#"{"actionResults":[{"status":"STATUS_SUCCEEDED"}]}"#
    ));
    assert!(!cover_commit_ok(r#"{"status":"STATUS_SUCCEEDEDISH"}"#));
}

#[test]
fn commit_verdict_combined_fields_follow_failed_veto_and_one_success() {
    assert!(!cover_commit_ok(
        r#"{"status":"STATUS_SUCCEEDED","actionResult":{"status":"STATUS_FAILED"}}"#
    ));
    assert!(cover_commit_ok(
        r#"{"status":"STATUS_SUCCEEDED","actionResult":{"status":"STATUS_UNKNOWN"}}"#
    ));
    assert!(cover_commit_ok(
        r#"{"actionResult":{"status":"STATUS_SUCCEEDED"},"actionResults":[{"status":"STATUS_SUCCEEDED"}]}"#
    ));
    assert!(cover_commit_ok(
        r#"{"status":"STATUS_SUCCEEDED","actionResult":{"status":"STATUS_SUCCEEDED"},"actionResults":[{"status":"STATUS_SUCCEEDED"}]}"#
    ));
}

#[test]
fn commit_verdict_rejects_failed_error_nonjson_and_empty() {
    assert!(!cover_commit_ok(r#"{"status":"STATUS_FAILED"}"#));
    assert!(!cover_commit_ok(
        r#"{"error":{"code":400,"message":"nope"},"status":"STATUS_SUCCEEDED"}"#
    ));
    assert!(!cover_commit_ok("not json"));
    assert!(!cover_commit_ok("{}"));
}

#[test]
fn image_guard_accepts_only_a_small_jpeg_or_png() {
    assert_eq!(
        cover_image_type(StatusCode::OK, Some("image/jpeg"), 10).unwrap(),
        "image/jpeg"
    );
    assert_eq!(
        cover_image_type(
            StatusCode::OK,
            Some("IMAGE/PNG; charset=binary"),
            2 * 1024 * 1024
        )
        .unwrap(),
        "image/png"
    );
}

#[test]
fn image_guard_rejects_bad_status_missing_type_empty_and_oversize() {
    let refused = cover_image_type(StatusCode::FORBIDDEN, Some("image/png"), 10).unwrap_err();
    assert_eq!(refused.msg, "cover download was refused");
    for ctype in [
        None,
        Some(""),
        Some("text/html"),
        Some("application/octet-stream"),
    ] {
        let bad = cover_image_type(StatusCode::OK, ctype, 10).unwrap_err();
        assert_eq!(bad.msg, "cover download was not a JPEG or PNG");
    }
    let empty = cover_image_type(StatusCode::OK, Some("image/png"), 0).unwrap_err();
    assert_eq!(empty.msg, "cover download was empty");
    let oversize =
        cover_image_type(StatusCode::OK, Some("image/png"), 2 * 1024 * 1024 + 1).unwrap_err();
    assert_eq!(oversize.msg, "cover image is too large");
}

#[tokio::test]
async fn cover_commit_retries_only_409_and_stops_after_four_attempts() {
    let calls = Arc::new(Mutex::new(0usize));
    let waits = Arc::new(Mutex::new(Vec::<u64>::new()));
    let c = Arc::clone(&calls);
    let reply = cover_commit_with_retry(
        || {
            *c.lock().unwrap() += 1;
            async {
                Ok(HttpReply {
                    status: StatusCode::CONFLICT,
                    text: String::new(),
                    retry_after: None,
                })
            }
        },
        |gap: Duration| {
            waits.lock().unwrap().push(gap.as_millis() as u64);
            async {}
        },
    )
    .await
    .unwrap();
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert_eq!(*calls.lock().unwrap(), 4, "four attempts at most");
    assert_eq!(*waits.lock().unwrap(), vec![200, 400, 800]);

    for status in [
        StatusCode::OK,
        StatusCode::BAD_REQUEST,
        StatusCode::FORBIDDEN,
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::INTERNAL_SERVER_ERROR,
    ] {
        let calls = Arc::new(Mutex::new(0usize));
        let waits = Arc::new(Mutex::new(0usize));
        let c = Arc::clone(&calls);
        let w = Arc::clone(&waits);
        let reply = cover_commit_with_retry(
            || {
                *c.lock().unwrap() += 1;
                async move {
                    Ok(HttpReply {
                        status,
                        text: String::new(),
                        retry_after: None,
                    })
                }
            },
            |_: Duration| {
                *w.lock().unwrap() += 1;
                async {}
            },
        )
        .await
        .unwrap();
        assert_eq!(reply.status, status);
        assert_eq!(*calls.lock().unwrap(), 1, "no retry for {status}");
        assert_eq!(*waits.lock().unwrap(), 0, "no wait for {status}");
    }

    let calls = Arc::new(Mutex::new(0usize));
    let c = Arc::clone(&calls);
    let err = cover_commit_with_retry(
        || {
            *c.lock().unwrap() += 1;
            async { Err(AppError::transient("the reply was lost")) }
        },
        |_: Duration| async {},
    )
    .await
    .unwrap_err();
    assert_eq!(err.msg, "the reply was lost");
    assert_eq!(*calls.lock().unwrap(), 1, "transport errors do not retry");
}
