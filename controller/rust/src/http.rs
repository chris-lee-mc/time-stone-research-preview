//! Bounded HTTP/1 framing shared by the advisory bridge and mTLS broker.

use crate::{Error, Result};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const MAX_HEADER_BYTES: usize = 8192;
const MAX_HEADERS: usize = 48;
const MAX_CONNECTIONS: usize = 32;
const HEADER_END: &[u8] = b"\r\n\r\n";

pub(crate) struct Request {
    pub(crate) method: String,
    pub(crate) path: String,
    headers: Vec<(String, Vec<u8>)>,
    pub(crate) body: Vec<u8>,
}

impl Request {
    pub(crate) fn headers(&self, name: &str) -> impl Iterator<Item = &[u8]> {
        self.headers.iter().filter_map(move |(key, value)| {
            key.eq_ignore_ascii_case(name).then_some(value.as_slice())
        })
    }

    pub(crate) fn header(&self, name: &str) -> Option<&[u8]> {
        let mut matches = self.headers(name);
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }

    pub(crate) fn has_header(&self, name: &str) -> bool {
        self.headers(name).next().is_some()
    }

    pub(crate) fn is_json(&self) -> bool {
        self.header("Content-Type")
            .and_then(|value| std::str::from_utf8(value).ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
    }
}

fn header_bytes(stream: &mut impl BufRead) -> Result<Vec<u8>> {
    let mut buffer = Vec::with_capacity(512);
    // BufReader avoids a network read per byte, while this stops exactly at
    // the header boundary and retains any prefetched body in the same stream.
    while buffer.len() < MAX_HEADER_BYTES {
        let bytes = stream.fill_buf()?;
        if bytes.is_empty() {
            break;
        }
        let byte = bytes[0];
        stream.consume(1);
        buffer.push(byte);
        if buffer.ends_with(HEADER_END) {
            return Ok(buffer);
        }
    }
    Err(Error("invalid HTTP header"))
}

fn body_bytes(
    stream: &mut impl BufRead,
    headers: &[httparse::Header<'_>],
    limit: usize,
) -> Result<Vec<u8>> {
    if headers
        .iter()
        .any(|header| header.name.eq_ignore_ascii_case("Transfer-Encoding"))
    {
        return Err(Error("unsupported HTTP framing"));
    }
    let mut lengths = headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("Content-Length"));
    let length = lengths.next().ok_or(Error("missing Content-Length"))?;
    if lengths.next().is_some() || !length.value.iter().all(u8::is_ascii_digit) {
        return Err(Error("invalid Content-Length"));
    }
    let length = std::str::from_utf8(length.value)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|size| *size > 0 && *size <= limit)
        .ok_or(Error("invalid Content-Length"))?;
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    Ok(body)
}

pub(crate) fn read_request(stream: &mut impl Read, limit: usize) -> Result<Request> {
    let mut stream = BufReader::new(stream);
    let head = header_bytes(&mut stream)?;
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut request = httparse::Request::new(&mut headers);
    if !matches!(request.parse(&head), Ok(httparse::Status::Complete(_))) {
        return Err(Error("invalid HTTP request"));
    }
    let method = request
        .method
        .ok_or(Error("missing HTTP method"))?
        .to_owned();
    let path = request.path.ok_or(Error("missing HTTP path"))?.to_owned();
    let body = body_bytes(&mut stream, request.headers, limit)?;
    let headers = request
        .headers
        .iter()
        .map(|header| (header.name.to_owned(), header.value.to_vec()))
        .collect();
    Ok(Request {
        method,
        path,
        headers,
        body,
    })
}

pub(crate) fn read_response(stream: &mut impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut stream = BufReader::new(stream);
    let head = header_bytes(&mut stream)?;
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut response = httparse::Response::new(&mut headers);
    if !matches!(response.parse(&head), Ok(httparse::Status::Complete(_)))
        || response.code != Some(200)
    {
        return Err(Error("remote request refused"));
    }
    body_bytes(&mut stream, response.headers, limit)
}

