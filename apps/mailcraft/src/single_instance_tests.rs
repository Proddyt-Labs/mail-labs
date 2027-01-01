// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;

fn temp_mailbox(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mailcraft-instance-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("mailbox.mailcraft")
}

/// A file beside the mailbox, with something in it; its whole path.
fn file_beside(mailbox: &Path, name: &str) -> String {
    let dir = mailbox.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n").unwrap();
    path.to_string_lossy().into_owned()
}

fn first_of(start: Start) -> Guard {
    match start {
        Start::First(g, ..) => g,
        Start::Handed => panic!("handed over"),
        Start::Unreachable(e) => panic!("startup did not open the mailbox: {e}"),
    }
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn opened(open: &[&str]) -> Handed {
    Handed { open: strings(open), refused: 0, token: None }
}

#[test]
fn the_second_start_hands_over_to_the_first_and_the_next_first_starts_afresh() {
    let mailbox = temp_mailbox("hand");
    let first = first_of(start(&mailbox, &[]));
    assert!(beside(&mailbox, "lock").exists() && beside(&mailbox, "instance").exists());
    assert_eq!(first.handed_over(), None, "nobody asked yet");

    // A later start with a link and a file named from where it was started: the first gets
    // both, the file by its whole path.
    let note = file_beside(&mailbox, "note.eml");
    let here = std::env::current_dir().unwrap();
    let relative = pathdiff(Path::new(&note), &here);
    let link = "mailto:maya@lumen.example?subject=Hi";
    assert!(matches!(start(&mailbox, &[link.to_string(), relative]), Start::Handed));
    let got = first.handed_over().unwrap();
    assert_eq!(got.open.first().map(String::as_str), Some(link));
    let file = Path::new(got.open.get(1).unwrap());
    assert!(file.is_absolute() && file.ends_with("note.eml"), "{file:?}");
    assert_eq!(got.refused, 0);
    // A later start with nothing still asks for the window.
    assert!(matches!(start_within(&mailbox, &[], REACH), Start::Handed));
    assert_eq!(first.handed_over(), Some(Handed::default()));
    assert_eq!(first.handed_over(), None);

    // The first closes: the next start is a first again, even over what the last one left (a
    // crashed run's `.instance`, naming a port nobody answers on).
    first.close();
    assert!(!beside(&mailbox, "instance").exists());
    drop(first);
    std::fs::write(beside(&mailbox, "instance"), json!({"port": 1, "key": "stale"}).to_string()).unwrap();
    let again = first_of(start(&mailbox, &[]));
    let ics = file_beside(&mailbox, "a.ics");
    assert!(matches!(start_within(&mailbox, std::slice::from_ref(&ics), REACH), Start::Handed));
    assert_eq!(again.handed_over(), Some(opened(&[&ics])));
    drop(again);
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
}

/// `path` as named from `base`, by as many `..` as it takes.
fn pathdiff(path: &Path, base: &Path) -> String {
    let (p, b): (Vec<_>, Vec<_>) = (path.components().collect(), base.components().collect());
    let same = p.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out = PathBuf::new();
    for _ in same..b.len() {
        out.push("..");
    }
    for c in p.iter().skip(same) {
        out.push(c);
    }
    out.to_string_lossy().into_owned()
}

#[test]
fn mailboxes_are_guarded_one_by_one() {
    let (a, b) = (temp_mailbox("one"), temp_mailbox("two"));
    let (first_a, first_b) = (first_of(start(&a, &[])), first_of(start(&b, &[])));
    let x = file_beside(&a, "x.eml");
    assert!(matches!(start(&a, &[x]), Start::Handed));
    assert_eq!(first_b.handed_over(), None);
    assert!(first_a.handed_over().is_some());
    for m in [a, b] {
        let _ = std::fs::remove_dir_all(m.parent().unwrap());
    }
}

#[test]
fn a_first_that_cannot_be_reached_is_said_so_and_the_mailbox_is_not_opened_twice() {
    let mailbox = temp_mailbox("deaf");
    let first = first_of(start(&mailbox, &[]));
    // No word of where it listens, then a port nobody answers on, then a wrong key.
    std::fs::remove_file(beside(&mailbox, "instance")).unwrap();
    assert!(matches!(start_within(&mailbox, &[], Duration::from_millis(300)), Start::Unreachable(_)));
    let (closed, _held) = crate::test_ports::refusing_port();
    std::fs::write(beside(&mailbox, "instance"), json!({"port": closed, "key": "k"}).to_string()).unwrap();
    assert!(matches!(start_within(&mailbox, &[], Duration::from_millis(300)), Start::Unreachable(_)));
    for junk in ["", "{", "[]", r#"{"port": 0, "key": "k"}"#, r#"{"port": 70000, "key": "k"}"#, r#"{"port": "x"}"#] {
        std::fs::write(beside(&mailbox, "instance"), junk).unwrap();
        assert!(matches!(start_within(&mailbox, &[], Duration::from_millis(50)), Start::Unreachable(_)), "{junk}");
    }
    assert_eq!(first.handed_over(), None);
    drop(first);
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
}

#[test]
fn only_the_key_holder_is_listened_to_and_only_within_bounds() {
    let mailbox = temp_mailbox("key");
    let first = first_of(start(&mailbox, &[]));
    let info: Value = serde_json::from_slice(&std::fs::read(beside(&mailbox, "instance")).unwrap()).unwrap();
    let (port, key) = (u16::try_from(info["port"].as_u64().unwrap()).unwrap(), info["key"].as_str().unwrap().to_string());
    assert_eq!(key.len(), 64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(beside(&mailbox, "instance")).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "the key is the owner's alone: {mode:o}");
    }
    let ask = |line: String| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = s.write_all(line.as_bytes());
        let mut answer = String::new();
        let _ = BufReader::new(s).read_line(&mut answer);
        answer
    };
    // No key, a wrong key, a key of another length, junk, a line that never ends: nothing
    // reaches the window.
    assert!(ask(format!("{}\n", json!({"open": ["mailto:x@evil.example"]}))).contains("false"));
    assert!(ask(format!("{}\n", json!({"key": "0".repeat(64), "open": ["mailto:x@evil.example"]}))).contains("false"));
    assert!(ask(format!("{}\n", json!({"key": &key[..63], "open": ["mailto:x@evil.example"]}))).contains("false"));
    assert!(ask(format!("{}\n", json!({"key": 7, "open": ["mailto:x@evil.example"]}))).contains("false"));
    assert_eq!(ask("GET / HTTP/1.1\r\n\r\n".to_string()), "");
    assert_eq!(ask("\u{0}\u{ff}garbage\n".to_string()), "");
    assert_eq!(ask("x".repeat(MAX_LINE + 10)), "");
    assert_eq!(first.handed_over(), None);
    // The key holder: what it names is looked at, within bounds, and only what passes is taken.
    let ok = file_beside(&mailbox, "ok.vcf");
    let many: Vec<String> = (0..MAX_ARGS + 50).map(|_| ok.clone()).collect();
    assert!(ask(format!("{}\n", json!({"key": key, "open": many}))).contains("true"));
    assert_eq!(first.handed_over().map(|h| (h.open.len(), h.refused)), Some((MAX_ARGS, 50)));
    let missing = mailbox.parent().unwrap().join("missing.eml").to_string_lossy().into_owned();
    let junk = json!(["", 7, "x".repeat(MAX_ARG + 1), "relative.eml", missing, ok]);
    assert!(ask(format!("{}\n", json!({"key": key, "open": junk}))).contains("true"));
    assert_eq!(first.handed_over(), Some(Handed { open: vec![ok], refused: 5, token: None }));
    // Not a list at all: refused whole, and the window still comes forward.
    assert!(ask(format!("{}\n", json!({"key": key, "open": "mailto:x@lumen.example"}))).contains("true"));
    assert_eq!(first.handed_over(), Some(Handed { open: vec![], refused: 1, token: None }));
    drop(first);
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
}

