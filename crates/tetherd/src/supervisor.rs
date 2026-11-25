//! Keeps the link up: waits for a phone, connects, and starts again when the link ends.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use andeth_rndis::consts::{
    DATA_HEADER_LEN, ETHERNET_HEADER_LEN, PACKET_TYPE_BROADCAST, PACKET_TYPE_DIRECTED,
    PACKET_TYPE_MULTICAST, STATUS_MEDIA_CONNECT, STATUS_MEDIA_DISCONNECT,
};
use andeth_rndis::control::InitComplete;
use andeth_rndis::session::Session;
use andeth_usb::transport;
use anyhow::Context;
use futures_lite::StreamExt;
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::datapath::{self, Control, Counters};
use crate::device;
use crate::helper::Helper;
use crate::setup;

const FILTER: u32 = PACKET_TYPE_DIRECTED | PACKET_TYPE_MULTICAST | PACKET_TYPE_BROADCAST;
/// Covers a hotplug event that was missed.
const RESCAN: Duration = Duration::from_secs(10);
/// A hotplug event can come before the device's interfaces are published, so scans repeat
/// quickly for a while after one.
const SETTLE_SCAN: Duration = Duration::from_millis(300);
const SETTLE: Duration = Duration::from_secs(6);
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(30);
/// A link that lasted this long starts its retries over.
const STABLE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// No phone offers tethering.
    Waiting,
    Connecting,
    Connected,
    /// The last attempt failed and another follows.
    Retrying,
    /// The user asked for no connection.
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub state: State,
    /// Seconds since the Unix epoch.
    pub since: u64,
    pub interface: Option<String>,
    pub host_mac: Option<String>,
    pub mtu: Option<u16>,
    pub device: Option<DeviceLimits>,
    /// False between the phone's media-disconnect and media-connect indications.
    pub media_up: bool,
    pub links: u64,
    pub last_error: Option<String>,
    pub counters: CounterValues,
    pub version: String,
}

/// From INITIALIZE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceLimits {
    pub rndis_version: (u32, u32),
    pub max_packets_per_message: u32,
    pub max_transfer_size: u32,
    pub packet_alignment_bytes: u32,
}

impl From<&InitComplete> for DeviceLimits {
    fn from(i: &InitComplete) -> Self {
        Self {
            rndis_version: (i.major, i.minor),
            max_packets_per_message: i.max_packets_per_message,
            max_transfer_size: i.max_transfer_size,
            packet_alignment_bytes: 1u32.checked_shl(i.packet_alignment).unwrap_or(0),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CounterValues {
    pub rx_frames: u64,
    pub rx_bytes: u64,
    pub rx_errors: u64,
    pub tx_frames: u64,
    pub tx_bytes: u64,
    pub tx_transfers: u64,
    pub tx_dropped: u64,
}

impl From<&Counters> for CounterValues {
    fn from(c: &Counters) -> Self {
        Self {
            rx_frames: c.rx_frames.load(Relaxed),
            rx_bytes: c.rx_bytes.load(Relaxed),
            rx_errors: c.rx_errors.load(Relaxed),
            tx_frames: c.tx_frames.load(Relaxed),
            tx_bytes: c.tx_bytes.load(Relaxed),
            tx_transfers: c.tx_transfers.load(Relaxed),
            tx_dropped: c.tx_dropped.load(Relaxed),
        }
    }
}

struct Inner {
    status: Status,
    /// Of the current link, or the last one.
    counters: Arc<Counters>,
    quit: bool,
    wanted: bool,
    woken: bool,
    last_hotplug: Option<Instant>,
}

/// Shared between the supervisor, the control socket and signal handling.
pub struct Shared {
    inner: Mutex<Inner>,
    wake: Condvar,
    /// Ends the current link.
    link_stop: AtomicBool,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                status: Status {
                    state: State::Waiting,
                    since: now(),
                    interface: None,
                    host_mac: None,
                    mtu: None,
                    device: None,
                    media_up: true,
                    links: 0,
                    last_error: None,
                    counters: CounterValues::default(),
                    version: env!("CARGO_PKG_VERSION").into(),
                },
                counters: Arc::default(),
                quit: false,
                wanted: true,
                woken: false,
                last_hotplug: None,
            }),
            wake: Condvar::new(),
            link_stop: AtomicBool::new(false),
        }
    }
}

impl Shared {
    pub fn status(&self) -> Status {
        let inner = self.lock();
        let mut status = inner.status.clone();
        status.counters = CounterValues::from(&*inner.counters);
        status
    }

