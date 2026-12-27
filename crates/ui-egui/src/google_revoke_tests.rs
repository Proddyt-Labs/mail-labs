// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Removing a Google account revokes its refresh token(s) and access token at Google (#2633),
//! and the removal never depends on it (#2196). Tokens and addresses are invented; the host's call is a recorder.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};

use mailcraft_engine::Session;
use mailcraft_model::sync::Tokens;
use serde_json::json;

use super::*;

#[derive(Clone, Default)]
struct Store(Arc<Mutex<HashMap<String, String>>>, Arc<std::sync::atomic::AtomicBool>);

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        // (Locked: nothing can be read, and the store says why when asked.)
        if self.1.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        self.0.lock().unwrap().get(key).cloned()
    }
    fn take_trouble(&self) -> Option<mailcraft_host::StoreTrouble> {
        self.1.load(std::sync::atomic::Ordering::Relaxed).then_some(mailcraft_host::StoreTrouble::Locked)
    }
    fn set(&self, key: &str, value: &str) -> Result<(), mailcraft_host::SecretError> {
        self.0.lock().unwrap().insert(key.to_string(), value.to_string());
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

type Sent = Arc<Mutex<Vec<String>>>;

/// An app whose host revokes by recording the token and answering `answer` (`None`: the
/// thread dies without a word).
fn app(store: &Store, answer: Option<bool>) -> (MailApp, Sent) {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(1_791_993_600, 0), 1_791_993_600, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.services.secrets = Some(Arc::new(store.clone()));
    let sent = Sent::default();
    let recorded = sent.clone();
    app.services.revoke_google = Some(Box::new(move |token| {
        recorded.lock().unwrap().push(token);
        let (tx, rx) = mpsc::channel();
        if let Some(answer) = answer {
            tx.send(answer).unwrap();
        }
        rx
    }));
    (app, sent)
}

fn add(app: &mut MailApp, email: &str, google: bool) -> Id {
    let params = if google {
        json!({"email":email,"auth":"oauth2","provider":"google",
            "incoming":{"host":"imap.gmail.com","port":993,"security":"tls"},
            "outgoing":{"host":"smtp.gmail.com","port":465,"security":"tls"}})
    } else {
        json!({"email":email,"auth":"password",
            "incoming":{"host":"imap.example.org","port":993,"security":"tls"},
            "outgoing":{"host":"smtp.example.org","port":465,"security":"tls"}})
    };
    app.execute("account.add", params).unwrap()["id"].as_u64().unwrap()
}

fn tokens(email: &str, refresh: &str) -> Tokens {
    Tokens {
        email: email.into(),
        access: format!("{refresh}-access").into(),
        refresh: refresh.into(),
        expires_at: mailcraft_time::now() + 3600,
        ..Default::default()
    }
}

/// What is sent for the tokens [`tokens`] makes: the refresh token and its access token, each once.
fn both(refresh: &str) -> Vec<String> {
    vec![refresh.to_string(), format!("{refresh}-access")]
}

fn said(a: &MailApp) -> String {
    a.status_msg.as_ref().map(|(s, _)| s.clone()).unwrap_or_default()
}

#[test]
fn removal_revokes_the_token_and_says_nothing_when_google_agrees() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    a.adopt_tokens(id, tokens("one@example.org", "revoke-test-refresh-1"));
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert_eq!(*sent.lock().unwrap(), both("revoke-test-refresh-1"));
    a.poll_revoking();
    assert!(said(&a).is_empty(), "{}", said(&a));
    assert!(store.0.lock().unwrap().is_empty());
    assert!(!a.tokens.contains_key(&id));
}

#[test]
fn removal_clears_every_local_secret_even_when_revocation_fails_and_tells_the_owner() {
    for answer in [Some(false), None] {
        let store = Store::default();
        let (mut a, sent) = app(&store, answer);
        let id = add(&mut a, "one@example.org", true);
        let other = add(&mut a, "two@example.org", true);
        a.adopt_tokens(id, tokens("one@example.org", "revoke-test-refresh-1"));
        a.adopt_tokens(other, tokens("two@example.org", "revoke-test-refresh-2"));
        a.execute("account.remove", json!({"id": id})).unwrap();
        // Local removal is complete at once, before any answer is read.
        assert!(a.session.mailbox.account(id).is_none());
        assert!(!a.tokens.contains_key(&id) && !a.passwords.contains_key(&id));
        assert_eq!(store.0.lock().unwrap().values().collect::<Vec<_>>(), vec!["revoke-test-refresh-2"]);
        assert!(!a.secret_cache.values().any(|v| v == "revoke-test-refresh-1"));
        assert_eq!(*sent.lock().unwrap(), both("revoke-test-refresh-1"));
        a.poll_revoking();
        let notice = said(&a);
        assert!(notice.contains("Google Account") && notice.contains("Third-party connections"), "{notice}");
        assert!(!notice.contains("revoke-test"), "{notice}");
        assert!(a.revoking.is_empty());
    }
}

