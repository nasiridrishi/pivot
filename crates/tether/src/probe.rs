use std::cell::RefCell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use andeth_rndis::consts::MAC_LEN;
use andeth_rndis::control::InitComplete;
use andeth_rndis::session::{ControlPipe, Session};
use andeth_usb::transport;
use tetherd::device::open_only_function;
use tetherd::setup;
use tracing::info;

use crate::capture::{self, Log, Recorder};
use crate::ethernet::Mac;

#[derive(clap::Args)]
pub struct Args {
    /// Write every control message to this directory. They contain the link's MAC address
    #[arg(long, value_name = "DIR")]
    capture: Option<PathBuf>,
    /// Also send KEEPALIVE and RESET
    #[arg(long)]
    exercise: bool,
}

pub fn run(args: &Args) -> anyhow::Result<ExitCode> {
    let (device, function) = open_only_function()?;
    let claimed = transport::claim(&device, &function)?;
    println!(
        "claimed control=if{} data=if{} as uid {}",
        function.control_interface,
        function.data_interface,
        // SAFETY: geteuid has no preconditions and cannot fail.
        unsafe { libc::geteuid() }
    );

    let log = Rc::new(RefCell::new(Log::new()));
    let mut session = Session::new(Recorder {
        inner: claimed.control,
        log: log.clone(),
    });
    let outcome = handshake(&mut session, args.exercise);
    for event in session.take_events() {
        info!(?event, "unsolicited message");
    }
    if let Some(dir) = &args.capture {
        capture::write(dir, &log.borrow())?;
    }
    drop(claimed.data);

    let report = outcome?;
    print_report(&report);
    Ok(ExitCode::SUCCESS)
}

struct Report {
    drained: usize,
    init: InitComplete,
    mac: [u8; MAC_LEN],
    max_frame: u32,
    exercised: Option<bool>,
}

fn handshake<P: ControlPipe>(session: &mut Session<P>, exercise: bool) -> anyhow::Result<Report> {
    let (drained, init) = setup::initialize(session)?;
    let mac = session.host_mac()?;
    let max_frame = session.max_frame_size()?;
    let exercised = if exercise {
        session.keepalive()?;
        Some(session.reset()?)
    } else {
        None
    };
    Ok(Report {
        drained,
        init,
        mac,
        max_frame,
        exercised,
    })
}

fn print_report(r: &Report) {
    let i = &r.init;
    if r.drained > 0 {
        println!("discarded {} stale responses", r.drained);
    }
    println!("RNDIS version        {}.{}", i.major, i.minor);
    println!("device flags         {:#x}", i.device_flags);
    println!("medium               {}", i.medium);
    println!("max packets/message  {}", i.max_packets_per_message);
    println!("max transfer size    {} bytes", i.max_transfer_size);
    println!("packet alignment     2^{}", i.packet_alignment);
    println!(
        "host MAC             {}  (assigned by the phone to the Mac's end)",
        Mac(&r.mac)
    );
    println!("max frame size       {} bytes", r.max_frame);
    if let Some(lost) = r.exercised {
        println!("KEEPALIVE            answered");
        println!("RESET                answered, addressing reset={lost}");
    }
}
