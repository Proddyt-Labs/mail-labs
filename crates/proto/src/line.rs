// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The bounded reader both protocols share: lines and counted blocks from a stream that may be hostile.

use std::io::{ErrorKind, Read, Write};

use crate::{MAX_LINE, MAX_LITERAL, ProtoError};
use mailcraft_i18n::said;

/// How much is asked of the stream in one read.
const CHUNK: usize = 16 * 1024;
/// Most bytes of one over-long untagged line read past ([`Wire::read_line_or_skip`]).
const MAX_SKIPPED: usize = 4 * 1024 * 1024;
/// Reads interrupted in a row before giving up.
const MAX_INTERRUPTS: u32 = 1_000;

/// What [`Wire::read_line_or_skip`] read.
pub(crate) enum Line {
    /// A line within [`MAX_LINE`], without its line ending.
    Complete(Vec<u8>),
    /// An untagged line longer than [`MAX_LINE`] that was read past, with the number of bytes consumed.
    Skipped(usize),
}

/// Whether [`Wire::read_line_or_skip`] may read past an over-long line.
#[derive(Clone, Copy)]
pub(crate) enum Skip {
    /// Do not skip this line.
    Never,
    /// Skip this data line unless it ends with `}` (which may introduce a literal).
    Data,
    /// Skip this status line even if it ends with `}` (status text carries no literals).
    Status,
}

/// A stream with the bytes read ahead of what was asked for.
pub(crate) struct Wire<S> {
    stream: S,
    /// Bytes read from the stream and not handed out yet (from `start`).
    buf: Vec<u8>,
    start: usize,
}

pub(crate) fn closed() -> ProtoError {
    ProtoError::Io(said!("the server closed the connection"))
}

/// An encrypted connection whose records failed their check in the middle (#1581): carried in an
/// `io::Error` by the transport, said in the interface's language here.
#[derive(Debug)]
pub struct DamagedStream;

impl std::fmt::Display for DamagedStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the encrypted connection was damaged on the way")
    }
}

impl std::error::Error for DamagedStream {}

fn io_error(e: &std::io::Error) -> ProtoError {
    if e.get_ref().is_some_and(|inner| inner.is::<DamagedStream>()) {
        return ProtoError::Io(said!(
            "the encrypted connection was damaged on the way (this is usually antivirus or firewall software that scans mail connections: turn off its mail or SSL scanning for MailCraft, or ask the mail provider)"
        ));
    }
    match e.kind() {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => ProtoError::Io(said!("the server took too long to answer")),
        ErrorKind::UnexpectedEof | ErrorKind::ConnectionAborted | ErrorKind::ConnectionReset | ErrorKind::BrokenPipe => closed(),
        // The system's own words, as it said them.
        _ => ProtoError::Io(crate::tidy(&e.to_string()).into()),
    }
}

impl<S> Wire<S> {
    pub(crate) fn new(stream: S) -> Self {
        Wire { stream, buf: Vec::new(), start: 0 }
    }

    /// Whether the server sent more than has been read so far.
    pub(crate) fn has_pending(&self) -> bool {
        self.start < self.buf.len()
    }

    pub(crate) fn into_inner(self) -> S {
        self.stream
    }

    /// The stream itself, for its owner to set up (what a socket waits for, say). Reading from
    /// it or writing to it here would take the session apart.
    pub(crate) fn get_mut(&mut self) -> &mut S {
        &mut self.stream
    }
}

impl<S: Read + Write> Wire<S> {
    /// Read some more into the buffer; the end of the stream is an error.
    fn fill(&mut self) -> Result<(), ProtoError> {
        if self.start > 0 {
            self.buf.drain(..self.start.min(self.buf.len()));
            self.start = 0;
        }
        let mut tmp = vec![0u8; CHUNK];
        let n = read_some(&mut self.stream, &mut tmp)?;
        self.buf.extend_from_slice(tmp.get(..n).unwrap_or(&[]));
        Ok(())
    }

