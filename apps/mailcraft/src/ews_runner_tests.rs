// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The host's side of an Exchange server account: what a certificate that is not accepted does to a
//! run (never a plain TLS error), how a failed exchange is told, and the credential.

use std::sync::atomic::AtomicBool;

use mailcraft_model::sync::{DraftDone, EwsFolderDeltas, EwsMessagePage, SendDone};
use mailcraft_net::{CertificateFault, CertificateInfo};

use super::*;

fn info() -> CertificateInfo {
    CertificateInfo {
        fingerprint: "ab".repeat(32),
        subject: "mail.example.org".into(),
        issuer: "An Invented CA".into(),
        not_before: 1_700_000_000,
        not_after: 1_900_000_000,
    }
}

fn last() -> EwsMailResult {
    EwsMailResult { errors: vec![NO_SECURE_LINE.into()], partial: false, whole: true, ..Default::default() }
}

#[test]
fn a_certificate_the_owner_may_be_asked_about_ends_the_run_with_the_question() {
    for problem in [CertificateProblem::NotTrusted(info()), CertificateProblem::Changed(info())] {
        let piece = settled(last(), Some(&problem), None, None);
        assert_eq!(piece.untrusted, "ab".repeat(32));
        assert!(piece.errors.is_empty(), "the line of a failed secure connection gives way to the question");
        assert!(!piece.whole && !piece.auth_refused && !piece.partial);
    }
}

#[test]
fn a_certificate_nobody_may_trust_is_told_in_words_and_never_offered() {
    for fault in [CertificateFault::Expired, CertificateFault::NotYetValid, CertificateFault::WrongName] {
        let problem = CertificateProblem::Unacceptable(fault, info());
        let piece = settled(last(), Some(&problem), None, None);
        assert!(piece.untrusted.is_empty());
        assert_eq!(piece.errors.len(), 1);
        assert!(piece.errors[0].starts_with("the server's certificate"), "{:?}", piece.errors);
        // (Nothing of the certificate is in the words.)
        assert!(!piece.errors[0].contains("mail.example.org") && !piece.errors[0].contains("Invented"));
    }
}

#[test]
fn a_run_without_a_certificate_problem_is_left_as_it_was_and_a_piece_under_way_is_never_touched() {
    let piece = EwsMailResult { whole: true, partial: false, ..Default::default() };
    assert_eq!(settled(piece.clone(), None, None, None), piece);
    let under_way = EwsMailResult { partial: true, ..Default::default() };
    assert_eq!(settled(under_way.clone(), Some(&CertificateProblem::NotTrusted(info())), None, None), under_way);
    let fetched = settled_fetch(GraphFetchResult::default(), Some(&CertificateProblem::NotTrusted(info())), None, None);
    assert_eq!(fetched.errors.len(), 1);
    assert!(fetched.errors[0].contains("not one this computer trusts"));
}

/// A download that the server answered 401 because no sign-in could be had (it offers none MailCraft
/// has, say) is no password turned down.
#[test]
fn a_download_whose_sign_in_could_not_be_had_refuses_no_password() {
    let refused = GraphFetchResult { auth_refused: true, ..Default::default() };
    assert!(settled_fetch(refused.clone(), None, None, None).auth_refused);
    let told = settled_fetch(refused, None, None, Some(AuthProblem::NtlmFailed));
    assert!(!told.auth_refused && told.errors.len() == 1);
}

/// A read of the calendar alone (#1274) has the certificate question and the words for a sign-in
/// that could not be had, as a run's last piece has them.
#[test]
fn a_calendar_read_has_the_certificate_question_as_a_run_has_it() {
    let failed = || EwsDirectoryResult { errors: vec![NO_SECURE_LINE.into()], ..Default::default() };
    let asked = settled_directory(failed(), Some(&CertificateProblem::NotTrusted(info())), None, None);
    assert_eq!(asked.untrusted, "ab".repeat(32));
    assert!(asked.errors.is_empty());
    let told = settled_directory(failed(), Some(&CertificateProblem::Unacceptable(CertificateFault::Expired, info())), None, None);
    assert!(told.untrusted.is_empty());
    assert_eq!(told.errors.len(), 1);
    assert!(!told.errors[0].contains("mail.example.org"));
    assert_eq!(settled_directory(EwsDirectoryResult::default(), None, None, None), EwsDirectoryResult::default());
}