    pub fn quit(&self) {
        self.change(|i| i.quit = true, true);
    }

    pub fn disconnect(&self) {
        self.change(|i| i.wanted = false, true);
    }

    /// Also skips the rest of a retry delay.
    pub fn connect(&self) {
        self.change(|i| i.wanted = true, false);
    }

    fn phone_may_have_changed(&self) {
        self.change(|i| i.last_hotplug = Some(Instant::now()), false);
    }

    fn change(&self, f: impl FnOnce(&mut Inner), end_link: bool) {
        let mut inner = self.lock();
        f(&mut inner);
        inner.woken = true;
        // Stored under the lock, so that `begin` cannot clear a request it has not seen.
        if end_link {
            self.link_stop.store(true, Relaxed);
        }
        self.wake.notify_all();
    }

    /// Arms a new link, unless there should be none.
    fn begin(&self) -> bool {
        let mut inner = self.lock();
        if inner.quit || !inner.wanted {
            return false;
        }
        inner.woken = false;
        self.link_stop.store(false, Relaxed);
        true
    }

    fn set_state(&self, state: State) {
        let mut inner = self.lock();
        if inner.status.state != state {
            inner.status.state = state;
            inner.status.since = now();
            info!(?state, "state");
        }
        if state != State::Connected {
            inner.status.interface = None;
            inner.status.host_mac = None;
            inner.status.mtu = None;
            inner.status.device = None;
            inner.status.media_up = true;
        }
    }

    fn update(&self, f: impl FnOnce(&mut Inner)) {
        f(&mut self.lock());
    }

    fn scan_delay(&self) -> Duration {
        match self.lock().last_hotplug {
            Some(t) if t.elapsed() < SETTLE => SETTLE_SCAN,
            _ => RESCAN,
        }
    }

    /// Returns early if something changed.
    fn wait(&self, timeout: Option<Duration>) {
        let mut inner = self.lock();
        let deadline = timeout.map(|t| Instant::now() + t);
        while !inner.woken {
            inner = match deadline {
                None => self.wake.wait(inner).expect("status lock poisoned"),
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    self.wake
                        .wait_timeout(inner, left)
                        .expect("status lock poisoned")
                        .0
                }
            };
        }
        inner.woken = false;
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("status lock poisoned")
    }
}

enum Attempt {
    NoPhone,
    /// The link was up and ended because it was asked to.
    Ended,
}

/// Runs until `Shared::quit`.
pub fn run(shared: &Arc<Shared>, helper: &Path) {
    watch_hotplug(shared.clone());
    let mut retry = FIRST_RETRY;
    loop {
        if !shared.begin() {
            if shared.lock().quit {
                return;
            }
            shared.set_state(State::Disconnected);
            shared.wait(None);
            continue;
        }
        let mut up_since = None;
        match attempt(shared, helper, &mut up_since) {
            Ok(Attempt::Ended) => {}
            Ok(Attempt::NoPhone) => {
                shared.set_state(State::Waiting);
                retry = FIRST_RETRY;
                shared.wait(Some(shared.scan_delay()));
            }
            Err(e) => {
                let message = format!("{e:#}");
                // The same failure every 30 seconds would fill the log.
                if up_since.is_some() || shared.status().last_error.as_ref() != Some(&message) {
                    warn!(error = message, "link ended");
                } else {
                    debug!(error = message, "link ended as before");
                }
                shared.update(|i| i.status.last_error = Some(message));
                if up_since.is_some_and(|t: Instant| t.elapsed() > STABLE) {
                    retry = FIRST_RETRY;
                }
                // A phone that has left is not a failing phone.
                if matches!(device::find(), Ok(None)) {
                    shared.set_state(State::Waiting);
                    retry = FIRST_RETRY;
                    shared.wait(Some(shared.scan_delay()));
                } else {
                    shared.set_state(State::Retrying);
                    shared.wait(Some(retry));
                    retry = next_retry(retry);
                }
            }
        }
    }
}

fn next_retry(current: Duration) -> Duration {
    (current * 2).min(LAST_RETRY)
}

