// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What was kept for a sign-in goes to its server, for its user, and nowhere else: whichever command
//! changes the account and however its params are written, whoever changed it, and whether or not the
//! credential store lets go of an entry.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use mailcraft_engine::Session;
use mailcraft_model::sync::SyncRequest;
use mailcraft_model::{Id, Mailbox};
use serde_json::{Value, json};

use crate::secret_read_tests::settle;
use crate::{MailApp, SecretError, SecretStore, Services, StoreState, StoreTrouble};

const NOW: i64 = 1_791_993_600;
const OF_ADA: &str = "invented-of-ada";
/// As 0.19 named an IMAP account's password.
const OLD: &str = "password:team@mail.example|imap=imap.mail.example:993|smtp=smtp.mail.example:465";

/// A credential store that can be locked: it gives nothing, takes nothing and lets go of nothing.
#[derive(Clone, Default)]
struct Store {
    kept: Arc<Mutex<HashMap<String, String>>>,
    locked: Arc<AtomicBool>,
}

impl Store {
    fn shut(&self) -> bool {
        self.locked.load(Ordering::SeqCst)
    }
    fn lock(&self, locked: bool) {
        self.locked.store(locked, Ordering::SeqCst);
    }
    fn holds(&self, secret: &str) -> usize {
        self.kept.lock().unwrap().values().filter(|kept| *kept == secret).count()
    }
}

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        if self.shut() { None } else { self.kept.lock().unwrap().get(key).cloned() }
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        if self.shut() {
            return Err(SecretError::Refused);
        }
        self.kept.lock().unwrap().insert(key.into(), secret.into());
        Ok(())
    }
    fn delete(&self, key: &str) {
        if !self.shut() {
            self.kept.lock().unwrap().remove(key);
        }
    }
    fn remove(&self, key: &str) -> Result<(), SecretError> {
        if self.shut() {
            return Err(SecretError::Refused);
        }
        self.delete(key);
        Ok(())
    }
    fn state(&self) -> StoreState {
        if self.shut() { StoreState::Shut } else { StoreState::Open }
    }
    fn take_trouble(&self) -> Option<StoreTrouble> {
        self.shut().then_some(StoreTrouble::Locked)
    }
}

/// What each run went with: the server, the user and the password.
pub(crate) type Went = Arc<Mutex<Vec<(String, String, String)>>>;

pub(crate) fn start<S: SecretStore + Clone + 'static>(mailbox: Mailbox, store: &S) -> (MailApp, Went) {
    let mut a = MailApp::new(Session::at(mailbox, NOW, 0), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    a.ui.remember_sign_in = true;
    a.services.secrets = Some(Arc::new(store.clone()));
    let went = Went::default();
    let log = went.clone();
    a.services.sync = Some(Box::new(move |r: SyncRequest| {
        let host = r.account.incoming.as_ref().map(|s| s.host.clone()).unwrap_or_default();
        log.lock().unwrap().push((host, r.account.login().to_string(), r.password.to_string()));
        mpsc::channel().1
    }));
    (a, went)
}

/// An account whose servers know its owner as ada, its outgoing server signing in by itself.
pub(crate) fn account(own_outgoing: bool) -> Value {
    let mut account = json!({"email": "team@mail.example", "username": "ada", "incoming": {"host": "imap.mail.example", "port": 993},
        "outgoing": {"host": "smtp.mail.example", "port": 465}});
    if own_outgoing {
        account["outgoingOwnSignIn"] = json!(true);
        account["outgoingUsername"] = json!("relay");
    }
    account
}

pub(crate) fn mailbox(accounts: &[Value]) -> (Mailbox, Vec<Id>) {
    let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let ids = accounts.iter().map(|a| s.run("account.add", a).unwrap()["id"].as_u64().unwrap()).collect();
    (s.mailbox, ids)
}

/// A window on that account, its passwords held and remembered.
fn signed_in(own_outgoing: bool) -> (MailApp, Went, Store, Id) {
    let store = Store::default();
    let (mailbox, ids) = mailbox(&[account(own_outgoing)]);
    let (mut a, went) = start(mailbox, &store);
    let id = ids[0];
    settle(&mut a);
    a.adopt_password(id, OF_ADA.into());
    a.remember("password", id, OF_ADA);
    if own_outgoing {
        a.adopt_outgoing_password(id, "of-the-relay".into());
        a.remember("smtp", id, "of-the-relay");
    }
    (a, went, store, id)
}

