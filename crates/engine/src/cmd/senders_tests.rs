// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An account's other sender addresses (#797): kept by `account.setSenderAddresses`, offered as
//! From, and a reply, Reply All or forward is from the address the original was sent to.

use mailcraft_model::{Address, FolderKind, Id, Message};
use serde_json::json;

use crate::Session;

const OWN: &str = "jorgen@company.example";
const PRODUCT: &str = "jorgen@product.example";
const SUPPORT: &str = "support@product.example";

/// A session with an IMAP account (`OWN`) that sends from two other addresses; its id.
fn session() -> (Session, Id) {
    let mut s = Session::empty();
    let id = s
        .run("account.add", &json!({"email": OWN, "displayName": "Jorgen", "incoming": {"host": "imap.company.example"}, "outgoing": {"host": "smtp.company.example"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.run("account.setSenderAddresses", &json!({"id": id, "addresses": [{"email": PRODUCT}, {"email": SUPPORT, "displayName": "Product Support"}]}))
        .unwrap();
    (s, id)
}

fn list(emails: &[&str]) -> Vec<Address> {
    emails.iter().map(|e| Address::new("", *e)).collect()
}

/// A message in the account's Inbox from a customer.
fn message(s: &mut Session, account: Id, to: &[&str], cc: &[&str], headers: &[(&str, &str)]) -> Id {
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let m = Message {
        account,
        folder,
        message_id: "797.1@example.net".into(),
        from: Address::new("Customer", "customer@example.net"),
        to: list(to),
        cc: list(cc),
        headers: headers.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect(),
        subject: "Licence".into(),
        date: 1_791_000_000,
        body: mailcraft_model::Body { text: "Which plan do I need?".into(), html: None },
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap()
}

/// What `command` on `id` opens: its From, To and Cc lines.
fn respond(s: &mut Session, command: &str, id: Id) -> (String, String, String) {
    s.run(command, &json!({"id": id})).unwrap();
    let c = s.compose.take().unwrap();
    (c.from, c.to, c.cc)
}

#[test]
fn the_list_is_kept_checked_and_answered() {
    let (mut s, id) = session();
    let shown = s.run("account.senderAddresses", &json!({"id": id})).unwrap();
    assert_eq!(shown["takes"], true);
    assert_eq!(
        shown["addresses"],
        json!([{"email": PRODUCT, "kind": "alias"}, {"email": SUPPORT, "displayName": "Product Support", "kind": "alias"}])
    );
    // An address that isn't one is refused, and nothing changes.
    for bad in
        [json!([{"email": "nobody"}]), json!([{"email": "a@b.example\r\nBcc: x@evil.example"}]), json!([{"email": 5}]), json!(["x"]), json!("x")]
    {
        assert!(s.run("account.setSenderAddresses", &json!({"id": id, "addresses": bad})).is_err(), "{bad}");
    }
    assert_eq!(s.mailbox.account(id).unwrap().sender_addresses.len(), 2);
    // A signature it names must be one; it is kept as it is spelled there.
    assert!(s.run("account.setSenderAddresses", &json!({"id": id, "addresses": [{"email": SUPPORT, "signature": "Nope"}]})).is_err());
    s.run("signature.set", &json!({"name": "Support", "text": "The Product team"})).unwrap();
    s.run("account.setSenderAddresses", &json!({"id": id, "addresses": [{"email": SUPPORT, "signature": "support"}]})).unwrap();
    assert_eq!(s.mailbox.account(id).unwrap().sender_addresses[0].signature, "Support");
    // Renamed or deleted, the signature follows.
    s.run("signature.rename", &json!({"name": "Support", "to": "Helpdesk"})).unwrap();
    assert_eq!(s.mailbox.account(id).unwrap().sender_addresses[0].signature, "Helpdesk");
    s.run("signature.remove", &json!({"name": "Helpdesk"})).unwrap();
    assert_eq!(s.mailbox.account(id).unwrap().sender_addresses[0].signature, "");
    // None is fine.
    s.run("account.setSenderAddresses", &json!({"id": id, "addresses": []})).unwrap();
    assert!(s.mailbox.account(id).unwrap().sender_addresses.is_empty());
}

#[test]
fn a_microsoft_account_takes_none() {
    let mut s = Session::empty();
    let id = s.run("account.add", &json!({"email": "ada@contoso.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let why = s.run("account.setSenderAddresses", &json!({"id": id, "addresses": [{"email": "sales@contoso.example"}]})).unwrap_err().to_string();
    assert!(why.contains("Microsoft"), "{why}");
    assert_eq!(s.run("account.senderAddresses", &json!({"id": id})).unwrap()["takes"], false);
    s.run("account.setSenderAddresses", &json!({"id": id, "addresses": []})).unwrap();
}

#[test]
fn a_jmap_accounts_list_is_its_servers_and_not_cleared_by_hand() {
    let mut s = Session::empty();
    let id = s
        .run(
            "account.add",
            &json!({"email": "ada@jmap.example", "kind": "jmap", "jmap": {"session": "https://jmap.example/.well-known/jmap", "bearer": true}}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let listed = vec![mailcraft_model::SenderAddress { email: "info@jmap.example".into(), ..Default::default() }];
    assert!(s.mailbox.account_mut(id).unwrap().take_server_senders(&listed));
    for addresses in [json!([]), json!([{"email": "sales@jmap.example"}])] {
        let why = s.run("account.setSenderAddresses", &json!({"id": id, "addresses": addresses})).unwrap_err().to_string();
        assert!(why.contains("JMAP"), "{why}");
    }
    assert_eq!(s.mailbox.account(id).unwrap().sender_addresses.len(), 1, "the server's list stays");
    // An address not on the server's list is refused without sending the owner to Account
    // Settings, where nothing can be added to it.
    let why = s.run("mail.new", &json!({"account": id, "from": "sales@jmap.example"})).unwrap_err().to_string();
    assert!(why.contains("server lets it send from") && !why.contains("Account Settings"), "{why}");
    s.run("mail.new", &json!({"account": id, "from": "info@jmap.example"})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().from, "info@jmap.example");
}

#[test]
fn a_reply_is_from_the_address_the_original_was_sent_to() {
    let (mut s, id) = session();
    // To, in any letter case: kept as the account spells it.
    let m = message(&mut s, id, &["SUPPORT@Product.example"], &[], &[]);
    assert_eq!(respond(&mut s, "mail.reply", m).0, SUPPORT);
    // Cc.
    let m = message(&mut s, id, &["someone@example.net"], &[PRODUCT], &[]);
    assert_eq!(respond(&mut s, "mail.replyAll", m).0, PRODUCT);
    // Plus-addressing only as it is kept; nothing of the account's: its own address.
    for to in ["support+urgent@product.example", "list@example.net"] {
        let m = message(&mut s, id, &[to], &[], &[]);
        assert_eq!(respond(&mut s, "mail.reply", m).0, "", "{to}");
    }
    // In Bcc: by the header its server wrote.
    let m = message(&mut s, id, &["list@example.net"], &[], &[("X-Original-To", PRODUCT), ("Delivered-To", OWN)]);
    assert_eq!(respond(&mut s, "mail.reply", m).0, PRODUCT);
    // A forward too.
    let m = message(&mut s, id, &[SUPPORT], &[], &[]);
    assert_eq!(respond(&mut s, "mail.forward", m).0, SUPPORT);
    s.run("mail.forwardAsAttachment", &json!({"id": m})).unwrap();
    assert_eq!(s.compose.take().unwrap().from, SUPPORT);
}

#[test]
fn reply_all_leaves_out_the_owners_other_addresses() {
    let (mut s, id) = session();
    let m = message(&mut s, id, &[SUPPORT, "colleague@example.net"], &[PRODUCT, "boss@example.net"], &[]);
    let (from, to, cc) = respond(&mut s, "mail.replyAll", m);
    assert_eq!(from, SUPPORT);
    assert_eq!((to.as_str(), cc.as_str()), ("Customer <customer@example.net>; colleague@example.net", "boss@example.net"));
}

#[test]
fn from_is_chosen_and_checked() {
    let (mut s, id) = session();
    s.run("mail.new", &json!({"account": id, "from": "Jorgen@Product.example"})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().from, PRODUCT);
    s.run("compose.set", &json!({"from": OWN})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().from, "");
    s.run("compose.set", &json!({"from": SUPPORT})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().from, SUPPORT);
    // Not one of the account's: refused, and From stays.
    for bad in ["boss@example.net", "support+x@product.example", "not an address"] {
        assert!(s.run("compose.set", &json!({"from": bad})).is_err(), "{bad}");
    }
    assert!(s.run("mail.new", &json!({"account": id, "from": "boss@example.net"})).is_err());
    assert_eq!(s.compose.as_ref().unwrap().from, SUPPORT);
    // Another account is from its own address.
    let local = s.mailbox.accounts.iter().find(|a| a.id != id).map(|a| a.id);
    if let Some(local) = local {
        s.run("compose.set", &json!({"account": local})).unwrap();
        assert_eq!(s.compose.as_ref().unwrap().from, "");
    }
}

#[test]
fn a_message_from_a_sender_address_is_sent_from_it_and_saved_with_it() {
    let (mut s, id) = session();
    s.run("signature.set", &json!({"name": "Support", "text": "The Product team"})).unwrap();
    s.run(
        "account.setSenderAddresses",
        &json!({"id": id, "addresses": [{"email": PRODUCT}, {"email": SUPPORT, "displayName": "Product Support", "signature": "Support"}]}),
    )
    .unwrap();
    // Its signature comes with it.
    s.run("mail.new", &json!({"account": id, "from": SUPPORT, "to": "customer@example.net", "subject": "Plans"})).unwrap();
    assert!(s.compose.as_ref().unwrap().body.text().to_plain().contains("The Product team"));
    // Saved as a draft, it opens again from the same address.
    let draft = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    assert_eq!(s.mailbox.message(draft).unwrap().from, Address::new("Product Support", SUPPORT));
    s.compose = None;
    s.run("mail.editDraft", &json!({"id": draft})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().from, SUPPORT);
    // Sent, it waits in the account's Outbox, from that address, and its Message-ID is of that domain.
    let sent = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let m = s.mailbox.message(sent).unwrap();
    assert_eq!(m.folder, s.mailbox.folder_of_kind(id, FolderKind::Outbox).unwrap());
    assert_eq!(m.from, Address::new("Product Support", SUPPORT));
    assert!(m.message_id.ends_with("@product.example"), "{}", m.message_id);
}

#[test]
fn a_signature_that_is_gone_falls_back_to_the_accounts() {
    let (mut s, id) = session();
    s.run("signature.set", &json!({"name": "Main", "text": "Jorgen at the company"})).unwrap();
    // A list read from a file may name a signature that isn't there.
    let account = s.mailbox.account_mut(id).unwrap();
    account.signature = "Main".into();
    account.sender_addresses[1].signature = "Gone".into();
    s.run("mail.new", &json!({"account": id, "from": SUPPORT, "to": "customer@example.net", "subject": "Plans"})).unwrap();
    assert!(s.compose.as_ref().unwrap().body.text().to_plain().contains("Jorgen at the company"));
}

#[test]
fn a_row_with_a_name_but_no_address_says_so() {
    let (mut s, id) = session();
    let why =
        s.run("account.setSenderAddresses", &json!({"id": id, "addresses": [{"email": "", "displayName": "Support"}]})).unwrap_err().to_string();
    assert!(why.contains("no e-mail address") && !why.contains("\"\""), "{why}");
}

#[test]
fn a_sender_address_taken_away_is_not_sent_from() {
    let (mut s, id) = session();
    s.run("mail.new", &json!({"account": id, "from": PRODUCT, "to": "customer@example.net", "subject": "Plans"})).unwrap();
    s.run("account.setSenderAddresses", &json!({"id": id, "addresses": [{"email": SUPPORT}]})).unwrap();
    let why = s.run("compose.send", &json!({})).unwrap_err().to_string();
    assert!(why.contains(PRODUCT) && why.contains("no longer"), "{why}");
    assert!(s.compose.is_some());
    // From its own address, it goes.
    s.run("compose.set", &json!({"from": ""})).unwrap();
    let sent = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(s.mailbox.message(sent).unwrap().from.email, OWN);
}

#[test]
fn an_agent_is_asked_before_it_changes_them_and_told_who_mail_is_from() {
    let (mut s, id) = session();
    let params = json!({"id": id, "addresses": [{"email": "ceo@company.example"}]});
    let verdict = crate::agent::check(&s, "account.setSenderAddresses", &params, &[]);
    assert!(matches!(verdict, crate::agent::Verdict::Ask(..)), "{verdict:?}");
    assert_eq!(crate::agent::check(&s, "account.senderAddresses", &json!({"id": id}), &[]), crate::agent::Verdict::Run);
    let said = crate::agent::describe(&s, "account.setSenderAddresses", &params);
    assert!(said.contains("ceo@company.example") && said.contains(OWN), "{said}");
    // Every address whole, however long: the end of its domain is what says whose it is.
    let long = format!("{}@{}.example", "a".repeat(60), "sub.".repeat(20));
    let said = crate::agent::describe(&s, "account.setSenderAddresses", &json!({"id": id, "addresses": [{"email": long}]}));
    assert!(said.contains(&long), "{said}");
    s.run("mail.new", &json!({"account": id, "from": SUPPORT, "to": "customer@example.net", "subject": "Plans"})).unwrap();
    let said = crate::agent::describe(&s, "compose.send", &json!({}));
    assert!(said.contains(&format!("from {SUPPORT}")), "{said}");
}

#[test]
fn a_message_as_its_server_delivered_it_is_answered_from_the_alias_and_sent_through_the_account() {
    let (mut s, id) = session();
    // To a list, the alias in Bcc: only its server's headers say which address it came to.
    let raw = "X-Original-To: support@product.example\r\nDelivered-To: jorgen@company.example\r\nFrom: Customer <customer@example.net>\r\n\
               To: list@example.net\r\nSubject: Licence\r\nMessage-ID: <797.2@example.net>\r\nDate: Tue, 01 Jul 2003 10:52:37 +0200\r\n\r\nWhich plan?\r\n";
    let mut m = mailcraft_mime_model::parse(raw.as_bytes());
    (m.account, m.folder) = (id, s.mailbox.folder_of_kind(id, FolderKind::Inbox).unwrap());
    let original = s.mailbox.add_message(m).unwrap();
    s.run("mail.reply", &json!({"id": original})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().from, SUPPORT);
    s.run("compose.send", &json!({})).unwrap();
    // What a Send/Receive hands the host: the account with its sender addresses, and the message
    // from the alias, for SMTP to send from it over the account's sign-in.
    let request = crate::cmd::account::sync_request(&s, id).unwrap();
    assert!(request.account.is_own(SUPPORT));
    assert_eq!(request.outbox.iter().map(|m| m.from.email.as_str()).collect::<Vec<_>>(), [SUPPORT]);
}

/// Every reader of "the owner's own addresses" on this side (#1313), each asked of an alias and of
/// a send-as address: an alias is the owner's own, a send-as address (a list colleagues and
/// spoofers send from too) never is. A new reader belongs here.
#[test]
fn a_send_as_address_is_never_the_owners_own_and_an_alias_is() {
    const TEAM: &str = "team@company.example";
    let (mut s, id) = session();
    s.run(
        "account.setSenderAddresses",
        &json!({"id": id, "addresses": [{"email": SUPPORT}, {"email": TEAM, "displayName": "Team (as)", "kind": "sendAs"}]}),
    )
    .unwrap();
    let shown = s.run("account.senderAddresses", &json!({"id": id})).unwrap();
    assert_eq!(shown["addresses"][0]["kind"], "alias");
    assert_eq!(shown["addresses"][1]["kind"], "sendAs");
    // Both are offered in From.
    assert_eq!(s.mailbox.account(id).unwrap().sender_addresses().count(), 2);

    // 1. The mailbox's own addresses (`Mailbox::is_owners`, `owners_addresses`).
    assert!(s.mailbox.is_owners(SUPPORT) && !s.mailbox.is_owners(TEAM));
    assert_eq!(s.mailbox.owners_addresses().collect::<Vec<_>>(), [OWN, SUPPORT]);
    // 2. The engine's (`compose::is_owners`): Reply-To, Resend, a decrypted message's recipients.
    assert!(crate::cmd::compose::is_owners(&s, SUPPORT) && !crate::cmd::compose::is_owners(&s, TEAM));
    // 3. Reply All leaves out the addresses it answers as (#1874): the alias, not the list.
    let customer = Address::new("Customer", "customer@example.net");
    for (address, skipped) in [(SUPPORT, true), (TEAM, false), (OWN, true)] {
        assert_eq!(crate::cmd::compose::reply_all_skips(&s, id, &customer, &Address::new("", address)), skipped, "{address}");
    }
    let original = message(&mut s, id, &[OWN, SUPPORT, TEAM], &[], &[]);
    let (from, to, _) = respond(&mut s, "mail.replyAll", original);
    assert!(from.is_empty() && to.contains(TEAM) && !to.contains(SUPPORT) && !to.contains(OWN), "{from} / {to}");
    // 4. A reply to mail sent to the list is from the account's own address; to the alias, from it.
    let to_team = message(&mut s, id, &[TEAM], &[], &[]);
    assert_eq!(respond(&mut s, "mail.reply", to_team).0, "");
    let to_alias = message(&mut s, id, &[SUPPORT], &[], &[]);
    assert_eq!(respond(&mut s, "mail.reply", to_alias).0, SUPPORT);
    // 5. Reply-To naming the owner is left out (#736): the alias is, the list is not.
    let with_reply_to = |s: &mut Session, reply_to: &str| {
        let m = message(s, id, &[OWN], &[], &[]);
        s.mailbox.message_mut(m).unwrap().reply_to = list(&[reply_to]);
        respond(s, "mail.reply", m).1
    };
    assert!(!with_reply_to(&mut s, SUPPORT).contains(SUPPORT));
    assert!(with_reply_to(&mut s, TEAM).contains(TEAM));
    // 6. Mail "sent from this account" is answered to its recipients (#1727): from the alias, yes;
    // from the list in the Inbox (a colleague's), it goes back to the list (the owner's own Sent copy: `mail_the_owner_sent_as_a_send_as_address_is_still_the_owners`).
    let sent_as = |s: &mut Session, from: &str| {
        let m = message(s, id, &["partner@example.net"], &[], &[]);
        s.mailbox.message_mut(m).unwrap().from = Address::new("", from);
        respond(s, "mail.reply", m).1
    };
    assert!(sent_as(&mut s, SUPPORT).contains("partner@example.net"));
    assert!(sent_as(&mut s, TEAM).contains(TEAM));
    // 7. Resend is only for what the owner sent (here: in the Inbox).
    let from_team = message(&mut s, id, &["partner@example.net"], &[], &[]);
    s.mailbox.message_mut(from_team).unwrap().from = Address::new("", TEAM);
    assert!(s.run("mail.resend", &json!({"id": from_team})).is_err());
    let from_alias = message(&mut s, id, &["partner@example.net"], &[], &[]);
    s.mailbox.message_mut(from_alias).unwrap().from = Address::new("", SUPPORT);
    s.run("mail.resend", &json!({"id": from_alias})).unwrap();
    s.compose = None;
    // 8. Recipient suggestions leave the owner's own out: the list is anybody's to write to.
    let suggested = |s: &Session, typed: &str| crate::cmd::compose::suggest_excluding_own(s, typed, 20).into_iter().any(|x| x.email == typed);
    assert!(!suggested(&s, SUPPORT) && suggested(&s, TEAM));
    // 9. Search suggestions put the owner's own addresses last, by the name the account gives
    // them: the list is offered as its mail knows it, not by the owner's name for sending as it.
    let people = crate::cmd::view::search_suggestions(&s, "from:team", 9);
    assert!(people.iter().any(|p| p.address.as_deref() == Some(TEAM)) && !people.iter().any(|p| p.label == "Team (as)"), "{people:?}");
}

/// Every place outside tests that reads an account's sender addresses (both kinds), counted per
/// file (#1313). Each of these is for From, a signature, sending, the owner's own Sent copy or the
/// list itself, never for "is this the owner's own" (that is `own_addresses` / `is_own`, aliases
/// only). A new one fails here: if it asks whose an address is, use `own_addresses` / `is_own`
/// and add it to `a_send_as_address_is_never_the_owners_own_and_an_alias_is`; else count it here.
const SENDER_ADDRESS_READERS: [(&str, usize); 8] = [
    ("crates/engine/src/cmd/compose.rs", 4),
    ("crates/engine/src/cmd/senders.rs", 2),
    ("crates/engine/src/cmd/signature.rs", 2),
    // (That one is only sent as says that it isn't the owner's, whatever a calendar server says.)
    ("crates/model/src/dav_own.rs", 1),
    // (12: three of them take a JMAP server's identities in, `take_server_senders`, #2377.)
    ("crates/model/src/senders.rs", 12),
    ("crates/net/src/send.rs", 1),
    ("crates/ui-egui/src/account_setup/senders.rs", 1),
    ("crates/ui-egui/src/compose/from_list.rs", 2),
];

/// `.sender_addresses` (the list or the method) and `.sender_address(` in `text`.
fn sender_address_reads(text: &str) -> usize {
    let list = text
        .match_indices(".sender_addresses")
        .filter(|(at, m)| !text[at + m.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_'))
        .count();
    list + text.matches(".sender_address(").count()
}

fn rust_sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if !["tests", "examples", "benches", "target"].contains(&name.as_str()) {
                rust_sources(&path, out);
            }
        } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") {
            out.push(path);
        }
    }
}

#[test]
fn a_new_reader_of_sender_addresses_is_looked_at() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in ["crates", "apps"] {
        rust_sources(&root.join(dir), &mut files);
    }
    let mut found: Vec<(String, usize)> = files
        .iter()
        .filter_map(|f| {
            let n = sender_address_reads(&std::fs::read_to_string(f).ok()?);
            let name = f.strip_prefix(&root).ok()?.to_string_lossy().replace('\\', "/");
            (n > 0).then_some((name, n))
        })
        .collect();
    found.sort();
    let known: Vec<(String, usize)> = SENDER_ADDRESS_READERS.iter().map(|(f, n)| (f.to_string(), *n)).collect();
    assert_eq!(found, known, "a reader of sender addresses was added or removed: see SENDER_ADDRESS_READERS");
}

/// The owner's own copy of mail sent as a send-as address (in Sent Items or the Outbox) is still
/// the owner's for a reply and Resend (#1313): a follow-up goes to its recipients, from the address
/// it was sent as. The same message in the Inbox (a colleague's, or a spoofer's) is not.
#[test]
fn mail_the_owner_sent_as_a_send_as_address_is_still_the_owners() {
    const TEAM: &str = "team@company.example";
    // Another of the owner's accounts, copied in.
    const HOME: &str = "jorgen@home.example";
    let (mut s, id) = session();
    s.run("account.add", &json!({"email": HOME, "incoming": {"host": "imap.home.example"}, "outgoing": {"host": "smtp.home.example"}})).unwrap();
    s.run("account.setSenderAddresses", &json!({"id": id, "addresses": [{"email": SUPPORT}, {"email": TEAM, "kind": "sendAs"}]})).unwrap();
    // `copied`: the list also in Reply-To and Cc, as a list's own copy often is.
    let filed = |s: &mut Session, kind: FolderKind, copied: bool| {
        let folder = s.mailbox.folder_of_kind(id, kind).unwrap();
        let m = Message {
            account: id,
            folder,
            from: Address::new("Team", TEAM),
            to: list(&["partner@example.net"]),
            cc: list(if copied { &["colleague@example.net", TEAM, HOME] } else { &["colleague@example.net"] }),
            reply_to: if copied { list(&[TEAM]) } else { Vec::new() },
            subject: "Offer".into(),
            date: 1_791_000_000,
            body: mailcraft_model::Body { text: "Here is the offer.".into(), html: None },
            ..Default::default()
        };
        s.mailbox.add_message(m).unwrap()
    };
    for (kind, copied) in [(FolderKind::Sent, false), (FolderKind::Outbox, false), (FolderKind::Sent, true)] {
        let sent = filed(&mut s, kind, copied);
        let (from, to, _) = respond(&mut s, "mail.reply", sent);
        assert_eq!((from.as_str(), to.as_str()), (TEAM, "partner@example.net"), "{kind:?}");
        let (from, to, cc) = respond(&mut s, "mail.replyAll", sent);
        assert!(
            from == TEAM && !to.contains(TEAM) && !cc.contains(TEAM) && !cc.contains(HOME) && cc.contains("colleague@example.net"),
            "{kind:?}: {to} / {cc}"
        );
        s.run("mail.resend", &json!({"id": sent})).unwrap();
        s.compose = None;
    }
    // In the Inbox it is someone else's: answered to the list, from the account's own address.
    let inbox = filed(&mut s, FolderKind::Inbox, false);
    let (from, to, _) = respond(&mut s, "mail.reply", inbox);
    assert_eq!((from.as_str(), to.as_str()), ("", "Team <team@company.example>"));
    assert!(s.run("mail.resend", &json!({"id": inbox})).is_err());
}

/// A message from `from` to `to` (and `cc`) in the account's folder of `kind`.
fn message_in(s: &mut Session, account: Id, kind: FolderKind, from: &str, to: &[&str], cc: &[&str]) -> Id {
    let m = message(s, account, to, cc, &[]);
    let folder = s.mailbox.folder_of_kind(account, kind).unwrap();
    let m = s.mailbox.message_mut(m).unwrap();
    m.from = Address::new("", from);
    m.folder = folder;
    m.id
}

/// #2888: mail one of the owner's aliases wrote to another of them, or to the account's own
/// address, and that is in the Inbox, was taken for mail the owner sent, so the reply went to its
/// recipient (the owner) and not to its sender.
#[test]
fn mail_the_owner_wrote_to_his_own_mailbox_is_answered_to_its_sender() {
    let (mut s, id) = session();
    // From one alias to another: answered from the one it came to, to the one it came from.
    let m = message_in(&mut s, id, FolderKind::Inbox, SUPPORT, &[PRODUCT], &[]);
    assert_eq!(respond(&mut s, "mail.reply", m), (PRODUCT.into(), SUPPORT.into(), String::new()));
    let (_, to, cc) = respond(&mut s, "mail.replyAll", m);
    assert_eq!((to.as_str(), cc.as_str()), (SUPPORT, ""));
    // From an alias to the account's own address, and the other way round.
    let m = message_in(&mut s, id, FolderKind::Inbox, SUPPORT, &[OWN], &[]);
    assert_eq!(respond(&mut s, "mail.reply", m).1, SUPPORT);
    let m = message_in(&mut s, id, FolderKind::Inbox, OWN, &[SUPPORT], &[]);
    assert_eq!(respond(&mut s, "mail.reply", m).1, OWN);
    // Moved to another folder, it is no more the owner's own Sent copy than it was.
    let m = message_in(&mut s, id, FolderKind::Archive, SUPPORT, &[PRODUCT], &[]);
    assert_eq!(respond(&mut s, "mail.reply", m).1, SUPPORT);
    // The owner's own Sent copy of the same message goes to whom it was sent to (#1727, #1313).
    let m = message_in(&mut s, id, FolderKind::Sent, SUPPORT, &[PRODUCT], &[]);
    assert_eq!(respond(&mut s, "mail.reply", m), (SUPPORT.into(), PRODUCT.into(), String::new()));
    // Mail from an alias to others too is still taken for the owner's own (#797), in the Inbox.
    let m = message_in(&mut s, id, FolderKind::Inbox, SUPPORT, &[PRODUCT, "partner@example.net"], &[]);
    assert!(respond(&mut s, "mail.reply", m).1.contains("partner@example.net"));
    // Mail from outside to an alias is answered to its sender.
    let m = message_in(&mut s, id, FolderKind::Inbox, "sender@example.net", &[PRODUCT], &[]);
    assert_eq!(respond(&mut s, "mail.reply", m), (PRODUCT.into(), "sender@example.net".into(), String::new()));
}

/// Mail the owner wrote to a shared mailbox opened through the account, and that is in his own Inbox,
/// is still answered to that mailbox: the account can't send from its address, so an answer to the
/// sender would go from the owner to himself (#2888, CodeRabbit on #3310).
#[test]
fn mail_the_owner_wrote_to_his_shared_mailbox_is_answered_to_it() {
    let mut s = Session::empty();
    let id = s.run("account.add", &json!({"email": OWN, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    s.run("account.addSharedMailbox", &json!({"account": id, "address": SUPPORT})).unwrap();
    let m = message_in(&mut s, id, FolderKind::Inbox, OWN, &[SUPPORT], &[]);
    assert_eq!(respond(&mut s, "mail.reply", m), (String::new(), SUPPORT.into(), String::new()));
    // To the account's own address: to its sender, the owner, as ever.
    let m = message_in(&mut s, id, FolderKind::Inbox, OWN, &[OWN], &[]);
    assert_eq!(respond(&mut s, "mail.reply", m).1, OWN);
}
