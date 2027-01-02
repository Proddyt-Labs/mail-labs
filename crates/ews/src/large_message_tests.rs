// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Messages whose whole text passes what an ordinary answer may weigh (#3129): fetched up to the
//! largest message MailCraft keeps, and one past that named as too large, without stopping the rest.

use std::cell::RefCell;
use std::sync::atomic::AtomicBool;

use mailcraft_model::sync::{EwsFetchRequest, GraphFetchResult};

use crate::standin::{AUTHORIZATION, StandIn, block_on};
use crate::*;

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";
const MB: usize = 1 << 20;

fn client() -> Client {
    Client::new(URL, Secret::new(AUTHORIZATION)).unwrap()
}

fn fetch<E: HttpExchange>(server: &E, ids: &[&str]) -> GraphFetchResult {
    let request = EwsFetchRequest {
        email: "ada@example.org".into(),
        url: URL.into(),
        ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        ..Default::default()
    };
    block_on(fetch_messages(&client(), server, &request, &AtomicBool::new(false), &mut |_| true)).unwrap()
}

/// A stand-in whose transport holds answers to the request's limit, as the real one does.
fn standin() -> StandIn {
    let standin = StandIn::new();
    standin.state().transport_caps_bodies = true;
    standin
}

/// A message of `octets` in the Inbox.
fn weighing(standin: &StandIn, subject: &str, octets: usize) -> String {
    let mut state = standin.state();
    let id = state.deliver("inbox", subject, false);
    let item = state.items.iter_mut().find(|i| i.id == id).unwrap();
    item.mime.resize(octets, b'x');
    id
}

/// The stand-in, noting the most each request takes, and giving some requests an answer of their own.
struct Watched<'a> {
    standin: &'a StandIn,
    limits: RefCell<Vec<usize>>,
    whole: RefCell<Vec<bool>>,
    trouble: Vec<(String, TransportError)>,
}

impl HttpExchange for Watched<'_> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        self.limits.borrow_mut().push(request.max_response_bytes());
        self.whole.borrow_mut().push(request.carries_whole_message());
        let body = String::from_utf8_lossy(request.body()).into_owned();
        match self.trouble.iter().find(|(id, _)| body.contains(id.as_str())) {
            Some((_, why)) => Err(*why),
            None => self.standin.exchange(request).await,
        }
    }
}

/// #3129: 13 MB of message is over 17 MB of answer, past what an ordinary answer may weigh.
#[test]
fn a_message_whose_answer_passes_the_usual_limit_is_fetched_whole() {
    let standin = standin();
    let big = weighing(&standin, "Drawings", 13 * MB);
    let small = weighing(&standin, "Kickoff", 2_000);
    let got = fetch(&standin, &[&big, &small]);
    assert!(got.failed.is_empty() && got.too_large.is_empty() && got.errors.is_empty(), "{:?} {:?}", got.failed, got.errors);
    assert_eq!(got.fetched.iter().map(|f| (f.id.as_str(), f.mime.len())).collect::<Vec<_>>(), [(big.as_str(), 13 * MB), (small.as_str(), 2_000)]);
}

/// The largest message kept is taken, and one a little larger is not: it is named as too large, with
/// the version it was. One whose answer passes what is read is only one that didn't come, for what
/// it weighs isn't known. The small one after them comes all the same.
#[test]
fn the_largest_message_is_fetched_and_one_past_it_is_named_as_too_large() {
    let standin = standin();
    let most = weighing(&standin, "Just fits", 50 * MB);
    assert_eq!(fetch(&standin, &[&most]).fetched.len(), 1);
    standin.state().items.clear();
    let over = weighing(&standin, "A little over", 50 * MB + 1);
    let far = weighing(&standin, "Far over", 60 * MB);
    let small = weighing(&standin, "Kickoff", 2_000);
    let got = fetch(&standin, &[&over, &far, &small]);
    assert_eq!(got.too_large, std::slice::from_ref(&over));
    assert_eq!(got.past_limit, std::slice::from_ref(&far));
    assert_eq!(got.failed, [over, far], "neither is given");
    assert_eq!(got.fetched.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), [small.as_str()]);
    assert!(!got.offline && got.errors.is_empty(), "{:?}", got.errors);
}

/// The room is a whole message's alone: every other request keeps the usual limit.
#[test]
fn only_a_whole_message_is_given_the_larger_room() {
    let standin = standin();
    let id = weighing(&standin, "Kickoff", 2_000);
    let server = Watched { standin: &standin, limits: RefCell::default(), whole: RefCell::default(), trouble: Vec::new() };
    fetch(&server, &[&id]);
    let whole = server.limits.take();
    assert!(whole.iter().all(|most| *most > 66 * MB && *most <= http::MAX_RESPONSE_LIMIT), "{whole:?}");
    let request =
        mailcraft_model::sync::EwsMailRequest { email: "ada@example.org".into(), url: URL.into(), list_folders: true, ..Default::default() };
    block_on(sync_mail(&client(), &server, &request, &AtomicBool::new(false), &mut |_| true, &mut |_| ())).unwrap();
    let run = server.limits.take();
    assert!(server.whole.take().iter().skip(whole.len()).all(|whole| !whole), "nor its time");
    assert!(!run.is_empty() && run.iter().all(|most| *most == http::RESPONSE_LIMIT), "{run:?}");
}

