//! Which connection Windows prefers. It sends traffic through the default route whose metric
//! and whose interface's metric add up to the least.
//!
//! The chosen connection keeps its metric and the others are raised above it. Lowering the
//! chosen one's could put it ahead of a VPN's route, and traffic would leave the VPN.

use std::io;

use serde::{Deserialize, Serialize};

/// High enough to stay behind any metric that Windows sets itself.
const RAISED: u32 = 900;
/// How far behind the chosen connection the others stay, if that is more.
const GAP: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    V4,
    V6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metric {
    /// Whether Windows works the value out from the link's kind and speed.
    pub automatic: bool,
    pub value: u32,
}

/// The metric an interface had before this program changed it. The LUID stays the same when
/// Windows restarts, unlike the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub luid: u64,
    pub family: Family,
    pub metric: Metric,
}

pub trait System {
    /// Nothing if the interface is gone or does not use the family.
    fn metric(&self, luid: u64, family: Family) -> io::Result<Option<Metric>>;
    /// Whether the interface was there to be changed.
    fn set_metric(&mut self, luid: u64, family: Family, metric: Metric) -> io::Result<bool>;
    /// The metric of the interface's own default route.
    fn route_metric(&self, luid: u64, family: Family) -> io::Result<Option<u32>>;
    /// Keeps the list where a later run finds it.
    fn save(&mut self, saved: &[Saved]) -> io::Result<()>;
}

pub struct Order<S> {
    system: S,
    saved: Vec<Saved>,
}

impl<S: System> Order<S> {
    pub fn new(system: S, saved: Vec<Saved>) -> Self {
        Self { system, saved }
    }

    /// Keeps one connection ahead of the others that are present, or leaves the choice to
    /// Windows when it is nothing or is not present. Adapters come and go, and one that has
    /// come back has its own metric again, so this is for calling again and again.
    pub fn keep(&mut self, chosen: Option<u64>, present: &[u64]) -> io::Result<()> {
        match chosen.filter(|chosen| present.contains(chosen)) {
            Some(chosen) if self.holds(chosen, present)? => Ok(()),
            Some(chosen) => self.choose(chosen, present),
            None if self.saved.iter().any(|s| present.contains(&s.luid)) => self.reset(),
            None => Ok(()),
        }
    }

    fn holds(&self, chosen: u64, others: &[u64]) -> io::Result<bool> {
        for family in [Family::V4, Family::V6] {
            let Some(least) = self.behind(chosen, family)? else {
                continue;
            };
            for &luid in others.iter().filter(|&&luid| luid != chosen) {
                if let Some(metric) = self.system.metric(luid, family)?
                    && metric.value < least
                {
                    return Ok(false);
                }
            }
        }
        Ok(!self.saved.iter().any(|saved| saved.luid == chosen))
    }

    /// The least metric that keeps another interface behind the chosen one. Nothing if the
    /// chosen one cannot carry the family.
    fn behind(&self, chosen: u64, family: Family) -> io::Result<Option<u32>> {
        let metric = self.system.metric(chosen, family)?;
        let route = self.system.route_metric(chosen, family)?;
        Ok(metric
            .zip(route)
            .map(|(metric, route)| RAISED.max(metric.value + route + GAP)))
    }

    /// Puts one connection ahead of the others.
    pub fn choose(&mut self, chosen: u64, others: &[u64]) -> io::Result<()> {
        self.restore(|saved| saved.luid == chosen)?;
        for family in [Family::V4, Family::V6] {
            let Some(value) = self.behind(chosen, family)? else {
                continue;
            };
            let raised = Metric {
                automatic: false,
                value,
            };
            for &luid in others.iter().filter(|&&luid| luid != chosen) {
                self.raise(luid, family, raised)?;
            }
        }
        Ok(())
    }

    /// Gives every interface back the metric it had. One that is unplugged stays on the list
    /// for the next time.
    pub fn reset(&mut self) -> io::Result<()> {
        self.restore(|_| true)
    }