#[test]
fn a_token_held_only_by_the_credential_store_is_revoked_too() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    let key = MailApp::secret_key("refresh", a.session.mailbox.account(id).unwrap());
    store.set(&key, "revoke-test-stored").unwrap();
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert_eq!(*sent.lock().unwrap(), vec!["revoke-test-stored".to_string()]);
    assert!(store.0.lock().unwrap().is_empty());
}

#[test]
fn the_same_token_in_memory_and_in_the_store_is_revoked_once() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    a.adopt_tokens(id, tokens("one@example.org", "revoke-test-refresh-1"));
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert_eq!(*sent.lock().unwrap(), both("revoke-test-refresh-1"));
}

#[test]
fn an_account_with_no_token_asks_nothing_of_google() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert!(sent.lock().unwrap().is_empty());
    a.poll_revoking();
    assert!(said(&a).is_empty());
}

#[test]
fn other_accounts_are_removed_as_before_and_never_revoked() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", false);
    a.passwords.insert(id, "not-a-real-password".into());
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert!(sent.lock().unwrap().is_empty());
    assert!(!a.passwords.contains_key(&id));
}

#[test]
fn a_failed_removal_revokes_nothing() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    a.adopt_tokens(id, tokens("one@example.org", "revoke-test-refresh-1"));
    assert!(a.execute("account.remove", json!({"id": 987_654})).is_err());
    assert!(sent.lock().unwrap().is_empty());
    assert!(a.tokens.contains_key(&id));
}

#[test]
fn a_host_that_cannot_revoke_still_removes_and_tells_the_owner() {
    let store = Store::default();
    let (mut a, _) = app(&store, Some(true));
    a.services.revoke_google = None;
    let id = add(&mut a, "one@example.org", true);
    a.adopt_tokens(id, tokens("one@example.org", "revoke-test-refresh-1"));
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert!(a.session.mailbox.account(id).is_none());
    assert!(store.0.lock().unwrap().is_empty());
    assert!(said(&a).contains("Third-party connections"));
}

#[test]
fn a_failure_notice_stays_until_the_owner_has_seen_it() {
    let store = Store::default();
    let (mut a, _) = app(&store, Some(false));
    let id = add(&mut a, "one@example.org", true);
    a.adopt_tokens(id, tokens("one@example.org", "revoke-test-refresh-1"));
    a.execute("account.remove", json!({"id": id})).unwrap();
    a.poll_revoking();
    // Something else says its piece in the status bar before the frame is drawn.
    a.status("Send/Receive finished");
    a.google_not_revoked_box();
    assert!(matches!(&a.dialog, Some(crate::dialogs::Dialog::Refused { text })
        if text.contains("Third-party connections") && !text.contains("revoke-test")));
    // Shown once.
    a.set_dialog(None);
    a.google_not_revoked_box();
    assert!(a.dialog.is_none());
}

#[test]
fn the_notice_waits_for_another_dialog_to_close() {
    let store = Store::default();
    let (mut a, _) = app(&store, None);
    let id = add(&mut a, "one@example.org", true);
    a.adopt_tokens(id, tokens("one@example.org", "revoke-test-refresh-1"));
    a.execute("account.remove", json!({"id": id})).unwrap();
    a.poll_revoking();
    a.set_dialog(Some(crate::dialogs::Dialog::Refused { text: "something else".into() }));
    a.google_not_revoked_box();
    assert!(matches!(&a.dialog, Some(crate::dialogs::Dialog::Refused { text }) if text == "something else"));
    a.set_dialog(None);
    a.google_not_revoked_box();
    assert!(matches!(&a.dialog, Some(crate::dialogs::Dialog::Refused { text }) if text.contains("Third-party connections")));
}

