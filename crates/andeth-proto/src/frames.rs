//! Ethernet frames on the relay stream: a little-endian u16 length, then the frame.

use std::io::{self, Read};

const PREFIX: usize = 2;
pub const MAX_FRAME: usize = 2048;

pub fn push(out: &mut Vec<u8>, frame: &[u8]) -> bool {
    if frame.is_empty() || frame.len() > MAX_FRAME {
        return false;
    }
    out.extend_from_slice(&(frame.len() as u16).to_le_bytes());
    out.extend_from_slice(frame);
    true
}

/// Reassembles frames from the stream in one fixed buffer.
pub struct FrameReader {
    buffer: Box<[u8]>,
    start: usize,
    end: usize,
}

impl FrameReader {
    pub fn new(capacity: usize) -> Self {
        Self {
            buffer: vec![0; capacity.max(PREFIX + MAX_FRAME)].into_boxed_slice(),
            start: 0,
            end: 0,
        }
    }

    /// Reads once. Returns the byte count, zero at end of stream.
    pub fn fill(&mut self, from: &mut impl Read) -> io::Result<usize> {
        self.buffer.copy_within(self.start..self.end, 0);
        self.end -= self.start;
        self.start = 0;
        let n = from.read(&mut self.buffer[self.end..])?;
        self.end += n;
        Ok(n)
    }

    /// The next whole frame, or `None` until more has been read.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> io::Result<Option<&[u8]>> {
        let have = &self.buffer[self.start..self.end];
        if have.len() < PREFIX {
            return Ok(None);
        }
        let len = u16::from_le_bytes([have[0], have[1]]) as usize;
        if len == 0 || len > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("relay frame of {len} bytes"),
            ));
        }
        if have.len() < PREFIX + len {
            return Ok(None);
        }
        let at = self.start + PREFIX;
        self.start = at + len;
        Ok(Some(&self.buffer[at..at + len]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dribble(Vec<u8>, usize);

    impl Read for Dribble {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let n = self.1.min(self.0.len()).min(out.len());
            out[..n].copy_from_slice(&self.0[..n]);
            self.0.drain(..n);
            Ok(n)
        }
    }

    #[test]
    fn frames_survive_any_split() {
        let frames: Vec<Vec<u8>> = [14, 60, 1514, 2048].map(|n| vec![n as u8; n]).to_vec();
        let mut stream = Vec::new();
        for f in &frames {
            assert!(push(&mut stream, f));
        }
        for step in [1, 2, 3, 7, 1000, 100_000] {
            let mut from = Dribble(stream.clone(), step);
            let mut reader = FrameReader::new(0);
            let mut got = Vec::new();
            while reader.fill(&mut from).unwrap() > 0 {
                while let Some(f) = reader.next().unwrap() {
                    got.push(f.to_vec());
                }
            }
            assert_eq!(got, frames, "step {step}");
        }
    }

    #[test]
    fn impossible_lengths_are_errors() {
        for len in [0u16, 2049, u16::MAX] {
            let mut from = Dribble(len.to_le_bytes().to_vec(), 2);
            let mut reader = FrameReader::new(0);
            reader.fill(&mut from).unwrap();
            assert!(reader.next().is_err());
        }
    }

    #[test]
    fn oversized_and_empty_frames_are_not_sent() {
        let mut out = Vec::new();
        assert!(!push(&mut out, &[]));
        assert!(!push(&mut out, &[0; MAX_FRAME + 1]));
        assert!(out.is_empty());
    }
}