/// What one batch holds is bounded in all, however many large messages it is asked for: it stops
/// at one that might not fit, names none of those it left, and the next batches bring them all.
#[test]
fn a_batch_of_large_messages_holds_no_more_than_its_total() {
    let standin = standin();
    let ids: Vec<String> = (0..6).map(|n| weighing(&standin, &format!("Drawings {n}"), 12 * MB)).collect();
    let mut left: Vec<&str> = ids.iter().map(String::as_str).collect();
    let mut batches = 0;
    while !left.is_empty() {
        let got = fetch(&standin, &left);
        let held: usize = got.fetched.iter().map(|f| f.mime.len()).sum();
        assert!(!got.fetched.is_empty() && held <= 64 * MB, "{} messages, {held} octets", got.fetched.len());
        assert!(got.failed.is_empty() && got.missing.is_empty() && got.errors.is_empty(), "{:?}", got.failed);
        assert!(got.fetched.iter().zip(&left).all(|(f, asked)| f.id == *asked), "in the order asked");
        left.drain(..got.fetched.len());
        batches += 1;
    }
    assert!((2..=3).contains(&batches), "{batches}");
}

/// A message that doesn't come in its time is passed over, and those after it come: it neither
/// ends the batch nor is asked for first again. Two in a row are the server's trouble.
#[test]
fn a_message_that_does_not_come_in_time_does_not_hold_up_the_rest() {
    let standin = standin();
    let slow = weighing(&standin, "Slow", 2_000);
    let small = weighing(&standin, "Kickoff", 2_000);
    let server = |ids: &[&String]| Watched {
        standin: &standin,
        limits: RefCell::default(),
        whole: RefCell::default(),
        trouble: ids.iter().map(|id| ((*id).clone(), TransportError::TimedOut)).collect(),
    };
    let got = fetch(&server(&[&slow]), &[&slow, &small]);
    assert_eq!(got.failed, std::slice::from_ref(&slow));
    assert!(got.too_large.is_empty(), "slow is not large");
    assert_eq!(got.fetched.len(), 1);
    assert!(!got.offline && got.errors.is_empty(), "{:?}", got.errors);
    let got = fetch(&server(&[&slow, &small]), &[&slow, &small]);
    assert!(got.offline && got.errors.len() == 1 && got.failed == [slow], "{got:?}");
}

/// After a message of 20 MB the next has less room, so that the batch stays within its total; it is
/// a message whole all the same, with the time of one, and slow it is passed over like any other.
#[test]
fn a_message_with_less_room_left_for_it_has_as_long_to_come() {
    let standin = standin();
    let big = weighing(&standin, "Drawings", 20 * MB);
    let slow = weighing(&standin, "Slow", 2_000);
    let small = weighing(&standin, "Kickoff", 2_000);
    let trouble = vec![(slow.clone(), TransportError::TimedOut)];
    let server = Watched { standin: &standin, limits: RefCell::default(), whole: RefCell::default(), trouble };
    let got = fetch(&server, &[&big, &slow, &small]);
    assert_eq!(got.failed, [slow]);
    assert_eq!(got.fetched.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), [big.as_str(), small.as_str()]);
    assert_eq!(server.limits.take(), [http::MAX_RESPONSE_LIMIT, http::RESPONSE_LIMIT, http::RESPONSE_LIMIT]);
    assert_eq!(server.whole.take(), [true, true, true]);
}

/// The versions the drafts were asked for in are said back with whatever becomes of them, and a
/// message that failed otherwise is not among those whose answer passed the limit.
#[test]
fn an_answer_says_which_versions_were_asked_for() {
    let standin = standin();
    let slow = weighing(&standin, "Slow", 2_000);
    let versions: std::collections::BTreeMap<String, String> = [(slow.clone(), "K1".to_owned())].into();
    let request = EwsFetchRequest { url: URL.into(), ids: vec![slow.clone()], versions: versions.clone(), ..Default::default() };
    let trouble = vec![(slow.clone(), TransportError::TimedOut)];
    let server = Watched { standin: &standin, limits: RefCell::default(), whole: RefCell::default(), trouble };
    let got = block_on(fetch_messages(&client(), &server, &request, &AtomicBool::new(false), &mut |_| true)).unwrap();
    assert_eq!((got.versions, got.failed), (versions, vec![slow]));
    assert!(got.past_limit.is_empty() && got.too_large.is_empty());
}
