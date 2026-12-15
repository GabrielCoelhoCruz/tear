//! A plain `#[test]` in a bench: `cargo test` alone builds no bench, and the property learns only
//! its package when it runs.

use tear_pbt::prelude::*;

#[test]
fn bench_plain_round_trip() {
    let planted = std::env::var("TEAR_REPLAY_FIXTURE_BUG").is_ok();
    property(gens::u8_range(0..=255), move |_cx, x| {
        assert!(!planted || x < 10, "planted bug: {x} >= 10");
    })
    .seed(1)
    .check();
}