/// A read that can't begin says why, and goes nowhere: a Microsoft host is never signed in to.
#[test]
fn a_calendar_read_that_cannot_begin_ends_with_a_line() {
    let request = EwsDirectoryRequest {
        account: 7,
        email: "ada@example.org".into(),
        url: "https://outlook.office365.com/EWS/Exchange.asmx".into(),
        username: "ada".into(),
        calendars: true,
        ..Default::default()
    };
    let result = run_calendar_with(&request, "secret", &AtomicBool::new(false));
    assert_eq!(result.account, 7);
    // (Said for the server and user it was for, so that it isn't dropped as another's.)
    assert_eq!((result.url.as_str(), result.username.as_str()), (request.url.as_str(), "ada"));
    assert_eq!(result.errors.len(), 1);
    assert!(result.events.is_empty() && result.calendars.is_none());
}

#[test]
fn a_failed_exchange_is_told_by_its_kind_and_a_certificate_is_kept_apart() {
    let transport = Transport::new(" ");
    assert_eq!(transport.problem(), None);
    assert_eq!(transport.judged(NetError::Connect { host: "mail.example.org".into(), reason: "refused".into() }), TransportError::Unreachable);
    assert_eq!(transport.judged(NetError::Config("x".into())), TransportError::Other);
    assert_eq!(transport.judged(NetError::Tls { host: "mail.example.org".into(), reason: "alert".into() }), TransportError::Tls);
    assert_eq!(transport.problem(), None, "a plain TLS failure is no certificate question");
    assert_eq!(transport.judged(NetError::Certificate(Box::new(CertificateProblem::Changed(info())))), TransportError::Tls);
    assert!(matches!(transport.problem(), Some(CertificateProblem::Changed(_))));
}

/// An answer past the size limit of its request is that request's own trouble, not a server out of
/// reach; any other garbled answer is still told no more than it was.
#[test]
fn an_answer_past_the_size_limit_is_told_apart_from_an_unreachable_server() {
    let transport = Transport::new(" ");
    let said = |why: &str| NetError::Proto(mailcraft_proto::ProtoError::Protocol(why.into()));
    assert_eq!(transport.judged(said("the server's answer is longer than 64 KB")), TransportError::BodyTooLarge);
    assert_eq!(transport.judged(said("the server's answer is garbled")), TransportError::Other);
}

/// An answer that didn't come in its time is told as that (#3129): a message that never comes whole
/// is passed over, not taken for a server out of reach. A message whole has longer to come.
#[test]
fn an_answer_too_slow_is_told_apart_and_a_message_whole_has_longer() {
    let slow = || NetError::Proto(mailcraft_proto::ProtoError::Io("the server took too long to answer".into()));
    assert!(mailcraft_net::https::is_too_slow(&slow()));
    let transport = Transport::new(" ");
    assert_eq!(transport.judged(slow()), TransportError::TimedOut);
    let request = HttpRequest::soap("https://mail.example.org/EWS/Exchange.asmx", &Secret::new("x"), String::new()).unwrap();
    // (One that is never sent twice may have been done all the same.)
    assert_eq!(transport.judged_for(slow(), &request.clone().once()), TransportError::Lost);
    assert_eq!(patience_for(&request), mailcraft_net::https::PATIENCE);
    assert_eq!(patience_for(&request.clone().with_larger_response_limit(usize::MAX)), WHOLE_PATIENCE);
    // (Also with no more room than any other answer: a batch has less left for its later messages.)
    assert_eq!(patience_for(&request.with_larger_response_limit(mailcraft_ews::http::RESPONSE_LIMIT)), WHOLE_PATIENCE);
}