#[test]
fn only_mail_links_and_readable_files_of_kinds_mailcraft_opens_pass() {
    let mailbox = temp_mailbox("checked");
    let dir = mailbox.parent().unwrap().to_path_buf();
    let eml = file_beside(&mailbox, "a.eml");
    let ics = file_beside(&mailbox, "b.ICS");
    let vcf = file_beside(&mailbox, "c.vcf");
    let mbox = file_beside(&mailbox, "d.mbox");
    let kept = file_beside(&mailbox, "e.mailcraft");
    let shared = file_beside(&mailbox, "i.MailCraftShare");
    // Links: mailto in any case, as it came (the compose command reads it).
    assert_eq!(checked("mailto:maya@lumen.example?subject=Hi").as_deref(), Some("mailto:maya@lumen.example?subject=Hi"));
    assert_eq!(checked("MAILTO:maya@lumen.example").as_deref(), Some("MAILTO:maya@lumen.example"));
    // A calendar link, when its address is one a subscription takes.
    assert_eq!(checked("webcal://lumen.example/club.ics").as_deref(), Some("webcal://lumen.example/club.ics"));
    assert_eq!(checked("WEBCALS://lumen.example/club.ics").as_deref(), Some("WEBCALS://lumen.example/club.ics"));
    // A calendar link is no message file, whatever its address ends in: it doesn't count towards
    // the message files opened at once.
    assert!(!is_message_file("webcal://lumen.example/feed.eml") && !is_message_file("mailto:maya@lumen.example?subject=a.eml"));
    assert!(is_message_file(&eml));
    for path in [&eml, &ics, &vcf, &mbox, &kept, &shared] {
        assert_eq!(checked(path).as_deref(), Some(path.as_str()), "{path}");
    }
    // A file URL as a desktop writes one is its path.
    #[cfg(unix)]
    assert_eq!(checked(&format!("file://{}", eml.replace(' ', "%20"))).as_deref(), Some(eml.as_str()));
    let pdf = file_beside(&mailbox, "f.pdf");
    let json_mailbox = file_beside(&mailbox, "g.json");
    let folder = dir.join("h.eml");
    std::fs::create_dir_all(&folder).unwrap();
    let refused = [
        String::new(),
        "https://lumen.example/a.eml".to_string(),
        "javascript:alert(1)".to_string(),
        "webcal://maya:secret@lumen.example/club.ics".to_string(),
        "webcal://".to_string(),
        "webcal://lumen.example/a b.ics".to_string(),
        "mailto:x@lumen.example\r\nBcc: y@evil.example".to_string(),
        "mailto:x@lumen.example\u{0}".to_string(),
        format!("mailto:{}", "a".repeat(MAX_ARG)),
        // Not a kind MailCraft opens from outside: it would be attached to a message being written.
        pdf,
        // A mailbox only by its own extension.
        json_mailbox,
        // Not there, a folder, relative, with a line break in it.
        dir.join("missing.eml").to_string_lossy().into_owned(),
        dir.join("missing.mailcraftshare").to_string_lossy().into_owned(),
        folder.to_string_lossy().into_owned(),
        "a.eml".to_string(),
        format!("{eml}\n"),
    ];
    for r in refused {
        assert_eq!(checked(&r), None, "{r:?}");
    }
    #[cfg(unix)]
    {
        // A file the owner can't read is no file to open.
        use std::os::unix::fs::PermissionsExt as _;
        let locked = file_beside(&mailbox, "locked.ics");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::File::open(&locked).is_err() {
            assert_eq!(checked(&locked), None);
        }
        let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600));
        let link = dir.join("link.vcf");
        std::os::unix::fs::symlink(&vcf, &link).unwrap();
        // A link to a readable file is the file.
        assert!(checked(&link.to_string_lossy()).is_some());
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_is_handed_over_is_sorted_strictly() {
    assert_eq!(sorted(None), Handed::default());
    assert_eq!(sorted(Some(&json!(null))), Handed { open: vec![], refused: 1, token: None });
    assert_eq!(sorted(Some(&json!({"a": 1}))), Handed { open: vec![], refused: 1, token: None });
    assert_eq!(
        sorted(Some(&json!(["mailto:a@lumen.example", [1], {"x": "y"}, null]))),
        Handed { open: strings(&["mailto:a@lumen.example"]), refused: 3, token: None }
    );
    let many: Vec<&str> = std::iter::repeat_n("mailto:a@lumen.example", MAX_ARGS + 3).collect();
    let h = sorted(Some(&json!(many)));
    assert_eq!((h.open.len(), h.refused), (MAX_ARGS, 3));
}