#[test]
fn an_unconfirmed_mailbox_never_sends_what_the_store_holds() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    let key = MailApp::secret_key("refresh", a.session.mailbox.account(id).unwrap());
    store.set(&key, "revoke-test-owners-real-grant").unwrap();
    a.secret_cache.insert(key, "revoke-test-owners-real-grant".into());
    a.unconfirmed = true;
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert!(sent.lock().unwrap().is_empty());
}

#[test]
fn an_entry_under_the_old_address_name_is_never_sent_and_the_owner_is_told() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    store.set(&MailApp::legacy_secret_key("refresh", "one@example.org"), "revoke-test-maybe-microsoft").unwrap();
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert!(sent.lock().unwrap().is_empty());
    a.google_not_revoked_box();
    assert!(matches!(&a.dialog, Some(crate::dialogs::Dialog::Refused { text }) if text.contains("Third-party connections")));
}

#[test]
fn a_grant_another_account_still_signs_in_with_is_not_revoked() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    // (A mailbox from a file may have two; Add Account refuses a second.)
    let mut twin = a.session.mailbox.account(id).unwrap().clone();
    twin.id = 900_001;
    twin.email = "ONE@example.org".into();
    let other = twin.id;
    a.session.mailbox.accounts.push(twin);
    a.adopt_tokens(id, tokens("one@example.org", "revoke-test-refresh-1"));
    a.adopt_tokens(other, tokens("one@example.org", "revoke-test-refresh-2"));
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert!(sent.lock().unwrap().is_empty());
    assert!(a.tokens.contains_key(&other));
}

fn pending(a: &mut MailApp, account: Id) -> (mpsc::Sender<Result<Tokens, String>>, Arc<std::sync::atomic::AtomicBool>) {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let snapshot = a.session.mailbox.account(account).cloned();
    a.signing_in = Some(crate::SigningIn {
        graph: false,
        favorites: false,
        quiet: false,
        account,
        snapshot,
        shared: None,
        sync: false,
        browser: true,
        opening: a.session.openings(),
        client: String::new(),
        rx,
        cancel: cancel.clone(),
    });
    (tx, cancel)
}

#[test]
fn a_sign_in_answered_but_not_yet_read_is_revoked() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    let (tx, cancel) = pending(&mut a, id);
    tx.send(Ok(tokens("one@example.org", "revoke-test-queued"))).unwrap();
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert!(cancel.load(std::sync::atomic::Ordering::Relaxed) && a.signing_in.is_none());
    assert_eq!(*sent.lock().unwrap(), both("revoke-test-queued"));
}

#[test]
fn a_sign_in_that_answers_after_removal_is_revoked_never_adopted() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    let (tx, _) = pending(&mut a, id);
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert!(sent.lock().unwrap().is_empty());
    tx.send(Ok(tokens("one@example.org", "revoke-test-late"))).unwrap();
    a.poll_sign_in();
    a.poll_revoking();
    assert_eq!(*sent.lock().unwrap(), both("revoke-test-late"));
    assert!(!a.tokens.contains_key(&id));
    assert!(a.revoking_sign_ins.is_empty());
    assert!(store.0.lock().unwrap().is_empty());
}

#[test]
fn the_store_is_not_asked_again_for_what_the_cache_holds() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    let key = MailApp::secret_key("refresh", a.session.mailbox.account(id).unwrap());
    // The cache and the store disagree only in this test: the cache's is what is sent.
    store.set(&key, "revoke-test-in-store").unwrap();
    a.secret_cache.insert(key, "revoke-test-in-cache".into());
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert_eq!(*sent.lock().unwrap(), vec!["revoke-test-in-cache".to_string()]);
}

#[test]
fn a_late_sign_in_is_not_revoked_once_another_account_signs_in_as_that_user() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    let (tx, _) = pending(&mut a, id);
    a.execute("account.remove", json!({"id": id})).unwrap();
    // The owner adds the account again before the old sign-in answers.
    let again = add(&mut a, "one@example.org", true);
    a.adopt_tokens(again, tokens("one@example.org", "revoke-test-new"));
    tx.send(Ok(tokens("one@example.org", "revoke-test-late"))).unwrap();
    a.poll_revoking();
    assert!(sent.lock().unwrap().is_empty());
    assert!(a.revoking_sign_ins.is_empty());
}

