// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #1556: an account that has to be signed in again. One mark for every kind of account
//! (`Account::sign_in_needed`), noted by the host's side of a run, kept in the mailbox file,
//! said by `account.list`, and left alone by Undo.

use std::path::PathBuf;

use mailcraft_model::Id;
use serde_json::{Value, json};

use super::account::{note_sign_in_needed, sign_in_identity, signer};
use crate::Session;

fn add(s: &mut Session, params: Value) -> Id {
    s.run("account.add", &params).unwrap()["id"].as_u64().unwrap()
}

fn listed(s: &mut Session, id: Id) -> Value {
    let list = s.run("account.list", &json!({})).unwrap();
    list["accounts"].as_array().unwrap().iter().find(|a| a["id"] == json!(id)).unwrap()["signInNeeded"].clone()
}

fn needed(s: &Session, id: Id) -> bool {
    s.mailbox.account(id).unwrap().sign_in_needed
}

/// Every kind of account with a server takes the one mark; a change is said once, and a mark
/// that is there already changes nothing (a round by itself turned down again).
#[test]
fn every_kind_of_account_with_a_server_takes_the_one_mark() {
    let mut s = Session::empty();
    let imap = add(&mut s, json!({"email": "imap@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}}));
    let google = add(
        &mut s,
        json!({"email": "ada@example.org", "auth": "oauth2", "provider": "google", "incoming": {"host": "imap.gmail.com"}, "outgoing": {"host": "smtp.gmail.com"}}),
    );
    let microsoft = add(&mut s, json!({"email": "bo@example.org", "kind": "microsoft"}));
    let exchange = add(&mut s, json!({"email": "cy@example.org", "kind": "exchange", "ews": {"url": "https://mail.example.org/EWS/Exchange.asmx"}}));
    let undo = s.undo_label();
    for id in [imap, google, microsoft, exchange] {
        assert_eq!(listed(&mut s, id), json!(false));
        s.dirty = false;
        assert!(note_sign_in_needed(&mut s, id, true));
        assert!(needed(&s, id) && s.dirty, "the file is to keep it");
        assert_eq!(listed(&mut s, id), json!(true));
        s.dirty = false;
        assert!(!note_sign_in_needed(&mut s, id, true));
        assert!(!s.dirty);
    }
    assert_eq!(s.mailbox.needing_sign_in().iter().map(|a| a.id).collect::<Vec<_>>(), [imap, google, microsoft, exchange]);
    // A sign-in that went through takes it away, and only that account's.
    assert!(note_sign_in_needed(&mut s, google, false));
    assert!(!needed(&s, google) && needed(&s, imap));
    assert!(!note_sign_in_needed(&mut s, google, false));
    // It is no step to undo.
    assert_eq!(s.undo_label(), undo);
}

/// An account on this computer alone has no sign-in to need; a shared mailbox's is its owner's,
/// whose sign-in reads it; an account that isn't there is nothing.
#[test]
fn a_shared_mailbox_marks_its_owner_and_a_local_account_never_is() {
    let mut s = Session::empty();
    let owner = add(&mut s, json!({"email": "noor@example.org", "kind": "microsoft"}));
    let shared = s.run("account.addSharedMailbox", &json!({"account": owner, "address": "team@example.org"})).unwrap()["id"].as_u64().unwrap();
    assert!(note_sign_in_needed(&mut s, shared, true));
    assert!(needed(&s, owner) && !needed(&s, shared));
    assert!(note_sign_in_needed(&mut s, shared, false));
    assert!(!needed(&s, owner));
    let local = add(&mut s, json!({"email": "here@example.org"}));
    assert!(!note_sign_in_needed(&mut s, local, true));
    assert!(!needed(&s, local));
    assert!(!note_sign_in_needed(&mut s, 999_999, true));
}

/// Undo and Redo of what the owner did leave the mark as it is now: it is the server's word.
#[test]
fn undo_and_redo_leave_the_mark_as_it_is_now() {
    let mut s = Session::empty();
    let id = add(&mut s, json!({"email": "imap@example.org", "incoming": {"host": "imap.example.org"}}));
    let was = s.mailbox.account(id).unwrap().name.clone();
    s.run("account.edit", &json!({"id": id, "name": "Work"})).unwrap();
    note_sign_in_needed(&mut s, id, true);
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(s.mailbox.account(id).unwrap().name, was);
    assert!(needed(&s, id));
    note_sign_in_needed(&mut s, id, false);
    s.run("edit.redo", &json!({})).unwrap();
    assert_eq!(s.mailbox.account(id).unwrap().name, "Work");
    assert!(!needed(&s, id));
}

/// An account that an Undo took away and a Redo brings back keeps the mark it had when it went:
/// nothing signed it in meanwhile.
#[test]
fn an_account_brought_back_keeps_its_mark() {
    let mut s = Session::empty();
    let id = add(&mut s, json!({"email": "imap@example.org", "incoming": {"host": "imap.example.org"}}));
    note_sign_in_needed(&mut s, id, true);
    s.run("edit.undo", &json!({})).unwrap();
    assert!(s.mailbox.account(id).is_none());
    s.run("edit.redo", &json!({})).unwrap();
    assert!(needed(&s, id));
    assert_eq!(listed(&mut s, id), json!(true));
}

/// An account that no longer has a server, by an edit or by undoing the edit that gave it one,
/// has nothing to sign in to: it isn't marked. Undoing the edit that took its server away gives
/// the mark back with the server.
#[test]
fn an_account_left_without_a_server_loses_the_mark() {
    let mut s = Session::empty();
    let id = add(&mut s, json!({"email": "imap@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}}));
    note_sign_in_needed(&mut s, id, true);
    s.run("account.edit", &json!({"id": id, "incoming": null, "outgoing": null})).unwrap();
    assert_eq!(s.mailbox.account(id).unwrap().kind, mailcraft_model::AccountKind::Local);
    assert!(!needed(&s, id));
    assert_eq!(listed(&mut s, id), json!(false));
    // Given a server, turned down, and the edit undone: it is the local account it was.
    let local = add(&mut s, json!({"email": "here@example.org"}));
    s.run("account.edit", &json!({"id": local, "incoming": {"host": "imap.example.org"}})).unwrap();
    note_sign_in_needed(&mut s, local, true);
    assert!(needed(&s, local));
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(s.mailbox.account(local).unwrap().kind, mailcraft_model::AccountKind::Local);
    assert!(!needed(&s, local));
    // An account marked, made one with no server, and the edit undone: its server is back, and the
    // mark with it (nothing signed it in meanwhile).
    let back = add(&mut s, json!({"email": "back@example.org", "incoming": {"host": "imap.example.org"}}));
    note_sign_in_needed(&mut s, back, true);
    s.run("account.edit", &json!({"id": back, "incoming": null})).unwrap();
    assert!(!needed(&s, back));
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(s.mailbox.account(back).unwrap().kind, mailcraft_model::AccountKind::Imap);
    assert!(needed(&s, back));
    assert_eq!(listed(&mut s, back), json!(true));
    // (An edit that keeps the server keeps the mark, as undoing one does: [`undo_and_redo_leave_the_mark_as_it_is_now`].)
    let kept = add(&mut s, json!({"email": "kept@example.org", "incoming": {"host": "imap.example.org"}}));
    note_sign_in_needed(&mut s, kept, true);
    s.run("account.edit", &json!({"id": kept, "outgoing": {"host": "smtp.example.org"}})).unwrap();
    assert!(needed(&s, kept));
}

/// Undo copies the mark it finds now only onto the same sign-in: an account edited to another
/// address and signed in there, then undone, gets its old address back with the mark that address
/// had, not the other's clear one (#1556 review).
#[test]
fn undo_keeps_the_mark_of_the_sign_in_it_gives_back() {
    let mut s = Session::empty();
    let id = add(&mut s, json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}}));
    note_sign_in_needed(&mut s, id, true);
    s.run("account.edit", &json!({"id": id, "email": "bo@example.org"})).unwrap();
    note_sign_in_needed(&mut s, id, false);
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(s.mailbox.account(id).unwrap().email, "ada@example.org");
    assert!(needed(&s, id), "ada's sign-in was never let in");
    // And the other way: the old address clear, the new one turned down, undone: clear again.
    note_sign_in_needed(&mut s, id, false);
    s.run("account.edit", &json!({"id": id, "incoming": {"host": "mail.example.org"}})).unwrap();
    note_sign_in_needed(&mut s, id, true);
    s.run("edit.undo", &json!({})).unwrap();
    assert!(!needed(&s, id), "the server it signs in to again said nothing against it");
}

/// However many steps lie between: what the server last said of a sign-in is what an undo or a redo
/// that gives that sign-in back says, not what the step was made with.
#[test]
fn the_last_word_on_a_sign_in_outlives_several_undos() {
    for refused_first in [true, false] {
        let mut s = Session::empty();
        let id = add(&mut s, json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}}));
        note_sign_in_needed(&mut s, id, refused_first);
        s.run("account.edit", &json!({"id": id, "email": "bo@example.org"})).unwrap();
        note_sign_in_needed(&mut s, id, refused_first);
        s.run("account.edit", &json!({"id": id, "email": "ada@example.org"})).unwrap();
        // The server's newest word on ada; bo's stays what it was.
        note_sign_in_needed(&mut s, id, !refused_first);
        for (command, email, want) in [
            ("edit.undo", "bo@example.org", refused_first),
            ("edit.undo", "ada@example.org", !refused_first),
            ("edit.redo", "bo@example.org", refused_first),
            ("edit.redo", "ada@example.org", !refused_first),
        ] {
            s.run(command, &json!({})).unwrap();
            assert_eq!(s.mailbox.account(id).unwrap().email, email);
            assert_eq!(needed(&s, id), want, "{command} to {email}, refused first: {refused_first}");
        }
    }
}

