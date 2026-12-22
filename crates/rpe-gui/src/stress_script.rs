//! What the stress workload does when.

use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Phase {
    Browse,
    Jumps,
    Alternate,
    Strokes,
    Import,
    Idle,
}

impl Phase {
    const ORDER: [Self; 6] = [
        Self::Browse,
        Self::Jumps,
        Self::Alternate,
        Self::Strokes,
        Self::Import,
        Self::Idle,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Browse => "browse",
            Self::Jumps => "jumps",
            Self::Alternate => "alternate",
            Self::Strokes => "strokes",
            Self::Import => "import",
            Self::Idle => "idle",
        }
    }
}

/// A fixed number of identical cycles, so their idle ends are comparable.
pub(super) struct Script {
    cycles: usize,
    /// Seconds per phase, in [`Phase::ORDER`].
    seconds: [u64; 6],
}

impl Script {
    pub(super) fn named(mode: &str) -> Option<Self> {
        let (cycles, seconds) = match mode {
            // About 2 minutes: proves the harness works, measures nothing.
            "smoke" => (2, [8, 8, 10, 8, 8, 18]),
            // 15 minutes.
            "15min" => (5, [45, 30, 35, 25, 25, 20]),
            // 8 hours: 16 cycles of 20 active and 10 idle minutes.
            "soak" => (16, [360, 240, 240, 180, 180, 600]),
            _ => return None,
        };
        Some(Self { cycles, seconds })
    }

    /// The cycle and phase at `elapsed`, or `None` once the script is over.
    pub(super) fn at(&self, elapsed: Duration) -> Option<(usize, Phase)> {
        let length: u64 = self.seconds.iter().sum();
        let cycle = (elapsed.as_secs() / length) as usize;
        if cycle >= self.cycles {
            return None;
        }
        let mut left = elapsed.as_secs() % length;
        for (phase, seconds) in Phase::ORDER.into_iter().zip(self.seconds) {
            if left < seconds {
                return Some((cycle, phase));
            }
            left -= seconds;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_last_as_long_as_they_say() {
        for (mode, seconds) in [("smoke", 120), ("15min", 900), ("soak", 28_800)] {
            let script = Script::named(mode).unwrap();
            let last = Duration::from_secs(seconds - 1);
            assert!(script.at(last).is_some_and(|(_, p)| p == Phase::Idle));
            assert!(script.at(Duration::from_secs(seconds)).is_none());
        }
        assert!(Script::named("forever").is_none());
    }
}
