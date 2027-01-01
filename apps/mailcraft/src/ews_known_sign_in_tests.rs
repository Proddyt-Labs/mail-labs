// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! When a refused sign-in is tried once more (#2325), and that it never is more often than that.

use super::*;

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";
const ADA: &str = "Basic YWRhOmludmVudGVk";
const CERTIFICATE: &[u8] = b"one certificate";

fn known() -> Arc<SignIns> {
    Arc::default()
}

fn take(known: &SignIns, url: &str, authorization: &str) {
    known.taken(&known.asking(url, authorization), CERTIFICATE);
}

/// A sign-in refused over NTLM just after it was asked.
fn refuse(known: &Arc<SignIns>, url: &str, authorization: &str) -> Refusal {
    known.refused(&known.asking(url, authorization), Some(CERTIFICATE), false, Instant::now())
}

#[test]
fn only_a_sign_in_that_was_taken_is_tried_once_more() {
    let known = known();
    assert!(matches!(refuse(&known, URL, ADA), Refusal::Counts), "never taken");
    take(&known, URL, ADA);
    // Another password or user name, server, port, scheme or address of the same server.
    assert!(matches!(refuse(&known, URL, "Basic YWRhOmNoYW5nZWQ="), Refusal::Counts));
    for url in [
        "https://other.example.org/EWS/Exchange.asmx",
        "https://mail.example.org:444/EWS/Exchange.asmx",
        "http://mail.example.org/EWS/Exchange.asmx",
        "https://mail.example.org/OAB/oab.xml",
    ] {
        assert!(matches!(refuse(&known, url, ADA), Refusal::Counts), "{url}");
    }
    // None of these took anything from it, and the letters of an address don't matter.
    // Nor does the usual port, written out: one server, and one try for all of them.
    let Refusal::TryOnce(trial) = refuse(&known, "https://MAIL.example.org:443/ews/exchange.asmx", ADA) else { panic!("it is tried") };
    assert!(matches!(refuse(&known, URL, ADA), Refusal::Unclear));
    trial.refused();
    assert!(matches!(refuse(&known, URL, ADA), Refusal::Counts), "refused twice in a row: it counts");
    // Taken again (the owner typed the same one once more): as at first.
    take(&known, URL, ADA);
    assert!(matches!(refuse(&known, URL, ADA), Refusal::TryOnce(_)));
}

#[test]
fn everybody_refused_at_once_shares_the_one_try() {
    let known = known();
    take(&known, URL, ADA);
    let runs: Vec<Asked> = (0..4).map(|_| known.asking(URL, ADA)).collect();
    let refused = |asked: &Asked| known.refused(asked, Some(CERTIFICATE), false, Instant::now());
    let Refusal::TryOnce(trial) = refused(&runs[0]) else { panic!("the first is tried") };
    assert!(matches!(refused(&runs[1]), Refusal::Unclear), "while it is tried");
    drop(trial);
    assert!(matches!(refused(&runs[2]), Refusal::Unclear), "asked before the try that was taken");
    // What was taken before the try doesn't earn another one; what is taken after it does.
    known.taken(&runs[3], CERTIFICATE);
    assert!(matches!(refuse(&known, URL, ADA), Refusal::Counts));
    take(&known, URL, ADA);
    let late = known.asking(URL, ADA);
    let Refusal::TryOnce(trial) = refuse(&known, URL, ADA) else { panic!("tried again") };
    trial.refused();
    assert!(matches!(refused(&late), Refusal::Counts), "the password was turned down for everybody");
    // An old answer doesn't make it good again.
    known.taken(&late, CERTIFICATE);
    assert!(matches!(refuse(&known, URL, ADA), Refusal::Counts));
}

#[test]
fn a_try_that_was_taken_earns_the_next_unless_somebody_was_refused_meanwhile() {
    let known = known();
    take(&known, URL, ADA);
    let Refusal::TryOnce(trial) = refuse(&known, URL, ADA) else { panic!("it is tried") };
    trial.taken(None);
    // Taken: the next one is tried too. This time another run is refused while it is.
    let Refusal::TryOnce(trial) = refuse(&known, URL, ADA) else { panic!("tried again") };
    let before = known.asking(URL, ADA);
    assert!(matches!(refuse(&known, URL, ADA), Refusal::Unclear));
    trial.taken(None);
    assert!(matches!(refuse(&known, URL, ADA), Refusal::Counts), "refused since the last that was surely taken");
    // Nor does an answer from before that refusal earn it, and one from after does.
    known.taken(&before, CERTIFICATE);
    assert!(matches!(refuse(&known, URL, ADA), Refusal::Counts));
    take(&known, URL, ADA);
    let late = known.asking(URL, ADA);
    let Refusal::TryOnce(trial) = refuse(&known, URL, ADA) else { panic!("tried again") };
    trial.taken(None);
    // The same for a refusal that comes only after the try, to a request from before it.
    assert!(matches!(known.refused(&late, Some(CERTIFICATE), false, Instant::now()), Refusal::Unclear));
    assert!(matches!(refuse(&known, URL, ADA), Refusal::Counts));
}

