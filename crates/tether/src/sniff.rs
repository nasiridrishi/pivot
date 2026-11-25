use std::cell::RefCell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, Instant};

use andeth_rndis::consts::{
    HOST_MAX_TRANSFER, PACKET_TYPE_BROADCAST, PACKET_TYPE_DIRECTED, PACKET_TYPE_MULTICAST,
};
use andeth_rndis::data::Packets;
use andeth_rndis::session::{ControlPipe, Event, Session};
use andeth_usb::transport::{self, BulkReader};
use anyhow::Context;
use tetherd::device::open_only_function;
use tetherd::setup;
use tracing::{debug, error, info};

use crate::capture::{self, Log, Recorder};
use crate::ethernet;

const QUEUED_TRANSFERS: usize = 4;
const CONTROL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(clap::Args)]
pub struct Args {
    /// How long to listen
    #[arg(long, default_value_t = 10, value_name = "SECONDS")]
    seconds: u64,
    /// Write control messages and raw bulk transfers to this directory. They contain real
    /// addresses and traffic
    #[arg(long, value_name = "DIR")]
    capture: Option<PathBuf>,
}

#[derive(Default)]
struct Counters {
    transfers: u64,
    frames: u64,
    bytes: u64,
    errors: u64,
    most_per_transfer: u64,
}

pub fn run(args: &Args) -> anyhow::Result<ExitCode> {
    let (device, function) = open_only_function()?;
    let claimed = transport::claim(&device, &function)?;
    let log = Rc::new(RefCell::new(Log::new()));
    let mut session = Session::new(Recorder {
        inner: claimed.control,
        log: log.clone(),
    });

    let outcome = setup::initialize(&mut session).and_then(|_| {
        // Reading starts before the filter opens so the first frames are not lost.
        let mut reader = BulkReader::start(
            &claimed.data,
            function.bulk_in.address,
            QUEUED_TRANSFERS,
            HOST_MAX_TRANSFER as usize,
        )?;
        session.set_packet_filter(
            PACKET_TYPE_DIRECTED | PACKET_TYPE_MULTICAST | PACKET_TYPE_BROADCAST,
        )?;
        println!("listening for {} s", args.seconds);
        listen(
            &mut session,
            &mut reader,
            Duration::from_secs(args.seconds),
            &log,
        )
    });
    report_events(&mut session);
    if let Some(dir) = &args.capture {
        capture::write(dir, &log.borrow())?;
    }

    let c = outcome?;
    println!(
        "{} frames, {} bytes, {} transfers, at most {} frames per transfer, {} errors",
        c.frames, c.bytes, c.transfers, c.most_per_transfer, c.errors
    );
    if c.frames == 0 {
        println!("No frames arrived. The link may be idle or stalled; sniff cannot tell which.");
    }
    Ok(if c.errors == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn listen<P: ControlPipe>(
    session: &mut Session<P>,
    reader: &mut BulkReader,
    duration: Duration,
    log: &RefCell<Log>,
) -> anyhow::Result<Counters> {
    let mut counters = Counters::default();
    let start = Instant::now();
    let mut next_control = start + CONTROL_INTERVAL;
    while start.elapsed() < duration {
        let wait = next_control
            .saturating_duration_since(Instant::now())
            .min(duration.saturating_sub(start.elapsed()));
        reader
            .next(wait, |transfer| {
                log.borrow_mut().push(("bulk", transfer.to_vec()));
                show(transfer, start.elapsed(), &mut counters);
            })
            .context("bulk IN failed")?;
        if Instant::now() >= next_control {
            session.service()?;
            report_events(session);
            next_control += CONTROL_INTERVAL;
        }
    }
    Ok(counters)
}

fn show(transfer: &[u8], elapsed: Duration, counters: &mut Counters) {
    counters.transfers += 1;
    let mut in_transfer = 0;
    for packet in Packets::new(transfer) {
        match packet {
            Ok(frame) => {
                in_transfer += 1;
                counters.frames += 1;
                counters.bytes += frame.len() as u64;
                match ethernet::summary(frame) {
                    Some(line) => println!("{:8.3}  {line}", elapsed.as_secs_f64()),
                    None => {
                        counters.errors += 1;
                        error!(bytes = frame.len(), "frame shorter than an Ethernet header");
                    }
                }
            }
            Err(e) => {
                counters.errors += 1;
                error!(error = %e, transfer = transfer.len(), "bad transfer");
            }
        }
    }
    debug!(bytes = transfer.len(), frames = in_transfer, "transfer");
    counters.most_per_transfer = counters.most_per_transfer.max(in_transfer);
}

fn report_events<P: ControlPipe>(session: &mut Session<P>) {
    for event in session.take_events() {
        match event {
            Event::Status(status) => info!(status = format_args!("{status:#010x}"), "status"),
            other => info!(event = ?other, "unsolicited message"),
        }
    }
}
