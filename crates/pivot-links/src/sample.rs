//! Downloads a little through one link to see how fast it arrives.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, Socket, Type};

use crate::Candidate;

/// Cloudflare's own speed test downloads from here. It is near nearly everyone, and gives as
/// many bytes as it is asked for. Without encryption there are no certificates to download.
const HOST: &str = "speed.cloudflare.com";
/// For each of connecting and the first byte.
const PATIENCE: Duration = Duration::from_secs(4);
/// A line that has not delivered by then has shown how slow it is, and is spared the rest.
const LONGEST: Duration = Duration::from_secs(3);
/// More than this of connecting is a packet sent again, not the distance.
const FARTHEST: Duration = Duration::from_millis(200);
const LONGEST_HEADER: usize = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sample {
    /// Bits per second.
    Speed(u64),
    /// No byte came, though the link may answer pings.
    Nothing,
    /// Something else answered, such as the sign-in page of a hotel.
    Odd,
}

pub fn server() -> Option<Ipv4Addr> {
    let found = (HOST, 80).to_socket_addrs().ok()?;
    found
        .filter_map(|address| match address {
            SocketAddr::V4(address) => Some(*address.ip()),
            SocketAddr::V6(_) => None,
        })
        .next()
}

pub fn take(link: &Candidate, server: Ipv4Addr, bytes: u32) -> Sample {
    let started = Instant::now();
    let Ok(stream) = connect(link, SocketAddrV4::new(server, 80)) else {
        return Sample::Nothing;
    };
    let distance = started.elapsed().min(FARTHEST);
    match download(stream, bytes, distance) {
        Ok(sample) => sample,
        Err(_) => Sample::Nothing,
    }
}

/// Leaves through the link whichever one is in use.
fn connect(link: &Candidate, to: SocketAddrV4) -> io::Result<TcpStream> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    // Windows looks the route up among those of the interface that has the source address.
    // macOS does not, and has to be told the interface.
    #[cfg(target_vendor = "apple")]
    socket.bind_device_by_index_v4(std::num::NonZeroU32::new(link.index))?;
    socket.bind(&SocketAddrV4::new(link.address, 0).into())?;
    socket.connect_timeout(&to.into(), PATIENCE)?;
    let stream = TcpStream::from(socket);
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    Ok(stream)
}

fn download(mut stream: impl Read + Write, bytes: u32, distance: Duration) -> io::Result<Sample> {
    let request = format!(
        "GET /__down?bytes={bytes} HTTP/1.1\r\nHost: {HOST}\r\nUser-Agent: Pivot\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;
    let mut part = [0; 16 * 1024];
    let mut header = Vec::new();
    let body = loop {
        let read = stream.read(&mut part)?;
        header.extend_from_slice(&part[..read]);
        if let Some(end) = header.windows(4).position(|four| four == b"\r\n\r\n") {
            break end + 4;
        }
        if read == 0 || header.len() > LONGEST_HEADER {
            return Ok(Sample::Odd);
        }
    };
    if !is_expected(&header[..body], bytes) {
        return Ok(Sample::Odd);
    }
    // The clock starts with the first bytes, so that looking the server up, connecting and
    // its thinking are left out.
    let first = Instant::now();
    let mut left = (bytes as usize).saturating_sub(header.len() - body);
    let mut arrived = 0;
    let mut last = first;
    while left > 0 && first.elapsed() < LONGEST {
        match stream.read(&mut part) {
            Ok(0) => break,
            Ok(read) => {
                left = left.saturating_sub(read);
                arrived += read;
                last = Instant::now();
            }
            // It started, and then stood still.
            Err(_) => {
                last = Instant::now();
                break;
            }
        }
    }
    let took = if left > 0 {
        first.elapsed()
    } else {
        last - first
    };
    Ok(Sample::Speed(speed(arrived, took, distance)))
}

fn is_expected(header: &[u8], bytes: u32) -> bool {
    let header = String::from_utf8_lossy(header).to_ascii_lowercase();
    let mut lines = header.lines();
    let good = lines
        .next()
        .is_some_and(|line| line.split(' ').nth(1) == Some("200"));
    let length = format!("content-length: {bytes}");
    good && lines.any(|line| line.trim() == length)
}

/// A server sends the first bytes in a few steps, each waiting for the last to be confirmed.
/// On a far one that alone takes longer than a slow line would, so it is taken off. That is at
/// most half of the time, since on a slow line the waiting and the moving overlap.
fn speed(bytes: usize, took: Duration, distance: Duration) -> u64 {
    let waiting = distance * if bytes > 64 * 1024 { 3 } else { 2 };
    let moving = took
        .saturating_sub(waiting)
        .max(took / 2)
        .max(Duration::from_millis(1))
        .as_secs_f64();
    (bytes as f64 * 8. / moving) as u64
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// Answers with what it was made with.
    struct Line(Cursor<Vec<u8>>);

    impl Read for Line {
        fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
            self.0.read(to)
        }
    }

    impl Write for Line {
        fn write(&mut self, from: &[u8]) -> io::Result<usize> {
            Ok(from.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn answer(header: &str, body: usize) -> Sample {
        let mut all = header.as_bytes().to_vec();
        all.resize(all.len() + body, 0);
        download(Line(Cursor::new(all)), 65536, Duration::ZERO).unwrap()
    }

    #[test]
    fn only_the_file_that_was_asked_for_counts() {
        let good = "HTTP/1.1 200 OK\r\nContent-Length: 65536\r\n\r\n";
        assert!(matches!(answer(good, 65536), Sample::Speed(_)));
        let moved = "HTTP/1.1 302 Found\r\nLocation: http://hotel/\r\n\r\n";
        assert_eq!(answer(moved, 0), Sample::Odd);
        let page = "HTTP/1.1 200 OK\r\nContent-Length: 900\r\n\r\n";
        assert_eq!(answer(page, 900), Sample::Odd);
        assert_eq!(answer("nonsense", 0), Sample::Odd);
    }

    #[test]
    fn distance_does_not_make_a_line_slow() {
        let ms = Duration::from_millis;
        assert!(speed(131_072, ms(620), ms(200)) > 3_000_000);
        assert!(speed(131_072, ms(700), ms(60)) < 3_000_000);
        assert_eq!(speed(65536, ms(1000), ms(0)), 524_288);
    }
}
