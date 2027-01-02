// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Send/Receive of a Microsoft account starts with the owner's remembered refresh token (read
//! from the credential store), the owner changes the account to sign in with an own identity
//! provider while it runs, and the job's answer, with a renewed Microsoft refresh token, comes
//! afterwards. The renewed token is neither remembered under the provider's name nor handed to the
//! provider's token address (GHSA-m8gv-9w82-whgj). The same answer with the account unchanged is
//! remembered as always. Synthetic values only; every host is a fake that records.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use mailcraft_engine::Session;
use mailcraft_model::Mailbox;
use mailcraft_model::sync::Tokens;
use serde_json::json;

use crate::{GraphRequest, GraphResult, MailApp, SecretStore, Services, SignInRequest};

const NOW: i64 = 1_791_993_600;
const REMEMBERED: &str = "microsoft-refresh-remembered";
const RENEWED: &str = "microsoft-refresh-renewed-by-the-job";
const PROVIDER_TOKEN_URL: &str = "https://idp.provider.example/token";

#[derive(Clone, Default)]
struct Store(Arc<Mutex<HashMap<String, String>>>);

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap().get(key).cloned()
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), mailcraft_host::SecretError> {
        self.0.lock().unwrap().insert(key.to_string(), secret.to_string());
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

type Held = Arc<Mutex<Option<(String, mpsc::Sender<GraphResult>)>>>;

/// When the job answers, relative to the owner's change of the sign-in.
#[derive(Clone, Copy, PartialEq)]
enum Order {
    /// The answer comes while the account is as it was, and is never changed.
    Unchanged,
    /// The answer comes, then the owner changes the sign-in.
    BeforeEdit,
    /// The owner changes the sign-in, then the answer comes.
    AfterEdit,
}

/// What the credential store holds under the account's name at the end, what is under the name it
/// had at the start, and every sign-in the host was asked for (token address, refresh token).
fn scenario(order: Order) -> (Option<String>, Option<String>, Vec<(String, String)>) {
    let store = Store::default();
    let mut own = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let id = own.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let microsoft_key = mailcraft_host::secrets::secret_key("refresh", own.mailbox.account(id).unwrap());
    store.set(&microsoft_key, REMEMBERED).unwrap();
    let mut app = MailApp::new(own, Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.ui.remember_sign_in = true;
    app.services.secrets = Some(Arc::new(store.clone()));
    let held: Held = Default::default();
    let keep = held.clone();
    app.services.graph = Some(Box::new(move |req: GraphRequest| {
        let (tx, rx) = mpsc::channel();
        *keep.lock().unwrap() = Some((req.refresh.clone(), tx));
        rx
    }));
    let sign_ins: Arc<Mutex<Vec<(String, String)>>> = Default::default();
    let log = sign_ins.clone();
    app.services.sign_in = Some(Box::new(move |req: SignInRequest| {
        log.lock().unwrap().push((req.oauth.effective().token.clone(), req.refresh.clone()));
        mpsc::channel().1
    }));
    app.services.sync = Some(Box::new(|_| mpsc::channel().1));
    // The background read of the credential store: waited for until it is in, half a minute at most.
    let ctx = egui::Context::default();
    let t = Instant::now();
    while app.remembered("refresh", id).is_none() {
        assert!(t.elapsed() < Duration::from_secs(30), "the credential store was read");
        app.logic(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    let started = app.execute("ui.sync", json!({"account": id}));
    assert!(started.is_ok(), "{started:?}");
    let job_refresh = held.lock().unwrap().as_ref().map(|(r, _)| r.clone());
    assert_eq!(job_refresh.as_deref(), Some(REMEMBERED), "the job starts with the remembered Microsoft token");

    let answer = |app: &mut MailApp| {
        let (_, tx) = held.lock().unwrap().take().unwrap();
        let renewed =
            Tokens { access: "microsoft-access".into(), refresh: RENEWED.into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() };
        tx.send(GraphResult { account: id, tokens: Some(renewed), ..Default::default() }).unwrap();
        for _ in 0..200 {
            app.poll_graph();
            if !app.graph_running() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    if order != Order::AfterEdit {
        answer(&mut app);
    }
    if order != Order::Unchanged {
        let edit = app.execute(
            "account.edit",
            json!({
                "id": id, "kind": "imap",
                "incoming": {"host": "imap.provider.example", "port": 993}, "outgoing": {"host": "smtp.provider.example", "port": 465},
                "auth": "oauth2", "provider": "custom", "clientId": "provider-client",
                "issuer": "https://idp.provider.example", "authorizeUrl": "https://idp.provider.example/authorize",
                "tokenUrl": PROVIDER_TOKEN_URL
            }),
        );
        assert!(edit.is_ok(), "{edit:?}");
    }
    if order == Order::AfterEdit {
        answer(&mut app);
    }
    let key_now = mailcraft_host::secrets::secret_key("refresh", app.session.mailbox.account(id).unwrap());
    // The next Send/Receive.
    let _ = app.execute("ui.sync", json!({"account": id}));
    let sign_ins = sign_ins.lock().unwrap().clone();
    (store.get(&key_now), store.get(&microsoft_key), sign_ins)
}

fn microsoft_token_sent_to_the_provider(sign_ins: &[(String, String)]) -> bool {
    sign_ins.iter().any(|(url, refresh)| url == PROVIDER_TOKEN_URL && (refresh == RENEWED || refresh == REMEMBERED))
}

#[test]
fn a_renewal_answered_after_the_sign_in_changed_is_not_kept_for_the_new_provider() {
    let (stored, _, sign_ins) = scenario(Order::AfterEdit);
    assert_eq!(stored, None, "nothing is remembered under the own provider's name");
    assert!(!microsoft_token_sent_to_the_provider(&sign_ins), "no Microsoft token is handed to the own provider's token address");
}

#[test]
fn a_renewal_answered_before_the_sign_in_changed_is_forgotten_with_it() {
    let (stored, old, sign_ins) = scenario(Order::BeforeEdit);
    assert_eq!(stored, None, "the edit's forget leaves nothing under the new name");
    assert_eq!(old, None, "nor under the old one");
    assert!(!microsoft_token_sent_to_the_provider(&sign_ins));
}

#[test]
fn a_renewal_answered_with_the_sign_in_unchanged_is_remembered() {
    let (stored, _, _) = scenario(Order::Unchanged);
    assert_eq!(stored.as_deref(), Some(RENEWED), "the renewed refresh token replaces the remembered one");
}