/// Who an account signs in as changes with its address and user name (what a run found of a sign-in
/// counts only while it is the same). A shared mailbox's run is its owner's sign-in.
#[test]
fn an_address_or_user_name_is_part_of_the_sign_in() {
    let mut s = Session::empty();
    let id = add(&mut s, json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}}));
    let then = signer(&s.mailbox, id).unwrap();
    assert!(!then.is_empty());
    s.run("account.edit", &json!({"id": id, "email": "bo@example.org"})).unwrap();
    let now = signer(&s.mailbox, id).unwrap();
    assert_ne!(now, then);
    s.run("account.edit", &json!({"id": id, "username": "bo-login"})).unwrap();
    assert_ne!(signer(&s.mailbox, id).unwrap(), now);
    // Case and spaces in the address are no other sign-in.
    let same = signer(&s.mailbox, id).unwrap();
    s.run("account.edit", &json!({"id": id, "email": " BO@example.org "})).unwrap();
    assert_eq!(signer(&s.mailbox, id).unwrap(), same);
    // A shared mailbox's signer is its owner's.
    let owner = add(&mut s, json!({"email": "cy@example.org", "kind": "microsoft"}));
    let shared = s.run("account.addSharedMailbox", &json!({"account": owner, "address": "team@example.org"})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(signer(&s.mailbox, shared), signer(&s.mailbox, owner));
    assert_eq!(signer(&s.mailbox, 9_999), None);
}