#[test]
fn the_count_of_requests_stops_at_the_most_it_holds() {
    let transport = Transport::new(" ");
    transport.count_request();
    assert_eq!(transport.requests_asked(), 1);
    transport.asked.store(u32::MAX - 1, Ordering::Relaxed);
    transport.count_request();
    transport.count_request();
    assert_eq!(transport.requests_asked(), u32::MAX, "held there, as Graph's is, never back to nothing");
}

#[test]
fn the_credential_is_the_user_name_or_the_address_and_nothing_else_is_accepted() {
    assert!(client("https://mail.example.org/EWS/Exchange.asmx", "", "ada@example.org", "pw").is_ok());
    assert!(client("https://mail.example.org/EWS/Exchange.asmx", "CORP\\ada", "ada@example.org", "pw").is_ok());
    // A colon in the name, a control character in the password, an address that is no address.
    assert!(client("https://mail.example.org/EWS/Exchange.asmx", "a:b", "ada@example.org", "pw").is_err());
    assert!(client("https://mail.example.org/EWS/Exchange.asmx", "ada", "ada@example.org", "p\nw").is_err());
    assert!(client("http://mail.example.org/EWS/Exchange.asmx", "ada", "ada@example.org", "pw").is_err(), "plain http only to this machine");
    // What it says names neither the user nor the password.
    let why = client("https://mail.example.org/EWS/Exchange.asmx", "ada:", "ada@example.org", "secret-pw").err().unwrap();
    assert!(!why.contains("ada") && !why.contains("secret-pw"));
}

#[test]
fn a_run_that_cannot_begin_ends_with_a_line() {
    let request = EwsMailRequest { url: "not an address".into(), email: "ada@example.org".into(), ..Default::default() };
    let mut pieces = Vec::new();
    run_mail_with(&request, "pw", &AtomicBool::new(false), &mut |piece| pieces.push(piece));
    assert_eq!(pieces.len(), 1);
    assert!(!pieces[0].partial && !pieces[0].whole && pieces[0].errors.len() == 1);
}

#[test]
fn automatic_replies_never_go_to_a_server_that_is_not_the_account_s_own_exchange() {
    // A file that names Microsoft's host for an Exchange server account: no request, no password.
    for url in ["https://outlook.office365.com/EWS/Exchange.asmx", "not an address", "http://exchange.example.org/EWS/Exchange.asmx"] {
        let request = EwsAutoRepliesRequest { account: 7, url: url.into(), email: "ada@example.org".into(), ..Default::default() };
        let out = run_auto_replies_with(&request, "pw", &Arc::new(AtomicBool::new(false)));
        assert_eq!(out.account, 7);
        assert!(out.setting.is_none() && !out.changed && !out.auth_refused, "{url}");
        assert!(out.error.starts_with("Couldn't read the automatic replies: "), "{url}: {}", out.error);
    }
    let change = mailcraft_model::auto_replies::AutoReplies::default();
    let request = EwsAutoRepliesRequest { url: "not an address".into(), email: "ada@example.org".into(), change: Some(change), ..Default::default() };
    let out = run_auto_replies_with(&request, "pw", &Arc::new(AtomicBool::new(false)));
    assert!(out.error.starts_with("Couldn't change the automatic replies: "), "{}", out.error);
}