#[test]
fn a_try_that_came_to_nothing_is_not_made_again() {
    let known = known();
    take(&known, URL, ADA);
    // (The connection failed: the try is dropped.)
    assert!(matches!(refuse(&known, URL, ADA), Refusal::TryOnce(_)));
    assert!(matches!(refuse(&known, URL, ADA), Refusal::Counts));
}

#[test]
fn a_server_with_another_certificate_never_gets_the_try() {
    for certificate in [None, Some(b"another certificate".as_slice())] {
        let known = known();
        take(&known, URL, ADA);
        assert!(matches!(known.refused(&known.asking(URL, ADA), certificate, false, Instant::now()), Refusal::Counts));
        assert!(matches!(refuse(&known, URL, ADA), Refusal::Counts), "and nobody after it");
    }
    let known = known();
    take(&known, URL, ADA);
    let Refusal::TryOnce(trial) = refuse(&known, URL, ADA) else { panic!("it is tried") };
    assert!(trial.same_server(Some(CERTIFICATE)) && !trial.same_server(None) && !trial.same_server(Some(b"another certificate")));
}

#[test]
fn with_basic_there_are_no_more_than_three_refusals_in_half_an_hour() {
    // One server of two takes the password from memory, the other refuses it: every other answer
    // is a refusal, for as long as the first remembers.
    let known = known();
    let start = Instant::now();
    let round = |basic: bool, minutes: u64| {
        take(&known, URL, ADA);
        known.refused(&known.asking(URL, ADA), Some(CERTIFICATE), basic, start + Duration::from_secs(minutes * 60))
    };
    assert!(matches!(round(true, 0), Refusal::TryOnce(_)));
    assert!(matches!(round(true, 10), Refusal::TryOnce(_)));
    assert!(matches!(round(true, 29), Refusal::Counts));
    assert!(matches!(round(true, 30), Refusal::TryOnce(_)), "the first is half an hour ago");
    assert!(matches!(round(true, 31), Refusal::Counts));
    // An NTLM server asks its directory each time: what it takes sets the count back.
    assert!((31..60).all(|minutes| matches!(round(false, minutes), Refusal::TryOnce(_))));
}

#[test]
fn what_is_kept_has_a_limit() {
    let known = known();
    for user in 0..=MOST_KNOWN {
        take(&known, URL, &format!("Basic {user}"));
    }
    assert_eq!(known.kept().known.len(), MOST_KNOWN);
    assert!(matches!(refuse(&known, URL, "Basic 0"), Refusal::TryOnce(_)));
    for page in 0..=MOST_ADDRESSES {
        take(&known, &format!("https://mail.example.org/{page}"), "Basic 1");
    }
    assert!(known.kept().known.values().all(|sign_in| sign_in.addresses.len() <= MOST_ADDRESSES));
    take(&known, URL, "Basic 1");
    let Refusal::TryOnce(_trial) = refuse(&known, URL, "Basic 1") else { panic!("it is tried") };
    for account in 0..=MOST_WAITING as u64 {
        Waiting::of(account).begin(&known, &known.asking(URL, "Basic 1"));
    }
    assert!(known.kept().known.values().all(|sign_in| sign_in.waiting.len() <= MOST_WAITING));
}

/// Two accounts refused while a third tries, and that try.
fn two_that_wait(known: &Arc<SignIns>) -> ([Waiting; 2], Trial) {
    take(known, URL, ADA);
    let Refusal::TryOnce(trial) = refuse(known, URL, ADA) else { panic!("it is tried") };
    let mut both = [Waiting::of(1), Waiting::of(2)];
    for waiting in &mut both {
        assert!(matches!(waiting.next(known, &known.asking(URL, ADA)), Next::Send), "it waits for nothing yet");
        assert!(matches!(refuse(known, URL, ADA), Refusal::Unclear));
        waiting.begin(known, &known.asking(URL, ADA));
        assert!(matches!(waiting.next(known, &known.asking(URL, ADA)), Next::Wait));
    }
    (both, trial)
}