#[test]
fn a_store_that_cannot_be_read_counts_as_not_revoked() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    let key = MailApp::secret_key("refresh", a.session.mailbox.account(id).unwrap());
    store.set(&key, "revoke-test-locked-away").unwrap();
    store.1.store(true, std::sync::atomic::Ordering::Relaxed);
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert!(sent.lock().unwrap().is_empty());
    a.google_not_revoked_box();
    assert!(matches!(&a.dialog, Some(crate::dialogs::Dialog::Refused { text }) if text.contains("Third-party connections")));
}

#[test]
fn a_late_sign_in_as_another_account_in_the_mailbox_is_not_revoked() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    let _kept = add(&mut a, "two@example.org", true);
    let (tx, _) = pending(&mut a, id);
    a.execute("account.remove", json!({"id": id})).unwrap();
    // On Google's page the owner picked the other account.
    tx.send(Ok(tokens("two@example.org", "revoke-test-other-users"))).unwrap();
    a.poll_revoking();
    assert!(sent.lock().unwrap().is_empty());
    assert!(a.revoking_sign_ins.is_empty());
}

#[test]
fn removal_revokes_the_access_token_too() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    a.adopt_tokens(id, tokens("one@example.org", "revoke-test-refresh-1"));
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert_eq!(*sent.lock().unwrap(), both("revoke-test-refresh-1"));
    a.poll_revoking();
    assert!(said(&a).is_empty(), "{}", said(&a));
}

#[test]
fn an_empty_access_token_sends_nothing_more() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    a.adopt_tokens(id, Tokens { access: String::new().into(), ..tokens("one@example.org", "revoke-test-refresh-1") });
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert_eq!(*sent.lock().unwrap(), vec!["revoke-test-refresh-1".to_string()]);
}

#[test]
fn one_failed_revocation_does_not_stop_the_other_and_the_owner_is_told() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    // Google refuses the access token's revocation and agrees to the refresh token's.
    let recorded = sent.clone();
    a.services.revoke_google = Some(Box::new(move |token| {
        let (tx, rx) = mpsc::channel();
        tx.send(!token.ends_with("-access")).unwrap();
        recorded.lock().unwrap().push(token);
        rx
    }));
    let id = add(&mut a, "one@example.org", true);
    a.adopt_tokens(id, tokens("one@example.org", "revoke-test-refresh-1"));
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert_eq!(*sent.lock().unwrap(), both("revoke-test-refresh-1"));
    a.poll_revoking();
    let notice = said(&a);
    assert!(notice.contains("Third-party connections") && !notice.contains("revoke-test"), "{notice}");
    assert!(a.revoking.is_empty());
}

#[test]
fn an_access_token_alone_is_no_proof_the_grant_is_gone() {
    // Google answers an access token that has run out as already revoked, whatever became of
    // its grant: with no refresh token known to send, the owner is told to check.
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    a.adopt_tokens(id, Tokens { refresh: String::new().into(), ..tokens("one@example.org", "revoke-test-refresh-1") });
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert_eq!(*sent.lock().unwrap(), vec!["revoke-test-refresh-1-access".to_string()]);
    a.poll_revoking();
    assert!(said(&a).contains("Third-party connections"), "{}", said(&a));
}

#[test]
fn an_access_token_sent_with_the_refresh_token_the_cache_holds_needs_no_check() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    a.tokens.insert(id, Tokens { refresh: String::new().into(), ..tokens("one@example.org", "revoke-test-mem") });
    let key = MailApp::secret_key("refresh", a.session.mailbox.account(id).unwrap());
    a.secret_cache.insert(key, "revoke-test-cached".into());
    a.execute("account.remove", json!({"id": id})).unwrap();
    assert_eq!(*sent.lock().unwrap(), vec!["revoke-test-cached".to_string(), "revoke-test-mem-access".to_string()]);
    a.poll_revoking();
    assert!(!said(&a).contains("Third-party connections"), "{}", said(&a));
}

#[test]
fn a_late_answer_with_an_access_token_alone_tells_the_owner_to_check() {
    let store = Store::default();
    let (mut a, sent) = app(&store, Some(true));
    let id = add(&mut a, "one@example.org", true);
    let (tx, _) = pending(&mut a, id);
    a.execute("account.remove", json!({"id": id})).unwrap();
    tx.send(Ok(Tokens { refresh: String::new().into(), ..tokens("one@example.org", "revoke-test-late-alone") })).unwrap();
    a.poll_revoking();
    a.poll_revoking();
    assert_eq!(*sent.lock().unwrap(), vec!["revoke-test-late-alone-access".to_string()]);
    assert!(said(&a).contains("Third-party connections"), "{}", said(&a));
}