/// Every password a Send/Receive of `id` would go with now, once the store has answered.
pub(crate) fn goes_with(a: &mut MailApp, went: &Went, id: Id) -> Vec<(String, String, String)> {
    let _ = a.execute("ui.sync", json!({"account": id}));
    for _ in 0..3 {
        settle(a);
    }
    std::mem::take(&mut *went.lock().unwrap())
}

#[test]
fn however_an_account_is_named_what_it_signed_in_with_is_let_go_of() {
    for id_as in [|id: Id| json!(id), |id: Id| json!(id as f64)] {
        for change in [
            json!({"incoming": {"host": "imap.other.example", "port": 993}}),
            json!({"username": "grace"}),
            json!({"email": "other@mail.example"}),
            json!({"kind": "jmap", "jmap": {"session": "https://jmap.other.example/session"}}),
        ] {
            let (mut a, went, store, id) = signed_in(false);
            let mut params = change.clone();
            params["id"] = id_as(id);
            if a.execute("account.edit", params).is_err() {
                assert!(change.get("kind").is_some(), "{change}");
                continue;
            }
            assert!(!a.passwords.contains_key(&id) && a.mail_password(id, crate::SignInFor::Owner).is_none(), "{change}");
            assert_eq!(store.holds(OF_ADA), 0, "{change}");
            assert!(goes_with(&mut a, &went, id).iter().all(|(.., password)| password != OF_ADA), "{change}");
        }
    }
}

#[test]
fn an_account_removed_by_any_spelling_of_its_id_takes_what_was_remembered_along() {
    let (mut a, _, store, id) = signed_in(true);
    a.execute("account.remove", json!({"id": id as f64})).unwrap();
    assert!(a.session.mailbox.account(id).is_none());
    assert!(store.kept.lock().unwrap().is_empty() && a.passwords.is_empty() && a.ui.remembered_keys.is_empty());
}

#[test]
fn a_calendar_servers_password_goes_when_the_server_changes_by_any_spelling() {
    let (mut a, _, _, id) = signed_in(false);
    let dav = |home: &str, id: Value| json!({"id": id, "calendarHomes": [home], "separatePassword": true});
    a.session.dav_enabled = true;
    a.execute("account.davSet", dav("https://dav.mail.example/ada/", json!(id))).unwrap();
    a.dav_passwords.insert((id, "https://dav.mail.example".into()), "of-the-calendar".into());
    a.execute("account.davSet", dav("https://dav.other.example/ada/", json!(id as f64))).unwrap();
    assert!(a.dav_passwords.is_empty());
}

#[test]
fn a_typed_password_is_the_named_accounts_or_nobodys() {
    let store = Store::default();
    let mut second = account(false);
    second["email"] = json!("second@other.example");
    second["incoming"] = json!({"host": "imap.other.example", "port": 993});
    let (mailbox, ids) = mailbox(&[account(false), second]);
    for named in [json!({}), json!({"account": null}), json!({"account": "2"}), json!({"account": 1.5}), json!({"account": 0})] {
        for typed in ["password", "smtpPassword"] {
            let (mut a, went) = start(mailbox.clone(), &store);
            settle(&mut a);
            let mut params = named.clone();
            params[typed] = json!("typed-for-somebody");
            assert!(a.execute("ui.sync", params).is_err(), "{named} {typed}");
            settle(&mut a);
            assert!(went.lock().unwrap().is_empty() && a.passwords.is_empty() && a.outgoing_passwords.is_empty(), "{named} {typed}");
        }
    }
    let (mut a, went) = start(mailbox, &store);
    settle(&mut a);
    a.execute("ui.sync", json!({"account": ids[1] as f64, "password": "typed-for-the-second"})).unwrap();
    assert_eq!(*went.lock().unwrap(), [("imap.other.example".to_string(), "ada".to_string(), "typed-for-the-second".to_string())]);
}

