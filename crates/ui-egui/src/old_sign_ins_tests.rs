// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What 0.19 remembered is found by this version, whatever the store does at the first start and
//! whatever mailbox that start is with; it is never taken for a newer one, nor for another user's.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use mailcraft_model::{Id, Mailbox};
use serde_json::{Value, json};

use crate::password_user_tests::{account, goes_with, mailbox, start};
use crate::secret_read_tests::settle;
use crate::{MailApp, SecretError, SecretStore, StoreState, StoreTrouble, UiState};

const OF_ADA: &str = "invented-of-ada";
/// As 0.19 named an IMAP account's password.
const OLD: &str = "password:team@mail.example|imap=imap.mail.example:993|smtp=smtp.mail.example:465";

/// What a store does with what is asked of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Does {
    #[default]
    Works,
    /// Finds nothing and says that it is open.
    AnswersNone,
    /// Its state says nothing of it, as on macOS and Windows: the read fails.
    FailsToRead,
    Shut,
    /// Shut when it is first asked, and opened by that.
    OpensWhenAsked,
    /// What isn't found may be in the part that is shut.
    PartlyShut,
    RefusesWrites,
    RefusesDeletes,
    /// The next write is done after the one that comes while it is under way.
    WritesLate,
}

#[derive(Clone, Default)]
struct Store {
    kept: Arc<Mutex<BTreeMap<String, String>>>,
    does: Arc<Mutex<Does>>,
}

impl Store {
    fn of(kept: &[(&str, &str)]) -> Self {
        let store = Store::default();
        *store.kept.lock().unwrap() = kept.iter().map(|(key, secret)| (key.to_string(), secret.to_string())).collect();
        store
    }
    fn now(&self, does: Does) {
        *self.does.lock().unwrap() = does;
    }
    fn does(&self) -> Does {
        *self.does.lock().unwrap()
    }
    fn secrets(&self) -> Vec<String> {
        self.kept.lock().unwrap().values().cloned().collect()
    }
}

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        self.read(key).ok().flatten()
    }
    fn read(&self, key: &str) -> Result<Option<String>, SecretError> {
        match self.does() {
            Does::AnswersNone | Does::Shut => Ok(None),
            Does::FailsToRead => Err(SecretError::Refused),
            Does::OpensWhenAsked => {
                self.now(Does::Works);
                Ok(None)
            }
            _ => Ok(self.kept.lock().unwrap().get(key).cloned()),
        }
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        if matches!(self.does(), Does::FailsToRead | Does::Shut | Does::RefusesWrites) {
            return Err(SecretError::Refused);
        }
        if self.does() == Does::WritesLate {
            self.now(Does::Works);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !self.kept.lock().unwrap().contains_key(key) && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        self.kept.lock().unwrap().insert(key.into(), secret.into());
        Ok(())
    }
    fn delete(&self, key: &str) {
        let _ = self.remove(key);
    }
    fn remove(&self, key: &str) -> Result<(), SecretError> {
        if matches!(self.does(), Does::FailsToRead | Does::Shut | Does::RefusesDeletes) {
            return Err(SecretError::Refused);
        }
        self.kept.lock().unwrap().remove(key);
        Ok(())
    }
    fn state(&self) -> StoreState {
        match self.does() {
            Does::Shut => StoreState::Shut,
            Does::PartlyShut => StoreState::PartlyShut,
            _ => StoreState::Open,
        }
    }
    fn take_trouble(&self) -> Option<StoreTrouble> {
        matches!(self.does(), Does::FailsToRead | Does::Shut).then_some(StoreTrouble::Locked)
    }
}

/// The next start, with the settings the last one left.
fn again(before: &MailApp, mailbox: Mailbox, store: &Store) -> (MailApp, crate::password_user_tests::Went) {
    let (mut a, went) = start(mailbox, store);
    a.ui = serde_json::from_str::<UiState>(&serde_json::to_string(&before.ui).unwrap()).unwrap();
    (a, went)
}

fn with(a: &mut MailApp, went: &crate::password_user_tests::Went, id: Id) -> Vec<String> {
    goes_with(a, went, id).into_iter().map(|(.., password)| password).collect()
}

fn ada() -> (Mailbox, Id) {
    let (mailbox, ids) = mailbox(&[account(false)]);
    (mailbox, ids[0])
}

