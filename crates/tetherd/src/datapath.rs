//! Moves frames between the phone and the helper's relay socket.

use std::io::{self, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};

use andeth_proto::frames::{self, FrameReader};
use andeth_rndis::consts::HOST_MAX_TRANSFER;
use andeth_rndis::control::InitComplete;
use andeth_rndis::data::{Batch, BatchLimits, Packets};
use andeth_rndis::session::{ControlPipe, Event, Session, SessionError};
use andeth_usb::transport::{BulkReader, BulkWriter};
use anyhow::{Context, bail};
use tracing::{info, warn};

const TRANSFERS: usize = 8;
const RELAY_BUFFER: usize = 256 * 1024;
const TICK: Duration = Duration::from_millis(250);
const CONTROL_TICK: Duration = Duration::from_secs(1);
/// Linux's gadget notes that a USB host sends KEEPALIVE this often (`gadget/function/rndis.c`).
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
/// Far longer than a healthy phone takes to accept a transfer.
const STALL: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub struct Counters {
    pub rx_frames: AtomicU64,
    pub rx_bytes: AtomicU64,
    pub rx_errors: AtomicU64,
    pub tx_frames: AtomicU64,
    pub tx_bytes: AtomicU64,
    pub tx_transfers: AtomicU64,
    pub tx_dropped: AtomicU64,
}

/// Every transfer buffer is this long, whatever the device says it could take.
pub fn batch_limits(init: &InitComplete, usb_packet: usize) -> anyhow::Result<BatchLimits> {
    const LARGEST: usize = 64 * 1024;
    const MAX_ALIGNMENT_SHIFT: u32 = 7;
    if init.packet_alignment > MAX_ALIGNMENT_SHIFT {
        bail!("device asks for alignment 2^{}", init.packet_alignment);
    }
    Ok(BatchLimits {
        max_transfer: (init.max_transfer_size as usize).min(LARGEST),
        max_packets: (init.max_packets_per_message as usize).max(1),
        alignment: 1 << init.packet_alignment,
        usb_packet,
    })
}

/// Runs until `stop` is set, the phone goes away or the helper does.
pub fn run<P: ControlPipe + Send>(
    session: &mut Session<P>,
    pipes: Pipes,
    relay: UnixStream,
    counters: &Counters,
    stop: &AtomicBool,
    control: Control<'_>,
) -> anyhow::Result<()> {
    let Pipes {
        mut reader,
        writer,
        limits,
    } = pipes;
    let to_phone = relay.try_clone()?;
    to_phone.set_read_timeout(Some(TICK))?;
    thread::scope(|scope| {
        let down = scope.spawn(|| {
            let result = phone_to_host(&mut reader, &relay, counters, stop);
            stop.store(true, Relaxed);
            result
        });
        let up = scope.spawn(|| {
            let result = host_to_phone(writer, limits, to_phone, counters, stop);
            stop.store(true, Relaxed);
            result
        });
        let control = control_loop(session, control, stop);
        stop.store(true, Relaxed);
        // Wakes the thread that may be blocked writing. Fails only if already closed.
        let _ = relay.shutdown(Shutdown::Both);
        let down = down.join().expect("phone_to_host panicked");
        let up = up.join().expect("host_to_phone panicked");
        control.and(down).and(up)
    })
}

/// The phone's bulk endpoints.
pub struct Pipes {
    reader: BulkReader,
    writer: BulkWriter,
    limits: BatchLimits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// The phone sent an INDICATE_STATUS with this code.
    Status(u32),
    /// Nothing happened; sent several times a second.
    Tick,
}

/// What the control channel needs besides the session.
pub struct Control<'a> {
    /// Set again after a RESET that lost it.
    pub filter: u32,
    pub notify: &'a mut dyn FnMut(Notice),
}

fn control_loop<P: ControlPipe>(
    session: &mut Session<P>,
    control: Control<'_>,
    stop: &AtomicBool,
) -> anyhow::Result<()> {
    let mut next_keepalive = Instant::now() + KEEPALIVE_INTERVAL;
    let mut next_tick = Instant::now() + CONTROL_TICK;
    while !stop.load(Relaxed) {
        (control.notify)(Notice::Tick);
        thread::sleep(TICK.min(next_tick.saturating_duration_since(Instant::now())));
        if Instant::now() < next_tick {
            continue;
        }
        next_tick += CONTROL_TICK;
        let mut result = session.service();
        if result.is_ok() && Instant::now() >= next_keepalive {
            result = session.keepalive();
            next_keepalive = Instant::now() + KEEPALIVE_INTERVAL;
        }
        match result {
            Ok(()) => {}
            Err(e @ SessionError::Pipe(_)) => return Err(e).context("control channel failed"),
            Err(e) => {
                warn!(error = %e, "resetting the RNDIS session");
                session
                    .recover(control.filter)
                    .context("the phone did not recover from a reset")?;
                info!("RNDIS session reset");
            }
        }
        for event in session.take_events() {
            info!(?event, "message from phone");
            if let Event::Status(status) = event {
                (control.notify)(Notice::Status(status));
            }
        }
    }
    Ok(())
}

