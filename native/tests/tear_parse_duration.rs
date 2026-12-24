use sp2yt::matching::parse_duration;
use tear_pbt::prelude::*;

#[tear_pbt::test]
fn parse_duration_mm_ss_matches_spec() {
    property(
        (gens::u32_range(0..=99), gens::u32_range(50..=70)),
        |_cx, (minutes, seconds)| {
            let text = format!("{minutes}:{seconds:02}");
            let want = if minutes < 60 && seconds < 60 {
                Some(minutes * 60 + seconds)
            } else {
                None
            };
            prop_assert_eq!(parse_duration(&text), want);
        },
    )
    .check();
}
