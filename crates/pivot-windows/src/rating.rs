//! How good a connection is for what people do with it. The limits are the ones that the Mac
//! app has in `Activity.swift`, and are Pivot's own choices. The speed is known only of a
//! connection that was found too slow.

use pivot_links::LinkReport;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Browsing,
    Gaming,
    Streaming,
    Calls,
}

/// The most that each rating from 5 down to 2 allows. Beyond the last is a 1.
type Limits = [f64; 4];

impl Activity {
    pub const ALL: [Self; 4] = [Self::Browsing, Self::Gaming, Self::Streaming, Self::Calls];

    pub fn title(self) -> &'static str {
        match self {
            Self::Browsing => "Browsing",
            Self::Gaming => "Gaming",
            Self::Streaming => "Streaming",
            Self::Calls => "Video calls",
        }
    }

    /// Slow replies and jitter in milliseconds, and loss in percent.
    fn limits(self) -> (Limits, Option<Limits>, Limits) {
        match self {
            Self::Browsing => ([100., 200., 400., 700.], None, [1., 3., 6., 12.]),
            Self::Gaming => (
                [40., 70., 110., 180.],
                Some([8., 15., 30., 50.]),
                [0.5, 1.5, 3., 6.],
            ),
            Self::Streaming => ([200., 400., 700., 900.], None, [2., 4., 8., 15.]),
            Self::Calls => (
                [100., 180., 300., 450.],
                Some([20., 35., 60., 100.]),
                [1., 3., 6., 12.],
            ),
        }
    }

    /// From 1 to 5. The worst of delay, jitter and loss decides, because a call that breaks up
    /// is no better for having a short delay.
    pub fn rating(self, link: &LinkReport) -> Option<u8> {
        let usage = link.everyday.as_ref()?;
        if !link.alive || usage.samples == 0 {
            return None;
        }
        if link.limited_bps.is_some() && self != Self::Gaming {
            return Some(1);
        }
        let (slow, jitter, lost) = self.limits();
        let ms = |us: u32| f64::from(us) / 1000.;
        let percent = f64::from(usage.lost) * 100. / f64::from(usage.samples);
        let steady = jitter.map_or(5, |limits| rate(ms(usage.jitter_us), limits));
        Some(
            rate(ms(usage.slow_us), slow)
                .min(rate(percent, lost))
                .min(steady),
        )
    }
}

fn rate(value: f64, limits: Limits) -> u8 {
    5 - limits.iter().filter(|&&limit| value > limit).count() as u8
}

/// From 0 for the worst to 1 for the best, judged by the slow replies unless little gets
/// through at all. The two ends are set
/// around the delays that links to another continent have, so that differences show.
pub fn score(link: &LinkReport) -> Option<f64> {
    const BEST: f64 = 200_000.;
    const WORST: f64 = 700_000.;
    let slow = f64::from(link.slow_us.filter(|_| link.alive)?);
    if link.limited_bps.is_some() {
        return Some(0.);
    }
    Some(((WORST - slow) / (WORST - BEST)).clamp(0., 1.))
}

#[cfg(test)]
mod tests {
    use pivot_links::Everyday;

    use super::*;

    fn link(slow_ms: u32, jitter_ms: u32, lost: u32) -> LinkReport {
        LinkReport {
            interface: "Ethernet".into(),
            primary: true,
            alive: true,
            samples: 90,
            lost,
            median_us: Some(slow_ms * 1000),
            slow_us: Some(slow_ms * 1000),
            jitter_us: Some(jitter_ms * 1000),
            cost_us: None,
            everyday: Some(Everyday {
                typical_us: slow_ms * 1000,
                slow_us: slow_ms * 1000,
                jitter_us: jitter_ms * 1000,
                samples: 100,
                lost,
            }),
            recent_us: None,
            limited_bps: None,
        }
    }

    fn ratings(link: &LinkReport) -> Vec<u8> {
        let all = Activity::ALL.iter();
        all.filter_map(|activity| activity.rating(link)).collect()
    }

    #[test]
    fn the_worst_of_the_three_decides() {
        assert_eq!(ratings(&link(20, 2, 0)), [5, 5, 5, 5]);
        assert_eq!(ratings(&link(100, 8, 0)), [5, 3, 5, 5]);
        assert_eq!(ratings(&link(20, 40, 0)), [5, 2, 5, 3]);
        assert_eq!(ratings(&link(20, 2, 20)), [1, 1, 1, 1]);
    }

    #[test]
    fn a_dead_connection_has_no_rating() {
        let mut dead = link(20, 2, 0);
        dead.alive = false;
        assert!(ratings(&dead).is_empty() && score(&dead).is_none());
    }

    #[test]
    fn a_connection_that_carries_little_is_good_only_for_games() {
        let mut slow = link(20, 2, 0);
        slow.limited_bps = Some(300_000);
        assert_eq!(ratings(&slow), [1, 5, 1, 1]);
        assert_eq!(score(&slow), Some(0.));
    }

    #[test]
    fn the_score_ends_at_the_two_ends() {
        assert_eq!(score(&link(100, 1, 0)), Some(1.));
        assert_eq!(score(&link(450, 1, 0)), Some(0.5));
        assert_eq!(score(&link(900, 1, 0)), Some(0.));
    }
}