    /// The next line without its line ending (CRLF, or a bare LF).
    pub(crate) fn read_line(&mut self) -> Result<Vec<u8>, ProtoError> {
        match self.next_line(None)? {
            Line::Complete(line) => Ok(line),
            Line::Skipped(_) => Err(too_long()),
        }
    }

    /// The next line, or [`Line::Skipped`] for a line longer than [`MAX_LINE`] that `can_skip`
    /// allows to be read past to its end (at most [`MAX_SKIPPED`] bytes of it) so that the session
    /// goes on. Any other line that long is an error, as for [`Wire::read_line`].
    pub(crate) fn read_line_or_skip(&mut self, can_skip: fn(&[u8]) -> Skip) -> Result<Line, ProtoError> {
        self.next_line(Some(can_skip))
    }

    fn next_line(&mut self, can_skip: Option<fn(&[u8]) -> Skip>) -> Result<Line, ProtoError> {
        // How much of the pending bytes has been searched for a line feed already.
        let mut scanned = 0usize;
        // Bytes of an over-long line dropped so far and its skip mode, when one is being read past.
        let mut skipped: Option<(usize, Skip)> = None;
        // Last two bytes of the most recently dropped chunk, so a literal marker (`{n}`) at the
        // end of a skipped data line is still caught even if `\r` and `\n` fall in different reads.
        let mut prev_tail = [0u8; 2];
        let mut prev_len = 0usize;
        loop {
            let pending = self.buf.get(self.start..).unwrap_or(&[]);
            if let Some(i) = pending.get(scanned..).and_then(|rest| rest.iter().position(|b| *b == b'\n')) {
                let end = scanned.saturating_add(i);
                let raw = pending.get(..end).unwrap_or(&[]);
                let line = raw.strip_suffix(b"\r").unwrap_or(raw);
                let out = if let Some((dropped, mode)) = skipped {
                    let total = dropped.saturating_add(end).saturating_add(1);
                    if total > MAX_SKIPPED
                        || (matches!(mode, Skip::Data) && last_before_eol(prev_tail.get(..prev_len).unwrap_or(&[]), raw) == Some(b'}'))
                    {
                        return Err(too_long());
                    }
                    Line::Skipped(total)
                } else if line.len() > MAX_LINE {
                    let total = end.saturating_add(1);
                    let mode = can_skip.map_or(Skip::Never, |ok| ok(line));
                    if matches!(mode, Skip::Never) || total > MAX_SKIPPED || (matches!(mode, Skip::Data) && line.ends_with(b"}")) {
                        return Err(too_long());
                    }
                    Line::Skipped(total)
                } else {
                    Line::Complete(line.to_vec())
                };
                self.start = self.start.saturating_add(end).saturating_add(1);
                return Ok(out);
            }
            scanned = pending.len();
            // The limit is on the line itself; a CR may still come on top.
            if scanned > MAX_LINE + 1 {
                let (dropped, mode) = match skipped {
                    Some(state) => state,
                    None => match can_skip.map_or(Skip::Never, |ok| ok(pending)) {
                        Skip::Never => return Err(too_long()),
                        mode => (0, mode),
                    },
                };
                let dropped = dropped.saturating_add(scanned);
                if dropped > MAX_SKIPPED {
                    return Err(too_long());
                }
                let keep = pending.get(pending.len().saturating_sub(2)..).unwrap_or(&[]);
                prev_len = keep.len();
                if let Some(dst) = prev_tail.get_mut(..prev_len) {
                    dst.copy_from_slice(keep);
                }
                skipped = Some((dropped, mode));
                self.start = self.buf.len();
                scanned = 0;
            }
            // Each round reads at least one byte, so this ends at the line feed, the cap or the end of the stream.
            self.fill()?;
        }
    }

