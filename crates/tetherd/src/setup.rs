use std::time::Duration;

use andeth_rndis::control::InitComplete;
use andeth_rndis::session::{ControlPipe, Session};
use anyhow::Context;
use tracing::warn;

/// Drains old responses and sends INITIALIZE, with one retry.
pub fn initialize<P: ControlPipe>(
    session: &mut Session<P>,
) -> anyhow::Result<(usize, InitComplete)> {
    let drained = session.drain().context("could not drain old responses")?;
    match session.initialize() {
        Ok(init) => Ok((drained, init)),
        Err(first) => {
            warn!(error = %first, "INITIALIZE failed, retrying once");
            std::thread::sleep(Duration::from_millis(100));
            session.drain().context("could not drain before retry")?;
            Ok((drained, session.initialize()?))
        }
    }
}
