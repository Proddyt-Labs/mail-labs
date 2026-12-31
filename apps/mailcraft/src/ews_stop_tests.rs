// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message being downloaded whole from an Exchange server, called off where it is: by Stop, by
//! Work Offline, by another message opened in its place, by another mailbox opened. The server here sends half of
//! the message and then nothing, for as long as the connection stays open; it is let go of at once,
//! and the message is one still to be downloaded.

use super::*;
use crate::download_places::{MOST, Places};

/// [`serve`]'s server behind one that passes everything on, but holds back the second half of the
/// message `held` names, while it names one.
struct Holding {
    server: Server,
    url: String,
    /// The server id of the message held back; empty for none.
    held: Arc<std::sync::Mutex<String>>,
    /// Half of a held message is out, and nothing more comes.
    waiting: Arc<AtomicBool>,
    /// The window closed the connection of a message held.
    let_go: Arc<AtomicBool>,
}

fn holding(subjects: &[&str]) -> Holding {
    let server = serve();
    for subject in subjects {
        server.standin.state().deliver("inbox", subject, false);
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/EWS/Exchange.asmx", listener.local_addr().unwrap());
    let behind = server.url.trim_start_matches("http://").split('/').next().unwrap().to_owned();
    let (held, waiting, let_go) =
        (Arc::new(std::sync::Mutex::new(String::new())), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (names, out, gone) = (held.clone(), waiting.clone(), let_go.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let (behind, names, out, gone) = (behind.clone(), names.clone(), out.clone(), gone.clone());
            std::thread::spawn(move || pass_on(stream, &behind, &names, &out, &gone));
        }
    });
    Holding { server, url, held, waiting, let_go }
}

fn pass_on(mut stream: TcpStream, behind: &str, held: &std::sync::Mutex<String>, waiting: &AtomicBool, let_go: &AtomicBool) -> Option<()> {
    let mut request = Vec::new();
    let mut byte = [0u8; 1];
    while !request.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).ok()?;
        request.extend_from_slice(&byte);
    }
    let head = String::from_utf8_lossy(&request).to_ascii_lowercase();
    let length = head.lines().find_map(|line| line.strip_prefix("content-length:")?.trim().parse::<usize>().ok()).unwrap_or(0);
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).ok()?;
    let asked = String::from_utf8_lossy(&body).into_owned();
    request.append(&mut body);
    let mut there = TcpStream::connect(behind).ok()?;
    there.write_all(&request).ok()?;
    let mut answer = Vec::new();
    there.read_to_end(&mut answer).ok()?;
    let name = held.lock().unwrap().clone();
    let hold = !name.is_empty() && asked.contains("IncludeMimeContent>true") && asked.contains(&name) && answer.starts_with(b"HTTP/1.1 200");
    if !hold {
        return stream.write_all(&answer).ok();
    }
    stream.write_all(&answer[..answer.len() - answer.len() / 4]).ok()?;
    waiting.store(true, Ordering::Relaxed);
    // (Until the window closes it: a minute without a byte would have it do so by itself.)
    stream.set_read_timeout(Some(Duration::from_secs(40))).ok()?;
    let closed = match stream.read(&mut byte) {
        Ok(n) => n == 0,
        Err(e) => !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut),
    };
    let_go.store(closed, Ordering::Relaxed);
    Some(())
}

impl Holding {
    /// Hold back the message `subject`.
    fn hold(&self, subject: &str) {
        let state = self.server.standin.state();
        let id = state.items.iter().find(|i| String::from_utf8_lossy(&i.mime).contains(&format!("Subject: {subject}\r\n"))).unwrap().id.clone();
        *self.held.lock().unwrap() = id;
    }

    fn release(&self) {
        self.held.lock().unwrap().clear();
    }

    fn is_waiting(&self) -> bool {
        self.waiting.load(Ordering::Relaxed)
    }

    fn has_let_go(&self) -> bool {
        self.let_go.load(Ordering::Relaxed)
    }