    fn raise(&mut self, luid: u64, family: Family, raised: Metric) -> io::Result<()> {
        let Some(metric) = self.system.metric(luid, family)? else {
            return Ok(());
        };
        let known = |saved: &Saved| saved.luid == luid && saved.family == family;
        if !self.saved.iter().any(known) {
            self.saved.push(Saved {
                luid,
                family,
                metric,
            });
            // Before the change, so that a crash after it can still be undone.
            self.system.save(&self.saved)?;
        }
        self.system.set_metric(luid, family, raised)?;
        Ok(())
    }

    fn restore(&mut self, wanted: impl Fn(&Saved) -> bool) -> io::Result<()> {
        let mut left = Vec::new();
        let mut failed = None;
        for saved in self.saved.drain(..) {
            if !wanted(&saved) {
                left.push(saved);
                continue;
            }
            match self
                .system
                .set_metric(saved.luid, saved.family, saved.metric)
            {
                Ok(true) => {}
                Ok(false) => left.push(saved),
                Err(error) => {
                    left.push(saved);
                    failed = Some(error);
                }
            }
        }
        self.saved = left;
        self.system.save(&self.saved)?;
        failed.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    const ETHERNET: u64 = 1;
    const WIFI: u64 = 2;
    const PHONE: u64 = 3;
    const VPN: u64 = 9;

    #[derive(Default)]
    struct Fake {
        metrics: HashMap<(u64, bool), Metric>,
        routes: HashMap<(u64, bool), u32>,
        stored: Vec<Saved>,
        refuses: bool,
    }

    fn key(luid: u64, family: Family) -> (u64, bool) {
        (luid, family == Family::V6)
    }

    fn automatic(value: u32) -> Metric {
        Metric {
            automatic: true,
            value,
        }
    }

    impl System for Fake {
        fn metric(&self, luid: u64, family: Family) -> io::Result<Option<Metric>> {
            Ok(self.metrics.get(&key(luid, family)).copied())
        }

        fn set_metric(&mut self, luid: u64, family: Family, metric: Metric) -> io::Result<bool> {
            if self.refuses {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let found = self.metrics.get_mut(&key(luid, family));
            Ok(found.map(|m| *m = metric).is_some())
        }

        fn route_metric(&self, luid: u64, family: Family) -> io::Result<Option<u32>> {
            Ok(self.routes.get(&key(luid, family)).copied())
        }

        fn save(&mut self, saved: &[Saved]) -> io::Result<()> {
            self.stored = saved.to_vec();
            Ok(())
        }
    }

    fn system() -> Fake {
        let mut fake = Fake::default();
        for (luid, value) in [(ETHERNET, 25), (WIFI, 45), (PHONE, 35), (VPN, 5)] {
            for v6 in [false, true] {
                fake.metrics.insert((luid, v6), automatic(value));
                fake.routes.insert((luid, v6), 0);
            }
        }
        fake
    }

    /// The interfaces in the order Windows would use them.
    fn ranking(system: &Fake, v6: bool) -> Vec<u64> {
        let mut all: Vec<(u32, u64)> = system
            .routes
            .iter()
            .filter(|((_, family), _)| *family == v6)
            .map(|(key, route)| (route + system.metrics[key].value, key.0))
            .collect();
        all.sort_unstable();
        all.into_iter().map(|(_, luid)| luid).collect()
    }

    #[test]
    fn the_chosen_connection_comes_first_but_never_before_a_vpn() {
        let mut order = Order::new(system(), Vec::new());
        for chosen in [WIFI, PHONE, ETHERNET, WIFI] {
            order.choose(chosen, &[ETHERNET, WIFI, PHONE]).unwrap();
            for v6 in [false, true] {
                assert_eq!(ranking(&order.system, v6)[..2], [VPN, chosen]);
            }
            assert!(order.system.metrics[&(chosen, false)].automatic);
        }
    }

    #[test]
    fn a_route_with_a_high_metric_of_its_own_is_still_put_first() {
        let mut fake = system();
        fake.routes.insert((WIFI, false), 5000);
        let mut order = Order::new(fake, Vec::new());
        order.choose(WIFI, &[ETHERNET, PHONE]).unwrap();
        assert_eq!(ranking(&order.system, false)[..2], [VPN, WIFI]);
    }

    #[test]
    fn a_reset_puts_every_metric_back_even_in_a_later_run() {
        let mut order = Order::new(system(), Vec::new());
        order.choose(WIFI, &[ETHERNET, PHONE]).unwrap();
        order.choose(PHONE, &[ETHERNET, WIFI]).unwrap();
        let stored = order.system.stored.clone();
        let mut later = Order::new(order.system, stored);
        later.reset().unwrap();
        assert_eq!(later.system.metrics, system().metrics);
        assert!(later.saved.is_empty() && later.system.stored.is_empty());
    }

    #[test]
    fn a_metric_that_someone_set_by_hand_comes_back_as_it_was() {
        let mut fake = system();
        let by_hand = Metric {
            automatic: false,
            value: 10,
        };
        fake.metrics.insert((ETHERNET, false), by_hand);
        let mut order = Order::new(fake, Vec::new());
        order.choose(WIFI, &[ETHERNET]).unwrap();
        order.choose(WIFI, &[ETHERNET]).unwrap();
        order.reset().unwrap();
        assert_eq!(order.system.metrics[&(ETHERNET, false)], by_hand);
    }

    #[test]
    fn an_unplugged_interface_is_restored_when_it_is_back() {
        let mut order = Order::new(system(), Vec::new());
        order.choose(WIFI, &[ETHERNET]).unwrap();
        let gone = order.system.metrics.remove(&(ETHERNET, false)).unwrap();
        order.reset().unwrap();
        assert!(!order.saved.is_empty());
        order.system.metrics.insert((ETHERNET, false), gone);
        order.reset().unwrap();
        assert_eq!(order.system.metrics[&(ETHERNET, false)], automatic(25));
        assert!(order.saved.is_empty());
    }

    #[test]
    fn what_could_not_be_restored_is_kept() {
        let mut order = Order::new(system(), Vec::new());
        order.choose(WIFI, &[ETHERNET]).unwrap();
        order.system.refuses = true;
        assert!(order.reset().is_err());
        assert_eq!(order.system.stored.len(), 2);
    }

    #[test]
    fn an_adapter_that_comes_back_is_put_behind_again() {
        let mut order = Order::new(system(), Vec::new());
        let present = [ETHERNET, WIFI, PHONE];
        order.keep(Some(WIFI), &present).unwrap();
        for v6 in [false, true] {
            order.system.metrics.insert((PHONE, v6), automatic(5));
        }
        order.keep(Some(WIFI), &present).unwrap();
        assert_eq!(ranking(&order.system, false)[..2], [VPN, WIFI]);
        order.reset().unwrap();
        assert_eq!(order.system.metrics[&(PHONE, false)], automatic(35));
    }

    #[test]
    fn the_choice_is_left_to_windows_while_the_chosen_one_is_gone() {
        let mut order = Order::new(system(), Vec::new());
        order.keep(Some(WIFI), &[ETHERNET, WIFI, PHONE]).unwrap();
        order.keep(Some(WIFI), &[ETHERNET, PHONE]).unwrap();
        assert_eq!(order.system.metrics, system().metrics);
        order.keep(Some(WIFI), &[ETHERNET, WIFI, PHONE]).unwrap();
        assert_eq!(ranking(&order.system, false)[..2], [VPN, WIFI]);
    }

    #[test]
    fn keeping_what_already_holds_changes_nothing() {
        let mut order = Order::new(system(), Vec::new());
        order.keep(Some(WIFI), &[ETHERNET, WIFI]).unwrap();
        order.system.refuses = true;
        order.keep(Some(WIFI), &[ETHERNET, WIFI]).unwrap();
        assert!(order.keep(Some(ETHERNET), &[ETHERNET, WIFI]).is_err());
    }

    /// Without its own IPv6 route the chosen connection cannot carry IPv6, so the others'
    /// stays as it is.
    #[test]
    fn a_family_without_a_route_is_left_alone() {
        let mut fake = system();
        fake.routes.remove(&(WIFI, true));
        let mut order = Order::new(fake, Vec::new());
        order.choose(WIFI, &[ETHERNET]).unwrap();
        assert_eq!(order.system.metrics[&(ETHERNET, true)], automatic(25));
    }
}