#[test]
fn what_an_earlier_version_remembered_stays_remembered() {
    let store = Store::default();
    store.set(OLD, OF_ADA).unwrap();
    let (mailbox, ids) = mailbox(&[account(false)]);
    // The store is locked at the first start with this version: it is read at the next.
    store.lock(true);
    let (mut a, went) = start(mailbox.clone(), &store);
    settle(&mut a);
    assert!(goes_with(&mut a, &went, ids[0]).is_empty());
    store.lock(false);
    let ui = serde_json::to_string(&a.ui).unwrap();
    let (mut b, went) = start(mailbox.clone(), &store);
    b.ui = serde_json::from_str(&ui).unwrap();
    settle(&mut b);
    assert_eq!(goes_with(&mut b, &went, ids[0]), [("imap.mail.example".to_string(), "ada".to_string(), OF_ADA.to_string())]);
    assert_eq!(store.holds(OF_ADA), 1, "moved, not copied");
    assert!(store.get(OLD).is_none() && !b.ui.remembered_keys.iter().any(|key| key == OLD));
    // And at the one after.
    let ui = serde_json::to_string(&b.ui).unwrap();
    let (mut c, went) = start(mailbox, &store);
    c.ui = serde_json::from_str(&ui).unwrap();
    settle(&mut c);
    assert_eq!(goes_with(&mut c, &went, ids[0]).len(), 1);
}

#[test]
fn what_a_locked_store_kept_for_one_user_is_not_given_to_another() {
    // Changed here, with the store locked; or by another program, in the file; each with what this
    // version or the one before it remembered.
    for (here, earlier) in [(true, false), (true, true), (false, false), (false, true)] {
        let store = Store::default();
        let (mailbox, ids) = mailbox(&[account(false)]);
        let (mut a, id) = (start(mailbox, &store).0, ids[0]);
        if earlier {
            store.set(OLD, OF_ADA).unwrap();
            store.lock(true);
        }
        settle(&mut a);
        if !earlier {
            a.adopt_password(id, OF_ADA.into());
            a.remember("password", id, OF_ADA);
        }
        store.lock(true);
        let mut mailbox = a.session.mailbox.clone();
        if here {
            a.execute("account.edit", json!({"id": id, "username": "grace"})).unwrap();
            mailbox = a.session.mailbox.clone();
        } else {
            mailbox.account_mut(id).unwrap().username = "grace".into();
        }
        store.lock(false);
        assert_eq!(store.holds(OF_ADA), 1, "the store let go of nothing");
        let next = |mailbox: Mailbox| {
            let (mut b, went) = start(mailbox, &store);
            b.ui = serde_json::from_str(&serde_json::to_string(&a.ui).unwrap()).unwrap();
            settle(&mut b);
            goes_with(&mut b, &went, id)
        };
        // At another server it is nobody's, whoever changed what.
        let mut elsewhere = mailbox.clone();
        elsewhere.account_mut(id).unwrap().incoming.as_mut().unwrap().host = "imap.other.example".into();
        assert!(next(elsewhere).iter().all(|(.., password)| password != OF_ADA), "here {here}, earlier {earlier}");
        let went = next(mailbox);
        if !here && earlier {
            // Changed by another program while what the one before it kept still waits: nothing tells,
            // and it goes where it always went.
            assert_eq!(went, [("imap.mail.example".to_string(), "grace".to_string(), OF_ADA.to_string())]);
        } else {
            assert!(went.iter().all(|(.., password)| password != OF_ADA), "here {here}, earlier {earlier}");
        }
    }
}

#[test]
fn an_old_entry_two_accounts_could_have_made_is_neithers() {
    let store = Store::default();
    store.set(OLD, OF_ADA).unwrap();
    let (mut mailbox, ids) = mailbox(&[account(false)]);
    let mut second = mailbox.account(ids[0]).unwrap().clone();
    (second.id, second.username) = (ids[0] + 1_000, "grace".into());
    mailbox.accounts.push(second);
    let (mut a, _) = start(mailbox, &store);
    a.secrets_tick();
    a.unconfirmed = false;
    a.start_secret_read(true);
    settle(&mut a);
    assert!(a.remembered("password", ids[0]).is_none() && a.remembered("password", ids[0] + 1_000).is_none());
}