pub(crate) fn write_response(
    stream: &mut impl Write,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> Result<()> {
    write!(
        stream,
        "HTTP/1.0 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}

/// A fixed deadline covers both TLS and HTTP I/O, including slow partial reads.
pub(crate) struct DeadlineStream {
    socket: TcpStream,
    deadline: Instant,
}

impl DeadlineStream {
    pub(crate) fn new(socket: TcpStream, lifetime: Duration) -> Self {
        Self {
            socket,
            deadline: Instant::now() + lifetime,
        }
    }

    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    fn remaining(&self) -> std::io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|duration| !duration.is_zero())
            .ok_or(std::io::ErrorKind::TimedOut.into())
    }
}

impl Read for DeadlineStream {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.socket.set_read_timeout(Some(self.remaining()?))?;
        self.socket.read(buffer)
    }
}

impl Write for DeadlineStream {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.socket.set_write_timeout(Some(self.remaining()?))?;
        self.socket.write(buffer)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.socket.flush()
    }
}

fn accept_backoff(error: &std::io::Error) -> Option<Duration> {
    use std::io::ErrorKind::{ConnectionAborted, ConnectionReset, Interrupted, WouldBlock};

    match error.kind() {
        ConnectionAborted | ConnectionReset | Interrupted => Some(Duration::ZERO),
        WouldBlock => Some(Duration::from_millis(5)),
        _ if error.raw_os_error().is_some_and(|code| {
            [
                rustix::io::Errno::MFILE,
                rustix::io::Errno::NFILE,
                rustix::io::Errno::NOBUFS,
                rustix::io::Errno::NOMEM,
            ]
            .iter()
            .any(|error| error.raw_os_error() == code)
        }) =>
        {
            Some(Duration::from_millis(25))
        }
        _ => None,
    }
}

pub(crate) fn serve(
    listener: TcpListener,
    stop: Option<Arc<AtomicBool>>,
    handle: impl Fn(TcpStream) + Send + Sync + 'static,
) -> Result<()> {
    if stop.is_some() {
        listener.set_nonblocking(true)?;
    }
    let workers = Arc::new(AtomicUsize::new(0));
    let handle = Arc::new(handle);
    while stop
        .as_ref()
        .is_none_or(|stop| !stop.load(Ordering::Acquire))
    {
        let socket = match listener.accept() {
            Ok((socket, _)) => socket,
            Err(error) => {
                let Some(backoff) = accept_backoff(&error) else {
                    return Err(error.into());
                };
                if !backoff.is_zero() {
                    std::thread::sleep(backoff);
                }
                continue;
            }
        };
        if workers.load(Ordering::Acquire) >= MAX_CONNECTIONS {
            continue;
        }
        if socket.set_nonblocking(false).is_err() {
            continue;
        }
        let worker_count = workers.clone();
        let worker = handle.clone();
        workers.fetch_add(1, Ordering::Release);
        let started = std::thread::Builder::new().spawn(move || {
            struct Guard(Arc<AtomicUsize>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                }
            }
            let _guard = Guard(worker_count);
            worker(socket);
        });
        if started.is_err() {
            workers.fetch_sub(1, Ordering::Release);
        }
    }
    while workers.load(Ordering::Acquire) != 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_and_resource_errors_retry_with_bounded_backoff() {
        use std::io::{Error, ErrorKind};

        for kind in [
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionAborted,
            ErrorKind::Interrupted,
        ] {
            assert_eq!(accept_backoff(&Error::from(kind)), Some(Duration::ZERO));
        }
        for error in [
            rustix::io::Errno::MFILE,
            rustix::io::Errno::NFILE,
            rustix::io::Errno::NOBUFS,
        ] {
            let delay = accept_backoff(&Error::from_raw_os_error(error.raw_os_error())).unwrap();
            assert!((Duration::from_millis(10)..=Duration::from_millis(50)).contains(&delay));
        }
        assert_eq!(
            accept_backoff(&Error::from(ErrorKind::PermissionDenied)),
            None
        );
    }
}