    /// The next line if one arrives before the stream's own read timeout, `None` when the stream
    /// had nothing for that long (IDLE waits like this, a second at a time, so that its owner can
    /// look at the clock and at whether it was told to stop). Bytes of a line that came so far are
    /// kept for the next call. A line over [`MAX_LINE`] is an error, as for [`Wire::read_line`].
    pub(crate) fn poll_line(&mut self) -> Result<Option<Vec<u8>>, ProtoError> {
        let mut interrupts = 0;
        loop {
            let pending = self.buf.get(self.start..).unwrap_or(&[]);
            if let Some(end) = pending.iter().position(|b| *b == b'\n') {
                let line = pending.get(..end).unwrap_or(&[]);
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                if line.len() > MAX_LINE {
                    return Err(too_long());
                }
                let line = line.to_vec();
                self.start = self.start.saturating_add(end).saturating_add(1);
                return Ok(Some(line));
            }
            // The limit is on the line itself; a CR may still come on top.
            if pending.len() > MAX_LINE + 1 {
                return Err(too_long());
            }
            if self.start > 0 {
                self.buf.drain(..self.start.min(self.buf.len()));
                self.start = 0;
            }
            let mut tmp = vec![0u8; CHUNK];
            match self.stream.read(&mut tmp) {
                Ok(0) => return Err(closed()),
                // A stream that claims more than the buffer holds is lying.
                Ok(n) => self.buf.extend_from_slice(tmp.get(..n.min(tmp.len())).unwrap_or(&[])),
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => return Ok(None),
                Err(e) if e.kind() == ErrorKind::Interrupted && interrupts < MAX_INTERRUPTS => interrupts += 1,
                Err(e) => return Err(io_error(&e)),
            }
        }
    }

    /// Exactly `n` bytes (at most [`MAX_LITERAL`]).
    pub(crate) fn read_block(&mut self, n: usize) -> Result<Vec<u8>, ProtoError> {
        if n > MAX_LITERAL {
            return Err(ProtoError::Protocol(said!("the server sent {n} bytes in one piece, more than MailCraft accepts", n)));
        }
        // The size is the server's word: memory is taken as the bytes arrive.
        let mut out = Vec::with_capacity(n.min(CHUNK));
        let pending = self.buf.get(self.start..).unwrap_or(&[]);
        let take = pending.len().min(n);
        out.extend_from_slice(pending.get(..take).unwrap_or(&[]));
        self.start = self.start.saturating_add(take);
        let mut tmp = vec![0u8; CHUNK];
        while out.len() < n {
            let want = (n - out.len()).min(tmp.len());
            let got = read_some(&mut self.stream, tmp.get_mut(..want).unwrap_or(&mut []))?;
            out.extend_from_slice(tmp.get(..got.min(want)).unwrap_or(&[]));
        }
        Ok(out)
    }

    pub(crate) fn write(&mut self, mut bytes: &[u8]) -> Result<(), ProtoError> {
        // Not `write_all`: that retries an interrupted write for ever.
        let mut interrupts = 0;
        while !bytes.is_empty() {
            match self.stream.write(bytes) {
                Ok(0) => return Err(closed()),
                Ok(n) => bytes = bytes.get(n..).unwrap_or(&[]),
                Err(e) if e.kind() == ErrorKind::Interrupted && interrupts < MAX_INTERRUPTS => interrupts += 1,
                Err(e) => return Err(io_error(&e)),
            }
        }
        Ok(())
    }

    pub(crate) fn flush(&mut self) -> Result<(), ProtoError> {
        self.stream.flush().map_err(|e| io_error(&e))
    }
}

fn too_long() -> ProtoError {
    ProtoError::Protocol(said!("the server sent a line longer than {kb} KB", kb = MAX_LINE / 1024))
}

/// The last byte before `\r?\n`, given the tail of a dropped chunk and the final chunk before `\n`.
fn last_before_eol(prev: &[u8], cur: &[u8]) -> Option<u8> {
    let mut both = [0u8; 4];
    let mut len = 0usize;
    for chunk in [prev, cur] {
        let take = chunk.get(chunk.len().saturating_sub(2)..).unwrap_or(&[]);
        if let Some(dst) = both.get_mut(len..len + take.len()) {
            dst.copy_from_slice(take);
            len += take.len();
        }
    }
    let slice = both.get(..len).unwrap_or(&[]);
    let slice = slice.strip_suffix(b"\r").unwrap_or(slice);
    slice.last().copied()
}

