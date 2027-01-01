// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An answer that goes on for a long time, read as it comes ([`exchange_streaming`]).

use std::collections::VecDeque;
use std::io::{Read, Write};

use super::*;

/// What the fake server does next: says something, or lets a read wait out its time.
enum Step {
    Say(Vec<u8>),
    Wait,
}

struct Script {
    steps: VecDeque<Step>,
    sent: Vec<u8>,
    /// When the steps are done: wait for ever (a server that says nothing) instead of hanging up.
    quiet: bool,
}

impl Script {
    fn new(steps: Vec<Step>) -> Self {
        Self { steps: steps.into(), sent: Vec::new(), quiet: false }
    }

    /// A server that takes the request and says nothing, ever.
    fn quiet() -> Self {
        Self { steps: VecDeque::new(), sent: Vec::new(), quiet: true }
    }
}

impl Read for Script {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.steps.pop_front() {
            Some(Step::Say(bytes)) => {
                let n = bytes.len().min(buf.len());
                buf[..n].copy_from_slice(&bytes[..n]);
                if n < bytes.len() {
                    self.steps.push_front(Step::Say(bytes[n..].to_vec()));
                }
                Ok(n)
            }
            Some(Step::Wait) => Err(std::io::ErrorKind::TimedOut.into()),
            None if self.quiet => Err(std::io::ErrorKind::TimedOut.into()),
            None => Ok(0),
        }
    }
}

impl Write for Script {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.sent.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn say(text: &str) -> Step {
    Step::Say(text.as_bytes().to_vec())
}

const HEAD_200: &str = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/xml\r\n\r\n";

fn ask() -> Request<'static> {
    Request { method: "POST", headers: &[("Content-Type", "text/xml")], body: Some(b"<x/>"), patience: Duration::from_secs(5), max_body: 1024 }
}

fn url() -> Url {
    Url::parse("https://mail.example.org/EWS/Exchange.asmx").unwrap()
}

/// Runs a streamed exchange against `steps`: what was handed over, the answer, and how often `tick` was asked.
fn run(
    steps: Vec<Step>,
    mut tick: impl FnMut() -> bool,
    mut keep_going: impl FnMut(usize) -> bool,
) -> (Vec<String>, Result<Reply, NetError>, Vec<u8>) {
    let mut script = Script::new(steps);
    let mut pieces: Vec<String> = Vec::new();
    let result = exchange_streaming(&mut script, &url(), &ask(), Duration::from_secs(60), &mut tick, &mut |_| {}, &mut |bytes: &[u8]| {
        pieces.push(String::from_utf8_lossy(bytes).into_owned());
        keep_going(pieces.len())
    });
    (pieces, result, script.sent)
}

#[test]
fn the_request_goes_out_whole_and_keeps_the_connection() {
    let (_, result, sent) = run(vec![say(&format!("{HEAD_200}0\r\n\r\n"))], || true, |_| true);
    assert_eq!(result.unwrap().status, 200);
    let sent = String::from_utf8(sent).unwrap();
    assert!(sent.starts_with("POST /EWS/Exchange.asmx HTTP/1.1\r\n"), "{sent}");
    assert!(sent.contains("Connection: keep-alive") && sent.ends_with("<x/>"), "{sent}");
}

#[test]
fn chunks_are_handed_over_as_they_arrive_with_waits_between() {
    let steps = vec![say(&format!("{HEAD_200}1\r\na\r\n")), Step::Wait, Step::Wait, say("2\r\nbc\r\n"), Step::Wait, say("0\r\n\r\n")];
    let mut ticks = 0;
    let (pieces, result, _) = run(
        steps,
        || {
            ticks += 1;
            true
        },
        |_| true,
    );
    assert_eq!(result.unwrap().status, 200);
    assert_eq!(pieces, vec!["a".to_string(), "bc".to_string()]);
    assert_eq!(ticks, 6, "each wait, and each read that brought bytes, was looked at");
}

#[test]
fn a_chunk_cut_into_pieces_comes_in_the_same_pieces_in_order() {
    let all = format!("{HEAD_200}5\r\nhello\r\n0\r\n\r\n");
    let steps: Vec<Step> = all.as_bytes().chunks(3).map(|piece| Step::Say(piece.to_vec())).collect();
    let (pieces, result, _) = run(steps, || true, |_| true);
    result.unwrap();
    assert_eq!(pieces.concat(), "hello");
}

