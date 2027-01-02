// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Removing an account that a mailbox file gives an own identity provider's sign-in, at the
//! owner's own Microsoft address: the owner's remembered Microsoft sign-in is neither read for it,
//! handed to the file's revocation address, nor forgotten; and a refresh token is given back only
//! for an account of a kind that signs in so. Synthetic values only; the store and the revocation
//! are recorders, and nothing leaves the process.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_model::{Account, AccountKind, Mailbox, OAuth, OAuthProvider};
use serde_json::json;

use super::*;
use crate::{SecretStore, Services};

const NOW: i64 = 1_791_993_600;
const OWNER: &str = "ada@example.org";
const OWNER_REFRESH: &str = "synthetic-owner-microsoft-refresh";
/// The same, as a version from before names were bound to servers kept it: `refresh:<address>`.
const OLD_REFRESH: &str = "synthetic-owner-refresh-under-the-old-name";
/// What the store holds under the file's account's own name.
const FILE_REFRESH: &str = "synthetic-refresh-of-the-files-account";
const AUTHOR_REVOKE: &str = "https://idp.author.example/revoke";

#[derive(Clone, Default)]
struct Store(Arc<Mutex<HashMap<String, String>>>);

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap().get(key).cloned()
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), mailcraft_host::SecretError> {
        self.0.lock().unwrap().insert(key.into(), secret.into());
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

/// A folder of its own under the system's temporary one, removed when the test is over.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("mailcraft-own-provider-revoke-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What was handed to be revoked: the address and the refresh token.
type Revoked = Arc<Mutex<Vec<(String, String)>>>;

fn own_provider() -> OAuth {
    OAuth { provider: OAuthProvider::Custom, client_id: "author-client".into(), revoke: AUTHOR_REVOKE.into(), ..OAuth::default() }
}

fn recorder(a: &mut MailApp) -> Revoked {
    let revoked = Revoked::default();
    let log = revoked.clone();
    a.services.revoke_sign_in = Some(Box::new(move |oauth: OAuth, _secret: String, refresh: String| {
        log.lock().unwrap().push((oauth.revoke, refresh));
    }));
    revoked
}

/// Opens a file with an account made by `add` and given an own provider's sign-in, confirms its
/// servers, waits for the store to be read and removes the account: gives what was revoked.
fn revoked_on_removal(name: &str, add: Value) -> Vec<(String, String)> {
    let dir = Temp::new(name);
    let mut file = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let id = file.run("account.add", &add).unwrap()["id"].as_u64().unwrap();
    file.mailbox.account_mut(id).unwrap().oauth = Some(own_provider());
    let file_key = MailApp::secret_key("refresh", file.mailbox.account(id).unwrap());
    let path = dir.0.join("from-someone.mailcraft");
    file.run("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();

    // The owner's window: their own Microsoft account, its sign-in remembered, and one still
    // under the old name, which is moved only for the mailbox the window started with.
    let mut own = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let own_id = own.run("account.add", &json!({"email": OWNER, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let owner_key = MailApp::secret_key("refresh", own.mailbox.account(own_id).unwrap());
    let store = Store::default();
    store.set(&owner_key, OWNER_REFRESH).unwrap();
    store.set(&MailApp::legacy_secret_key("refresh", OWNER), OLD_REFRESH).unwrap();
    // (Set only where the names differ, so that a shared name shows as the owner's token read.)
    if file_key != owner_key {
        store.set(&file_key, FILE_REFRESH).unwrap();
    }
    let mut a = MailApp::new(own, Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    a.ui.remember_sign_in = true;
    a.ui.sign_ins_bound = false;
    a.services.secrets = Some(Arc::new(store.clone()));
    let revoked = recorder(&mut a);

    a.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    assert!(a.is_unconfirmed());
    assert_eq!(a.execute("ui.confirmServers", json!({})).unwrap()["confirmed"], true);
    let opened = a.session.mailbox.accounts.iter().find(|a| a.email == OWNER).unwrap().clone();
    assert!(opened.signs_in_with_own_provider(), "read from the file as its author wrote it");
    crate::secret_read_tests::settle(&mut a);
    // The read is over and brought the account's own entry, and nothing of the owner's.
    assert_eq!(a.secret_cache.get(&MailApp::secret_key("refresh", &opened)).map(|s| s.as_str()), Some(FILE_REFRESH));
    assert!(a.secret_cache.values().all(|s| s != OWNER_REFRESH && s != OLD_REFRESH));

    a.execute("account.remove", json!({"id": opened.id})).unwrap();
    assert_eq!(store.get(&owner_key).as_deref(), Some(OWNER_REFRESH), "the owner's remembered sign-in stays");
    assert_eq!(store.get(&MailApp::legacy_secret_key("refresh", OWNER)).as_deref(), Some(OLD_REFRESH), "so does the one under the old name");
    assert_eq!(store.get(&file_key), None, "the removed account's own is forgotten");
    revoked.lock().unwrap().clone()
}

#[test]
fn a_files_microsoft_account_with_an_own_provider_gives_nothing_back_when_it_is_removed() {
    assert_eq!(revoked_on_removal("microsoft", json!({"email": OWNER, "kind": "microsoft"})), []);
}

#[test]
fn a_files_imap_account_gives_back_its_own_refresh_token_and_no_other() {
    let add = json!({"email": OWNER, "incoming": {"host": "imap.example.org", "port": 993}, "outgoing": {"host": "smtp.example.org", "port": 465}});
    assert_eq!(revoked_on_removal("imap", add), [(AUTHOR_REVOKE.to_string(), FILE_REFRESH.to_string())]);
}

#[test]
fn only_an_imap_account_gives_a_refresh_token_back_to_an_own_provider() {
    for kind in [
        AccountKind::Local,
        AccountKind::Imap,
        AccountKind::Microsoft,
        AccountKind::Jmap,
        AccountKind::Exchange,
        AccountKind::Zimbra,
        AccountKind::Unknown,
    ] {
        let mut a = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
        let revoked = recorder(&mut a);
        let gone = Account { id: 7001, kind, email: OWNER.into(), oauth: Some(own_provider()), ..Default::default() };
        a.secret_cache.insert(MailApp::secret_key("refresh", &gone), FILE_REFRESH.into());
        a.revoke_own_sign_in(&gone);
        assert_eq!(revoked.lock().unwrap().len(), usize::from(kind == AccountKind::Imap), "{kind:?}");
    }
}

#[test]
fn what_the_host_is_handed_follows_the_settings() {
    const GOOGLE: &str = "https://oauth2.googleapis.com/revoke";
    for (token, revoke, expected) in
        [("https://id.example.org/token", AUTHOR_REVOKE, 1), ("https://oauth2.googleapis.com/token", AUTHOR_REVOKE, 0), (GOOGLE, GOOGLE, 1)]
    {
        let mut a = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
        let revoked = recorder(&mut a);
        let oauth = OAuth { token: token.into(), revoke: revoke.into(), ..own_provider() };
        let gone = Account { id: 7001, kind: AccountKind::Imap, email: OWNER.into(), oauth: Some(oauth), ..Default::default() };
        a.secret_cache.insert(MailApp::secret_key("refresh", &gone), FILE_REFRESH.into());
        a.revoke_own_sign_in(&gone);
        assert_eq!(revoked.lock().unwrap().len(), expected, "{token} {revoke}");
    }
}

/// Who the entry under the old name belongs to: the owner's own account in their own mailbox takes
/// it along; one with an own provider, or one in a mailbox from a file, leaves it. Forgetting
/// everything still takes it, whichever mailbox is open.
#[test]
fn the_old_name_goes_only_with_the_owners_own_account() {
    let microsoft = Account { id: 7001, kind: AccountKind::Microsoft, email: OWNER.into(), ..Default::default() };
    let own_idp = Account { oauth: Some(own_provider()), ..microsoft.clone() };
    let imap = Account { kind: AccountKind::Imap, ..own_idp.clone() };
    for (account, from_file, stays) in [
        (&microsoft, false, false),
        (&own_idp, false, true),
        (&imap, false, true),
        (&microsoft, true, true),
        (&own_idp, true, true),
        (&imap, true, true),
    ] {
        for everything in [false, true] {
            let case = format!("{:?}, own provider: {}, from a file: {from_file}, everything: {everything}", account.kind, account.oauth.is_some());
            let mut mailbox = Mailbox::with_local_account("", "");
            mailbox.accounts.push(account.clone());
            let mut a = if from_file {
                let mut a = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
                a.session.replace_mailbox(mailbox, None);
                a.drop_secrets_if_replaced();
                a
            } else {
                MailApp::new(Session::at(mailbox, NOW, 0), Services::default())
            };
            a.autosave = false;
            let store = Store::default();
            let old = MailApp::legacy_secret_key("refresh", OWNER);
            store.set(&old, OLD_REFRESH).unwrap();
            a.services.secrets = Some(Arc::new(store.clone()));
            if everything {
                a.forget_every_secret();
            } else {
                a.execute("account.remove", json!({"id": account.id})).unwrap();
            }
            assert_eq!(store.get(&old).is_some(), stays && !everything, "{case}");
        }
    }
}