#[test]
fn only_what_a_change_touches_is_forgotten() {
    // Another user at the incoming server: the outgoing one's own sign-in is as it was.
    let (mut a, _, store, id) = signed_in(true);
    a.execute("account.edit", json!({"id": id, "username": "grace"})).unwrap();
    assert!(!a.passwords.contains_key(&id) && store.holds(OF_ADA) == 0);
    assert_eq!((a.outgoing_passwords.get(&id).map(|p| p.to_string()).as_deref(), store.holds("of-the-relay")), (Some("of-the-relay"), 1));
    a.execute("edit.undo", json!({})).unwrap();
    assert!(a.outgoing_passwords.contains_key(&id) && store.holds("of-the-relay") == 1, "nor by its undo");
    // Another incoming server: its name for the outgoing one's entry is no name any more.
    let (mut a, _, store, id) = signed_in(true);
    a.execute("account.edit", json!({"id": id, "incoming": {"host": "imap.other.example", "port": 993}})).unwrap();
    assert!(a.passwords.is_empty() && store.kept.lock().unwrap().is_empty() && a.ui.remembered_keys.is_empty());
    assert_eq!(a.outgoing_passwords.get(&id).map(|p| p.to_string()).as_deref(), Some("of-the-relay"), "it is that server's still");
    // Another user at the outgoing one: that password alone.
    let (mut a, _, store, id) = signed_in(true);
    a.execute("account.edit", json!({"id": id, "outgoingUsername": "other"})).unwrap();
    assert!(!a.outgoing_passwords.contains_key(&id) && store.holds("of-the-relay") == 0);
    assert!(a.passwords.contains_key(&id) && store.holds(OF_ADA) == 1);
    // Another outgoing server: both, as the account's password is kept for its two servers.
    let (mut a, _, store, id) = signed_in(true);
    a.execute("account.edit", json!({"id": id, "outgoing": {"host": "smtp.other.example", "port": 465}})).unwrap();
    assert!(a.passwords.is_empty() && a.outgoing_passwords.is_empty() && store.kept.lock().unwrap().is_empty());
}

/// What was typed after a change goes with its undo, and what the store once didn't let go of goes
/// with the next change, or with the account.
#[test]
fn nothing_an_account_ever_kept_stays_after_it_is_changed_or_removed() {
    for change in [json!({"username": "grace"}), json!({"incoming": {"host": "imap.other.example", "port": 993}})] {
        for end in ["edit.undo", "account.remove"] {
            for locked in [false, true] {
                let (mut a, _, store, id) = signed_in(true);
                store.lock(locked);
                let mut params = change.clone();
                params["id"] = json!(id);
                a.execute("account.edit", params).unwrap();
                store.lock(false);
                a.adopt_password(id, "of-the-later".into());
                a.remember("password", id, "of-the-later");
                assert_eq!(store.holds(OF_ADA), usize::from(locked));
                a.execute(end, if end == "edit.undo" { json!({}) } else { json!({"id": id}) }).unwrap();
                assert_eq!(store.holds("of-the-later"), 0, "{change} {end} {locked}");
                if end == "account.remove" {
                    assert!(store.kept.lock().unwrap().is_empty() && a.ui.remembered_keys.is_empty(), "{change} {locked}");
                }
            }
        }
    }
    // Another account's of the same address stays, under this version's name or the one before's.
    let (mut a, _, store, id) = signed_in(false);
    let mut other = a.session.mailbox.account(id).unwrap().clone();
    let second = id + 1_000;
    (other.id, other.incoming.as_mut().unwrap().host) = (second, "imap.second.example".into());
    a.session.mailbox.accounts.push(other);
    a.remember("refresh", second, "of-the-second");
    let old = mailcraft_host::secrets::secret_key("password", a.session.mailbox.account(second).unwrap());
    store.set(&old, "of-the-second-once").unwrap();
    a.ui.remembered_keys.push(old);
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert_eq!((store.holds(OF_ADA), store.holds("of-the-second"), store.holds("of-the-second-once")), (0, 1, 1));
    // Nor does an account whose adding is undone leave its own.
    let store = Store::default();
    let (mut a, _) = start(Mailbox::with_local_account("", ""), &store);
    settle(&mut a);
    let id = a.execute("account.add", account(false)).unwrap()["id"].as_u64().unwrap();
    a.remember("password", id, OF_ADA);
    a.execute("edit.undo", json!({})).unwrap();
    assert!(a.session.mailbox.account(id).is_none() && store.kept.lock().unwrap().is_empty());
}