#[test]
fn whatever_the_store_does_at_the_first_start_the_next_finds_what_was_remembered() {
    for (does, at_once) in [
        (Does::Works, true),
        (Does::AnswersNone, false),
        (Does::FailsToRead, false),
        (Does::Shut, false),
        (Does::OpensWhenAsked, true),
        (Does::PartlyShut, true),
        (Does::RefusesWrites, true),
        (Does::RefusesDeletes, true),
    ] {
        let store = Store::of(&[(OLD, OF_ADA)]);
        let (mailbox, id) = ada();
        store.now(does);
        let (mut a, went) = start(mailbox.clone(), &store);
        settle(&mut a);
        assert_eq!(with(&mut a, &went, id).contains(&OF_ADA.to_string()), at_once, "{does:?}");
        assert!(store.secrets().contains(&OF_ADA.to_string()), "{does:?}: nothing is lost");
        // In the same run too, once the store answers and the owner asks again.
        store.now(Does::Works);
        a.start_secret_read(false);
        settle(&mut a);
        assert_eq!(a.remembered("password", id).as_deref(), Some(OF_ADA), "{does:?}");
        let (mut b, went) = again(&a, mailbox, &store);
        settle(&mut b);
        assert_eq!(with(&mut b, &went, id), [OF_ADA], "{does:?}");
    }
}

#[test]
fn whatever_mailbox_the_first_start_is_with_the_owners_own_finds_what_was_remembered() {
    let (other, _) = {
        let mut other = account(false);
        other["email"] = json!("other@elsewhere.example");
        mailbox(&[other])
    };
    let sample = mailcraft_engine::sample::mailbox(1_791_993_600, 0);
    for first in [Mailbox::default(), Mailbox::with_local_account("", ""), sample, other] {
        let store = Store::of(&[(OLD, OF_ADA)]);
        let (mut a, _) = start(first, &store);
        settle(&mut a);
        let (mailbox, id) = ada();
        let (mut b, went) = again(&a, mailbox, &store);
        settle(&mut b);
        assert_eq!(with(&mut b, &went, id), [OF_ADA]);
    }
}

/// A store as 0.19 left it: none of it is lost, and the next version finds it again.
#[test]
fn everything_an_earlier_version_remembered_is_still_there() {
    let servers = json!({"incoming": {"host": "imap.mail.example", "port": 993}, "outgoing": {"host": "smtp.mail.example", "port": 465}});
    let of = |email: &str, more: Value| {
        let mut account = servers.clone();
        account["email"] = json!(email);
        account.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        account
    };
    let custom = json!({"auth": "oauth2", "provider": "custom", "clientId": "mailcraft", "issuer": "https://id.mail.example",
        "authorizeUrl": "https://id.mail.example/auth", "tokenUrl": "https://id.mail.example/token", "hasSecret": true});
    let (mut mailbox, ids) = mailbox(&[
        account(true),
        of("signed@mail.example", json!({"auth": "oauth2", "provider": "google"})),
        of("own@mail.example", custom),
        json!({"email": "graph@mail.example", "kind": "microsoft"}),
    ]);
    mailbox.account_mut(ids[0]).unwrap().dav = Some(mailcraft_model::DavServer {
        calendar_homes: vec!["https://dav.mail.example/ada/".into()],
        separate_password: true,
        ..Default::default()
    });
    let named = |kind: &str, n: usize| mailcraft_host::secrets::secret_key(kind, mailbox.account(ids[n]).unwrap());
    let dav = MailApp::dav_secret_key(mailbox.account(ids[0]).unwrap(), "https://dav.mail.example").unwrap();
    let names = [
        named("password", 0),
        named("smtp", 0),
        named("refresh", 1),
        named("refresh", 2),
        named(mailcraft_host::secrets::OAUTH_CLIENT, 2),
        named("refresh", 3),
        dav.clone(),
    ];
    assert_eq!(names[0], OLD);
    let kept: Vec<(&str, String)> = names.iter().enumerate().map(|(n, name)| (name.as_str(), format!("invented-{n}"))).collect();
    let store = Store::of(&kept.iter().map(|(name, secret)| (*name, secret.as_str())).collect::<Vec<_>>());
    let before = store.secrets().into_iter().collect::<std::collections::BTreeSet<_>>();
    let (mut a, _) = start(mailbox.clone(), &store);
    a.ui.remembered_keys = names.to_vec();
    for _ in 0..2 {
        settle(&mut a);
        for (n, (kind, account)) in
            [("password", 0), ("smtp", 0), ("refresh", 1), ("refresh", 2), (mailcraft_host::secrets::OAUTH_CLIENT, 2), ("refresh", 3)]
                .iter()
                .enumerate()
        {
            assert_eq!(a.remembered(kind, ids[*account]).as_deref(), Some(format!("invented-{n}").as_str()), "{kind} of {account}");
        }
        assert_eq!(store.kept.lock().unwrap().get(&dav).map(String::as_str), Some("invented-6"));
        assert_eq!(store.secrets().into_iter().collect::<std::collections::BTreeSet<_>>(), before);
        assert_eq!(store.secrets().len(), names.len(), "moved, not copied");
        // (Every one is noted under the name it has now, and no other.)
        assert!(a.ui.remembered_keys.iter().filter(|key| **key != dav).all(|key| store.kept.lock().unwrap().contains_key(key)));
        a = again(&a, mailbox.clone(), &store).0;
    }
}