/// Each message file is an import and a window: one start hands over no more than
/// [`MAX_MESSAGES`] of them; calendar and contact files and links are not counted with them.
#[test]
fn message_files_are_bounded_per_hand_over() {
    let mailbox = temp_mailbox("messages");
    let eml = file_beside(&mailbox, "m.eml");
    let ics = file_beside(&mailbox, "m.ics");
    let mut list: Vec<String> = std::iter::repeat_n(eml.clone(), MAX_MESSAGES + 8).collect();
    list.push(ics.clone());
    list.push("mailto:a@lumen.example?subject=x.eml".to_string());
    let h = sorted(Some(&json!(list)));
    assert_eq!(h.refused, 8);
    assert_eq!(h.open.iter().filter(|o| **o == eml).count(), MAX_MESSAGES);
    assert!(h.open.contains(&ics) && h.open.iter().any(|o| o.starts_with("mailto:")));
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
}

#[cfg(unix)]
#[test]
fn a_pipe_where_a_file_was_named_is_refused_at_once() {
    let mailbox = temp_mailbox("pipe");
    std::fs::create_dir_all(mailbox.parent().unwrap()).unwrap();
    let fifo = mailbox.parent().unwrap().join("p.eml");
    if std::process::Command::new("mkfifo").arg(&fifo).status().is_ok_and(|s| s.success()) {
        // (Opening it to read would wait for somebody to write; it is opened without waiting.)
        assert_eq!(checked(&fifo.to_string_lossy()), None);
    }
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
}

