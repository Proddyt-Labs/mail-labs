// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Digitally signed and Encrypted mail imported into a mailbox with no room left for the bytes it
//! came as (`MAX_ORIGINALS`, #3366): an Encrypted message could never be opened again, so it is
//! left out and counted; a signed one comes in, and the answer says its signature can't be checked.

use mailcraft_model::{ContentRef, Id, MAX_ORIGINALS, Message, Original};
use serde_json::{Value, json};

use crate::Session;
use crate::decrypt::Decryption;
use crate::decrypt_tests::{DETACHED, pgp_mime, smime};
use crate::import_pst_memory_tests::{Temp, now};
use crate::import_tree_large_tests::looked_at_then_imported;

const INLINE: &str = "From: alice@example.org\r\nSubject: Inline\r\nContent-Type: text/plain\r\n\r\n-----BEGIN PGP MESSAGE-----\r\n\r\nwQ0DAQIDBAUGBwgBAAj/0ikBAQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyAhIiMkJSYnKA==\r\n-----END PGP MESSAGE-----\r\n";
const PLAIN: &str =
    "From: alice@example.org\r\nSubject: Plain\r\nMessage-ID: <plain@example.org>\r\nDate: Mon, 12 Oct 2026 10:00:00 +0000\r\n\r\nHello.\r\n";

fn encrypted() -> [Vec<u8>; 3] {
    [smime("alice@smime.example", "Vault"), pgp_mime("alice@example.org"), INLINE.into()]
}

fn mbox(messages: &[&[u8]]) -> Vec<u8> {
    messages.iter().flat_map(|m| [b"From a@example.org Mon Oct 12 10:00:00 2026\n", *m, b"\n"].concat()).collect()
}

/// A mailbox kept in a file in `dir`, whose originals leave room for `room` bytes more, and the
/// message that takes the rest (its bytes are only named, not there).
fn nearly_full(dir: &Temp, room: usize) -> (Session, Id) {
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), now(), 0);
    s.run("file.save", &json!({"path": dir.mailbox()})).unwrap();
    let folder = s.mailbox.inbox().unwrap();
    let kept = Some(ContentRef { sha256: [7; 32], len: MAX_ORIGINALS - room as u64 });
    let original = Some(Original { data: Default::default(), kept });
    let id = s.mailbox.add_message(Message { folder, original, ..Default::default() }).unwrap();
    (s, id)
}

/// Saved without the message `filler`, and opened again.
fn reopened(dir: &Temp, s: &mut Session, filler: Id) -> Session {
    s.mailbox.messages.remove(&filler);
    s.run("file.save", &json!({"path": dir.mailbox()})).unwrap();
    Session::at(crate::io::open_path(&dir.mailbox()).unwrap(), now(), 0)
}

/// Why an import leaves them out: what the mailbox keeps of such a message is a shell.
#[test]
fn an_encrypted_message_without_the_bytes_it_came_as_never_opens_again() {
    let dir = Temp::new("originals-shell");
    let (mut s, filler) = nearly_full(&dir, 0);
    let folder = s.mailbox.inbox().unwrap();
    for bytes in encrypted() {
        let m = Message { folder, ..mailcraft_mime_model::parse_fetched(&bytes) };
        assert!(m.has_original());
        s.mailbox.add_message(m).unwrap();
    }
    let mut back = reopened(&dir, &mut s, filler);
    let ids: Vec<Id> = back.mailbox.messages.keys().copied().collect();
    assert_eq!(ids.len(), 3);
    for id in ids {
        assert!(!matches!(back.decryption(id), Decryption::Waiting(_)) && back.begin_decrypt(id).is_none());
        assert!(back.run("mail.checkAgain", &json!({"id": id})).is_err(), "nor is there a server to ask for them");
    }
}

fn counts(r: &Value) -> (u64, u64, u64) {
    let n = |k: &str| r[k].as_u64().unwrap_or_else(|| panic!("{k} in {r}"));
    (n("messages"), n("noRoom"), n("unchecked"))
}

