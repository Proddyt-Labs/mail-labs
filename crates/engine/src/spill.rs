// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What reading a file of mail as a stream shares (#3366, #3368): a reader that counts and stops,
//! and the keeping of what was read, whole until a few megabytes of it, then as headers in
//! memory and content on disk beside the mailbox file. Used by an mbox file imported by its path
//! ([`crate::import_mbox`]) and by a folder of them ([`crate::import_tree`]).

use std::path::PathBuf;
use std::sync::Arc;

use mailcraft_model::Message;

use crate::CmdError;

/// A reader that counts what passes and stops, with an error, once `stop` says so.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Watched<'a, R> {
    pub(crate) inner: R,
    pub(crate) stop: &'a dyn Fn() -> bool,
    pub(crate) count: &'a dyn Fn(u64),
}

#[cfg(not(target_arch = "wasm32"))]
impl<R: std::io::Read> std::io::Read for Watched<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if (self.stop)() {
            return Err(std::io::Error::other("cancelled"));
        }
        let n = self.inner.read(buf)?;
        (self.count)(n as u64);
        Ok(n)
    }
}

/// What a test does to the files once the one at the path given has been opened and looked at, and
/// before it is read.
#[cfg(test)]
pub(crate) type Meanwhile = Box<dyn FnMut(&std::path::Path)>;

#[cfg(test)]
thread_local! {
    pub(crate) static MEANWHILE: std::cell::RefCell<Option<Meanwhile>> = const { std::cell::RefCell::new(None) };
}

/// The file at `path` is open and its size known: a test's turn ([`MEANWHILE`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn opened(path: &std::path::Path) {
    #[cfg(test)]
    MEANWHILE.with_borrow_mut(|then| then.iter_mut().for_each(|then| then(path)));
    #[cfg(not(test))]
    let _ = path;
}

/// Where the messages of a file (or of many, in a tree) are kept as they are read: whole until
/// [`Caps::held`] bytes of them are, then their content goes to the content folder beside the
/// mailbox file and only their headers stay in memory. Without a mailbox file everything stays
/// whole (the caller bounds the bytes then).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) struct Spill {
    /// What goes to disk, taken away again unless its messages come in.
    #[cfg(not(target_arch = "wasm32"))]
    written: Option<crate::store::Written>,
    /// Only a look: content is let go of where it would be written.
    look: bool,
    held_cap: u64,
    headers_cap: u64,
    /// Bytes of headers (as JSON) of what went to disk, in all.
    headers: u64,
    /// The headers hold as much as they may: no more messages are taken.
    pub(crate) full: bool,
}

/// The messages of one file that are held whole: from `whole` on, with `held` bytes of them.
#[derive(Default)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) struct Batch {
    whole: usize,
    held: u64,
}

impl Batch {
    /// Whether any of the file has been put on disk yet.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn spilled(&self) -> bool {
        self.whole > 0
    }
}

impl Spill {
    pub(crate) fn new(keep_at: Option<PathBuf>, look: bool, held_cap: u64, headers_cap: u64) -> Spill {
        #[cfg(target_arch = "wasm32")]
        let _ = keep_at;
        Spill {
            #[cfg(not(target_arch = "wasm32"))]
            written: keep_at.filter(|_| !look).map(|at| crate::store::Written::beside(&at)),
            look,
            held_cap,
            headers_cap,
            headers: 0,
            full: false,
        }
    }

    /// What was written, for whoever holds its messages from here on.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn into_written(self) -> Option<crate::store::Written> {
        self.written
    }

    /// How much the headers hold so far, for [`Spill::back_to`].
    pub(crate) fn share(&self) -> (u64, bool) {
        (self.headers, self.full)
    }

    /// The messages read since `share` was taken were let go of: what they took of memory and disk is
    /// free again. (What messages still held name stays on disk.)
    pub(crate) fn back_to(&mut self, share: (u64, bool)) {
        (self.headers, self.full) = share;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(written) = &self.written {
            written.take_back();
        }
    }

    /// `out`'s last message came in, from `raw` bytes of the file.
    pub(crate) fn added(&mut self, out: &mut [Arc<Message>], batch: &mut Batch, raw: u64) -> Result<(), CmdError> {
        batch.held = batch.held.saturating_add(raw);
        if batch.held >= self.held_cap {
            self.flush(out, batch)?;
        }
        Ok(())
    }

    /// Put what is held whole on disk (the end of a file, or the held bytes have come to the most).
    pub(crate) fn flush(&mut self, out: &mut [Arc<Message>], batch: &mut Batch) -> Result<(), CmdError> {
        #[cfg(target_arch = "wasm32")]
        {
            // (No mailbox file to write beside: everything stays whole.)
            let _ = (out, batch);
            Ok(())
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.put_on_disk(out, batch)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn put_on_disk(&mut self, out: &mut [Arc<Message>], batch: &mut Batch) -> Result<(), CmdError> {
        if self.written.is_none() && !self.look {
            return Ok(());
        }
        let part = out.get_mut(batch.whole..).unwrap_or_default();
        if part.is_empty() {
            return Ok(());
        }
        match &self.written {
            Some(written) => crate::store::stash_messages(written, part).map_err(crate::cmd::fail)?,
            None => crate::store::lighten(part),
        }
        self.headers = part.iter().map(|m| json_len(m)).fold(self.headers, u64::saturating_add);
        *batch = Batch { whole: out.len(), held: 0 };
        self.full |= self.headers > self.headers_cap;
        Ok(())
    }
}

/// How long `m` is as JSON: near what it takes in memory, whatever its headers hold.
#[cfg(not(target_arch = "wasm32"))]
fn json_len(m: &Message) -> u64 {
    struct Count(u64);
    impl std::io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(buf.len() as u64);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut n = Count(0);
    let _ = serde_json::to_writer(&mut n, m);
    n.0
}