#[test]
fn what_has_arrived_of_a_chunk_is_handed_over_before_the_chunk_is_whole() {
    // A chunk of 9 bytes: 4 arrive, then the server waits (and the caller is asked), then 5.
    let steps = vec![say(&format!("{HEAD_200}9\r\nnews")), Step::Wait, say("-here\r\n0\r\n\r\n")];
    let mut at_wait = Vec::new();
    let seen = std::cell::Cell::new(0usize);
    let mut script = Script::new(steps);
    let mut pieces: Vec<String> = Vec::new();
    let result = exchange_streaming(
        &mut script,
        &url(),
        &ask(),
        Duration::from_secs(60),
        &mut || {
            at_wait.push(seen.get());
            true
        },
        &mut |_| {},
        &mut |bytes: &[u8]| {
            pieces.push(String::from_utf8_lossy(bytes).into_owned());
            seen.set(pieces.len());
            true
        },
    );
    result.unwrap();
    // (Asked after each read that brought bytes, and at the wait between them.)
    assert_eq!(at_wait, vec![0, 1, 1], "the first bytes were already handed over when the wait came");
    assert_eq!(pieces, vec!["news".to_string(), "-here".to_string()]);
}

#[test]
fn a_chunk_larger_than_the_piece_limit_is_handed_over_in_pieces() {
    let size = 3 * MAX_STREAM_CHUNK + 5;
    let body = "x".repeat(size);
    let (pieces, result, _) = run(vec![say(&format!("{HEAD_200}{size:x}\r\n{body}\r\n0\r\n\r\n"))], || true, |_| true);
    result.unwrap();
    assert!(pieces.iter().all(|p| p.len() <= MAX_STREAM_CHUNK), "no piece is over the limit");
    assert_eq!(pieces.concat(), body);
}

#[test]
fn the_caller_can_stop_in_the_middle_of_a_chunk() {
    let steps = vec![say(&format!("{HEAD_200}9\r\nnews")), Step::Wait, say("-here\r\n0\r\n\r\n")];
    let (pieces, result, _) = run(steps, || true, |_| false);
    result.unwrap();
    assert_eq!(pieces, vec!["news".to_string()]);
}

#[test]
fn the_wait_ends_when_the_caller_says_stop() {
    let steps = vec![say(&format!("{HEAD_200}1\r\na\r\n")), Step::Wait, say("1\r\nb\r\n")];
    let (pieces, result, _) = run(steps, || false, |_| true);
    assert!(result.is_err(), "a stopped wait is an error the caller knows");
    assert_eq!(pieces, vec!["a".to_string()], "what came before the stop was handed over, what would have come after was not");
}

#[test]
fn a_chunk_line_dripped_a_byte_at_a_time_is_cut_off_by_stop_not_waited_out() {
    // Every read succeeds at once, so no read ever waits out its time: only a look at `tick` between
    // reads can stop this. (The extension is allowed, and long enough to take minutes at a byte per 500 ms.)
    let mut steps = vec![say(&format!("{HEAD_200}1;"))];
    steps.extend(std::iter::repeat_with(|| say("x")).take(200));
    let mut ticks = 0;
    let (pieces, result, _) = run(
        steps,
        || {
            ticks += 1;
            ticks <= 3
        },
        |_| true,
    );
    assert!(pieces.is_empty());
    assert!(is_too_slow(&result.unwrap_err()), "a stopped read is an error the caller knows");
    assert!(ticks <= 5, "stopped at the first look that said stop, not 200 bytes later ({ticks})");
}

#[test]
fn a_server_that_takes_the_request_and_says_nothing_is_given_up_on_at_the_requests_patience_not_the_streams() {
    let mut script = Script::quiet();
    let request = Request { patience: Duration::from_millis(30), ..ask() };
    // (`tick` says "go on" for ever: it is the patience of the request that ends the wait.)
    let result = exchange_streaming(&mut script, &url(), &request, Duration::from_secs(3600), &mut || true, &mut |_| {}, &mut |_| true);
    assert!(is_too_slow(&result.unwrap_err()));
}

#[test]
fn the_caller_can_end_the_answer_from_what_it_hears() {
    let steps = vec![say(&format!("{HEAD_200}1\r\na\r\n1\r\nb\r\n1\r\nc\r\n0\r\n\r\n"))];
    let (pieces, result, _) = run(steps, || true, |n| n < 2);
    result.unwrap();
    assert_eq!(pieces, vec!["a".to_string(), "b".to_string()], "nothing is read past the piece that said stop");
}

