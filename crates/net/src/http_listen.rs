// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A `GET` whose answer has no end to wait for: an event stream (RFC 8620 §7.3, #2405). The head of
//! the answer has a deadline; its body, read a chunk at a time as it comes, has none but silence: a
//! read that brings nothing within the time its caller gives is called off, and so is any wait once
//! the caller says stop. Unlike [`super::stream`] (the update download) there is no total patience
//! and no sink: the body goes back to the caller piece by piece, for as long as the server goes on.

use std::io::{ErrorKind, Read, Write};
use std::time::{Duration, Instant};

use super::{
    LINE_PATIENCE, MAX_INTERRUPTS, MAX_STREAM_CHUNK, Reader, Url, closed, connect_until, head_of, io_problem, nonsense, problem, read_head, too_slow,
    write_all,
};
use crate::NetError;
use crate::transport::Stream;

/// A connection read with [`Stream::read_watched`], and written the same way: every read and write ends
/// once `go_on` says no, also in the middle of a TLS record that comes a byte at a time, and nothing is
/// written after it.
struct Watched<'a, 'b> {
    stream: &'a mut Stream<'static>,
    go_on: &'b mut dyn FnMut() -> bool,
}

impl Read for Watched<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stream.read_watched(buf, self.go_on)
    }
}

impl Watched<'_, '_> {
    /// `step`, again for as long as it gives up waiting for the server and `go_on` says yes.
    fn watched<T>(&mut self, mut step: impl FnMut(&mut Stream<'static>) -> std::io::Result<T>) -> std::io::Result<T> {
        loop {
            if !(self.go_on)() {
                return Err(ErrorKind::TimedOut.into());
            }
            match step(self.stream) {
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                other => return other,
            }
        }
    }
}

impl Write for Watched<'_, '_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.watched(|stream| stream.write(buf))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.watched(Stream::flush)
    }
}

/// How long one read or write waits before the caller's stop and the clock are looked at again.
pub(crate) const LOOK: Duration = Duration::from_millis(250);

/// What a listen that was told to stop ends with.
const STOPPED: &str = "the stream was stopped";
/// What a body that said nothing for longer than it was given ends with.
const SILENT: &str = "the server went silent";

/// What a listen that was told to stop ends with.
pub(crate) fn stopped() -> NetError {
    problem(STOPPED)
}

/// Whether `error` says that the caller stopped the listen.
pub(crate) fn is_stopped(error: &NetError) -> bool {
    matches!(error, NetError::Proto(mailcraft_proto::ProtoError::Io(why)) if why.to_string() == STOPPED)
}

/// Whether `error` says that the body said nothing for as long as it was given.
pub(crate) fn is_silent(error: &NetError) -> bool {
    matches!(error, NetError::Proto(mailcraft_proto::ProtoError::Io(why)) if why.to_string() == SILENT)
}

/// The head of the answer: what [`super::Reply`] keeps of one, without a body.
pub(crate) type Head = super::Reply;

/// How the body is framed, and where in it the reading is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    /// In chunks, at the line that gives the next one's size.
    SizeLine,
    /// In chunks, this many octets of the chunk to go.
    Chunk(u64),
    /// In chunks, at the line ending after a chunk's octets.
    ChunkEnd,
    /// By its `Content-Length`: this many octets to go.
    Length(u64),
    /// To the end of the connection.
    ToClose,
    /// Over.
    Done,
}

/// The body of an open answer, read as it comes. Dropped, the connection is closed.
pub(crate) struct Flow {
    stream: Stream<'static>,
    buf: Vec<u8>,
    start: usize,
    framing: Framing,
    /// The connection has ended.
    ended: bool,
    /// How long a line of the framing may take once its first byte is here.
    pub(crate) line_patience: Duration,
}