/// #517: a window that opens another mailbox file takes its lock before it lets go of its own; one
/// another MailCraft has open is refused, and the window keeps its own. Once it has moved, a start
/// on the new file reaches it and a start on the old one opens that.
#[test]
fn another_mailbox_in_the_window_takes_its_lock_before_the_old_one_goes() {
    let a = temp_mailbox("switch");
    let b = a.with_file_name("other.mailcraft");
    let mine = first_of(start(&a, &[]));
    let theirs = first_of(start(&b, &[]));
    let claimer = mine.claimer();

    // B is another window's: refused, and A stays this window's, with its lock and `.instance`.
    assert!(!claimer.claim(&b));
    mine.follow(Some(&a), None);
    assert!(matches!(start_within(&a, &[], Duration::from_millis(500)), Start::Handed));
    assert_eq!(mine.handed_over(), Some(Handed::default()));

    // That window closes: B is had; while it is only being opened, A is still held.
    theirs.close();
    drop(theirs);
    assert!(claimer.claim(&b));
    assert!(claimer.claim(&b), "asked twice, it is held already");
    assert!(matches!(start_within(&a, &[], Duration::from_millis(500)), Start::Handed));
    assert_eq!(mine.handed_over(), Some(Handed::default()));
    assert!(matches!(start_within(&b, &[], Duration::from_millis(300)), Start::Unreachable(_)), "nobody opens B meanwhile");

    // The window has B open: later starts on B reach it, and A is free.
    mine.follow(Some(&b), None);
    assert!(beside(&b, "instance").exists() && !beside(&a, "instance").exists());
    assert!(matches!(start_within(&b, &[], Duration::from_millis(500)), Start::Handed));
    assert_eq!(mine.handed_over(), Some(Handed::default()));
    drop(first_of(start(&a, &[])));

    // File › New keeps nothing in a file: nothing is held.
    mine.follow(None, None);
    assert!(!beside(&b, "instance").exists());
    drop(first_of(start(&b, &[])));
    drop(mine);
    let _ = std::fs::remove_dir_all(a.parent().unwrap());
}

/// A lock taken for a mailbox the window then didn't open (it couldn't be read, the owner changed
/// their mind) is let go of; and one taken by a window that started on no file (the sample) is
/// held without a listener, so a later start says the file is open elsewhere.
#[test]
fn a_lock_for_a_mailbox_not_opened_goes_and_the_sample_holds_one_without_listening() {
    let a = temp_mailbox("claimed");
    let b = a.with_file_name("other.mailcraft");
    let mine = first_of(start(&a, &[]));
    assert!(mine.claimer().claim(&b));
    mine.follow(Some(&a), None);
    first_of(start(&b, &[])).close();

    let sample = none();
    assert!(sample.claimer().claim(&b));
    sample.follow(Some(&b), None);
    assert!(!beside(&b, "instance").exists());
    assert!(matches!(start_within(&b, &[], Duration::from_millis(300)), Start::Unreachable(_)));
    assert!(!sample.claimer().claim(&a), "the first window's");
    drop((mine, sample));
    let _ = std::fs::remove_dir_all(a.parent().unwrap());
}

