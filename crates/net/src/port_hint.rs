// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What to choose when a mail server's port and the way the connection is encrypted don't go
//! together: ports 993 and 465 speak TLS from the first byte, ports 143 and 587 begin in the
//! clear and are secured with STARTTLS (RFC 8314 section 7, RFC 6409). With one taken for the
//! other each side waits for the other to begin, or can't make out what it says, and the bare
//! error names a time-out. It is only said: no connection is tried another way.

use mailcraft_i18n::{Arg, Text, said};
use mailcraft_model::{Security, Server};
use mailcraft_proto::ProtoError;

use crate::NetError;
use crate::transport::{self, STOPPED, Service};

/// The port and the way that goes with it, when `server` names the usual port of the other way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mismatch {
    /// The port speaks TLS from the first byte; STARTTLS is set.
    WantsTls(u16),
    /// The port begins in the clear; TLS from the first byte is set.
    WantsStartTls(u16),
}

impl Mismatch {
    pub(crate) fn of(server: &Server, service: Service) -> Option<Mismatch> {
        let port = transport::port(server, service);
        match (service, port, server.security) {
            (Service::Imap, 993, Security::StartTls) | (Service::Smtp, 465, Security::StartTls) => Some(Mismatch::WantsTls(port)),
            (Service::Imap, 143, Security::Tls) | (Service::Smtp, 587, Security::Tls) => Some(Mismatch::WantsStartTls(port)),
            _ => None,
        }
    }

    /// `reason`, with what to choose after it.
    pub(crate) fn after(self, reason: Text) -> Text {
        let reason = Arg::said(reason);
        match self {
            Mismatch::WantsTls(port) => said!("{reason}. Port {port} takes TLS, not STARTTLS: choose TLS", reason, port),
            Mismatch::WantsStartTls(port) => said!("{reason}. Port {port} takes STARTTLS, not TLS: choose STARTTLS", reason, port),
        }
    }
}

/// Why no greeting came on a connection that began in the clear, with what to choose when the
/// port is one for TLS. A server of that kind waits for the other side to begin, so only silence or
/// a closed connection says so: one that did greet, if with a refusal or with something odd, and a
/// run that was called off are left as they are.
pub(crate) fn no_greeting(server: &Server, service: Service, error: ProtoError) -> NetError {
    let Some(mismatch) = Mismatch::of(server, service).filter(|m| matches!(m, Mismatch::WantsTls(_))) else { return error.into() };
    NetError::Proto(match error {
        ProtoError::Io(why) if why.to_string() != STOPPED => ProtoError::Io(mismatch.after(why)),
        other => other,
    })
}

#[cfg(test)]
#[path = "port_hint_tests.rs"]
mod tests;
