//! Checks that a cost grows with the size of the input, not with its square.

use std::time::Duration;

/// Checks that one input of 4 times `size` costs less than twice what 4 inputs of `size` cost,
/// by the time that `time` measures. The two are the same for a cost that grows with the size,
/// and 4 times as much for one that grows with its square.
///
/// No limit on a time holds on every machine, an unoptimized build and a busy one included. What
/// else runs only makes a run slower, and the two take about as long, so it slows both down. The
/// fastest of a few attempts counts, and there are more only as long as the check fails.
#[track_caller]
pub fn assert_linear_time(size: usize, time: impl Fn(usize) -> Duration) {
    let (mut apart, mut at_once) = (Duration::MAX, Duration::MAX);
    for _ in 0..8 {
        apart = apart.min((0..4).map(|_| time(size)).sum());
        at_once = at_once.min(time(4 * size));
        if at_once < 2 * apart {
            return;
        }
    }
    panic!("4 times size {size} takes {apart:?}, and 4 times the size {at_once:?}");
}
