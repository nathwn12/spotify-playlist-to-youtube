use sp2yt::engine::{
    add_batch_metric, completion_metric, search_page_metric, PaceReport, METRIC_LINE_MAX,
};

fn pace() -> PaceReport {
    PaceReport {
        adds: 3,
        searches: 12,
        reads: 4,
        backoffs: 0,
        retry_after: 1,
        cooldown_waits: 2,
    }
}

#[test]
fn search_page_line_is_exact() {
    assert_eq!(
        search_page_metric(8, 1240, 6, 2, 0, false),
        "page search q=8 1240ms hit=6 miss=2 cd=0 r=0"
    );
    assert_eq!(
        search_page_metric(1, 3, 0, 1, 1, true),
        "page search q=1 3ms hit=0 miss=1 cd=1 r=1"
    );
}

#[test]
fn add_batch_line_is_exact() {
    assert_eq!(
        add_batch_metric(100, 990, false),
        "add batch n=100 990ms inline=0"
    );
    assert_eq!(
        add_batch_metric(50, 12, true),
        "add batch n=50 12ms inline=1"
    );
}

#[test]
fn completion_line_is_exact() {
    assert_eq!(
        completion_metric(4820, 12, 75, 2, 990, &pace()),
        "done 4820ms s12 h75 cd2 a990ms p3/12/4/0/1/2"
    );
}

#[test]
fn every_metric_line_fits_the_audit_tail() {
    for line in [
        search_page_metric(8, 1240, 6, 2, 0, false),
        add_batch_metric(100, 990, false),
        completion_metric(4820, 12, 75, 2, 990, &pace()),
    ] {
        assert!(
            line.chars().count() <= METRIC_LINE_MAX,
            "{line} exceeds {METRIC_LINE_MAX}"
        );
    }
}

#[test]
fn absent_counters_print_as_zero_not_none() {
    let page = search_page_metric(0, 0, 0, 0, 0, false);
    assert_eq!(page, "page search q=0 0ms hit=0 miss=0 cd=0 r=0");
    let batch = add_batch_metric(0, 0, false);
    assert_eq!(batch, "add batch n=0 0ms inline=0");
    let done = completion_metric(0, 0, 0, 0, 0, &PaceReport::default());
    assert_eq!(done, "done 0ms s0 h0 cd0 a0ms p0/0/0/0/0/0");
    for line in [page, batch, done] {
        assert!(!line.contains("None"), "{line} leaked an absent value");
        assert!(
            line.bytes().all(|b| b.is_ascii()),
            "{line} depends on locale or unicode numerals"
        );
    }
}
