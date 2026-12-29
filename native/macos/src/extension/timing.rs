//! How often the extension looks for something to do.

use std::time::Duration;

/// Without pictures from airsub for this long, the camera shows the plain picture.
pub const STALE: Duration = Duration::from_secs(1);
/// How often the plain picture is repeated: programs give up on a camera that sends nothing.
pub const PLACEHOLDER_PERIOD: Duration = Duration::from_millis(100);

/// How long to wait after the sink had no new picture. CoreMediaIO does not tell when one comes.
pub fn poll_delay(is_watched: bool, since_last_picture: Duration) -> Duration {
    if !is_watched {
        // Only so that the queue does not stay full. airsub draws no faster than this empties it.
        Duration::from_millis(100)
    } else if since_last_picture < STALE {
        Duration::from_millis(3)
    } else {
        Duration::from_millis(30)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polling_is_quick_only_while_it_matters() {
        let recent = Duration::from_millis(16);
        assert!(poll_delay(true, recent) <= Duration::from_millis(4));
        assert!(poll_delay(true, Duration::from_secs(9)) >= Duration::from_millis(20));
        assert!(poll_delay(false, recent) >= Duration::from_millis(50));
        // airsub gives up on a camera that takes no pictures for 5 seconds.
        assert!(poll_delay(false, Duration::MAX) < Duration::from_secs(1));
    }
}
