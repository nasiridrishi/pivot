//! The data path must not allocate per packet.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use andeth_rndis::data::{Batch, BatchLimits, Packets};

thread_local! {
    static COUNT: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

// SAFETY: every call is forwarded unchanged to the system allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNT.with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        COUNT.with(|c| c.set(c.get() + 1));
        unsafe { System.realloc(p, layout, size) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn encoding_and_decoding_do_not_allocate() {
    let limits = BatchLimits {
        max_transfer: 23700,
        max_packets: 15,
        alignment: 16,
        usb_packet: 1024,
    };
    let frame = [3u8; 1514];
    let mut buffer = Vec::with_capacity(limits.max_transfer);
    let before = COUNT.with(Cell::get);
    let mut frames = 0;
    for _ in 0..1000 {
        let mut batch = Batch::new(limits, buffer);
        while batch.push(&frame) {}
        buffer = batch.finish();
        frames += Packets::new(&buffer).filter(Result::is_ok).count();
    }
    let allocations = COUNT.with(Cell::get) - before;
    assert_eq!((frames, allocations), (15 * 1000, 0));
}
