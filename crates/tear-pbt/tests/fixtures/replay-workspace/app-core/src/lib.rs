//! Each property fails only when `TEAR_REPLAY_FIXTURE_BUG=1`. `round_trip_more` shares a prefix
//! with `round_trip`, so a command without `--exact` would run it too.

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    #[tear_pbt::test(seed = 1)]
    fn round_trip(_cx: &mut PropCx, x: u8) {
        let planted = std::env::var("TEAR_REPLAY_FIXTURE_BUG").is_ok();
        assert!(!planted || x < 10, "planted bug: {x} >= 10");
    }

    #[tear_pbt::test(seed = 1)]
    fn round_trip_more(_cx: &mut PropCx, _x: u8) {}
}