/// A file's account with the address of the owner's own, at other servers: whatever is done with it,
/// confirmed or not, the owner's sign-ins stay, in the store and among the noted names.
#[test]
fn an_account_in_a_file_takes_none_of_the_owners_sign_ins_along() {
    let owners = [
        "refresh:team@mail.example|graph",
        "password:team@mail.example|imap=imap.own.example:993|smtp=smtp.own.example:465|user=ada",
        "password:team@mail.example|imap=imap.own.example:993|smtp=smtp.own.example:465",
        "smtp:team@mail.example|imap=imap.own.example:993|smtp=smtp.own.example:465|user=relay",
        "dav-password:team@mail.example|dav=https://dav.own.example|user=ada|pin=",
    ];
    let mut lost = Vec::new();
    for confirmed in [false, true] {
        for change in ["server", "user", "undone", "removed", "add undone"] {
            let store = Store::default();
            let (mut a, _) = start(Mailbox::with_local_account("", ""), &store);
            settle(&mut a);
            for name in owners {
                store.set(name, name).unwrap();
                a.ui.remembered_keys.push(name.into());
            }
            let mut other = account(false);
            other["email"] = json!("other@elsewhere.example");
            let accounts = if change == "add undone" { vec![other] } else { vec![other, account(true)] };
            let (file, ids) = mailbox(&accounts);
            a.session.replace_mailbox(file, Some("/nowhere/a-file.mailcraft".into()));
            a.judge_mailbox();
            assert!(a.unconfirmed);
            if confirmed {
                a.confirm_servers().unwrap();
            }
            let id = ids.last().copied().unwrap();
            let mut run = |command: &str, params: Value| drop(a.execute(command, params).unwrap());
            match change {
                "server" => run("account.edit", json!({"id": id, "incoming": {"host": "imap.other.example", "port": 993}})),
                "user" => run("account.edit", json!({"id": id, "username": "grace"})),
                "undone" => {
                    run("account.edit", json!({"id": id, "username": "grace"}));
                    run("edit.undo", json!({}));
                }
                "removed" => run("account.remove", json!({"id": id})),
                _ => {
                    run("account.add", account(true));
                    run("edit.undo", json!({}));
                }
            }
            if !owners.iter().all(|name| store.holds(name) == 1 && a.ui.remembered_keys.iter().any(|key| key == name)) {
                lost.push((change, confirmed));
            }
        }
    }
    assert!(lost.is_empty(), "the owner's sign-ins went: {lost:?}");
}

#[test]
fn a_user_name_as_long_as_a_file_likes_is_no_name_to_keep_a_secret_by() {
    let store = Store::default();
    let (mut mailbox, ids) = mailbox(&[account(false)]);
    mailbox.account_mut(ids[0]).unwrap().username = "a".repeat(1_000_000);
    let (mut a, _) = start(mailbox, &store);
    settle(&mut a);
    a.remember("password", ids[0], OF_ADA);
    assert!(store.kept.lock().unwrap().is_empty() && serde_json::to_string(&a.ui).unwrap().len() < 100_000);
    // Nor is what the version before kept moved there: it stays where it is.
    store.set(OLD, OF_ADA).unwrap();
    a.start_secret_read(false);
    settle(&mut a);
    assert_eq!(a.remembered("password", ids[0]).as_deref(), Some(OF_ADA));
    assert!(store.kept.lock().unwrap().keys().eq([OLD]) && serde_json::to_string(&a.ui).unwrap().len() < 100_000);
}

#[test]
fn the_case_of_an_address_is_no_other_user_and_that_of_a_name_is() {
    for (first, then, stays) in [("team@mail.example", "Team@Mail.example", true), ("ada", "Ada", false)] {
        let (mut a, _, store, id) = signed_in(false);
        a.execute("account.edit", json!({"id": id, "username": first})).unwrap();
        a.adopt_password(id, "of-the-first".into());
        a.remember("password", id, "of-the-first");
        a.execute("account.edit", json!({"id": id, "username": then})).unwrap();
        assert_eq!((a.passwords.contains_key(&id), store.holds("of-the-first")), (stays, usize::from(stays)), "{then}");
    }
}

#[test]
fn a_files_confirmation_is_for_the_user_its_servers_are_given_too() {
    let of = |username: &str| {
        let mut account = account(false);
        account["username"] = json!(username);
        crate::unconfirmed::fingerprint(&mailbox(&[account]).0)
    };
    assert_ne!(of("ada"), of("grace"));
    assert_eq!(of(""), of("Team@mail.example"), "its own address, said or not");
}