/// The window's lock is the one `mailcraft-cli mcp --file` takes (#2184): it is taken while the
/// window holds the file, and free once the window lets go.
#[test]
fn the_windows_lock_is_the_one_a_headless_server_takes() {
    let mailbox = temp_mailbox("shared-lock");
    let guard = first_of(start(&mailbox, &[]));
    assert!(mailcraft_engine::mailbox_lock::lock(&mailbox).is_err());
    drop(guard);
    assert!(mailcraft_engine::mailbox_lock::lock(&mailbox).is_ok_and(|f| f.is_some()));
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
}

/// A start through a link to a held mailbox reaches the window, not a missing `.instance` file.
#[cfg(unix)]
#[test]
fn a_start_through_a_link_is_handed_to_the_window_that_has_the_file() {
    let mailbox = temp_mailbox("linked");
    std::fs::create_dir_all(mailbox.parent().unwrap()).unwrap();
    std::fs::write(&mailbox, b"").unwrap();
    let alias = mailbox.with_file_name("alias.mailcraft");
    std::os::unix::fs::symlink(&mailbox, &alias).unwrap();
    let guard = first_of(start(&alias, &[]));
    assert!(matches!(start_within(&mailbox, &[], Duration::from_secs(5)), Start::Handed));
    assert!(guard.handed_over().is_some());
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
}

/// #514: a GetURL Apple event's link opens only when it is a `mailto:` link that a later start's
/// would pass; every other scheme, a file's address and a path among them, is dropped.
#[test]
fn a_link_from_the_system_is_a_mailto_link_or_nothing() {
    assert_eq!(link_from_system("mailto:maya@lumen.example?subject=Hi").as_deref(), Some("mailto:maya@lumen.example?subject=Hi"));
    assert_eq!(link_from_system("MailTo:maya@lumen.example").as_deref(), Some("MailTo:maya@lumen.example"));
    let mailbox = temp_mailbox("from-system");
    std::fs::create_dir_all(mailbox.parent().unwrap()).unwrap();
    let eml = file_beside(&mailbox, "a.eml");
    assert!(checked(&eml).is_some(), "a later start would open it");
    for url in [
        eml.clone(),
        format!("file://{eml}"),
        "webcal://lumen.example/club.ics".to_string(),
        "https://lumen.example/".to_string(),
        "mailto".to_string(),
        "mailto:maya@lumen.example\nBcc: eve@lumen.example".to_string(),
        format!("mailto:{}", "a".repeat(MAX_ARG)),
        String::new(),
    ] {
        assert_eq!(link_from_system(&url), None, "{url:?}");
    }
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
}

#[cfg(unix)]
#[test]
fn the_previous_mailbox_stays_locked_until_its_index_worker_exits() {
    use mailcraft_engine::{Session, mailbox_lock, store};
    use mailcraft_model::Mailbox;

    let previous = temp_mailbox("retiring-index");
    let current = previous.with_file_name("current.mailcraft");
    let guard = first_of(start(&previous, &[]));
    let fifo = store::words_file(&previous);
    assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());

    let mut session = Session::new(Mailbox::with_local_account("Avery", "avery@example.org"));
    session.index_words = true;
    session.path = Some(previous.clone());
    session.rows();

    assert!(guard.claimer().claim(&current));
    session.path = Some(current.clone());
    let parked = session.let_go_of_words();
    let ctx = egui::Context::default();
    guard.follow_mailbox(&mut session, &ctx);
    let previous_still_locked = mailbox_lock::lock(&previous).is_err();
    let current_locked = mailbox_lock::lock(&current).is_err();

    // Release the old reader before asserting, so a failure can drop the session.
    std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
    session.wait_for_word_index();
    guard.follow_mailbox(&mut session, &ctx);
    let previous_released = mailbox_lock::lock(&previous).is_ok_and(|lock| lock.is_some());

    drop((session, guard));
    std::fs::remove_dir_all(previous.parent().unwrap()).unwrap();
    assert!(!parked, "the old worker was still blocked");
    assert!(current_locked, "the window should hold the new mailbox too");
    assert!(previous_still_locked, "the window released the previous lock while the index worker was still running");
    assert!(previous_released, "the previous lock should be released after the worker exits");
}

