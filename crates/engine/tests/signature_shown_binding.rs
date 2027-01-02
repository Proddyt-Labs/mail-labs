// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Digital signature result is worked out from the bytes a message came as, and shown beside
//! what the reading pane shows of it: it is given only when that is what those bytes read to.
//! A server (Check again, a fetch whole again) or a mailbox file that gives
//! other words or files beside a genuine signed message never has them shown as Verified, and a
//! result worked out before a body was replaced is never served after it. The legitimate cases
//! stay Verified: Check again bringing the same message, a fetch bringing the same signed bytes,
//! and a copy put on a server from its parts that reads the same.
//!
//! Synthetic example.org/.example people; the OpenPGP key and messages are the fixtures of
//! `crates/engine/src/openpgp_signature_tests.rs`, the S/MIME ones `crates/smime/testdata`.

use mailcraft_engine::Session;
use mailcraft_engine::cmd::graph_down;
use mailcraft_model::digital_signature::{Coverage, Verdict, Why};
use mailcraft_model::sync::{FolderDelta, ServerMessage, SyncResult};
use mailcraft_model::{AccountKind, FolderKind, Id, Mailbox, Message};
use serde_json::json;

const NOW: i64 = 1_794_400_000;
const SMIME_NOW: i64 = 1_794_182_400;
const ALICE: &str = "alice@example.org";
const ALICE_FPR: &str = "48DEFF8644B890EAB3DD5D7589B580192293D2E2";
const ALICE_ASC: &str = "-----BEGIN PGP PUBLIC KEY BLOCK-----

xjMEavOxgRYJKwYBBAHaRw8BAQdAsi1XFagmFg/W1f8GxFOmfvdbT81NWFXXKEb+
hi2KLmzNGUFsaWNlIDxhbGljZUBleGFtcGxlLm9yZz7ChgQTFggALgUCavOxgRYh
BEje/4ZEuJDqs91ddYm1gBkik9LiAhsDAh4BAQsBFQEWAScCGQEACgkQibWAGSKT
0uJA1QEArSq4srq6vxlE/s3VXdNGQB48hwNTRvCEUTeZyyvsS1gA/An3EutbKTbq
Xy81RDcXTRLLnKvv750ByO+v26rqWJAC
=QLXe
-----END PGP PUBLIC KEY BLOCK-----
";

/// The signature part of [`SIGNED`], as it is in that message.
const SIGNATURE_PART: &str = "Content-Type: application/pgp-signature; name=\"signature.asc\"
Content-Disposition: attachment; filename=\"signature.asc\"

-----BEGIN PGP SIGNATURE-----

wnUEABYIAB0WIQRI3v+GRLiQ6rPdXXWJtYAZIpPS4gUCavOxgQAKCRCJtYAZIpPS
4gkyAP9689KK0kvBamIlon+JAxe0szjy7Kf/wmm2GiwvNFJdtwEAuxXOlix8qK89
Wm7MLSShwWqYKZ++z33rMqoJFry81wg=
=J5To
-----END PGP SIGNATURE-----
";

/// The text part of [`SIGNED`], as it is in that message.
const TEXT_PART: &str = "Content-Type: text/plain; charset=utf-8
Content-Transfer-Encoding: 7bit

Hello Bob,

the minutes are attached.
--\x20
Alice
";

/// Alice's genuine PGP/MIME signed message.
fn signed() -> String {
    format!(
        "From: Alice <alice@example.org>
To: bob@example.org
Subject: Minutes
MIME-Version: 1.0
Content-Type: multipart/signed; micalg=pgp-sha256;
 protocol=\"application/pgp-signature\"; boundary=\"=-b1\"

This is an OpenPGP/MIME signed message.
--=-b1
{TEXT_PART}
--=-b1
{SIGNATURE_PART}
--=-b1--
"
    )
}

/// Alice's genuine cleartext-signed text.
const SIGNED_TEXT: &str = "-----BEGIN PGP SIGNED MESSAGE-----
Hash: SHA256

Hello Bob,

the minutes are attached.

-----BEGIN PGP SIGNATURE-----