fn phone_to_host(
    reader: &mut BulkReader,
    mut relay: &UnixStream,
    counters: &Counters,
    stop: &AtomicBool,
) -> anyhow::Result<()> {
    let mut out = Vec::with_capacity(HOST_MAX_TRANSFER as usize);
    while !stop.load(Relaxed) {
        let got = reader
            .next(TICK, |transfer| {
                out.clear();
                for packet in Packets::new(transfer) {
                    match packet {
                        Ok(frame) if frames::push(&mut out, frame) => {
                            counters.rx_frames.fetch_add(1, Relaxed);
                            counters.rx_bytes.fetch_add(frame.len() as u64, Relaxed);
                        }
                        Ok(frame) => {
                            counters.rx_errors.fetch_add(1, Relaxed);
                            warn!(bytes = frame.len(), "frame from phone has a bad length");
                        }
                        Err(e) => {
                            counters.rx_errors.fetch_add(1, Relaxed);
                            warn!(error = %e, bytes = transfer.len(), "bad transfer from phone");
                        }
                    }
                }
            })
            .context("reading from the phone failed")?;
        if got.is_some()
            && let Err(e) = relay.write_all(&out)
        {
            return closed(e, stop);
        }
    }
    Ok(())
}

fn host_to_phone(
    mut writer: BulkWriter,
    limits: BatchLimits,
    mut relay: UnixStream,
    counters: &Counters,
    stop: &AtomicBool,
) -> anyhow::Result<()> {
    let mut frames = FrameReader::new(RELAY_BUFFER);
    while !stop.load(Relaxed) {
        match frames.fill(&mut relay) {
            Ok(0) => return closed(io::ErrorKind::UnexpectedEof.into(), stop),
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(e) => return closed(e, stop),
        }
        let mut batch = Batch::new(limits, buffer(&mut writer)?);
        while let Some(frame) = frames.next()? {
            if !batch.push(frame) {
                submit(&mut writer, batch, counters);
                batch = Batch::new(limits, buffer(&mut writer)?);
                if !batch.push(frame) {
                    counters.tx_dropped.fetch_add(1, Relaxed);
                    warn!(bytes = frame.len(), "frame does not fit the phone's limits");
                    continue;
                }
            }
            counters.tx_frames.fetch_add(1, Relaxed);
            counters.tx_bytes.fetch_add(frame.len() as u64, Relaxed);
        }
        submit(&mut writer, batch, counters);
    }
    Ok(())
}

fn buffer(writer: &mut BulkWriter) -> anyhow::Result<Vec<u8>> {
    writer
        .buffer(STALL)
        .context("writing to the phone failed")?
        .context("the phone has stopped accepting data; unplug it and plug it in again")
}

fn submit(writer: &mut BulkWriter, batch: Batch, counters: &Counters) {
    let empty = batch.is_empty();
    let transfer = batch.finish();
    if empty {
        writer.release(transfer);
    } else {
        counters.tx_transfers.fetch_add(1, Relaxed);
        writer.submit(transfer);
    }
}

fn closed(e: io::Error, stop: &AtomicBool) -> anyhow::Result<()> {
    if stop.load(Relaxed) {
        Ok(())
    } else {
        Err(e).context("tether-helper closed the link")
    }
}

/// Opens the bulk endpoints for `run`.
pub fn open(
    data: &nusb::Interface,
    function: &andeth_usb::matcher::RndisFunction,
    init: &InitComplete,
) -> anyhow::Result<Pipes> {
    let reader = BulkReader::start(
        data,
        function.bulk_in.address,
        TRANSFERS,
        HOST_MAX_TRANSFER as usize,
    )?;
    let limits = batch_limits(init, usize::from(function.bulk_out.max_packet))?;
    let writer = BulkWriter::start(
        data,
        function.bulk_out.address,
        TRANSFERS,
        limits.max_transfer,
    )?;
    Ok(Pipes {
        reader,
        writer,
        limits,
    })
}