/// A connection to `url`'s server (TLS shaken hands over included), all of it by `until`; while it
/// is made, `stop` is looked at a few times a second, and once it says so the call ends
/// ([`is_stopped`]) and the connection that was being made is given up.
/// The name lookup, the TCP connect and the handshake run on a thread of their own, which holds
/// nothing of the caller's and may outlive the call: a name lookup, or a connect to one address,
/// that is under way isn't cut short. Nothing is begun after it.
pub(crate) fn connect(
    url: &Url,
    tls: Option<std::sync::Arc<rustls::ClientConfig>>,
    until: Instant,
    stop: &dyn Fn() -> bool,
) -> Result<Stream<'static>, NetError> {
    let abort = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let (own, flag) = (url.clone(), abort.clone());
    std::thread::Builder::new()
        .name("https connect".into())
        .spawn(move || {
            let _ = tx.send(connect_until(&own, until, tls, &flag));
        })
        .map_err(|_| problem("couldn't start a connection"))?;
    // (The thread ends by `until` by itself, unless a name lookup holds it up; a moment more for its answer to come.)
    let last = until.checked_add(LOOK * 2).unwrap_or(until);
    loop {
        match rx.recv_timeout(LOOK) {
            Ok(done) if stop() => {
                drop(done);
                return Err(stopped());
            }
            Ok(done) => return done,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if stop() => {
                abort.store(true, std::sync::atomic::Ordering::Relaxed);
                return Err(stopped());
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if Instant::now() >= last => {
                abort.store(true, std::sync::atomic::Ordering::Relaxed);
                return Err(too_slow());
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(problem("couldn't make a connection")),
        }
    }
}

/// Send a `GET` of `url` with `headers` on `stream` (whose reads and writes give up after [`LOOK`] or so) and read
/// the head of its answer, which has `within` from `started` (when the call began) to come whole; while it waits, `stop`
/// is looked at a few times a second. Once that time is over, or `stop` says so, nothing more is sent. The body is not read: it is given back to be read as it comes.
pub(crate) fn open(
    mut stream: Stream<'static>,
    url: &Url,
    headers: &[(&str, &str)],
    started: Instant,
    within: Duration,
    stop: &dyn Fn() -> bool,
) -> Result<(Head, Flow), NetError> {
    let mut go_on = || !stop() && started.elapsed() < within;
    let (head, rest) = {
        let mut watched = Watched { stream: &mut stream, go_on: &mut go_on };
        // (A `GET` has no body; the connection is not kept for another request.)
        let sent =
            write_all(&mut watched, head_of("GET", url, headers, None, false).as_bytes()).and_then(|()| watched.flush().map_err(|e| io_problem(&e)));
        let mut reader = Reader { stream: &mut watched, buf: Vec::new(), start: 0, ended: false, started, patience: within };
        let head = sent.and_then(|()| {
            let mut head = read_head(&mut reader)?;
            for _ in 0..4 {
                if !(100..200).contains(&head.status) {
                    break;
                }
                head = read_head(&mut reader)?;
            }
            Ok(head)
        });
        let head = match head {
            Err(_) if stop() => return Err(problem(STOPPED)),
            other => other?,
        };
        let rest = (reader.pending().to_vec(), reader.ended);
        (head, rest)
    };
    let framing = if (100..200).contains(&head.status) {
        return Err(nonsense("the server didn't answer"));
    } else if matches!(head.status, 204 | 304) {
        Framing::Done
    } else if head.chunked {
        Framing::SizeLine
    } else if let Some(length) = head.length {
        Framing::Length(length)
    } else {
        Framing::ToClose
    };
    let reply = Head {
        status: head.status,
        body: Vec::new(),
        retry_after: head.retry_after,
        location: head.location,
        challenges: head.challenges,
        policy_reason: head.policy_reason,
        content_type: head.content_type,
        dav: head.dav,
        etag: head.etag,
        date: head.date,
    };
    log::debug!("{} answered {} (a stream)", url.host, reply.status);
    Ok((reply, Flow { stream, buf: rest.0, start: 0, framing, ended: rest.1, line_patience: LINE_PATIENCE }))
}

impl Flow {
    /// The octets of the body still to come, when the answer gave its length.
    pub(crate) fn length(&self) -> Option<u64> {
        match self.framing {
            Framing::Length(left) => Some(left),
            _ => None,
        }
    }

    fn pending(&self) -> &[u8] {
        self.buf.get(self.start..).unwrap_or(&[])
    }

    /// The next octets of the body (at most [`MAX_STREAM_CHUNK`]), `None` at its end. Nothing for
    /// `within` since the last octets came is [`is_silent`]; `stop` is looked at a few times a
    /// second, and once it says so the read ends ([`is_stopped`]). A body cut off before it said it ends is [`super::is_closed`].
    pub(crate) fn next(&mut self, within: Duration, stop: &dyn Fn() -> bool) -> Result<Option<Vec<u8>>, NetError> {
        // Silence is measured from the last octets that came, not from the call.
        let mut started = Instant::now();
        // A line of the framing that has begun is whole in moments.
        let mut begun: Option<Instant> = None;
        loop {
            if stop() {
                return Err(problem(STOPPED));
            }
            match self.framing {
                Framing::Done => return Ok(None),
                Framing::Length(0) => {
                    self.framing = Framing::Done;
                    return Ok(None);
                }
                // A chunk read whole: its line end may be in hand already, with what follows it.
                Framing::Chunk(0) => {
                    self.framing = Framing::ChunkEnd;
                    continue;
                }
                Framing::Chunk(left) | Framing::Length(left) if !self.pending().is_empty() => {
                    let n = usize::try_from(left).unwrap_or(usize::MAX).min(self.pending().len()).min(MAX_STREAM_CHUNK);
                    let out = self.pending().get(..n).unwrap_or(&[]).to_vec();
                    self.start = self.start.saturating_add(n);
                    let left = left.saturating_sub(u64::try_from(n).unwrap_or(u64::MAX));
                    self.framing = if matches!(self.framing, Framing::Chunk(_)) { Framing::Chunk(left) } else { Framing::Length(left) };
                    return Ok(Some(out));
                }
                Framing::ToClose if !self.pending().is_empty() => {
                    let n = self.pending().len().min(MAX_STREAM_CHUNK);
                    let out = self.pending().get(..n).unwrap_or(&[]).to_vec();
                    self.start = self.start.saturating_add(n);
                    return Ok(Some(out));
                }
                Framing::SizeLine | Framing::ChunkEnd => {
                    if let Some(end) = self.pending().iter().position(|b| *b == b'\n') {
                        // A line that came whole but late is no better than one that never did.
                        if begun.is_some_and(|at| at.elapsed() >= self.line_patience) {
                            return Err(problem(SILENT));
                        }
                        let line = self.pending().get(..end).unwrap_or(&[]);
                        let line = line.strip_suffix(b"\r").unwrap_or(line).to_vec();
                        self.start = self.start.saturating_add(end).saturating_add(1);
                        begun = None;
                        self.framing = self.after_line(&line)?;
                        continue;
                    }
                    if self.pending().len() > 257 {
                        return Err(nonsense("the server's answer has a line that is too long"));
                    }
                    if !self.pending().is_empty() && begun.get_or_insert_with(Instant::now).elapsed() >= self.line_patience {
                        return Err(problem(SILENT));
                    }
                }
                _ => {}
            }
            // More is needed: no longer than a line that has begun may still take.
            let room = begun.map_or(within, |at| within.min(self.line_patience.saturating_sub(started.saturating_duration_since(at))));
            if !self.fill(started, room, stop)? {
                return match self.framing {
                    // A body that runs to the end of the connection has ended.
                    Framing::ToClose => {
                        self.framing = Framing::Done;
                        Ok(None)
                    }
                    _ => Err(closed()),
                };
            }
            started = Instant::now();
        }
    }

    /// Where the framing goes after a line of it.
    fn after_line(&self, line: &[u8]) -> Result<Framing, NetError> {
        let broken = || nonsense("the server's answer is garbled");
        if self.framing == Framing::ChunkEnd {
            return if line.is_empty() { Ok(Framing::SizeLine) } else { Err(broken()) };
        }
        if line.len() > 256 {
            return Err(nonsense("the server's answer has a line that is too long"));
        }
        let line = String::from_utf8_lossy(line);
        let digits = line.split(';').next().unwrap_or("").trim();
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(broken());
        }
        // (A size beyond u64 is read as the most there is: the silence and the caller's limit end it.)
        let size = u64::from_str_radix(digits, 16).unwrap_or(u64::MAX);
        // The last chunk: its trailers, if any, are not waited for.
        Ok(if size == 0 { Framing::Done } else { Framing::Chunk(size) })
    }

    /// Read some more: `false` at the end of the connection.
    fn fill(&mut self, started: Instant, within: Duration, stop: &dyn Fn() -> bool) -> Result<bool, NetError> {
        if self.ended {
            return Ok(false);
        }
        if self.start > 0 {
            self.buf.drain(..self.start.min(self.buf.len()));
            self.start = 0;
        }
        let mut chunk = [0u8; 4096];
        let mut interrupts = 0;
        loop {
            match self.stream.read_watched(&mut chunk, &mut || !stop() && started.elapsed() < within) {
                Ok(0) => break,
                Ok(n) => {
                    self.buf.extend_from_slice(chunk.get(..n.min(chunk.len())).unwrap_or(&[]));
                    return Ok(true);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted && interrupts < MAX_INTERRUPTS => interrupts += 1,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if stop() {
                        return Err(problem(STOPPED));
                    }
                    if started.elapsed() >= within {
                        return Err(problem(SILENT));
                    }
                }
                // A server that hangs up without TLS's goodbye has ended all the same.
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(io_problem(&e)),
            }
        }
        self.ended = true;
        Ok(false)
    }
}

#[cfg(test)]
#[path = "http_listen_tests.rs"]
mod tests;