#[test]
fn an_mbox_file_leaves_out_and_counts_what_could_not_be_opened_again() {
    let [smime, pgp, inline] = encrypted();
    let file = mbox(&[PLAIN.as_bytes(), &smime, DETACHED, &pgp, &inline]);
    for by_path in [true, false] {
        let dir = Temp::new("originals-mbox");
        let (mut s, filler) = nearly_full(&dir, 0);
        let path = dir.0.join("old.mbox");
        std::fs::write(&path, &file).unwrap();
        let from = if by_path { json!({"path": path}) } else { json!({"name": "old.mbox", "data": crate::cmd::base64_encode(&file)}) };
        let r = s.run("file.import", &from).unwrap();
        assert_eq!(counts(&r), (2, 3, 1), "{r}");
        let mut back = reopened(&dir, &mut s, filler);
        assert!(back.mailbox.messages.values().any(|m| m.subject == "Plain"));
        let signed = back.mailbox.messages.values().find(|m| m.subject != "Plain").unwrap();
        assert!(!signed.has_original() && !signed.body.text.trim().is_empty(), "all it says is here");
        // With room for them, the file again brings them, and they can be opened. (The signed one has
        // no Message-ID, so it is never known to be here.)
        let r = back.run("file.import", &from).unwrap();
        assert_eq!((counts(&r), r["already"].as_u64()), ((4, 0, 0), Some(1)), "{r}");
        let ids = r["ids"].as_array().unwrap().iter().map(|id| id.as_u64().unwrap());
        assert_eq!(ids.filter(|id| matches!(back.decryption(*id), Decryption::Waiting(_))).count(), 3);
    }
}

#[test]
fn a_message_that_still_fits_comes_in_with_the_bytes_it_came_as() {
    let dir = Temp::new("originals-fits");
    let [smime, pgp, _] = encrypted();
    let (mut s, _) = nearly_full(&dir, smime.len());
    let r = s.run("file.import", &json!({"name": "a.mbox", "data": crate::cmd::base64_encode(&mbox(&[&smime, &pgp]))})).unwrap();
    assert_eq!(counts(&r), (1, 1, 0), "{r}");
}

#[test]
fn a_message_file_is_left_out_and_counted_the_same() {
    let dir = Temp::new("originals-eml");
    let (mut s, _) = nearly_full(&dir, 0);
    let eml = |bytes: &[u8]| json!({"name": "a.eml", "data": crate::cmd::base64_encode(bytes)});
    for bytes in encrypted() {
        assert_eq!(counts(&s.run("file.import", &eml(&bytes)).unwrap()), (0, 1, 0));
    }
    assert_eq!(counts(&s.run("file.import", &eml(DETACHED)).unwrap()), (1, 0, 1));
    // Opened by the system: refused, or said.
    let opened = |bytes: &[u8]| json!({"name": "a.eml", "data": crate::cmd::base64_encode(bytes), "opened": true});
    let before = s.mailbox.messages.len();
    for bytes in encrypted() {
        let e = s.run("file.import", &opened(&bytes)).unwrap_err().to_string();
        assert!(e.contains("no room"), "{e}");
    }
    assert_eq!(s.mailbox.messages.len(), before);
    assert_eq!(s.run("file.import", &opened(DETACHED)).unwrap()["unchecked"], 1);
}

/// A message whose own bytes are more than are kept of any (`MAX_ORIGINAL`) is no different.
#[test]
fn an_encrypted_message_too_large_to_keep_as_it_came_is_left_out_too() {
    let dir = Temp::new("originals-large");
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), now(), 0);
    let line = format!("{}\r\n", "A".repeat(76));
    let fill = line.repeat(mailcraft_model::MAX_ORIGINAL / line.len() + 1);
    let large = String::from_utf8(pgp_mime("alice@example.org")).unwrap().replace("wcDMA3wvqk35PDeyAQv/\r\n", &fill);
    let path = dir.0.join("a.eml");
    std::fs::write(&path, large).unwrap();
    assert_eq!(counts(&s.run("file.import", &json!({"path": path})).unwrap()), (0, 1, 0));
}

#[test]
fn a_folder_leaves_out_and_counts_what_could_not_be_opened_again() {
    let dir = Temp::new("originals-tree");
    let (mut s, filler) = nearly_full(&dir, 0);
    let root = dir.0.join("Mail");
    std::fs::create_dir_all(&root).unwrap();
    let [smime, pgp, inline] = encrypted();
    std::fs::write(root.join("A"), mbox(&[PLAIN.as_bytes(), &smime, &pgp])).unwrap();
    std::fs::write(root.join("B"), mbox(&[DETACHED, &inline])).unwrap();
    let r = looked_at_then_imported(&mut s, &dir, &root.to_string_lossy());
    assert_eq!((r["messages"].as_u64(), r["unchecked"].as_u64(), r["stopped"].as_bool()), (Some(2), Some(1), Some(true)), "{r}");
    let part: Vec<_> = r["inPart"].as_array().unwrap().iter().map(|f| (f["path"].as_str().unwrap(), f["noRoom"].as_u64().unwrap())).collect();
    assert_eq!(part, [("A", 2), ("B", 1)]);
    assert_eq!(r["notes"].as_array().unwrap().len(), 2, "{r}");
    let mut back = reopened(&dir, &mut s, filler);
    let r = back.run("file.importFolderTree", &json!({"path": root, "name": "Again"})).unwrap();
    assert_eq!((r["messages"].as_u64(), r["unchecked"].as_u64(), r["stopped"].as_bool()), (Some(5), Some(0), Some(false)), "{r}");
}