#[test]
fn a_change_the_server_took_is_never_said_as_failed_when_only_the_read_after_it_failed() {
    // #2255 review: SetUserOofSettings went through, GetUserOofSettings after it didn't.
    let run = mailcraft_ews::OofRun { changed: true, error: Some(mailcraft_ews::Error::Unexpected), ..Default::default() };
    let out = auto_replies_result(AutoRepliesResult { account: 7, ..Default::default() }, true, run, None, None);
    assert!(out.changed && out.setting.is_none(), "{}", out.error);
    assert!(out.error.starts_with("Couldn't read the automatic replies: "), "{}", out.error);
    // A change the server refused, or one that never went, is a change that failed.
    let run = mailcraft_ews::OofRun {
        error: Some(mailcraft_ews::Error::Server(mailcraft_ews::ResponseCode::Other("ErrorInvalidRequest".into()))),
        ..Default::default()
    };
    let out = auto_replies_result(AutoRepliesResult::default(), true, run, None, None);
    assert!(!out.changed && out.error.starts_with("Couldn't change the automatic replies: "), "{}", out.error);
    let run = mailcraft_ews::OofRun { refused: true, error: Some(mailcraft_ews::Error::TooLarge), ..Default::default() };
    let out = auto_replies_result(AutoRepliesResult::default(), true, run, None, None);
    assert_eq!(out.error, "Couldn't change the automatic replies: a reply is too long for the server");
    // A read alone is a read.
    let run = mailcraft_ews::OofRun { error: Some(mailcraft_ews::Error::Unexpected), ..Default::default() };
    let out = auto_replies_result(AutoRepliesResult::default(), false, run, None, None);
    assert!(out.error.starts_with("Couldn't read the automatic replies: "), "{}", out.error);
}

#[test]
fn a_wait_hears_cancel() {
    let cancel = AtomicBool::new(true);
    let started = std::time::Instant::now();
    assert!(!wait(&cancel, 60_000));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(wait(&AtomicBool::new(false), 120));
}

/// Each piece's time goes to what it brings, as Send/Receive Progress names the step (#748).
#[test]
fn a_pieces_time_goes_to_what_it_brings_and_its_requests_are_those_since_the_piece_before() {
    let page = EwsMailResult { pages: vec![EwsMessagePage::default()], ..Default::default() };
    let folders = EwsMailResult { folders: Some(EwsFolderDeltas::default()), ..Default::default() };
    let sent = EwsMailResult { sent: vec![SendDone::default()], ..Default::default() };
    let told = EwsMailResult { drafts: vec![DraftDone::default()], ..Default::default() };
    let last = EwsMailResult::default();
    for (piece, phase) in [(&page, SyncPhase::NewMail), (&folders, SyncPhase::Folders), (&sent, SyncPhase::Sending), (&told, SyncPhase::Folders)] {
        assert_eq!(phase_of(false, piece, SyncPhase::Sending), phase, "{piece:?}");
        assert_eq!(phase_of(true, piece, SyncPhase::Sending), SyncPhase::Inbox, "the Inbox pass is the Inbox's");
    }
    assert_eq!(phase_of(false, &last, SyncPhase::NewMail), SyncPhase::NewMail, "the last piece ends the phase before it");
    let mut lap = Lap::start(2);
    let first = lap.take(SyncPhase::Folders, 5);
    assert_eq!((first.phases.len(), first.phases[0].phase, first.requests()), (1, SyncPhase::Folders, 3));
    let second = lap.take(SyncPhase::NewMail, 9);
    assert_eq!((second.phases[0].phase, second.requests(), lap.phase), (SyncPhase::NewMail, 4, SyncPhase::NewMail));
}

/// A read that already has as many problems as are taken in, and a sign-in or a certificate
/// that couldn't be had, still has no more than that: the result is taken in, not refused whole
/// (#2416).
#[test]
fn a_calendar_read_full_of_problems_stays_within_the_cap() {
    let full = || EwsDirectoryResult { errors: vec!["e".into(); mailcraft_model::sync::MAX_EWS_ERRORS], ..Default::default() };
    let told = settled_directory(full(), Some(&CertificateProblem::Unacceptable(CertificateFault::Expired, info())), None, None);
    assert_eq!(told.errors.len(), mailcraft_model::sync::MAX_EWS_ERRORS);
    assert!(!told.errors[0].starts_with('e'), "the certificate's line is kept: {:?}", told.errors[0]);
    assert_eq!(told.check(), Ok(()));
    let signed = settled_directory(full(), None, None, Some(AuthProblem::NtlmFailed));
    assert_eq!(signed.errors.len(), mailcraft_model::sync::MAX_EWS_ERRORS);
    assert_eq!(signed.check(), Ok(()));
}

