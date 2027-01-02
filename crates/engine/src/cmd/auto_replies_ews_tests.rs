// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Info › Automatic Replies for an Exchange server account (#2110): the same commands as
//! for a Microsoft account, the request its host reads them with, and what is refused.

use mailcraft_model::Id;
use mailcraft_model::auto_replies::{AutoReplies, AutoReplyStatus};
use serde_json::{Value, json};

use super::auto_replies::{ARCHIVE, NOT_READ, NOT_SUPPORTED, REPLY_TOO_LONG, ews_request, is_ews, reply_accounts};
use crate::Session;
use crate::agent::{self, Access, Class};
use crate::sync_driver::{Busy, RepliesCame, RepliesFacts, RepliesPlan};

/// 2026-09-21T13:46:40Z.
const NOW: i64 = 1_790_000_000;
const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";

fn session() -> (Session, Id) {
    let mut s = Session::at(crate::sample::mailbox(NOW, 0), NOW, 0);
    let added = s.run("account.add", &json!({"email": "ada@example.org", "kind": "exchange", "ews": {"url": URL, "username": "CORP\\ada"}})).unwrap();
    (s, added["id"].as_u64().unwrap())
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// What the host brings back from `GetUserOofSettings`, in Graph's names (`OofSettings::to_graph`).
fn from_server() -> Value {
    json!({
        "status": "scheduled",
        "externalAudience": "contactsOnly",
        "scheduledStartDateTime": {"dateTime": "2026-09-21T08:00:00", "timeZone": "UTC"},
        "scheduledEndDateTime": {"dateTime": "2026-09-28T17:00:00", "timeZone": "UTC"},
        "internalReplyMessage": "<html><body><p>Away until <b>Monday</b>.</p><script>steal()</script></body></html>",
        "externalReplyMessage": "Out of the office<br>Ask bo@example.org",
    })
}

#[test]
fn an_exchange_server_account_has_automatic_replies_like_a_microsoft_one() {
    let (mut s, account) = session();
    assert!(is_ews(&s.mailbox, account));
    assert_eq!(reply_accounts(&s.mailbox), vec![account]);
    let asked = run(&mut s, "account.automaticReplies", json!({}));
    assert_eq!((asked["account"].as_u64(), asked["known"].clone(), asked["ask"]["account"].as_u64()), (Some(account), Value::Null, Some(account)));
    // Changed before the server's setting is read: refused, so nothing is written over unseen.
    assert_eq!(s.run("account.setAutomaticReplies", &json!({"account": account, "status": "disabled"})).unwrap_err().to_string(), NOT_READ);

    let known = run(&mut s, "sync.applyAutomaticReplies", json!({"account": account, "setting": from_server()}));
    assert_eq!((known["status"].as_str(), known["audience"].as_str()), (Some("scheduled"), Some("contactsOnly")));
    assert_eq!((known["start"].as_str(), known["end"].as_str()), (Some("2026-09-21T08:00"), Some("2026-09-28T17:00")));
    // Plain text: nothing of the HTML runs or is kept; the lines of a plain reply stay lines.
    let internal = known["internal"].as_str().unwrap();
    assert!(internal.contains("Away until Monday.") && !internal.contains('<') && !internal.contains("steal"), "{internal}");
    let external = known["external"].as_str().unwrap();
    assert!(external.contains("Out of the office\nAsk bo@example.org"), "{external}");
    assert_eq!(known["on"].as_bool(), Some(true));

    // A change in Graph's names, its times in UTC and what the owner typed as escaped HTML.
    let said = run(
        &mut s,
        "account.setAutomaticReplies",
        json!({"account": account, "status": "scheduled", "start": "2026-10-01T09:00", "end": "2026-10-02T09:00", "external": "Back <soon> & well", "audience": "none"}),
    );
    assert_eq!(said["pending"], "automaticReplies");
    let change = &said["change"];
    assert_eq!(change["scheduledStartDateTime"], json!({"dateTime": "2026-10-01T09:00:00", "timeZone": "UTC"}));
    assert_eq!(change["externalAudience"], "none");
    assert_eq!(change["externalReplyMessage"], "<p>Back &lt;soon&gt; &amp; well</p>\n");
    // The reply inside the organisation, untouched, isn't sent: the host writes back the server's own.
    assert!(change.get("internalReplyMessage").is_none(), "{change}");

    // What the host is given: the account's own server, sign-in name and address, and the change.
    let change: AutoReplies = serde_json::from_value(said["change"].clone()).unwrap();
    let request = ews_request(&s, account, Some(change.clone())).unwrap();
    assert_eq!((request.url.as_str(), request.username.as_str(), request.email.as_str()), (URL, "CORP\\ada", "ada@example.org"));
    assert_eq!(request.change, Some(change));
    let logged = format!("{request:?}");
    assert!(!logged.contains("exchange.example.org") && !logged.contains("ada@"), "{logged}");

    // Working offline: no change, and the server isn't to be asked.
    run(&mut s, "sync.offline", json!({"value": true}));
    assert!(run(&mut s, "account.automaticReplies", json!({"account": account})).get("ask").is_none());
    let offline = s.run("account.setAutomaticReplies", &json!({"account": account, "status": "disabled"})).unwrap_err().to_string();
    assert!(offline.contains("offline"), "{offline}");
}

#[test]
fn an_online_archive_or_an_account_without_a_usable_server_has_none() {
    let (mut s, account) = session();
    // An address an older file could hold, which no request may go to.
    if let Some(server) = s.mailbox.accounts.iter_mut().find(|a| a.id == account).and_then(|a| a.ews.as_mut()) {
        server.url = "http://exchange.example.org/EWS/Exchange.asmx".into();
    }
    assert!(reply_accounts(&s.mailbox).is_empty());
    // Said as every request of the account says it, never as if Exchange server accounts had none.
    let said = s.run("account.automaticReplies", &json!({"account": account})).unwrap_err().to_string();
    assert!(said.contains("has no Exchange server address that can be used") && said != NOT_SUPPORTED, "{said}");
    assert!(ews_request(&s, account, None).is_err());
    assert!(s.run("sync.applyAutomaticReplies", &json!({"account": account, "setting": {"status": "disabled"}})).is_err());

    // An online archive: its mailbox's replies are the ones there are.
    let (mut s, account) = session();
    let archive = s.mailbox.accounts.iter().find(|a| a.id == account).cloned().map(|mut a| {
        a.id = account + 1_000;
        a.archive_of = Some(account);
        a
    });
    s.mailbox.accounts.extend(archive);
    assert_eq!(reply_accounts(&s.mailbox), vec![account]);
    assert_eq!(s.run("account.automaticReplies", &json!({"account": account + 1_000})).unwrap_err().to_string(), ARCHIVE);
}

#[test]
fn a_reply_too_long_for_the_server_is_refused_never_cut() {
    let (mut s, account) = session();
    run(&mut s, "sync.applyAutomaticReplies", json!({"account": account, "setting": from_server()}));
    // Short enough to type, too long once written as HTML (a link is written twice, escaped).
    let typed = vec![format!("https://example.org/?{}a", "&".repeat(1_900)); 7].join(" ");
    assert!(typed.chars().count() <= mailcraft_model::auto_replies::MAX_REPLY_TEXT);
    let refused = s.run("account.setAutomaticReplies", &json!({"account": account, "status": "alwaysEnabled", "internal": typed}));
    assert_eq!(refused.unwrap_err().to_string(), REPLY_TOO_LONG);
    // One that fits goes whole: its HTML ends as it was written, never inside a tag.
    let said = run(&mut s, "account.setAutomaticReplies", json!({"account": account, "status": "alwaysEnabled", "internal": "x".repeat(16_000)}));
    let html = said["change"]["internalReplyMessage"].as_str().unwrap();
    assert!(html.ends_with("</p>\n") && html.len() <= mailcraft_model::auto_replies::MAX_REPLY_HTML, "{}", html.len());
}

#[test]
fn the_driver_reads_an_exchange_server_account_s_replies_without_a_sign_in() {
    let (mut s, account) = session();
    let facts = RepliesFacts { reachable: true, running: false, busy: Busy::default() };
    // No refresh token: an Exchange server account signs in with its password, given by the host.
    let look = s.auto_replies_due(&facts, |_| None, 0.0);
    assert_eq!(look.plans, vec![RepliesPlan { account, change: None }]);
    s.auto_replies_started(account, 0.0);
    let setting = AutoReplies { status: Some(AutoReplyStatus::AlwaysEnabled), ..Default::default() };
    let answer = s.auto_replies_answered(account, 0, 1.0, &RepliesCame { setting: Some(&setting), ..Default::default() }).unwrap();
    assert!(answer.trouble.is_none() && !answer.ask);
    assert!(s.auto_replies.get(&account).is_some_and(|known| known.on_at(s.now())));
    // The organisation keeps them: said as such, never a question about a sign-in.
    let denied = s.auto_replies_answered(
        account,
        0,
        2.0,
        &RepliesCame { setting: Some(&setting), write_denied: true, error: "refused", ..Default::default() },
    );
    assert!(denied.is_some_and(|a| !a.ask));
}

#[test]
fn an_agent_needs_the_owner_to_change_an_exchange_server_account_s_replies() {
    assert_eq!(agent::access("account.setAutomaticReplies"), Some(Access::Owner(Class::Send)));
    let (s, account) = session();
    let what = agent::describe(&s, "account.setAutomaticReplies", &json!({"account": account, "status": "alwaysEnabled", "internal": "Away"}));
    assert!(what.contains("ada@example.org") && what.contains("on the owner's behalf"), "{what}");
}