/// Only signed mail: everything is in, so nothing says that something was left out.
#[test]
fn a_folder_whose_signatures_cannot_be_checked_is_not_said_to_be_incomplete() {
    let dir = Temp::new("originals-signed");
    let (mut s, _) = nearly_full(&dir, 0);
    let root = dir.0.join("Mail");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("A"), mbox(&[DETACHED])).unwrap();
    let r = s.run("file.importFolderTree", &json!({"path": root})).unwrap();
    assert_eq!((r["messages"].as_u64(), r["unchecked"].as_u64(), r["stopped"].as_bool()), (Some(1), Some(1), Some(false)), "{r}");
}

/// The same mail once Encrypted and once not: the copy there is room for comes in, though the other
/// came first in the file.
#[test]
fn a_copy_with_no_room_does_not_keep_out_a_later_one() {
    let dated = |m: Vec<u8>| [&b"Message-ID: <vault@example.org>\r\nDate: Mon, 12 Oct 2026 10:00:00 +0000\r\n"[..], &m].concat();
    let sealed = dated(smime("alice@smime.example", "Vault"));
    let plain = dated(b"From: alice@smime.example\r\nTo: bob@smime.example\r\nSubject: Vault\r\n\r\nIn the clear.\r\n".to_vec());
    for (room, came) in [(0, (1, 1, 0)), (1 << 20, (1, 0, 0))] {
        let dir = Temp::new("originals-copies");
        let (mut s, _) = nearly_full(&dir, room);
        let path = dir.0.join("old.mbox");
        std::fs::write(&path, mbox(&[&sealed, &plain])).unwrap();
        let r = s.run("file.import", &json!({"path": path})).unwrap();
        assert_eq!((counts(&r), r["already"].as_u64()), (came, Some(u64::from(room > 0))), "{r}");
    }
}

/// What was written of a signed message's bytes goes from disk again when they aren't kept.
#[test]
fn bytes_there_is_no_room_for_do_not_stay_on_disk() {
    let signed: Vec<Vec<u8>> = (0..6)
        .map(|i| {
            let signature = crate::cmd::base64_encode(&crate::import_pst_memory_tests::noise(i, 3_000));
            format!("From: a@example.org\r\nSubject: Signed {i}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/signed; protocol=\"application/pkcs7-signature\"; micalg=sha-256; boundary=\"q\"\r\n\r\n--q\r\nContent-Type: text/plain\r\n\r\nHi {i}.\r\n--q\r\nContent-Type: application/pkcs7-signature; name=\"smime.p7s\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{signature}\r\n--q--\r\n").into_bytes()
        })
        .collect();
    let file = mbox(&signed.iter().map(Vec::as_slice).collect::<Vec<_>>());
    for folder in [false, true] {
        let dir = Temp::new("originals-disk");
        let (mut s, _) = nearly_full(&dir, 0);
        let root = dir.0.join("Mail");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("A");
        std::fs::write(&path, &file).unwrap();
        let r = if folder {
            s.run("file.importFolderTree", &json!({"path": root})).unwrap()
        } else {
            let path = path.to_string_lossy();
            let job = crate::import_mbox::job(&s, &path, "A.mbox", None).unwrap().with_caps(|c| c.held = 10_000);
            s.staged_mbox = Some(crate::import_mbox::read(job, &Default::default()).unwrap());
            s.run("file.import", &json!({"staged": true})).unwrap()
        };
        assert_eq!((r["messages"].as_u64(), r["unchecked"].as_u64()), (Some(6), Some(6)), "{r}");
        let named: usize = s.mailbox.messages.values().map(|m| m.attachments.iter().filter(|a| a.kept.is_some()).count()).sum();
        assert_eq!((named, dir.blobs()), (6, 6), "folder: {folder}");
    }
}