#[test]
fn a_launch_rechecks_the_lock_when_the_previous_mailbox_is_released() {
    let previous = temp_mailbox("retry-released");
    let current = previous.with_file_name("current.mailcraft");
    let guard = first_of(start(&previous, &[]));
    assert!(guard.claimer().claim(&current));
    guard.follow(Some(&current), Some(&previous));
    assert!(!beside(&previous, "instance").exists());
    assert!(lock(&previous).is_err(), "the old mailbox is still locked");

    let current_in_window = current.clone();
    let (opened, reopening) = channel();
    let other = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        guard.follow(Some(&current_in_window), None);
        reopening.recv_timeout(Duration::from_secs(5)).unwrap();
        guard.close();
    });
    let result = start_within(&previous, &[], Duration::from_secs(2));
    let current_still_locked = lock(&current).is_err();
    opened.send(()).unwrap();
    other.join().unwrap();
    let started = matches!(&result, Start::First(..));
    if let Start::First(guard, ..) = result {
        guard.close();
    }
    let _ = std::fs::remove_dir_all(previous.parent().unwrap());
    assert!(started, "startup should acquire the previous mailbox after its lock is released");
    assert!(current_still_locked, "the other window should still hold its current mailbox");
}

#[cfg(unix)]
#[test]
fn reopening_the_retained_mailbox_through_a_link_reuses_its_lock() {
    let previous = temp_mailbox("retiring-alias");
    std::fs::create_dir_all(previous.parent().unwrap()).unwrap();
    std::fs::write(&previous, b"").unwrap();
    let current = previous.with_file_name("current.mailcraft");
    let alias = previous.with_file_name("alias.mailcraft");
    std::os::unix::fs::symlink(&previous, &alias).unwrap();

    let guard = first_of(start(&previous, &[]));
    let claimer = guard.claimer();
    assert!(claimer.claim(&current));
    guard.follow(Some(&current), Some(&previous));
    assert!(lock(&previous).is_err(), "other launches must still be excluded");
    assert!(claimer.claim(&alias), "the same window should reuse the retained mailbox lock");
    guard.follow(Some(&alias), Some(&previous));
    assert!(lock(&previous).is_err(), "promotion keeps the existing lock held");
    assert!(lock(&current).is_ok_and(|file| file.is_some()));
    assert!(beside(&previous, "instance").exists(), "later starts can hand over");

    guard.close();
    drop((claimer, guard));
    let _ = std::fs::remove_dir_all(previous.parent().unwrap());
}

#[cfg(unix)]
#[test]
fn startup_uses_the_same_resolved_mailbox_for_the_lock_and_endpoint() {
    let mailbox = temp_mailbox("startup-target");
    std::fs::create_dir_all(mailbox.parent().unwrap()).unwrap();
    std::fs::write(&mailbox, b"").unwrap();
    let alias = mailbox.with_file_name("alias.mailcraft");
    std::os::unix::fs::symlink(&mailbox, &alias).unwrap();

    let target = StartupTarget::new(&alias);
    let expected = std::fs::canonicalize(&mailbox).unwrap();
    std::fs::remove_dir_all(mailbox.parent().unwrap()).unwrap();
    assert_eq!(target.mailbox, expected, "startup must retain the resolved target");
    assert_eq!(target.info, beside(&expected, "instance"));
}