fn attempt(
    shared: &Shared,
    helper: &Path,
    up_since: &mut Option<Instant>,
) -> anyhow::Result<Attempt> {
    let Some((device, function)) = device::find()? else {
        return Ok(Attempt::NoPhone);
    };
    shared.set_state(State::Connecting);
    let mut helper = Helper::connect(helper)?;
    let claimed = transport::claim(&device, &function)?;
    let mut session = Session::new(claimed.control);
    let (_, init) = setup::initialize(&mut session)?;
    let mac = session.host_mac()?;
    let mtu = mtu(session.max_frame_size()?, init.max_transfer_size)?;
    let pipes = datapath::open(&claimed.data, &function, &init)?;
    let (interface, relay) = helper.create(mac, mtu)?;
    session.set_packet_filter(FILTER)?;

    let counters = Arc::new(Counters::default());
    shared.set_state(State::Connected);
    shared.update(|i| {
        i.counters = counters.clone();
        i.status.links += 1;
        i.status.interface = Some(interface.clone());
        i.status.host_mac = Some(mac.map(|b| format!("{b:02x}")).join(":"));
        i.status.mtu = Some(mtu);
        i.status.device = Some(DeviceLimits::from(&init));
    });
    info!(interface, "link up");
    *up_since = Some(Instant::now());

    let mut on_status = |status| {
        let up = match status {
            STATUS_MEDIA_CONNECT => true,
            STATUS_MEDIA_DISCONNECT => false,
            _ => return,
        };
        shared.update(|i| i.status.media_up = up);
        if let Err(e) = helper.set_link(up) {
            warn!(error = format!("{e:#}"), up, "could not change link state");
        }
    };
    let result = datapath::run(
        &mut session,
        pipes,
        relay,
        &counters,
        &shared.link_stop,
        Control {
            filter: FILTER,
            on_status: &mut on_status,
        },
    );
    if let Err(e) = helper.destroy() {
        warn!(
            error = format!("{e:#}"),
            "the helper did not confirm removal"
        );
    }
    result.map(|()| Attempt::Ended)
}

/// The frame size the phone reports excludes the Ethernet header. One byte of the transfer
/// is kept for padding.
fn mtu(max_frame: u32, max_transfer: u32) -> anyhow::Result<u16> {
    let overhead = (DATA_HEADER_LEN + ETHERNET_HEADER_LEN + 1) as u32;
    let fits = max_transfer
        .checked_sub(overhead)
        .context("the phone's transfer size is too small")?;
    let largest = u32::from(*andeth_proto::MTU_RANGE.end());
    Ok(max_frame.min(fits).min(largest) as u16)
}

fn watch_hotplug(shared: Arc<Shared>) {
    thread::spawn(move || {
        let mut events = match nusb::watch_devices() {
            Ok(events) => events,
            Err(e) => {
                warn!(error = %e, "no hotplug events, rescanning instead");
                return;
            }
        };
        while futures_lite::future::block_on(events.next()).is_some() {
            shared.phone_may_have_changed();
        }
    });
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mtu_is_the_smallest_limit() {
        assert_eq!(mtu(1500, 23700).unwrap(), 1500);
        assert_eq!(mtu(9000, 23700).unwrap(), 1500);
        assert_eq!(mtu(1500, 1558).unwrap(), 1499);
        assert!(mtu(1500, 58).is_err());
    }

    #[test]
    fn retries_slow_down_to_a_limit() {
        let mut t = FIRST_RETRY;
        let mut seen = Vec::new();
        for _ in 0..7 {
            seen.push(t.as_secs());
            t = next_retry(t);
        }
        assert_eq!(seen, [1, 2, 4, 8, 16, 30, 30]);
    }

    #[test]
    fn no_link_begins_after_disconnect_or_quit() {
        let s = Shared::default();
        assert!(s.begin());
        s.disconnect();
        assert!(s.link_stop.load(Relaxed));
        assert!(!s.begin());
        s.connect();
        assert!(s.begin());
        assert!(!s.link_stop.load(Relaxed));
        s.quit();
        assert!(!s.begin());
    }

    #[test]
    fn scans_repeat_quickly_after_a_hotplug_event() {
        let s = Shared::default();
        assert_eq!(s.scan_delay(), RESCAN);
        s.phone_may_have_changed();
        assert_eq!(s.scan_delay(), SETTLE_SCAN);
        s.lock().last_hotplug = Instant::now().checked_sub(SETTLE);
        assert_eq!(s.scan_delay(), RESCAN);
    }

    #[test]
    fn a_request_made_before_waiting_is_not_lost() {
        let s = Shared::default();
        s.connect();
        let start = Instant::now();
        s.wait(Some(Duration::from_secs(5)));
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
