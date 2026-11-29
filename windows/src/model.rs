//! Abyss points earned while fighting, counted as the Linux overlay's
//! MeterClient does: the daemon states the total and the progress toward the
//! game's limit.
use serde::{Deserialize, Serialize};

/// Only rises count, so spending doesn't sink the rate, and a session ends 5
/// minutes after its last gain.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Abyss {
    pub balance: i64,
    /// Toward the game's limit; -1 before the game states it.
    pub progress: i64,
    /// The limit (4,500,000 when found); -1 before the game states it.
    pub limit: i64,
    pub gained: i64,
    /// The gain that opened the session: it isn't timed.
    pub first: i64,
    pub start_ms: u64,
    pub last_ms: u64,
}

impl Default for Abyss {
    fn default() -> Self {
        Self {
            balance: -1,
            progress: -1,
            limit: -1,
            gained: 0,
            first: 0,
            start_ms: 0,
            last_ms: 0,
        }
    }
}

pub const ABYSS_SESSION_MS: u64 = 5 * 60 * 1000;

impl Abyss {
    pub fn update(&mut self, balance: i64, progress: i64, limit: i64, now: u64) {
        self.progress = progress;
        self.limit = limit;
        let delta = if self.balance < 0 {
            0
        } else {
            balance - self.balance
        };
        self.balance = balance;
        if delta <= 0 {
            return;
        }
        if self.last_ms == 0 || now.saturating_sub(self.last_ms) > ABYSS_SESSION_MS {
            self.gained = 0;
            self.first = delta;
            self.start_ms = now;
        }
        self.gained += delta;
        self.last_ms = now;
    }

    /// Ends the session: the next points earned start a new one.
    pub fn reset(&mut self) {
        self.gained = 0;
        self.first = 0;
        self.start_ms = 0;
        self.last_ms = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abyss_counts_rises_only_and_restarts_after_five_idle_minutes() {
        let mut a = Abyss::default();
        // The first total is a baseline, not a gain.
        a.update(230_802, 3_723_512, 4_500_000, 1_000);
        assert_eq!((a.gained, a.last_ms), (0, 0));
        a.update(230_850, 3_723_560, 4_500_000, 2_000);
        assert_eq!((a.gained, a.first, a.start_ms), (48, 48, 2_000));
        a.update(230_900, 3_723_610, 4_500_000, 12_000);
        // Spending doesn't count.
        a.update(200_000, 3_723_610, 4_500_000, 13_000);
        assert_eq!(a.gained, 98);
        // A gain after 5 idle minutes opens a new session.
        a.update(200_050, 3_723_660, 4_500_000, 12_000 + ABYSS_SESSION_MS + 1);
        assert_eq!((a.gained, a.first), (50, 50));
        assert_eq!((a.progress, a.limit), (3_723_660, 4_500_000));
    }

    #[test]
    fn reset_keeps_the_balance_and_starts_over() {
        let mut a = Abyss::default();
        a.update(100, 0, 1_000, 1_000);
        a.update(200, 100, 1_000, 2_000);
        a.reset();
        assert_eq!((a.gained, a.last_ms, a.balance), (0, 0, 200));
        a.update(260, 160, 1_000, 3_000);
        assert_eq!((a.gained, a.first, a.start_ms), (60, 60, 3_000));
    }
}
