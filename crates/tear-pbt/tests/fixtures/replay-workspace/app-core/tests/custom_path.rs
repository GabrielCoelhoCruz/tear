//! `same_name` is also a test in the lib, which runs first and refuses another test's token.

use tear_pbt::prelude::*;

#[tear_pbt::test(seed = 1)]
fn same_name(_cx: &mut PropCx, x: u8) {
    let planted = std::env::var("TEAR_REPLAY_FIXTURE_BUG").is_ok();
    assert!(!planted || x < 10, "planted bug: {x} >= 10");
}