    /// A window on it, its folders and headers read, nothing downloaded whole.
    fn window(&self) -> (MailApp, Id) {
        self.window_with(Places::new())
    }

    fn window_with(&self, places: Places) -> (MailApp, Id) {
        let at = Server { url: self.url.clone(), standin: self.server.standin.clone(), stop: Arc::new(AtomicBool::new(true)) };
        let (mut app, account) = window_with(&at, places);
        send_receive(&mut app, json!({"account": account, "password": PASSWORD}));
        (app, account)
    }
}

fn unfetched(app: &MailApp, account: Id, subject: &str) -> bool {
    here(app, account, subject).unwrap().2
}

#[test]
fn stop_gives_up_the_message_being_downloaded_in_the_background_and_it_comes_with_the_next_send_receive() {
    let server = holding(&["Kickoff"]);
    let (mut app, account) = server.window();
    server.hold("Kickoff");
    app.session.sync_progress.full_paused = false;
    until(&mut app, &|_| server.is_waiting());
    // A Send/Receive beside it, and Stop.
    app.execute("ui.sync", json!({"account": account})).unwrap();
    app.execute("ui.cancelSync", json!({})).unwrap();
    until(&mut app, &|_| server.has_let_go());
    until(&mut app, &|app| !app.syncing());
    assert!(unfetched(&app, account, "Kickoff"), "half a message is none");
    let kickoff = here(&app, account, "Kickoff").unwrap().0;
    assert_eq!(app.session.mailbox.message(kickoff).unwrap().not_downloaded, 0, "not one too large");
    // It wasn't refused: the background asks for it again once a Send/Receive lets it go on.
    server.release();
    app.execute("ui.sync", json!({"account": account})).unwrap();
    until(&mut app, &|app| !unfetched(app, account, "Kickoff"));
    assert!(app.session.mailbox.message(kickoff).unwrap().body.text.contains("Hello about Kickoff."));
}

#[test]
fn a_message_opened_in_its_place_gives_up_the_one_being_downloaded() {
    let server = holding(&["Kickoff", "Budget"]);
    let (mut app, account) = server.window();
    let (kickoff, budget) = (here(&app, account, "Kickoff").unwrap().0, here(&app, account, "Budget").unwrap().0);
    server.hold("Kickoff");
    app.session.sel.messages = vec![kickoff];
    until(&mut app, &|_| server.is_waiting());
    // (A reply waits for its own message, whatever else is being downloaded.)
    assert_eq!(app.run("mail.reply", json!({"id": budget})).unwrap()["pending"], "download");
    until(&mut app, &|_| server.has_let_go());
    until(&mut app, &|app| !unfetched(app, account, "Budget"));
    assert!(unfetched(&app, account, "Kickoff"));
}

/// #3158: Reply, Forward, Print and Save As on one large message after another, each while the one
/// before is half way. Each gets its place as soon as the one it replaces is given up, never more at a time than there are places
/// for, and the last, which the owner waits for, is answered.
#[test]
fn many_commands_one_after_another_never_download_more_than_there_are_places_for() {
    let commands = ["mail.reply", "mail.forward", "file.print", "file.exportMessage"];
    let subjects: Vec<String> = (0..12).map(|n| format!("Photos {n}")).collect();
    let mut all: Vec<&str> = subjects.iter().map(String::as_str).collect();
    all.push("Budget");
    let server = holding(&all);
    let places = Places::new();
    let (mut app, account) = server.window_with(places.clone());
    for (subject, command) in subjects.iter().zip(commands.iter().cycle()) {
        server.waiting.store(false, Ordering::Relaxed);
        server.hold(subject);
        let id = here(&app, account, subject).unwrap().0;
        assert_eq!(app.run(command, json!({"id": id})).unwrap()["pending"], "download", "{command}");
        until(&mut app, &|_| server.is_waiting());
    }
    let budget = here(&app, account, "Budget").unwrap().0;
    assert_eq!(app.run("mail.reply", json!({"id": budget})).unwrap()["pending"], "download");
    let replies = |app: &MailApp| usize::from(app.session.compose.is_some()) + app.session.composing.len();
    until(&mut app, &|app| !unfetched(app, account, "Budget") && replies(app) > 0);
    assert_eq!(replies(&app), 1, "the others were called off");
    assert!(subjects.iter().all(|subject| unfetched(&app, account, subject)));
    until(&mut app, &|_| places.counts().0 == 0);
    assert!(places.counts().2 <= MOST, "{:?}", places.counts());
}