/// Both servers whole (another port or another encryption is another server) and the outgoing user
/// name are part of the sign-in, and so are the settings of an identity provider and whether a JMAP
/// secret is a bearer token: a run refused by what the account had before an edit says nothing of
/// what it has now.
#[test]
fn the_servers_and_the_providers_settings_are_part_of_the_sign_in() {
    let mut s = Session::empty();
    let id = add(&mut s, json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}}));
    let mut left_out = Vec::new();
    let mut other = |s: &mut Session, what: &'static str, edit: &dyn Fn(&mut mailcraft_model::Account)| {
        let then = signer(&s.mailbox, id).unwrap();
        edit(s.mailbox.account_mut(id).unwrap());
        if signer(&s.mailbox, id).unwrap() == then {
            left_out.push(what);
        }
    };
    other(&mut s, "incoming port", &|a| a.incoming.as_mut().unwrap().port = 1993);
    other(&mut s, "incoming encryption", &|a| a.incoming.as_mut().unwrap().security = mailcraft_model::Security::StartTls);
    other(&mut s, "outgoing server", &|a| a.outgoing.as_mut().unwrap().host = "mail.example.org".into());
    other(&mut s, "outgoing port", &|a| a.outgoing.as_mut().unwrap().port = 1587);
    other(&mut s, "outgoing encryption", &|a| a.outgoing.as_mut().unwrap().security = mailcraft_model::Security::StartTls);
    other(&mut s, "no sign-in at the outgoing server", &|a| a.outgoing_without_sign_in = true);
    other(&mut s, "its own sign-in", &|a| (a.outgoing_without_sign_in, a.outgoing_own_sign_in) = (false, true));
    other(&mut s, "its user name", &|a| a.outgoing_username = "relay".into());
    other(&mut s, "its user name's case", &|a| a.outgoing_username = "Relay".into());
    other(&mut s, "a sign-in on a page", &|a| {
        a.oauth = Some(mailcraft_model::OAuth { provider: mailcraft_model::OAuthProvider::Custom, client_id: "one".into(), ..Default::default() });
    });
    other(&mut s, "the application", &|a| a.oauth.as_mut().unwrap().client_id = "two".into());
    other(&mut s, "the provider's address", &|a| a.oauth.as_mut().unwrap().issuer = "https://id.example.org".into());
    other(&mut s, "how the mail servers are given the token", &|a| a.oauth.as_mut().unwrap().mechanism = mailcraft_model::SaslChoice::XOAuth2);
    other(&mut s, "what the tokens are for", &|a| a.oauth.as_mut().unwrap().scopes = "mail".into());
    other(&mut s, "of the usual, what they are for", &|a| a.oauth.as_mut().unwrap().base_scopes = Some("openid".into()));
    other(&mut s, "a client secret", &|a| a.oauth.as_mut().unwrap().has_secret = true);
    other(&mut s, "how it is sent", &|a| a.oauth.as_mut().unwrap().client_auth = mailcraft_model::ClientAuth::Post);
    assert!(left_out.is_empty(), "{left_out:?}");
    // Case and spaces are no other server.
    let then = signer(&s.mailbox, id).unwrap();
    s.mailbox.account_mut(id).unwrap().outgoing.as_mut().unwrap().host = " MAIL.example.org".into();
    assert_eq!(signer(&s.mailbox, id).unwrap(), then);
    let jmap = add(&mut s, json!({"email": "cy@example.org", "kind": "jmap", "jmap": {"session": "https://jmap.example.org/session"}}));
    let then = signer(&s.mailbox, jmap).unwrap();
    s.run("account.edit", &json!({"id": jmap, "jmap": {"bearer": true}})).unwrap();
    assert_ne!(signer(&s.mailbox, jmap).unwrap(), then, "a password and a bearer token");
}