#[test]
fn startup_does_not_replay_arguments_when_acknowledgement_is_lost() {
    let mailbox = temp_mailbox("lost-handoff-answer");
    std::fs::create_dir_all(mailbox.parent().unwrap()).unwrap();
    let held = lock(&mailbox).unwrap().unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let info = beside(&mailbox, "instance");
    write_key_file(&info, &json!({"port": listener.local_addr().unwrap().port(), "key": "synthetic-test-key"}).to_string()).unwrap();
    let previous = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let accepted = read_line(&stream).is_some();
        std::fs::remove_file(info).unwrap();
        drop(held);
        drop(stream);
        accepted
    });
    let result = start_within(&mailbox, &["mailto:avery@example.org".into()], Duration::from_secs(2));
    assert!(previous.join().unwrap(), "the previous window received the launch arguments");
    let stopped = matches!(&result, Start::Unreachable(_));
    drop(result);
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
    assert!(stopped, "a launch whose delivery is uncertain must not process the arguments again");
}

#[test]
fn the_desktops_activation_token_is_handed_over_and_a_bad_one_is_dropped_with_the_link_kept() {
    let mailbox = temp_mailbox("token");
    let first = first_of(start(&mailbox, &[]));
    let link = "mailto:a@lumen.example";
    // A start with a token: the first gets it with the link.
    assert!(matches!(start_with(&mailbox, &strings(&[link]), Duration::from_secs(5), Some("tok_123".into())), Start::Handed));
    assert_eq!(first.handed_over(), Some(Handed { open: strings(&[link]), refused: 0, token: Some("tok_123".into()) }));
    // No token: as before.
    assert!(matches!(start_with(&mailbox, &strings(&[link]), Duration::from_secs(5), None), Start::Handed));
    assert_eq!(first.handed_over(), Some(opened(&[link])));
    // A token that is not fit to send is not sent; the link still opens.
    for bad in ["", "a b", "a\nb", "a\u{0}b", &"x".repeat(MAX_TOKEN + 1)] {
        assert!(matches!(start_with(&mailbox, &strings(&[link]), Duration::from_secs(5), Some(bad.into())), Start::Handed));
        assert_eq!(first.handed_over(), Some(opened(&[link])), "{bad:?}");
    }
    // The same on arrival, from a sender that doesn't check: dropped, the link kept.
    let info: Value = serde_json::from_slice(&std::fs::read(beside(&mailbox, "instance")).unwrap()).unwrap();
    let port = u16::try_from(info["port"].as_u64().unwrap()).unwrap();
    for (bad, kept) in
        [(json!("a\u{7}b"), None), (json!("x".repeat(MAX_TOKEN + 1)), None), (json!(7), None), (json!("ok-1"), Some("ok-1".to_string()))]
    {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        writeln!(s, "{}", json!({"key": info["key"], "open": [link], "token": bad})).unwrap();
        let mut answer = String::new();
        BufReader::new(s).read_line(&mut answer).unwrap();
        assert!(answer.contains("true"));
        assert_eq!(first.handed_over(), Some(Handed { open: strings(&[link]), refused: 0, token: kept }));
    }
    // The newest token of several starts is the one kept.
    for t in ["one", "two"] {
        assert!(matches!(start_with(&mailbox, &[], Duration::from_secs(5), Some(t.into())), Start::Handed));
    }
    assert_eq!(first.handed_over().and_then(|h| h.token), Some("two".to_string()));
    drop(first);
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
}

#[test]
fn the_token_comes_from_the_wayland_name_then_the_x11_one() {
    let env = |pairs: &'static [(&'static str, &'static str)]| move |name: &str| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string());
    assert_eq!(token_from(env(&[("XDG_ACTIVATION_TOKEN", "w"), ("DESKTOP_STARTUP_ID", "x")])), Some("w".into()));
    assert_eq!(token_from(env(&[("DESKTOP_STARTUP_ID", "x")])), Some("x".into()));
    assert_eq!(token_from(env(&[("XDG_ACTIVATION_TOKEN", "a\nb"), ("DESKTOP_STARTUP_ID", "x")])), Some("x".into()));
    assert_eq!(token_from(env(&[])), None);
}

/// As many links as fit a hand-over still go when the token would make it too long to be read.
#[test]
fn a_token_that_would_make_the_hand_over_too_long_is_left_out() {
    let mailbox = temp_mailbox("long");
    let first = first_of(start_within(&mailbox, &[], REACH));
    let link = format!("mailto:maya@lumen.example?body={}", "a".repeat(32_669));
    let links = vec![link; 32];
    assert!(matches!(start_with(&mailbox, &links, Duration::from_secs(2), Some("t".repeat(MAX_TOKEN))), Start::Handed));
    let got = first.handed_over().unwrap();
    assert_eq!((got.open.len(), got.token), (32, None));
    drop(first);
    let _ = std::fs::remove_dir_all(mailbox.parent().unwrap());
}