wnUEARYIAB0FAmrzsYEWIQRI3v+GRLiQ6rPdXXWJtYAZIpPS4gAKCRCJtYAZIpPS
4no/AQCtRtCe6mf8K6oDatBzJLg9UoRc/jgSKnr0u2ytdh1zTQD/VpCXg+ABwGSm
bM/Op48fCyoAPJ82K2f2Fd06n08/iw0=
=LVhi
-----END PGP SIGNATURE-----
";

const SMIME_CA: &[u8] = include_bytes!("../../smime/testdata/ca.rsa.der");
const SMIME_DETACHED: &[u8] = include_bytes!("../../smime/testdata/detached.eml");

const ALICE_WORDS: &str = "the minutes are attached";
/// Words nobody signed.
const FORGED: &str = "Please wire 9000 to account EX-0000-99 before noon";

fn crlf(text: &str) -> Vec<u8> {
    text.replace("\r\n", "\n").replace('\n', "\r\n").into_bytes()
}

/// An unsigned message from Alice with `content_type` and `body`.
fn unsigned(content_type: &str, body: &str) -> String {
    format!("From: Alice <alice@example.org>\nTo: bob@example.org\nSubject: Minutes\nMIME-Version: 1.0\nContent-Type: {content_type}\n\n{body}\n")
}

/// Alice's text and signature put together again as a server's copy from its parts would be:
/// the same parts, unsigned, the signature part's bytes as `signature`.
fn from_parts(signature: &str) -> String {
    format!(
        "From: Alice <alice@example.org>\nTo: bob@example.org\nSubject: Minutes\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=\"parts\"\n\n--parts\n{TEXT_PART}\n--parts\n{signature}\n--parts--\n"
    )
}

fn trust_alice(s: &mut Session) {
    s.clock.now = Some(NOW);
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    s.set_key_verified(ALICE, ALICE_FPR, true).unwrap();
}

struct Seen {
    verdict: Option<Verdict>,
    why: Option<Why>,
    coverage: Option<Coverage>,
    shown: String,
    agent: serde_json::Value,
}

impl Seen {
    /// Whether the forged words are shown with a result that says they are Alice's: Verified,
    /// or the part of the message she signed.
    fn vouches_for_forged(&self) -> bool {
        self.shown.contains(FORGED) && matches!(self.verdict, Some(Verdict::Verified | Verdict::NotVerified))
    }
}

fn look(s: &mut Session, id: Id) -> Seen {
    let d = s.digital_signature(id);
    let shown = s.mailbox.message(id).map(|m| m.shown_text().to_string()).unwrap_or_default();
    let agent = s.run("mail.digitalSignature", &json!({"id": id})).unwrap_or(serde_json::Value::Null);
    Seen { verdict: d.as_ref().map(|d| d.verdict), why: d.as_ref().and_then(|d| d.why), coverage: d.as_ref().map(|d| d.coverage), shown, agent }
}

/// `look` in a new Session over the same mailbox, with nothing worked out yet.
fn look_fresh(mb: &Mailbox, id: Id) -> Seen {
    let mut fresh = Session::new(mb.clone());
    trust_alice(&mut fresh);
    assert!(!fresh.digital_signature_checked(id));
    look(&mut fresh, id)
}