#[test]
fn who_waits_goes_on_once_the_try_was_taken() {
    let known = known();
    let ([mut one, _], trial) = two_that_wait(&known);
    trial.taken(None);
    // (Though a refusal now counts: others were refused while it was tried.)
    assert!(matches!(one.next(&known, &known.asking(URL, ADA)), Next::Send));
    assert!(matches!(Waiting::of(2).next(&known, &known.asking(URL, ADA)), Next::Send));
    assert!(matches!(refuse(&known, URL, ADA), Refusal::Counts));
}

#[test]
fn who_waits_is_told_of_a_refusal_once() {
    let known = known();
    let ([mut one, _], trial) = two_that_wait(&known);
    trial.refused();
    for _ in 0..2 {
        assert!(matches!(one.next(&known, &known.asking(URL, ADA)), Next::TurnedDown));
        assert!(matches!(Waiting::of(2).next(&known, &known.asking(URL, ADA)), Next::TurnedDown));
    }
    // Another password goes, and so does an account that wasn't waiting.
    assert!(matches!(Waiting::of(2).next(&known, &known.asking(URL, "Basic YWRhOmNoYW5nZWQ=")), Next::Send));
    assert!(matches!(Waiting::of(3).next(&known, &known.asking(URL, ADA)), Next::Send));
    // The owner of the second is asked, and types the same one again. (What it waits for at
    // another server stays.)
    const OTHER: &str = "https://other.example.org/EWS/Exchange.asmx";
    take(&known, OTHER, ADA);
    let Refusal::TryOnce(trial) = refuse(&known, OTHER, ADA) else { panic!("it is tried") };
    Waiting::of(2).begin(&known, &known.asking(OTHER, ADA));
    trial.refused();
    let mut two = Waiting::of(2);
    assert!(matches!(two.next(&known, &known.asking(URL, ADA)), Next::TurnedDown));
    two.told(&known);
    assert!(matches!(Waiting::of(2).next(&known, &known.asking(OTHER, ADA)), Next::TurnedDown));
    assert!(matches!(Waiting::of(2).next(&known, &known.asking(URL, ADA)), Next::Send));
    assert!(matches!(Waiting::of(1).next(&known, &known.asking(URL, ADA)), Next::TurnedDown));
    // The server takes it: nobody waits any more.
    take(&known, URL, ADA);
    assert!(matches!(one.next(&known, &known.asking(URL, ADA)), Next::Send));
    assert!(matches!(Waiting::of(1).next(&known, &known.asking(URL, ADA)), Next::Send));
}

#[test]
fn a_try_that_came_to_nothing_is_settled_by_one_request_of_a_later_run() {
    let known = known();
    let ([mut one, mut two], trial) = two_that_wait(&known);
    drop(trial);
    // Not in the runs that were refused, nor at an address the sign-in was never taken at.
    assert!(matches!(one.next(&known, &known.asking(URL, ADA)), Next::Wait));
    assert!(matches!(Waiting::of(1).next(&known, &known.asking("https://mail.example.org/OAB/oab.xml", ADA)), Next::Wait));
    for _ in 0..2 {
        // One at a time; one that comes to nothing too leaves it to the next.
        let mut later = Waiting::of(1);
        let Next::Settle(trial) = later.next(&known, &known.asking(URL, ADA)) else { panic!("it is sent") };
        assert!(matches!(Waiting::of(2).next(&known, &known.asking(URL, ADA)), Next::Wait));
        drop(trial);
        assert!(matches!(later.next(&known, &known.asking(URL, ADA)), Next::Wait));
    }
    let Next::Settle(trial) = Waiting::of(2).next(&known, &known.asking(URL, ADA)) else { panic!("it is sent") };
    trial.refused();
    assert!(matches!(one.next(&known, &known.asking(URL, ADA)), Next::TurnedDown));
    assert!(matches!(two.next(&known, &known.asking(URL, ADA)), Next::TurnedDown));
}

#[test]
fn a_refusal_elsewhere_on_the_server_says_nothing_while_the_sign_in_is_tried() {
    // (The sign-in was never taken there.)
    const ELSEWHERE: &str = "https://mail.example.org/OAB/oab.xml";
    let known = known();
    take(&known, URL, ADA);
    let Refusal::TryOnce(trial) = refuse(&known, URL, ADA) else { panic!("it is tried") };
    let late = known.asking(ELSEWHERE, ADA);
    assert!(matches!(refuse(&known, ELSEWHERE, ADA), Refusal::Unclear));
    trial.taken(None);
    assert!(matches!(known.refused(&late, Some(CERTIFICATE), false, Instant::now()), Refusal::Unclear), "asked before the try was over");
    // From then on it is that address's own refusal, as ever, and takes nothing from the others.
    assert!(matches!(refuse(&known, ELSEWHERE, ADA), Refusal::Counts));
    assert!(matches!(refuse(&known, URL, ADA), Refusal::TryOnce(_)));
}