/// A server that is busy is waited for without a place: nothing is being downloaded meanwhile.
#[test]
fn a_busy_server_is_waited_for_without_a_place() {
    let server = holding(&["Kickoff"]);
    let places = Places::new();
    let (mut app, account) = server.window_with(places.clone());
    let kickoff = here(&app, account, "Kickoff").unwrap().0;
    // (Busy for far longer than the test, which calls it off.)
    let asked = server.server.standin.state().requests.len();
    server.server.standin.state().busy = (u32::MAX, 600_000);
    app.session.sel.messages = vec![kickoff];
    until(&mut app, &|_| server.server.standin.state().requests.len() > asked + 1 && places.counts().2 == 1);
    until(&mut app, &|_| places.counts().0 == 0);
    // It still waits for the server: there is a download to stop.
    assert!(unfetched(&app, account, "Kickoff"));
    app.run("ui.cancelSync", json!({})).unwrap();
}

#[test]
fn another_mailbox_opened_gives_up_the_messages_being_downloaded() {
    let server = holding(&["Kickoff"]);
    let (mut app, _) = server.window();
    server.hold("Kickoff");
    app.session.sync_progress.full_paused = false;
    until(&mut app, &|_| server.is_waiting());
    app.execute("file.new", json!({})).unwrap();
    until(&mut app, &|_| server.has_let_go());
}

/// A window on `server` where the message Kickoff was opened and is held half way: Kickoff, Budget.
fn opened(server: &Holding) -> (MailApp, Id, Id, Id) {
    let (mut app, account) = server.window();
    let (kickoff, budget) = (here(&app, account, "Kickoff").unwrap().0, here(&app, account, "Budget").unwrap().0);
    server.hold("Kickoff");
    app.session.sel.messages = vec![kickoff];
    until(&mut app, &|_| server.is_waiting());
    (app, account, kickoff, budget)
}

/// Kickoff is still to be downloaded, isn't too large, and comes when it is opened again.
fn comes_when_opened_again(server: &Holding, app: &mut MailApp, account: Id, kickoff: Id) {
    assert!(unfetched(app, account, "Kickoff"));
    assert_eq!(app.session.mailbox.message(kickoff).unwrap().not_downloaded, 0, "not one too large");
    server.release();
    app.session.sel.messages.clear();
    app.drive_fetch();
    app.session.sel.messages = vec![kickoff];
    until(app, &|app| !unfetched(app, account, "Kickoff"));
}

/// #3158: a large message being downloaded because it was opened doesn't hold up the next.
#[test]
fn another_message_opened_takes_the_place_of_the_one_being_downloaded() {
    let server = holding(&["Kickoff", "Budget"]);
    let (mut app, account, kickoff, budget) = opened(&server);
    app.session.sel.messages = vec![budget];
    until(&mut app, &|app| !unfetched(app, account, "Budget"));
    until(&mut app, &|_| server.has_let_go());
    comes_when_opened_again(&server, &mut app, account, kickoff);
}

/// #3158: so do Stop and Work Offline end it.
#[test]
fn stop_and_work_offline_give_up_the_message_opened() {
    for (command, params) in [("ui.cancelSync", json!({})), ("sync.offline", json!({"value": true}))] {
        let server = holding(&["Kickoff", "Budget"]);
        let (mut app, account, kickoff, _) = opened(&server);
        app.run(command, params).unwrap();
        until(&mut app, &|_| server.has_let_go());
        if command == "sync.offline" {
            app.run(command, json!({"value": false})).unwrap();
        }
        comes_when_opened_again(&server, &mut app, account, kickoff);
    }
}
