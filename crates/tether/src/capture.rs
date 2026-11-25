use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use andeth_rndis::session::ControlPipe;
use andeth_usb::transport::UsbControl;
use anyhow::Context;

pub type Log = Vec<(&'static str, Vec<u8>)>;

pub struct Recorder {
    pub inner: UsbControl,
    pub log: Rc<RefCell<Log>>,
}

impl ControlPipe for Recorder {
    type Error = <UsbControl as ControlPipe>::Error;

    fn send(&mut self, message: &[u8]) -> Result<(), Self::Error> {
        self.log.borrow_mut().push(("out", message.to_vec()));
        self.inner.send(message)
    }

    fn receive(&mut self) -> Result<Option<Vec<u8>>, Self::Error> {
        let response = self.inner.receive()?;
        if let Some(bytes) = &response {
            self.log.borrow_mut().push(("in", bytes.clone()));
        }
        Ok(response)
    }

    fn wait_ready(&mut self, timeout: Duration) -> Result<(), Self::Error> {
        self.inner.wait_ready(timeout)
    }
}

pub fn write(dir: &Path, log: &Log) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("could not create {}", dir.display()))?;
    for (i, (direction, bytes)) in log.iter().enumerate() {
        let path = dir.join(format!("{i:02}_{direction}.bin"));
        std::fs::write(&path, bytes)
            .with_context(|| format!("could not write {}", path.display()))?;
    }
    println!("captured {} messages to {}", log.len(), dir.display());
    Ok(())
}
