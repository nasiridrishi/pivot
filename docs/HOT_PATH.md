# Hot path

What happens to each frame, where it is copied, and what is allocated.

## Phone to Mac

| Step | Copies of the frame | System calls |
|---|---|---|
| USB transfer arrives in a reused 16 KB buffer | kernel to user, by IOKit | one completion per transfer |
| `Packets` finds the frames | none, it borrows | none |
| `frames::push` adds a length prefix | 1 | none |
| `tetherd` writes the relay socket | 1, into the kernel | one per USB transfer |
| helper reads the relay socket | 1, out of the kernel | one per read, up to 256 KB |
| helper writes BPF | 1, into an mbuf | **one per frame** |

## Mac to phone

| Step | Copies of the frame | System calls |
|---|---|---|
| helper reads BPF | 1, out of the kernel | one per BPF read |
| `frames::push` | 1 | none |
| helper writes the relay socket | 1, into the kernel | one per BPF read |
| `tetherd` reads the relay socket | 1, out of the kernel | one per read |
| `Batch::push` writes the RNDIS header and the frame in place | 1 | none |
| USB transfer is queued | user to kernel, by IOKit | one submission per transfer |

## Allocations

- None per packet in andeth's own code. `tests/allocations.rs` counts them for encoding and
  decoding. The relay and data-path loops reuse fixed buffers; that was checked by reading.
- nusb keeps one idle transfer per endpoint. When several bulk OUT transfers finish between
  submissions, the extra ones are freed and allocated again. That is per transfer, not per
  packet, and has not been measured.

## Where time would go

- The BPF write per frame towards the Mac is the largest avoidable cost. The kernel has a batch
  write ioctl (`BIOCSBATCHWRITE`), but the public SDK does not declare it.
- The relay costs two copies and two system calls per batch that passing the BPF descriptor
  would avoid. Passing it is unsafe, because a holder can rebind it to another interface.

## Measurement

2026-11-25, macOS 27.2.1, Apple Silicon, Galaxy S23 Ultra over USB 3, mobile data, release build.
100 MB from a public server over four connections, `feth0` only:

- 26.4 Mbit/s over 33.7 s
- 119,806 frames in and 96,602 out, no errors, none dropped
- 35,101 bulk OUT transfers, 2.75 frames each
- CPU: `tetherd` 2.21 s (7% of one core), the helper's worker 1.55 s (5%)

The mobile network probably set the speed, so this is not the limit of the link or of andeth.
The four connections finished at 0.7 to 2.0 MB/s each. Upload was not measured.