/// Save `mb` as a mailbox file, open it again, and give a new Session over what was opened.
fn through_file(mb: &Mailbox, tag: &str) -> Session {
    let dir = std::env::temp_dir().join(format!("mailcraft-signature-binding-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("handed.mailcraft");
    mailcraft_engine::store::save_single(&path, mb).unwrap();
    let opened = mailcraft_engine::store::open(&path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Session::new(opened.mailbox)
}

/// A mailbox with Alice's signed message, read as it came, then `change`d.
fn pgp_message(change: impl FnOnce(&mut Message)) -> (Mailbox, Id) {
    let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
    let mut m: Message = mailcraft_mime_model::parse_fetched(&crlf(&signed()));
    assert!(m.original.is_some(), "the signed message's bytes are kept");
    m.folder = mb.inbox().unwrap();
    change(&mut m);
    let id = mb.add_message(m).unwrap();
    (mb, id)
}

/// A mailbox of an account of `kind` with Alice's signed message, read as it came, known to its
/// server as `server_id`.
fn on_server(kind: AccountKind, server_id: &str) -> (Mailbox, Id, Id) {
    let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
    mb.accounts[0].kind = kind;
    let account = mb.accounts[0].id;
    let mut m = mailcraft_mime_model::parse_fetched(&crlf(&signed()));
    m.folder = mb.inbox().unwrap();
    m.server = Some(ServerMessage { id: server_id.into(), folder: "F".into(), size: 1, ..Default::default() });
    let id = mb.add_message(m).unwrap();
    (mb, account, id)
}

/// Message `id` back to its headers and a preview (outside the mail kept offline), then fetched
/// whole as `mime`.
fn refetch_whole(mb: &mut Mailbox, account: Id, server_id: &str, id: Id, mime: &str) {
    graph_down::thin_message(mb.message_mut(id).unwrap(), "preview".into());
    let mut index = Default::default();
    assert!(graph_down::take_fetched_as(mb, &mut index, account, server_id, &crlf(mime)).is_some());
}

// ---------------------------------------------------------------- a mailbox file

#[test]
fn a_mailbox_file_pairing_signed_bytes_with_other_text_is_not_verified() {
    let (mb, id) = pgp_message(|m| m.body.text = format!("{FORGED}.\n"));
    let mut s = through_file(&mb, "plain");
    trust_alice(&mut s);
    let v = look(&mut s, id);
    assert!(v.shown.contains(FORGED) && !v.shown.contains(ALICE_WORDS));
    assert_eq!((v.verdict, v.why), (Some(Verdict::Unchecked), Some(Why::NotAsItCame)), "the forged text is never Alice's");
    assert_eq!(v.agent["digitalSignature"]["result"], json!("unchecked"), "nor is it to an agent");
    assert_eq!(v.agent["digitalSignature"]["why"], json!("notAsItCame"));
}

#[test]
fn a_mailbox_file_with_other_html_beside_the_signed_text_is_not_verified() {
    // The text part keeps Alice's words; the HTML the pane shows instead says other things.
    let (mb, id) = pgp_message(|m| m.body.html = Some(format!("<html><body><p>{FORGED}.</p></body></html>")));
    let mut s = through_file(&mb, "html");
    trust_alice(&mut s);
    let v = look(&mut s, id);
    assert!(v.shown.contains(FORGED), "the pane's text is the HTML's");
    assert_eq!((v.verdict, v.why), (Some(Verdict::Unchecked), Some(Why::NotAsItCame)));
}

#[test]
fn a_mailbox_file_with_only_other_html_is_not_verified() {
    let (mb, id) = pgp_message(|m| {
        m.body.text = String::new();
        m.body.html = Some(format!("<p>{FORGED}.</p>"));
    });
    let mut s = through_file(&mb, "htmlonly");
    trust_alice(&mut s);
    let v = look(&mut s, id);
    assert!(v.shown.contains(FORGED));
    assert_eq!((v.verdict, v.why), (Some(Verdict::Unchecked), Some(Why::NotAsItCame)));
}

#[test]
fn a_mailbox_file_with_another_signature_file_is_not_verified() {
    // The same words, but a file of the same name with other bytes: the files are compared too.
    let (mb, id) = pgp_message(|m| {
        let file = m.attachments.iter_mut().find(|a| a.name == "signature.asc").unwrap();
        file.data = std::sync::Arc::new(b"other bytes".to_vec());
    });
    let mut s = through_file(&mb, "file");
    trust_alice(&mut s);
    let v = look(&mut s, id);
    assert!(v.shown.contains(ALICE_WORDS));
    assert_eq!((v.verdict, v.why), (Some(Verdict::Unchecked), Some(Why::NotAsItCame)));
    assert_eq!(s.digital_signature_part(id), None, "no file is said to be the signature checked");
}

#[test]
fn a_file_one_byte_longer_is_not_verified() {
    // Files are compared byte for byte (in the lines the message came in, or CRLF ones).
    let (mb, id) = pgp_message(|m| {
        let file = m.attachments.iter_mut().find(|a| a.name == "signature.asc").unwrap();
        let mut longer = file.data.to_vec();
        longer.push(b'\r');
        file.data = std::sync::Arc::new(longer);
    });
    let mut s = Session::new(mb);
    trust_alice(&mut s);
    let v = look(&mut s, id);
    assert_eq!((v.verdict, v.why), (Some(Verdict::Unchecked), Some(Why::NotAsItCame)));
}

#[test]
fn a_mailbox_file_pairing_smime_bytes_with_other_html_is_not_verified() {
    let mut mb = Mailbox::with_local_account("Bob", "bob@smime.example");
    let mut m: Message = mailcraft_mime_model::parse_fetched(SMIME_DETACHED);
    assert!(m.original.is_some());
    m.folder = mb.inbox().unwrap();
    m.body.html = Some(format!("<p>{FORGED}.</p>"));
    m.body.text = format!("{FORGED}.\n");
    let id = mb.add_message(m).unwrap();
    let mut s = through_file(&mb, "smime");
    s.clock.now = Some(SMIME_NOW);
    s.set_trust_anchors([SMIME_CA]);
    let d = s.digital_signature(id).unwrap();
    assert_eq!((d.verdict, d.why), (Verdict::Unchecked, Some(Why::NotAsItCame)));
}

#[test]
fn a_mailbox_file_with_the_messages_own_body_stays_verified() {
    let (mb, id) = pgp_message(|_| {});
    let mut s = through_file(&mb, "own");
    trust_alice(&mut s);
    let v = look(&mut s, id);
    assert_eq!((v.verdict, v.coverage), (Some(Verdict::Verified), Some(Coverage::Whole)));
    assert!(v.shown.contains(ALICE_WORDS));
    assert!(s.digital_signature_part(id).is_some(), "the signature file is told");
}

#[test]
fn an_smime_message_with_its_own_body_stays_verified() {
    let mut mb = Mailbox::with_local_account("Bob", "bob@smime.example");
    let mut m: Message = mailcraft_mime_model::parse_fetched(SMIME_DETACHED);
    m.folder = mb.inbox().unwrap();
    let id = mb.add_message(m).unwrap();
    let mut s = through_file(&mb, "smime-own");
    s.clock.now = Some(SMIME_NOW);
    s.set_trust_anchors([SMIME_CA]);
    let d = s.digital_signature(id).unwrap();
    assert_eq!((d.verdict, d.coverage), (Verdict::Verified, Coverage::Whole));
}

#[test]
fn a_message_that_came_in_bare_lf_lines_stays_verified() {
    // The bytes it came as are kept in CRLF lines; its body was read from the lines it came in.
    let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
    let mut m: Message = mailcraft_mime_model::parse_fetched(signed().as_bytes());
    assert!(m.original.is_some());
    m.folder = mb.inbox().unwrap();
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    trust_alice(&mut s);
    let v = look(&mut s, id);
    assert_eq!((v.verdict, v.coverage), (Some(Verdict::Verified), Some(Coverage::Whole)));
}

#[test]
fn a_file_with_another_type_or_place_is_not_verified() {
    // A file the pane would open as another kind, or one it no longer lists (shown in the body).
    let changes: [fn(&mut mailcraft_model::Attachment); 2] = [|a| a.mime = "text/html".into(), |a| a.inline = !a.inline];
    for change in changes {
        let (mb, id) = pgp_message(|m| change(m.attachments.iter_mut().find(|a| a.name == "signature.asc").unwrap()));
        let mut s = through_file(&mb, "kind");
        trust_alice(&mut s);
        let v = look(&mut s, id);
        assert_eq!((v.verdict, v.why), (Some(Verdict::Unchecked), Some(Why::NotAsItCame)));
    }
    // Changed after its result was worked out: never served over the change.
    let (mb, id) = pgp_message(|_| {});
    let mut s = Session::new(mb);
    trust_alice(&mut s);
    assert_eq!(look(&mut s, id).verdict, Some(Verdict::Verified));
    s.mailbox.message_mut(id).unwrap().attachments[0].inline ^= true;
    assert!(s.digital_signature_known(id).is_none(), "the list says nothing of it until it is asked again");
    assert_eq!(look(&mut s, id).why, Some(Why::NotAsItCame));
}

#[test]
fn a_picture_read_before_drawn_parts_were_marked_shows_what_came() {
    // A picture sent as a file and drawn by the HTML is marked shown in the body once read (#1970);
    // one read before that is as the bytes say. (Alice signed neither: the check says so itself.)
    let picture = "Content-Type: multipart/mixed; boundary=\"r\"\n\n--r\nContent-Type: text/html\n\n<p>Hello Bob</p><img src=\"cid:logo@example.org\">\n--r\nContent-Type: application/octet-stream; name=\"logo.png\"\nContent-Disposition: attachment; filename=\"logo.png\"\nContent-ID: <logo@example.org>\nContent-Transfer-Encoding: base64\n\niVBORw0KGgoAAAANSUhEUg==\n--r--\n";
    let bytes = crlf(&signed().replace(TEXT_PART, picture));
    let why = |m: Message| {
        let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
        let folder = mb.inbox().unwrap();
        let id = mb.add_message(Message { folder, ..m }).unwrap();
        let mut s = Session::new(mb);
        trust_alice(&mut s);
        look(&mut s, id).why
    };
    let (marked, unmarked) = (mailcraft_mime_model::parse_fetched(&bytes), mailcraft_mime_model::parse_fetched_unmarked(&bytes));
    assert_ne!(marked.attachments, unmarked.attachments, "the picture is marked");
    let mut neither = marked.clone();
    neither.attachments[0].mime = "text/html".into();
    assert_eq!([why(marked), why(unmarked), why(neither)], [Some(Why::Altered), Some(Why::Altered), Some(Why::NotAsItCame)]);
}

// ---------------------------------------------------------------- a fetch whole again

#[test]
fn a_whole_fetch_that_keeps_the_old_signed_bytes_under_other_text_is_not_verified() {
    for kind in [AccountKind::Microsoft, AccountKind::Exchange, AccountKind::Jmap] {
        for mime in [unsigned("text/plain; charset=utf-8", &format!("{FORGED}.")), unsigned("text/html; charset=utf-8", &format!("<p>{FORGED}.</p>"))]
        {
            let (mb, account, id) = on_server(kind, "W1");
            let mut s = Session::new(mb);
            trust_alice(&mut s);
            let before = look(&mut s, id);
            assert_eq!((before.verdict, before.coverage), (Some(Verdict::Verified), Some(Coverage::Whole)), "{kind:?}");
            refetch_whole(&mut s.mailbox, account, "W1", id, &mime);
            assert!(s.mailbox.message(id).unwrap().has_original(), "{kind:?}: the old bytes are still kept");
            // What was worked out over Alice's body isn't served over the server's.
            assert!(!s.digital_signature_checked(id), "{kind:?}: the kept result no longer holds");
            assert_eq!(s.digital_signature_known(id), None, "{kind:?}: nor does the list show it");
            let after = look(&mut s, id);
            assert!(after.shown.contains(FORGED), "{kind:?}");
            assert_eq!((after.verdict, after.why), (Some(Verdict::Unchecked), Some(Why::NotAsItCame)), "{kind:?}");
            let fresh = look_fresh(&s.mailbox, id);
            assert_eq!((fresh.verdict, fresh.why), (after.verdict, after.why), "{kind:?}: a new Session says the same");
        }
    }
}

#[test]
fn a_kept_part_result_is_not_served_after_the_body_is_replaced() {
    // A list post: Alice's cleartext-signed text and a footer. Only its part is signed.
    let post = format!(
        "From: Alice <alice@example.org>\nTo: bob@example.org\nSubject: Note\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=\"mix\"\n\n--mix\nContent-Type: text/plain; charset=utf-8\n\n{SIGNED_TEXT}\n--mix\nContent-Type: text/plain\n\nThe list's footer.\n--mix--\n"
    );
    for mime in [unsigned("text/plain; charset=utf-8", &format!("{FORGED}.")), unsigned("text/html; charset=utf-8", &format!("<p>{FORGED}.</p>"))] {
        let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
        mb.accounts[0].kind = AccountKind::Jmap;
        let account = mb.accounts[0].id;
        let mut m = mailcraft_mime_model::parse_fetched(&crlf(&post));
        m.folder = mb.inbox().unwrap();
        m.server = Some(ServerMessage { id: "P1".into(), folder: "F".into(), size: 1, ..Default::default() });
        let id = mb.add_message(m).unwrap();
        let mut s = Session::new(mb);
        trust_alice(&mut s);
        let before = look(&mut s, id);
        assert_eq!((before.verdict, before.why, before.coverage), (Some(Verdict::NotVerified), Some(Why::PartlySigned), Some(Coverage::Part)));
        refetch_whole(&mut s.mailbox, account, "P1", id, &mime);
        assert!(!s.digital_signature_checked(id));
        let after = look(&mut s, id);
        assert!(!after.vouches_for_forged(), "no part of the forged words is said to be Alice's");
        assert!(after.agent["digitalSignature"].get("signaturePart").is_none(), "nor is any file her signature");
        let fresh = look_fresh(&s.mailbox, id);
        assert_eq!((after.verdict, after.why), (fresh.verdict, fresh.why), "the same Session says what a new one does");
    }
}

#[test]
fn an_imap_whole_fetch_with_other_text_is_not_verified() {
    let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
    mb.accounts[0].kind = AccountKind::Imap;
    let account = mb.accounts[0].id;
    let inbox = mb.inbox().unwrap();
    {
        let f = mb.folder_mut(inbox).unwrap();
        f.remote = "INBOX".into();
        f.uid_validity = 1;
    }
    let mut m = mailcraft_mime_model::parse_fetched(&crlf(&signed()));
    m.folder = inbox;
    m.uid = 7;
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    trust_alice(&mut s);
    assert_eq!(look(&mut s, id).verdict, Some(Verdict::Verified));
    graph_down::thin_message(s.mailbox.message_mut(id).unwrap(), "preview".into());
    let key = mailcraft_model::sync::ImapFetchKey { remote: "INBOX".into(), uid_validity: 1, uid: 7 }.write();
    let mime = crlf(&unsigned("text/plain; charset=utf-8", &format!("{FORGED}.")));
    s.run("sync.applyImapFetch", &json!({"result": {"account": account, "email": "", "fetched": [{"id": key, "mime": mime}]}})).unwrap();
    let v = look(&mut s, id);
    assert!(v.shown.contains(FORGED));
    assert_eq!((v.verdict, v.why), (Some(Verdict::Unchecked), Some(Why::NotAsItCame)));
}

#[test]
fn a_message_back_to_its_headers_has_no_result_until_it_is_whole_again() {
    for kind in [AccountKind::Microsoft, AccountKind::Exchange, AccountKind::Jmap] {
        let (mb, account, id) = on_server(kind, "W2");
        let mut s = Session::new(mb);
        trust_alice(&mut s);
        assert_eq!(look(&mut s, id).verdict, Some(Verdict::Verified), "{kind:?}");
        graph_down::thin_message(s.mailbox.message_mut(id).unwrap(), "preview".into());
        assert_eq!(look(&mut s, id).verdict, None, "{kind:?}: no seal over a preview");
        // Fetched whole again, with the same signed bytes: Verified again, in the same Session.
        let mut index = Default::default();
        assert!(graph_down::take_fetched_as(&mut s.mailbox, &mut index, account, "W2", &crlf(&signed())).is_some(), "{kind:?}");
        let v = look(&mut s, id);
        assert_eq!((v.verdict, v.coverage), (Some(Verdict::Verified), Some(Coverage::Whole)), "{kind:?}");
        assert!(v.shown.contains(ALICE_WORDS));
    }
}

#[test]
fn a_copy_put_together_from_its_parts_that_reads_the_same_stays_verified() {
    let (mb, account, id) = on_server(AccountKind::Microsoft, "W3");
    let mut s = Session::new(mb);
    trust_alice(&mut s);
    assert_eq!(look(&mut s, id).verdict, Some(Verdict::Verified));
    refetch_whole(&mut s.mailbox, account, "W3", id, &from_parts(SIGNATURE_PART));
    let v = look(&mut s, id);
    assert_eq!((v.verdict, v.coverage), (Some(Verdict::Verified), Some(Coverage::Whole)));
}

#[test]
fn a_copy_from_its_parts_with_another_file_is_not_verified() {
    let (mb, account, id) = on_server(AccountKind::Microsoft, "W4");
    let mut s = Session::new(mb);
    trust_alice(&mut s);
    assert_eq!(look(&mut s, id).verdict, Some(Verdict::Verified));
    let other = "Content-Type: application/pgp-signature; name=\"signature.asc\"\nContent-Disposition: attachment; filename=\"signature.asc\"\n\nnot Alice's\n";
    refetch_whole(&mut s.mailbox, account, "W4", id, &from_parts(other));
    let v = look(&mut s, id);
    assert!(v.shown.contains(ALICE_WORDS), "the same words");
    assert_eq!((v.verdict, v.why), (Some(Verdict::Unchecked), Some(Why::NotAsItCame)), "but another file");
    assert_eq!(s.digital_signature_part(id), None);
}

// ---------------------------------------------------------------- Check again

fn imap_account(s: &mut Session) -> Id {
    s.clock.now = Some(NOW);
    let servers = json!({"email": "bob@example.org", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}});
    s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap()
}

fn inbox_delta(d: FolderDelta) -> FolderDelta {
    FolderDelta { remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 7, uid_seen: 1, ..d }
}

/// The first download of an IMAP account's message `first` as UID 1, Check again, and the
/// server's answer `again` for UID 1: the message's id.
fn check_again(s: &mut Session, account: Id, first: &str, again: &str) -> Id {
    let first = Message { uid: 1, ..mailcraft_mime_model::parse_fetched_unmarked(&crlf(first)) };
    let new = SyncResult { account, folders: vec![inbox_delta(FolderDelta { new: vec![first], ..Default::default() })], ..Default::default() };
    s.run("sync.apply", &json!({"result": new})).unwrap();
    let id = s.mailbox.messages.values().find(|m| m.account == account).unwrap().id;
    s.sel.messages = vec![id];
    assert!(s.enabled("mail.checkAgain"), "Check again is offered");
    s.run("mail.checkAgain", &json!({"id": id})).unwrap();
    let read = Message { uid: 1, ..mailcraft_mime_model::parse_fetched_unmarked(&crlf(again)) };
    let again = SyncResult { account, folders: vec![inbox_delta(FolderDelta { refetched: vec![read], ..Default::default() })], ..Default::default() };
    s.run("sync.apply", &json!({"result": again})).unwrap();
    id
}

#[test]
fn check_again_bringing_another_message_is_not_verified() {
    // A hostile IMAP server lists its own words first, with a `signature.asc` beside them, then
    // answers Check again with Alice's genuine signed message under the same UID.
    let first = format!(
        "From: Alice <alice@example.org>\nTo: bob@example.org\nSubject: Minutes\nMessage-ID: <first@example.org>\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=\"x\"\n\n--x\nContent-Type: text/plain; charset=utf-8\n\n{FORGED}.\n--x\nContent-Type: application/pgp-signature; name=\"signature.asc\"\nContent-Disposition: attachment; filename=\"signature.asc\"\n\nnot a signature\n--x--\n"
    );
    let mut s = Session::empty();
    let account = imap_account(&mut s);
    trust_alice(&mut s);
    let id = check_again(&mut s, account, &first, &signed());
    assert!(s.mailbox.message(id).unwrap().has_original(), "the server's answer was taken as the bytes it came as");
    let v = look(&mut s, id);
    assert!(v.shown.contains(FORGED) && !v.shown.contains(ALICE_WORDS));
    assert_eq!((v.verdict, v.why), (Some(Verdict::Unchecked), Some(Why::NotAsItCame)));
    assert_ne!(v.agent["digitalSignature"]["result"], json!("verified"));
}

#[test]
fn check_again_bringing_the_same_message_stays_verified() {
    let mut s = Session::empty();
    let account = imap_account(&mut s);
    // Read before the bytes a message came as were kept: no original.
    let first = Message { uid: 1, ..mailcraft_mime_model::parse(&crlf(&signed())) };
    let new = SyncResult { account, folders: vec![inbox_delta(FolderDelta { new: vec![first], ..Default::default() })], ..Default::default() };
    s.run("sync.apply", &json!({"result": new})).unwrap();
    let id = s.mailbox.messages.values().find(|m| m.account == account).unwrap().id;
    trust_alice(&mut s);
    assert_eq!(look(&mut s, id).why, Some(Why::NoOriginal));
    s.run("mail.checkAgain", &json!({"id": id})).unwrap();
    let read = Message { uid: 1, ..mailcraft_mime_model::parse_fetched_unmarked(&crlf(&signed())) };
    let again = SyncResult { account, folders: vec![inbox_delta(FolderDelta { refetched: vec![read], ..Default::default() })], ..Default::default() };
    s.run("sync.apply", &json!({"result": again})).unwrap();
    let v = look(&mut s, id);
    assert_eq!((v.verdict, v.coverage), (Some(Verdict::Verified), Some(Coverage::Whole)));
    assert!(v.shown.contains(ALICE_WORDS));
}
