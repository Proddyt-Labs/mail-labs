// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An error as a log line says it (#2682): `Error::logged` is the reason the owner reads, with a
//! server's code named only when it is exactly one of the service's published list
//! (`response_codes`). Any other is whatever letters and digits the server wrote, which could be
//! the password it was sent, and is so even written as the service writes its codes. The program's new-mail watch logs its
//! errors through it, from outside the crate.

use crate::error::UNLOGGED_CODE;
use crate::{EndpointError, Error, PolicyReason, ResponseCode, TransportError};

/// A password, as a server that was sent it could write it back in place of a code: letters and
/// digits, as a code is.
const PASSWORD: &str = "Hunter2Secret";
/// Short identifiers that are none of the service's codes: a password, one written just as a code
/// is, one with digits, one with no more than the start, and codes in another case, cut short or
/// with more after them.
const NOT_CODES: [&str; 8] = [
    PASSWORD,
    "ErrorPurplemonkey",
    "Error4Hunter2",
    "Error",
    "errorpropertyupdate",
    "ERRORPROPERTYUPDATE",
    "ErrorPropertyUpdat",
    "ErrorPropertyUpdates",
];

#[test]
fn a_code_not_named_here_is_in_the_reason_but_not_in_the_log() {
    for code in NOT_CODES {
        let refused = ResponseCode::from_name(code);
        assert_eq!(refused, ResponseCode::Other(code.to_owned()), "a short identifier is kept as the code it was");
        assert_eq!(refused.logged(), UNLOGGED_CODE);
        let error = Error::Server(refused);
        assert_eq!(error.logged(), format!("the server answered with {UNLOGGED_CODE}"));
        assert!(!error.logged().contains(code), "the log never names {code}: {}", error.logged());
        // The reason the owner reads is as it was, and names the code.
        assert_eq!(error.to_string(), format!("the server answered with {code}"));
    }
    // A name that is no code is not named either, nor one too long to be one.
    for name in ["", &format!("Error{}", "A".repeat(60))] {
        let unnamed = Error::Server(ResponseCode::from_name(name));
        assert_eq!(unnamed.logged(), format!("the server answered with {UNLOGGED_CODE}"));
        assert_eq!(unnamed.to_string(), "the server answered with an unnamed error");
    }
}

/// A code this program has no words for but the service's published list has is not anything of
/// the owner's: the log names it, so that a refusal of a kind not met before says which (an
/// Exchange server's refusal of a contact change, logged only as "a code not named").
#[test]
fn a_code_of_the_published_list_is_named_in_the_log() {
    for name in ["ErrorIncorrectUpdatePropertyCount", "ErrorPropertyUpdate", "ErrorInvalidPropertySet", "ErrorWin32InteropError"] {
        let code = ResponseCode::from_name(name);
        assert_eq!(code, ResponseCode::Other(name.to_owned()));
        assert_eq!(code.logged(), name);
        let error = Error::Server(code);
        assert_eq!(error.logged(), format!("the server answered with {name}"));
        assert_eq!(error.logged(), error.to_string());
    }
}

#[test]
fn a_code_named_here_is_named_in_the_log_as_in_the_reason() {
    for name in ["ErrorAccessDenied", "ErrorServerBusy", "ErrorInvalidRequest", "ErrorMailboxMoveInProgress", "ErrorInternalServerTransientError"] {
        let code = ResponseCode::from_name(name);
        assert_eq!(code.logged(), name);
        let error = Error::Server(code);
        assert_eq!(error.logged(), format!("the server answered with {name}"));
        assert_eq!(error.logged(), error.to_string());
    }
}

#[test]
fn every_other_error_is_logged_as_the_owner_reads_it() {
    let errors = [
        Error::Endpoint(EndpointError::NotEncrypted),
        Error::Transport(TransportError::Unreachable),
        Error::Unauthorized,
        Error::Blocked(PolicyReason::Disabled),
        Error::Blocked(PolicyReason::Other),
        Error::Forbidden,
        Error::Busy { back_off_ms: 2_500 },
        Error::Malformed,
        Error::Unexpected,
        Error::Unreadable,
        Error::TooLarge,
        Error::Status(502),
    ];
    for error in errors {
        assert_eq!(error.logged(), error.to_string(), "{error:?}");
    }
}
