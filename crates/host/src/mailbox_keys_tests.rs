// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A mailbox is encrypted only under a key the credential store gives back, and opens again with
//! the key from there or with its recovery key.

use std::collections::HashMap;
use std::sync::Mutex;

use mailcraft_model::{Mailbox, Message};

use super::*;
use crate::secrets::SecretError;

/// A credential store in memory, which can lose what it is given or be locked.
#[derive(Default)]
struct Store {
    kept: Mutex<HashMap<String, String>>,
    forgetful: bool,
    locked: Mutex<bool>,
}

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        if *self.locked.lock().unwrap() { None } else { self.kept.lock().unwrap().get(key).cloned() }
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        if !self.forgetful {
            self.kept.lock().unwrap().insert(key.into(), secret.into());
        }
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.kept.lock().unwrap().remove(key);
    }
    fn take_trouble(&self) -> Option<StoreTrouble> {
        self.locked.lock().unwrap().then_some(StoreTrouble::Locked)
    }
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> (Temp, PathBuf) {
        let dir = std::env::temp_dir().join(format!("mailcraft-keys-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("mailbox.mailcraft");
        let mut mb = Mailbox::with_local_account("Avery Quinn", "avery@example.org");
        let folder = mb.inbox().unwrap();
        mb.add_message(Message { folder, subject: "Hello".into(), ..Default::default() }).unwrap();
        store::save(&file, &mb).unwrap();
        (Temp(dir), file)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn prepare(path: &Path, keys: &Arc<Store>) -> Result<Box<Prepared>, String> {
    match run(Job::Prepare { path: path.into(), copies: convert::plain_copies(path) }, Some(keys.clone()))? {
        Answer::Prepared(p) => Ok(p),
        _ => Err("another answer".into()),
    }
}

#[test]
fn a_mailbox_is_encrypted_with_a_key_the_store_has_and_opens_with_it() {
    let (_t, path) = Temp::new("on");
    let keys = Arc::new(Store::default());
    let prepared = prepare(&path, &keys).unwrap();
    let id = prepared.id;
    assert!(keys.get(&entry(&id)).is_some(), "kept before anything is converted");
    assert_eq!(store::sealed_id(&path).unwrap(), None);
    let recovery = prepared.recovery();
    let n = prepared.asked_group();
    assert!((2..=14).contains(&n) && prepared.has_group(n, recovery.split('-').nth(n - 1).unwrap()));
    assert!(!format!("{prepared:?}").contains(&recovery[..4]));
    let on = Job::TurnOn { path: path.clone(), prepared, without: Lost::default(), progress: Arc::default() };
    assert!(matches!(run(on, Some(keys.clone())), Ok(Answer::Converted(_))));
    assert_eq!(store::sealed_id(&path).unwrap(), Some(id));
    store::unlock_with(&path, &Keys(keys.clone())).unwrap();
    assert_eq!(store::open(&path).unwrap().mailbox.messages.len(), 1);
    // Shown again, from the store; and the store locked says so.
    assert!(matches!(run(Job::Recovery { path: path.clone() }, Some(keys.clone())), Ok(Answer::Recovery(text)) if *text == *recovery));
    *keys.locked.lock().unwrap() = true;
    assert!(run(Job::Recovery { path: path.clone() }, Some(keys.clone())).is_err_and(|e| e.contains("locked")));
    *keys.locked.lock().unwrap() = false;
    // Lost from the store: the recovery key opens it, and is kept again; another one isn't.
    keys.delete(&entry(&id));
    let typed = |text: &str| Job::Unlock { path: path.clone(), typed: Zeroizing::new(text.into()) };
    assert!(run(typed(&MailboxKey::random().unwrap().recovery()), Some(keys.clone())).is_err());
    assert!(run(typed("nothing"), Some(keys.clone())).is_err());
    assert!(keys.kept.lock().unwrap().is_empty());
    assert!(matches!(run(typed(&recovery.to_lowercase()), Some(keys.clone())), Ok(Answer::Unlocked { kept: true })));
    assert_eq!(keys.get(&entry(&id)).as_deref(), Some(recovery.as_str()));
    assert!(matches!(run(typed(&recovery), None), Ok(Answer::Unlocked { kept: false })));
    let off = Job::TurnOff { path: path.clone(), without: Lost::default(), progress: Arc::default() };
    assert!(matches!(run(off, Some(keys.clone())), Ok(Answer::Converted(_))));
    assert_eq!(store::sealed_id(&path).unwrap(), None);
    assert!(keys.get(&entry(&id)).is_some(), "a backup may need it yet");
}

#[test]
fn without_a_store_that_gives_the_key_back_nothing_is_encrypted() {
    let (_t, path) = Temp::new("no-store");
    let before = std::fs::read(&path).unwrap();
    assert!(run(Job::Prepare { path: path.clone(), copies: Vec::new() }, None).is_err_and(|e| e == NO_STORE));
    let forgetful = Arc::new(Store { forgetful: true, ..Default::default() });
    assert_eq!(prepare(&path, &forgetful).err().as_deref(), Some(NO_STORE));
    // Working at first, and not when it comes to it.
    let good = Arc::new(Store::default());
    let prepared = prepare(&path, &good).unwrap();
    let on = Job::TurnOn { path: path.clone(), prepared, without: Lost::default(), progress: Arc::default() };
    assert!(run(on, Some(forgetful)).is_err_and(|e| e == NO_STORE));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn a_key_nothing_was_encrypted_with_is_let_go_of() {
    let (t, path) = Temp::new("forget");
    let keys = Arc::new(Store::default());
    let prepared = prepare(&path, &keys).unwrap();
    assert!(run(Job::Forget { prepared }, Some(keys.clone())).is_ok());
    assert!(keys.kept.lock().unwrap().is_empty());
    // A folder in the way: the mailbox stays as it is, and so does the store.
    std::fs::create_dir(t.0.join("mailbox.mailcraft.sealed")).unwrap();
    let prepared = prepare(&path, &keys).unwrap();
    assert!(run(Job::TurnOn { path, prepared, without: Lost::default(), progress: Arc::default() }, Some(keys.clone())).is_err());
    assert!(keys.kept.lock().unwrap().is_empty());
}

#[test]
fn a_mailbox_with_parts_missing_is_converted_only_once_its_owner_says_so_and_the_key_waits() {
    let (_t, path) = Temp::new("missing");
    let mut mb = store::open(&path).unwrap().mailbox;
    let folder = mb.inbox().unwrap();
    for n in 0..4 {
        let html = Some(format!("<p>{n}</p>").repeat(400));
        mb.add_message(mailcraft_model::Message { folder, body: mailcraft_model::Body { html, ..Default::default() }, ..Default::default() })
            .unwrap();
    }
    store::save(&path, &mb).unwrap();
    // One content file cut short.
    let content = path.with_file_name("mailbox.mailcraft.blobs");
    let sub = std::fs::read_dir(&content).unwrap().flatten().find(|e| e.path().is_dir()).unwrap();
    let one = std::fs::read_dir(sub.path()).unwrap().flatten().next().unwrap().path();
    std::fs::write(one, b"short").unwrap();
    let keys = Arc::new(Store::default());
    let prepared = prepare(&path, &keys).unwrap();
    let id = prepared.id;
    let on = |prepared, without| Job::TurnOn { path: path.clone(), prepared, without, progress: Arc::default() };
    let Ok(Answer::Missing { lost, prepared: Some(prepared) }) = run(on(prepared, Lost::default()), Some(keys.clone())) else { panic!("not asked") };
    assert_eq!(lost.count(), 1);
    assert_eq!(store::sealed_id(&path).unwrap(), None);
    assert!(keys.get(&entry(&id)).is_some(), "the key the owner wrote down is the one it will have");
    assert!(matches!(run(on(prepared, lost), Some(keys.clone())), Ok(Answer::Converted(done)) if done.missing == 1));
    assert_eq!(store::sealed_id(&path).unwrap(), Some(id));
    let off = |without| Job::TurnOff { path: path.clone(), without, progress: Arc::default() };
    // (The damaged original stayed in the folder of the other form.)
    std::fs::remove_dir_all(&content).unwrap();
    let Ok(Answer::Missing { lost, prepared: None }) = run(off(Lost::default()), Some(keys.clone())) else { panic!("not asked") };
    assert!(matches!(run(off(lost), Some(keys)), Ok(Answer::Converted(_))));
}

/// A store that finds nothing while it is shut, and says nothing of it, isn't one without the key.
#[test]
fn a_store_that_is_shut_without_a_word_is_said_to_be_locked() {
    struct Silent(crate::secrets::StoreState);
    impl SecretStore for Silent {
        fn get(&self, _: &str) -> Option<String> {
            None
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretError> {
            Err(SecretError::Refused)
        }
        fn delete(&self, _: &str) {}
        fn state(&self) -> crate::secrets::StoreState {
            self.0
        }
    }
    use crate::secrets::StoreState;
    let id = MailboxId::random().unwrap();
    let said = |state| Keys(Arc::new(Silent(state))).key(&id).map(|key| key.is_some());
    assert_eq!(said(StoreState::Open), Ok(false));
    assert!(said(StoreState::Shut).unwrap_err().contains("is locked"));
    assert!(said(StoreState::Unreachable).unwrap_err().contains("isn't running"));
}