/// #977: a server whose suites are all ones MailCraft doesn't use (an old Exchange offering only
/// CBC, say) was told as "Couldn't set up a secure connection with the server", which reads as a
/// certificate nobody trusts. The transport's own reason takes that line's place, in every run.
#[test]
fn a_secure_connection_with_no_suite_in_common_is_told_in_the_transport_s_own_words() {
    const CBC: &str = "the server offers only older encryption (CBC suites) that MailCraft doesn't use; \
                       its administrator can turn on the AES-GCM suites";
    let transport = Transport::new(" ");
    let failed = NetError::Tls { host: "mail.example.org".into(), reason: CBC.into() };
    assert_eq!(transport.judged(failed), TransportError::Tls);
    assert_eq!(transport.tls_problem().as_deref(), Some(CBC), "the reason is kept, not dropped");
    assert_eq!(transport.problem(), None, "no suite in common is no certificate question");

    // The run's last piece: the reason replaces the line that only names the certificate.
    let piece = settled(EwsMailResult { whole: false, ..last() }, None, transport.tls_problem().as_deref(), None);
    assert_eq!(piece.errors, vec![CBC.to_owned()]);
    assert!(!piece.whole && !piece.partial && !piece.auth_refused);

    // A read of the calendar alone says it the same way.
    let read = settled_directory(EwsDirectoryResult { errors: vec![NO_SECURE_LINE.into()], ..Default::default() }, None, Some(CBC), None);
    assert_eq!(read.errors, vec![CBC.to_owned()]);

    // A message download too.
    let line = format!("Couldn't download the messages from the server: {NO_SECURE_LINE}");
    let fetched = settled_fetch(GraphFetchResult { errors: vec![line], ..Default::default() }, None, Some(CBC), None);
    assert_eq!(fetched.errors, vec![format!("Couldn't download the messages from the server: {CBC}")]);
}

/// A request the run can do without (a signature, the look for an archive) may fail its handshake
/// while all the rest is read: the run is as good as it was, or mail removed on the server would
/// not be looked for.
#[test]
fn a_failed_handshake_the_run_went_on_from_leaves_a_good_run_as_it_is() {
    let good = EwsMailResult { whole: true, partial: false, ..Default::default() };
    assert_eq!(settled(good.clone(), None, Some("timed out"), None), good);
    assert_eq!(settled_directory(EwsDirectoryResult::default(), None, Some("timed out"), None), EwsDirectoryResult::default());
    assert_eq!(settled_fetch(GraphFetchResult::default(), None, Some("timed out"), None), GraphFetchResult::default());
    let other = EwsMailResult { errors: vec!["Couldn't reach the server".into()], ..Default::default() };
    assert_eq!(settled(other.clone(), None, Some("timed out"), None), other);
}

/// A certificate question is still the one thing said, when both a certificate and a reason for a
/// failed secure connection are there, and a piece under way is never touched.
#[test]
fn a_certificate_question_wins_over_a_tls_reason_and_a_piece_under_way_is_left_alone() {
    const CBC: &str = "the server offers only older encryption (CBC suites) that MailCraft doesn't use";
    let piece = settled(last(), Some(&CertificateProblem::NotTrusted(info())), Some(CBC), None);
    assert_eq!(piece.untrusted, "ab".repeat(32));
    assert!(piece.errors.is_empty(), "{:?}", piece.errors);

    let under_way = EwsMailResult { errors: vec![NO_SECURE_LINE.into()], partial: true, ..Default::default() };
    assert_eq!(settled(under_way.clone(), None, Some(CBC), None), under_way);
}

#[path = "ews_called_off_tests.rs"]
mod called_off;