#[test]
fn another_answer_is_read_whole_as_always() {
    let steps = vec![say("HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: NTLM\r\nContent-Length: 4\r\n\r\nnope")];
    let (pieces, result, _) = run(steps, || true, |_| true);
    let reply = result.unwrap();
    assert_eq!((reply.status, reply.body.as_slice(), reply.challenges.as_slice()), (401, &b"nope"[..], &["NTLM".to_string()][..]));
    assert!(pieces.is_empty());
    // A 200 that is no chunks is read whole too, within the limit of the request.
    let steps = vec![say("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")];
    let (pieces, result, _) = run(steps, || true, |_| true);
    assert_eq!(result.unwrap().body, b"ok");
    assert!(pieces.is_empty());
}

#[test]
fn a_size_that_is_no_number_or_a_chunk_without_its_line_ending_is_refused() {
    let (_, result, _) = run(vec![say(&format!("{HEAD_200}zz\r\n"))], || true, |_| true);
    assert!(matches!(result, Err(NetError::Proto(_))));
    let (_, result, _) = run(vec![say(&format!("{HEAD_200}1\r\nabX"))], || true, |_| true);
    assert!(matches!(result, Err(NetError::Proto(_))), "a chunk not followed by its line ending is garbled");
}

#[test]
fn a_connection_the_server_closes_mid_answer_is_closed() {
    let (pieces, result, _) = run(vec![say(&format!("{HEAD_200}1\r\na\r\n"))], || true, |_| true);
    assert_eq!(pieces, vec!["a".to_string()]);
    assert!(is_closed(&result.unwrap_err()));
}

/// The refusal is in the head: a body that breaks off, or is more than is read, doesn't hide it.
#[test]
fn a_401_whose_body_breaks_off_is_still_a_401() {
    for body in ["Content-Length: 1\r\n\r\n", "Transfer-Encoding: chunked\r\n\r\n5\r\nab", "Content-Length: 99999999999\r\n\r\n"] {
        let answer = format!("HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: NTLM\r\n{body}");
        let (_, streamed, _) = run(vec![say(&answer)], || true, |_| true);
        let (whole, reusable) = exchange(&mut Script::new(vec![say(&answer)]), &url(), &ask(), true).unwrap();
        for reply in [streamed.unwrap(), whole] {
            assert_eq!((reply.status, reply.challenges.len(), reply.body.len()), (401, 1, 0), "{body}");
        }
        assert!(!reusable, "nothing more is asked on that connection");
    }
    let (_, other, _) = run(vec![say("HTTP/1.1 500 No\r\nContent-Length: 1\r\n\r\n")], || true, |_| true);
    assert!(other.is_err());
}

#[test]
fn the_status_is_told_before_a_body_that_never_comes() {
    let mut heard = Vec::new();
    let mut script = Script::new(vec![say("HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\n")]);
    assert!(exchange_told(&mut script, &url(), &ask(), true, &mut |status| heard.push(status)).is_err());
    assert_eq!(heard, [200]);
}

#[test]
fn a_server_that_drips_bytes_without_a_wait_is_still_stopped_at_once() {
    // A server that never lets a read wait out its time: the caller's stop is looked at after each read.
    let mut steps = vec![say(&format!("{HEAD_200}1\r\na\r\n1"))];
    steps.extend((0..200).map(|_| say(";")));
    let mut script = Script::new(steps);
    let mut asked = 0;
    let mut tick = || {
        asked += 1;
        asked == 1
    };
    let mut pieces = Vec::new();
    let result = exchange_streaming(&mut script, &url(), &ask(), Duration::from_secs(60), &mut tick, &mut |_| {}, &mut |bytes: &[u8]| {
        pieces.push(bytes.to_vec());
        true
    });
    assert!(result.is_err(), "a stopped wait is an error the caller knows");
    assert_eq!(pieces, vec![b"a".to_vec()]);
    assert!(script.steps.len() >= 198, "stopped after a read or two, not after the drip: {} left", script.steps.len());
}

#[test]
fn a_head_that_finishes_as_its_patience_ends_does_not_end_the_stream() {
    let steps = vec![say(HEAD_200), say("1\r\na\r\n0\r\n\r\n")];
    let mut script = Script::new(steps);
    let request = Request { patience: Duration::from_millis(20), ..ask() };
    let mut asked = 0;
    let mut tick = || {
        asked += 1;
        if asked == 1 {
            // The head's patience runs out while its last bytes are being taken in.
            std::thread::sleep(Duration::from_millis(60));
        }
        true
    };
    let mut pieces = Vec::new();
    let result = exchange_streaming(&mut script, &url(), &request, Duration::from_secs(60), &mut tick, &mut |_| {}, &mut |bytes: &[u8]| {
        pieces.push(bytes.to_vec());
        true
    });
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(pieces, vec![b"a".to_vec()]);
}
