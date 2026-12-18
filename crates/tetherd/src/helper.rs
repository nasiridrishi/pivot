//! Client for `tether-helper`.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use andeth_proto::{Outcome, REPLY_LEN, Reply, Request, Routing, fd};
use anyhow::{Context, bail};

/// Longer than the helper may wait for the DHCP client.
const TIMEOUT: Duration = Duration::from_secs(20);

/// Closing the connection makes the helper remove whatever it created.
pub struct Helper {
    socket: UnixStream,
    /// Set when an exchange failed part way, after which requests and replies no longer pair.
    broken: bool,
}

impl Helper {
    pub fn connect(path: &Path) -> anyhow::Result<Self> {
        let socket = UnixStream::connect(path)
            .with_context(|| format!("could not reach tether-helper at {}", path.display()))?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        let mut helper = Self {
            socket,
            broken: false,
        };
        helper.call(Request::Hello)?;
        Ok(helper)
    }

    pub fn create(&mut self, mac: [u8; 6], mtu: u16) -> anyhow::Result<(String, UnixStream)> {
        let (reply, relay) = self.exchange(Request::Create { mac, mtu })?;
        let relay = relay.context("the helper sent no relay socket")?;
        Ok((reply.interface, relay.into()))
    }

    pub fn status(&mut self) -> anyhow::Result<Reply> {
        self.call(Request::Status)
    }

    pub fn set_link(&mut self, up: bool) -> anyhow::Result<()> {
        self.call(Request::LinkState { up }).map(drop)
    }

    pub fn set_routing(&mut self, routing: Routing) -> anyhow::Result<()> {
        self.call(Request::Route(routing)).map(drop)
    }

    pub fn destroy(&mut self) -> anyhow::Result<()> {
        self.call(Request::Destroy).map(drop)
    }

    pub fn prefer(&mut self, unit: Option<u8>) -> anyhow::Result<()> {
        self.call(Request::Prefer(unit)).map(drop)
    }

    fn call(&mut self, request: Request) -> anyhow::Result<Reply> {
        Ok(self.exchange(request)?.0)
    }

    fn exchange(
        &mut self,
        request: Request,
    ) -> anyhow::Result<(Reply, Option<std::os::fd::OwnedFd>)> {
        self.broken = true;
        let answer = self.transfer(request)?;
        self.broken = false;
        let (reply, fd) = answer;
        match reply.outcome {
            Outcome::Done => Ok((reply, fd)),
            Outcome::System(errno) => bail!(
                "tether-helper could not carry out {request:?}: {}",
                std::io::Error::from_raw_os_error(errno)
            ),
            Outcome::Dhcp => bail!(
                "macOS would not run DHCP on the new interface; the helper's log has the reason"
            ),
            Outcome::BadRequest if matches!(request, Request::Prefer(_)) => bail!(
                "the installed tether-helper is older than this tetherd; run tether install again"
            ),
            other => bail!("tether-helper refused {request:?}: {other:?}"),
        }
    }

    fn transfer(
        &mut self,
        request: Request,
    ) -> anyhow::Result<(Reply, Option<std::os::fd::OwnedFd>)> {
        self.socket
            .write_all(&request.encode())
            .context("could not write to tether-helper")?;
        let mut bytes = [0; REPLY_LEN];
        let fd = fd::receive(&self.socket, &mut bytes)
            .context("tether-helper did not answer; it may be serving another client")?;
        let reply = Reply::decode(&bytes).context("tether-helper sent an unreadable reply")?;
        Ok((reply, fd))
    }
}

/// The one connection to the helper, which serves a single client. The supervisor and the
/// monitor both use it. It is open only while it holds a link or a preference, because the
/// helper removes both when it closes.
pub struct Shared {
    path: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    helper: Option<Helper>,
    has_link: bool,
    preferred: Option<u8>,
}

impl Shared {
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
            state: Mutex::default(),
        }
    }

    /// Fails if the helper cannot be reached.
    pub fn check(&self) -> anyhow::Result<()> {
        self.with(|_| Ok(()))
    }

    pub fn create(&self, mac: [u8; 6], mtu: u16) -> anyhow::Result<(String, UnixStream)> {
        self.with_state(|helper, state| {
            let made = helper.create(mac, mtu)?;
            state.has_link = true;
            Ok(made)
        })
    }

    pub fn set_link(&self, up: bool) -> anyhow::Result<()> {
        self.with(|h| h.set_link(up))
    }

    pub fn set_routing(&self, routing: Routing) -> anyhow::Result<()> {
        self.with(|h| h.set_routing(routing))
    }

    pub fn destroy(&self) -> anyhow::Result<()> {
        if self.lock().helper.is_none() {
            return Ok(());
        }
        self.with_state(|helper, state| {
            state.has_link = false;
            helper.destroy()
        })
    }

    /// The unit of the built-in interface that comes first, as far as the helper has confirmed.
    pub fn preferred(&self) -> Option<u8> {
        self.lock().preferred
    }

    pub fn prefer(&self, unit: Option<u8>) -> anyhow::Result<()> {
        if unit.is_none() && self.lock().helper.is_none() {
            return Ok(());
        }
        self.with_state(|helper, state| {
            state.preferred = None;
            helper.prefer(unit)?;
            state.preferred = unit;
            Ok(())
        })
    }

    fn with<T>(&self, f: impl FnOnce(&mut Helper) -> anyhow::Result<T>) -> anyhow::Result<T> {
        self.with_state(|helper, _| f(helper))
    }

    fn with_state<T>(
        &self,
        f: impl FnOnce(&mut Helper, &mut State) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let mut state = self.lock();
        let mut helper = match state.helper.take() {
            Some(helper) => helper,
            None => Helper::connect(&self.path)?,
        };
        let result = f(&mut helper, &mut state);
        if helper.broken {
            *state = State::default();
        } else if state.has_link || state.preferred.is_some() {
            state.helper = Some(helper);
        }
        result
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("helper lock poisoned")
    }
}