#[test]
fn a_newer_secret_is_never_written_over_by_an_older_one() {
    // There already (after a stay on the earlier version); typed while the store didn't answer; and
    // typed while it was being read; and there, in a store that opens between two questions.
    for when in ["before", "shut", "reading", "opens"] {
        let store = Store::of(&[(OLD, OF_ADA)]);
        let (mailbox, id) = ada();
        let (mut a, _) = start(mailbox.clone(), &store);
        let key = MailApp::secret_key("password", a.session.mailbox.account(id).unwrap());
        match when {
            "before" => store.set(&key, "newer").unwrap(),
            "opens" => {
                store.set(&key, "newer").unwrap();
                store.now(Does::OpensWhenAsked);
            }
            "shut" => {
                store.now(Does::Shut);
                settle(&mut a);
                store.now(Does::Works);
                a.remember("password", id, "newer");
            }
            _ => {
                store.now(Does::WritesLate);
                a.start_secret_read(false);
                // (Until the older one is being written.)
                while store.does() == Does::WritesLate {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                a.remember("password", id, "newer");
            }
        }
        settle(&mut a);
        a.start_secret_read(false);
        settle(&mut a);
        assert_eq!(a.remembered("password", id).as_deref(), Some("newer"), "{when}");
        assert_eq!(store.kept.lock().unwrap().get(&key).map(String::as_str), Some("newer"), "{when}");
        let (mut b, _) = again(&a, mailbox, &store);
        settle(&mut b);
        assert_eq!(b.remembered("password", id).as_deref(), Some("newer"), "{when}");
    }
}

/// The store lets go of nothing, so what 0.19 kept stays in it: it is used for nobody once the
/// account was another, or gone, or remembering was off.
#[test]
fn what_the_store_did_not_let_go_of_is_used_for_nobody_afterwards() {
    for first in [Does::Shut, Does::FailsToRead, Does::RefusesDeletes] {
        for change in ["user", "server", "removed", "off"] {
            let store = Store::of(&[(OLD, OF_ADA)]);
            let (mailbox, id) = ada();
            store.now(first);
            let (mut a, _) = start(mailbox, &store);
            settle(&mut a);
            match change {
                "user" => drop(a.execute("account.edit", json!({"id": id, "username": "grace"})).unwrap()),
                "server" => {
                    for host in ["imap.other.example", "imap.mail.example"] {
                        a.execute("account.edit", json!({"id": id, "incoming": {"host": host, "port": 993}})).unwrap();
                    }
                }
                "removed" => drop(a.execute("account.remove", json!({"id": id})).unwrap()),
                _ => drop(a.execute("ui.rememberSignIn", json!({"value": false})).unwrap()),
            }
            assert!(store.kept.lock().unwrap().contains_key(OLD), "{first:?} {change}");
            store.now(Does::Works);
            // (What was moved and couldn't be deleted either is the same account's own: the old one alone.)
            store.kept.lock().unwrap().retain(|key, _| key == OLD);
            // (The names that end are no list of who the accounts were.)
            assert!(!a.ui.old_names_ended.is_empty() && !a.ui.old_names_ended.iter().any(|name| name.contains("mail.example")));
            let (mut mailbox, _) = ada();
            if change == "user" {
                mailbox.account_mut(id).unwrap().username = "grace".into();
            }
            let (mut b, went) = again(&a, mailbox, &store);
            b.ui.remember_sign_in = true;
            settle(&mut b);
            let went = with(&mut b, &went, id);
            assert!(!went.contains(&OF_ADA.to_string()), "{first:?} {change}");
        }
    }
}

/// Found under the old name, not written under the new one, and wrong: it isn't sent again.
#[test]
fn an_old_password_the_server_refused_is_forgotten() {
    let store = Store::of(&[(OLD, OF_ADA)]);
    store.now(Does::RefusesWrites);
    let (mailbox, id) = ada();
    let (mut a, went) = start(mailbox.clone(), &store);
    settle(&mut a);
    assert_eq!(with(&mut a, &went, id), [OF_ADA]);
    a.forget_wrong_password(id, false, OF_ADA);
    store.now(Does::Works);
    let (mut b, went) = again(&a, mailbox, &store);
    settle(&mut b);
    assert!(with(&mut b, &went, id).is_empty() && store.secrets().is_empty());
}

#[test]
fn an_old_entry_is_not_used_while_the_settings_that_may_say_it_ended_cannot_be_read() {
    let store = Store::of(&[(OLD, OF_ADA)]);
    for unread in ["sealed", "aside", "full"] {
        let (mailbox, id) = ada();
        let (mut a, went) = start(mailbox, &store);
        match unread {
            "sealed" => a.ui.sealed = "00".into(),
            "aside" => a.ui.sealed_aside = vec!["00".into()],
            _ => a.ui.old_names_ended = (0..4_000).map(|n| n.to_string()).collect(),
        }
        settle(&mut a);
        assert!(with(&mut a, &went, id).is_empty() && store.kept.lock().unwrap().contains_key(OLD), "{unread}");
    }
}

#[test]
fn a_file_that_is_not_the_owners_own_never_gets_an_old_entry() {
    let store = Store::of(&[(OLD, OF_ADA)]);
    let (mut a, went) = start(Mailbox::with_local_account("", ""), &store);
    settle(&mut a);
    let (file, id) = ada();
    a.session.replace_mailbox(file, Some("/nowhere/a-file.mailcraft".into()));
    a.judge_mailbox();
    settle(&mut a);
    assert!(a.unconfirmed && with(&mut a, &went, id).is_empty());
    a.confirm_servers().unwrap();
    settle(&mut a);
    assert!(!a.unconfirmed && with(&mut a, &went, id).is_empty());
    assert!(store.kept.lock().unwrap().contains_key(OLD));
}

fn ticks(a: &mut MailApp) {
    for _ in 0..400 {
        a.private_settings_tick();
        a.secrets_tick();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Send/Receive pressed before the settings' key has come waits for it, and then goes with what was
/// remembered: no password is asked for.
#[test]
fn a_send_receive_waits_for_the_settings_too() {
    // (The store was read already in this run, or wasn't.)
    for read_before in [false, true] {
        let store = Store::of(&[(OLD, OF_ADA)]);
        let (mailbox, id) = ada();
        let (mut a, _) = start(Mailbox::with_local_account("", ""), &store);
        a.seal_settings = true;
        a.ui.remembered_keys.push(OLD.into());
        ticks(&mut a);
        let (mut b, went) = start(mailbox, &store);
        b.seal_settings = true;
        b.ui = serde_json::from_str(&serde_json::to_string(&a.prefs_to_keep()).unwrap()).unwrap();
        if read_before {
            b.secrets_asked = Some((b.session.openings(), true));
        }
        b.private_settings_tick();
        assert!(b.settings_awaited());
        assert_eq!(b.execute("ui.sync", json!({"account": id})).unwrap()["pending"], "secrets");
        b.secrets_tick();
        assert!(b.dialog.is_none() && went.lock().unwrap().is_empty(), "held");
        ticks(&mut b);
        assert!(b.dialog.is_none(), "nothing is asked for");
        assert_eq!(went.lock().unwrap().iter().map(|(.., password)| password.as_str()).collect::<Vec<_>>(), [OF_ADA]);
    }
}

/// Which names have ended is in the sealed part of the settings: the first read of the store waits
/// until that part is open.
#[test]
fn the_first_read_waits_for_the_settings_that_say_which_names_ended() {
    for ended in [false, true] {
        let store = Store::of(&[(OLD, OF_ADA)]);
        let (mailbox, id) = ada();
        let (mut a, _) = start(Mailbox::with_local_account("", ""), &store);
        a.seal_settings = true;
        a.ui.remembered_keys.push(OLD.into());
        if ended {
            a.ui.old_names_ended.push(crate::unconfirmed::digest(OLD.as_bytes()));
        }
        ticks(&mut a);
        let kept = serde_json::to_string(&a.prefs_to_keep()).unwrap();
        assert!(a.settings_sealed() && !kept.contains("mail.example"));
        assert!(a.ui.old_names_ended.iter().all(|name| !kept.contains(name)));
        let (mut b, _) = start(mailbox, &store);
        b.seal_settings = true;
        b.ui = serde_json::from_str(&kept).unwrap();
        ticks(&mut b);
        assert_eq!(b.remembered("password", id).is_some(), !ended);
    }
}