/// An Exchange or a Zimbra server is another one with another address, user name or trusted
/// certificate; what a run learns of it, and how the account looks here, are no part of the sign-in.
#[test]
fn an_exchange_or_zimbra_server_is_part_of_the_sign_in() {
    type Change = fn(&mut mailcraft_model::Account);
    let changes: [(&str, bool, Change); 10] = [
        ("Exchange address", true, |a| a.ews.as_mut().unwrap().url = "https://other.example.org/EWS/Exchange.asmx".into()),
        ("Exchange user name", true, |a| a.ews.as_mut().unwrap().username = "EXAMPLE\\ada".into()),
        ("Exchange certificate", true, |a| a.ews.as_mut().unwrap().trusted = "ab".repeat(32)),
        ("Exchange folder state", false, |a| a.ews.as_mut().unwrap().hierarchy = "later".into()),
        ("Zimbra address", true, |a| a.zimbra.as_mut().unwrap().url = "https://other.example.org".into()),
        ("Zimbra user name", true, |a| a.zimbra.as_mut().unwrap().username = "ada".into()),
        ("Zimbra certificate", true, |a| a.zimbra.as_mut().unwrap().trusted = "ab".repeat(32)),
        ("Zimbra state", false, |a| a.zimbra.as_mut().unwrap().token = "later".into()),
        ("GNOME's account", true, |a| a.goa = Some(mailcraft_model::GoaAccount { id: "1".into(), provider: "imap_smtp".into() })),
        ("its name and signature", false, |a| (a.name, a.signature) = ("Work".into(), "Mine".into())),
    ];
    let mut wrong = Vec::new();
    for (what, other, change) in changes {
        let mut a = mailcraft_model::Account {
            email: "ada@example.org".into(),
            ews: Some(mailcraft_model::EwsServer { url: "https://exchange.example.org/EWS/Exchange.asmx".into(), ..Default::default() }),
            zimbra: Some(mailcraft_model::ZimbraServer { url: "https://mail.example.org".into(), ..Default::default() }),
            ..Default::default()
        };
        let then = sign_in_identity(&a);
        change(&mut a);
        if (sign_in_identity(&a) != then) != other {
            wrong.push(what);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The mark is kept in the file: a restart still says it, and a file from before there was one
/// opens with none; a clear one isn't written.
#[test]
fn the_mark_is_kept_in_the_mailbox_file() {
    let dir = Temp(std::env::temp_dir().join(format!("mailcraft-1556-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let path = dir.0.join("mailbox.mailcraft");
    let mut s = Session::empty();
    let (a, b) = (
        add(&mut s, json!({"email": "a@example.org", "incoming": {"host": "imap.example.org"}})),
        add(&mut s, json!({"email": "b@example.org", "incoming": {"host": "imap.example.org"}})),
    );
    note_sign_in_needed(&mut s, b, true);
    crate::store::save(&path, &s.mailbox).unwrap();
    let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
    assert_eq!(text.matches(r#""signInNeeded":true"#).count(), 1, "{text}");
    let opened = crate::store::open(&path).unwrap().mailbox;
    assert!(!opened.account(a).unwrap().sign_in_needed && opened.account(b).unwrap().sign_in_needed);
    // Cleared, it opens cleared.
    note_sign_in_needed(&mut s, b, false);
    crate::store::save(&path, &s.mailbox).unwrap();
    assert!(crate::store::open(&path).unwrap().mailbox.needing_sign_in().is_empty());
    // A file from before there was one says nothing, which is none.
    let before: mailcraft_model::Account = serde_json::from_str(r#"{"id": 7, "email": "c@example.org", "kind": "imap"}"#).unwrap();
    assert!(!before.sign_in_needed);
    assert!(!serde_json::to_string(&before).unwrap().contains("signInNeeded"));
}
