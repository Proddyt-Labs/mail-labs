// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A connection the server closes while the message is being written: what it said first counts.

use std::io::{Error, ErrorKind, Read, Write};

use super::*;
use crate::script::Script;

/// A scripted server that takes no more once the message has begun.
struct HangsUp(Script, ErrorKind);

impl Read for HangsUp {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for HangsUp {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.0.sent().ends_with("DATA\r\n") { Err(Error::from(self.1)) } else { self.0.write(buf) }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Sends a message to a server that says `last` and hangs up as it is being written.
fn cut_off(last: &str, how: ErrorKind) -> (ProtoError, bool, bool) {
    let mut smtp = Smtp::resume(HangsUp(Script::new(format!("250 OK\r\n250 OK\r\n354 go\r\n{last}")), how));
    let error = smtp.send("ada@example.org", &["bob@example.org"], b"Subject: Hi\r\n\r\nHello.\r\n").unwrap_err();
    (error, smtp.may_have_gone(), smtp.refused_for_good())
}

#[test]
fn a_refusal_said_before_the_connection_went_is_a_refusal() {
    let (error, in_doubt, for_good) = cut_off("421 4.7.0 too many messages\r\n", ErrorKind::ConnectionReset);
    assert_eq!((error, in_doubt, for_good), (ProtoError::Rejected("421 4.7.0 too many messages".into()), false, false));
    let (error, in_doubt, for_good) = cut_off("552 5.3.4 too large\r\n", ErrorKind::BrokenPipe);
    assert_eq!((error, in_doubt, for_good), (ProtoError::Rejected("552 5.3.4 too large".into()), false, true));
}

#[test]
fn a_connection_gone_without_a_refusal_leaves_it_in_doubt() {
    for last in ["", "250 queued\r\n", "junk\r\n", "42"] {
        let (error, in_doubt, for_good) = cut_off(last, ErrorKind::ConnectionReset);
        assert_eq!((error, in_doubt, for_good), (crate::line::closed(), true, false), "{last:?}");
    }
    // One that only stalls is not waited for a second time.
    let (error, in_doubt, _) = cut_off("421 4.7.0 too many messages\r\n", ErrorKind::TimedOut);
    assert!(matches!(error, ProtoError::Io(_)) && in_doubt, "{error:?}");
}
