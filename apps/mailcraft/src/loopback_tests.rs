// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use std::io::BufRead as _;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::channel;

use super::*;

fn port(within: Duration, serve: impl Fn(Conn) + Send + Sync + 'static) -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listen(listener, within, serve).unwrap();
    port
}

/// However many connect, no more threads than the places allow run at once.
#[test]
fn the_threads_are_bounded_while_many_connect() {
    let (now, most, all) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (count, highest, taken) = (now.clone(), most.clone(), all.clone());
    let port = port(Duration::from_secs(60), move |conn| {
        taken.fetch_add(1, Ordering::SeqCst);
        highest.fetch_max(count.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        let _ = (&conn).read(&mut [0; 8]);
        // (Before the connection lets go of its place.)
        count.fetch_sub(1, Ordering::SeqCst);
    });
    let idle: Vec<_> = (0..300).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
    // All have been taken, and those that were sent away have gone: only the newest still wait.
    let began = Instant::now();
    while all.load(Ordering::SeqCst) < idle.len() || now.load(Ordering::SeqCst) > MAX_WAITING {
        assert!(began.elapsed() < Duration::from_secs(15), "{all:?} taken, {now:?} there");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(now.load(Ordering::SeqCst), MAX_WAITING);
    assert!(most.load(Ordering::SeqCst) <= MAX_WORKERS, "{most:?}");
    drop(idle);
}

/// Connections that showed the key have their own number of places: one over it is told so, and a
/// place is free again once one of them ends.
#[test]
fn the_places_of_connections_with_the_key_are_counted_and_given_back() {
    let (tx, rx) = channel();
    let port = port(Duration::from_secs(20), move |conn| {
        let _ = tx.send(conn.keyed());
        conn.set_deadline(None);
        let _ = (&conn).read(&mut [0; 1]);
    });
    let next = || {
        let client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        (client, rx.recv_timeout(Duration::from_secs(5)).unwrap())
    };
    let mut held: Vec<_> = (0..MAX_KEYED).map(|_| next()).collect();
    assert!(held.iter().all(|(_, keyed)| *keyed));
    let over = next();
    assert!(!over.1);
    drop(over);
    held.pop();
    std::thread::sleep(Duration::from_millis(200));
    assert!(next().1, "the place that was given back");
}

/// The deadline covers writing too: a client that never reads its answers doesn't hold the thread.
/// (Answers until one is refused: Windows takes the first whole, however long it is, and the next ones
/// only once that was read.)
#[test]
fn an_answer_nobody_reads_is_given_up() {
    let within = Duration::from_millis(300);
    let (tx, rx) = channel();
    let port = port(within, move |conn| {
        let (began, answer) = (Instant::now(), Value::String("x".repeat(1 << 20)));
        let refused = loop {
            if let Err(e) = conn.say(&answer) {
                break e.kind();
            }
        };
        let _ = tx.send((refused, began.elapsed()));
    });
    let _deaf = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let (refused, held) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(refused, ErrorKind::TimedOut);
    assert!(held < within + Duration::from_secs(2), "{held:?}");
}

/// After the deadline is taken away the connection is read as long as it takes.
#[test]
fn without_a_deadline_a_connection_may_be_silent() {
    let port = port(Duration::from_millis(100), |conn| {
        assert!(conn.keyed());
        conn.set_deadline(None);
        let mut line = String::new();
        std::io::BufReader::new(&conn).read_line(&mut line).unwrap();
        conn.say(&Value::String(line)).unwrap();
    });
    let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    client.write_all(b"late\n").unwrap();
    client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut answer = String::new();
    std::io::BufReader::new(client).read_line(&mut answer).unwrap();
    assert_eq!(answer, "\"late\\n\"\n");
}

/// The listener rests when the system has nothing to give, and not when one client went away: a
/// client that keeps doing that would slow it down for everybody.
#[test]
fn the_listener_rests_only_when_the_system_has_no_more_to_give() {
    for gone in [ErrorKind::ConnectionAborted, ErrorKind::ConnectionReset, ErrorKind::Interrupted] {
        assert!(!needs_rest(gone), "{gone:?}");
    }
    for out in [ErrorKind::Other, ErrorKind::OutOfMemory, ErrorKind::PermissionDenied, ErrorKind::InvalidInput] {
        assert!(needs_rest(out), "{out:?}");
    }
    #[cfg(unix)]
    assert!(needs_rest(std::io::Error::from_raw_os_error(24).kind()), "no file handle left");
}