/// One read of at least one byte; the end of the stream is an error.
fn read_some<S: Read>(stream: &mut S, buf: &mut [u8]) -> Result<usize, ProtoError> {
    let mut interrupts = 0;
    loop {
        match stream.read(buf) {
            Ok(0) => return Err(closed()),
            // A stream that claims more than the buffer holds is lying.
            Ok(n) => return Ok(n.min(buf.len())),
            Err(e) if e.kind() == ErrorKind::Interrupted && interrupts < MAX_INTERRUPTS => interrupts += 1,
            Err(e) => return Err(io_error(&e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::{Broken, Script};

    #[test]
    fn lines_and_blocks_arrive_in_pieces() {
        let mut s = Script::new("first\r\nsecond\nab\r\ncd\r\nlast\r\n");
        let mut w = Wire::new(&mut s);
        assert_eq!(w.read_line().unwrap(), b"first");
        assert_eq!(w.read_line().unwrap(), b"second");
        assert_eq!(w.read_block(6).unwrap(), b"ab\r\ncd");
        assert_eq!(w.read_block(0).unwrap(), b"");
        assert_eq!(w.read_line().unwrap(), b"");
        assert_eq!(w.read_line().unwrap(), b"last");
        assert!(!w.has_pending());
    }

    #[test]
    fn the_end_of_the_stream_is_an_error() {
        let mut s = Script::new("no line ending");
        let mut w = Wire::new(&mut s);
        assert_eq!(w.read_line(), Err(ProtoError::Io(said!("the server closed the connection"))));
        let mut s = Script::new("short");
        assert!(matches!(Wire::new(&mut s).read_block(10), Err(ProtoError::Io(_))));
    }

    #[test]
    fn long_lines_and_large_blocks_are_refused() {
        let mut s = Script::whole(vec![b'x'; MAX_LINE + CHUNK * 2]);
        assert!(matches!(Wire::new(&mut s).read_line(), Err(ProtoError::Protocol(_))));
        // A line of exactly the limit is fine.
        let mut ok = vec![b'x'; MAX_LINE];
        ok.extend_from_slice(b"\r\n");
        let mut s = Script::whole(ok);
        assert_eq!(Wire::new(&mut s).read_line().unwrap().len(), MAX_LINE);
        // The claim alone is refused: nothing is read or allocated.
        let mut s = Script::new("");
        assert!(matches!(Wire::new(&mut s).read_block(MAX_LITERAL + 1), Err(ProtoError::Protocol(_))));
    }

    #[test]
    fn a_damaged_stream_is_said_in_words_that_can_be_translated() {
        let e = std::io::Error::new(ErrorKind::InvalidData, DamagedStream);
        let said = match io_error(&e) {
            ProtoError::Io(said) => said.to_string(),
            other => format!("{other:?}"),
        };
        assert!(said.contains("antivirus or firewall"), "{said}");
        // Any other invalid data is as the system said it.
        let other = std::io::Error::new(ErrorKind::InvalidData, "bad");
        assert_eq!(io_error(&other), ProtoError::Io("bad".to_string().into()));
    }

    #[test]
    fn stream_errors_become_connection_problems() {
        let mut w = Wire::new(Broken(ErrorKind::TimedOut));
        assert_eq!(w.read_line(), Err(ProtoError::Io(said!("the server took too long to answer"))));
        assert!(matches!(w.write(b"x"), Err(ProtoError::Io(_))));
        // A stream that is interrupted for ever hangs neither the reader nor the writer.
        assert!(matches!(Wire::new(Broken(ErrorKind::Interrupted)).read_line(), Err(ProtoError::Io(_))));
        assert!(matches!(Wire::new(Broken(ErrorKind::Interrupted)).write(b"x"), Err(ProtoError::Io(_))));
    }
}
