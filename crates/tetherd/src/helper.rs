//! Client for `tether-helper`.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use andeth_proto::{Outcome, REPLY_LEN, Reply, Request, fd};
use anyhow::{Context, bail};

/// Longer than the helper may wait for the DHCP client.
const TIMEOUT: Duration = Duration::from_secs(20);

/// Closing the connection makes the helper remove whatever it created.
pub struct Helper {
    socket: UnixStream,
}

impl Helper {
    pub fn connect(path: &Path) -> anyhow::Result<Self> {
        let socket = UnixStream::connect(path)
            .with_context(|| format!("could not reach tether-helper at {}", path.display()))?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        let mut helper = Self { socket };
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

    pub fn destroy(&mut self) -> anyhow::Result<()> {
        self.call(Request::Destroy).map(drop)
    }

    fn call(&mut self, request: Request) -> anyhow::Result<Reply> {
        Ok(self.exchange(request)?.0)
    }

    fn exchange(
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
        match reply.outcome {
            Outcome::Done => Ok((reply, fd)),
            Outcome::System(errno) => bail!(
                "tether-helper could not carry out {request:?}: {}",
                std::io::Error::from_raw_os_error(errno)
            ),
            Outcome::Dhcp => bail!(
                "macOS would not run DHCP on the new interface; the helper's log has the reason"
            ),
            other => bail!("tether-helper refused {request:?}: {other:?}"),
        }
    }
}