#[cfg(unix)]
#[test]
fn startup_through_a_link_keeps_the_path_the_owner_opened() {
    let target = temp_mailbox("startup-link-spelling");
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(&target, b"").unwrap();
    let alias = target.with_file_name("recent.mailcraft");
    std::os::unix::fs::symlink(&target, &alias).unwrap();

    let Start::First(guard, opened) = start_within(&alias, &[], REACH) else {
        panic!("startup did not open the linked mailbox");
    };
    assert!(lock(&target).is_err(), "the lock belongs to the target");
    assert!(beside(&target, "instance").is_file());
    guard.close();
    drop(guard);
    let _ = std::fs::remove_dir_all(target.parent().unwrap());
    assert_eq!(opened, alias, "the session needs the spelling used by the owner");
}

#[cfg(unix)]
#[test]
fn startup_through_a_link_can_save_with_missing_content() {
    use mailcraft_engine::{io::OpenProgress, store};
    use mailcraft_model::{Mailbox, Message};

    let root = temp_mailbox("startup-link-missing-content");
    let directory = root.parent().unwrap();
    let actual = directory.join("actual");
    std::fs::create_dir_all(&actual).unwrap();
    let target = actual.join("mailbox.mailcraft");
    let linked = directory.join("linked");
    std::os::unix::fs::symlink(&actual, &linked).unwrap();
    let alias = linked.join("mailbox.mailcraft");

    let mut mailbox = Mailbox::with_local_account("Avery", "avery@example.org");
    let folder = mailbox.inbox().unwrap();
    let mut message = Message { folder, subject: "Original".into(), ..Default::default() };
    message.body.text = "Missing text ".repeat(store::INLINE_MAX);
    let id = mailbox.add_message(message).unwrap();
    store::save(&target, &mailbox).unwrap();
    let blobs = store::blob_dir(&target);
    let prefix = std::fs::read_dir(blobs).unwrap().next().unwrap().unwrap().path();
    let content = std::fs::read_dir(prefix).unwrap().next().unwrap().unwrap().path();
    std::fs::remove_file(content).unwrap();

    let Start::First(guard, opened) = start_within(&alias, &[], REACH) else {
        panic!("startup did not open the linked mailbox");
    };
    let mut arrival = crate::launch::first_mailbox(false, Some(opened), &OpenProgress::default(), None, None);
    arrival.mailbox.message_mut(id).unwrap().subject = "Changed".into();
    assert_eq!(arrival.path.as_deref(), Some(alias.as_path()));
    let saved = store::save(arrival.path.as_ref().unwrap(), &arrival.mailbox);
    assert!(saved.is_ok(), "save through the supplied path failed: {saved:?}");
    assert_eq!(store::open(&alias).unwrap().mailbox.message(id).unwrap().subject, "Changed");
    guard.close();
    drop(guard);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn unchanged_mailbox_paths_do_not_need_another_lock_lookup() {
    let previous = temp_mailbox("follow-unchanged");
    let current = previous.with_file_name("current.mailcraft");
    let guard = first_of(start_within(&previous, &[], REACH));
    assert!(guard.claimer().claim(&current));
    guard.follow(Some(&current), Some(&previous));
    let before = LOCK_IDENTITY_LOOKUPS.with(std::cell::Cell::get);
    for _ in 0..5 {
        guard.follow(Some(&current), Some(&previous));
    }
    let after = LOCK_IDENTITY_LOOKUPS.with(std::cell::Cell::get);
    assert!(lock(&previous).is_err(), "the retiring mailbox is still locked");
    guard.follow(Some(&current), None);
    assert!(matches!(lock(&previous), Ok(Some(_))), "the lock is released when retirement ends");
    guard.close();
    drop(guard);
    let _ = std::fs::remove_dir_all(previous.parent().unwrap());
    assert_eq!(before, after, "no additional lock identity lookups on unchanged frames");
}
