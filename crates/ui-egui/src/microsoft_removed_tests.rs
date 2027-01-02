// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Removing an account that signs in with Microsoft says that Microsoft keeps the sign-in, and
//! offers Microsoft's page, which opens only when the owner presses the button (#2633).
//! Addresses are invented.

use egui_kittest::kittest::Queryable as _;
use mailcraft_model::sync::Tokens;
use serde_json::{Value, json};

use super::{PERSONAL_PAGE, WORK_PAGE};
use crate::MailApp;
use crate::people_view::testing::{self, Window};

fn add(w: &mut Window, params: Value) -> u64 {
    w.state_mut().execute("account.add", params).unwrap()["id"].as_u64().unwrap()
}

/// A Microsoft account: a work one, as it says, unless its address is one only a personal
/// account has.
fn microsoft(email: &str) -> Value {
    let directory = if email.ends_with("@outlook.com") { Value::Null } else { json!("organisation") };
    json!({"email": email, "auth": "oauth2", "provider": "microsoft", "directory": directory,
        "incoming": {"host": "outlook.office365.com"}, "outgoing": {"host": "smtp.office365.com", "port": 587, "security": "starttls"}})
}

fn remove(w: &mut Window, id: u64) {
    w.state_mut().execute("account.remove", json!({"id": id})).unwrap();
    w.run_steps(3);
}

fn opened(w: &Window) -> Vec<String> {
    w.output()
        .platform_output
        .commands
        .iter()
        .filter_map(|c| match c {
            egui::OutputCommand::OpenUrl(open) => Some(open.url.clone()),
            _ => None,
        })
        .collect()
}

/// The account has signed in: what the sign-in brought is taken in, as account setup does.
fn signed_in(w: &mut Window, id: u64) {
    signed_in_with(w, id, "a");
}

fn signed_in_with(w: &mut Window, id: u64, access: &str) {
    w.state_mut().adopt_tokens(id, Tokens { access: access.into(), refresh: format!("{access}-r").into(), ..Default::default() });
}

fn page(app: &MailApp) -> Option<&'static str> {
    app.microsoft_removed.first().map(|r| r.page)
}

#[test]
fn a_work_account_offers_my_apps_and_opens_nothing_by_itself() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, id);
    assert_eq!(page(w.state()), Some(WORK_PAGE));
    assert!(w.query_by_label_contains("Microsoft keeps it").is_some(), "the line is shown");
    assert!(opened(&w).is_empty(), "nothing opens unless the owner asks");
    assert!(w.state().dialog.is_none(), "no dialog is opened");
}

#[test]
fn the_button_opens_the_page_and_puts_the_line_away() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, id);
    w.get_by_label("Open Microsoft's page").click();
    w.step();
    assert_eq!(opened(&w), vec![WORK_PAGE.to_string()]);
    w.run_steps(2);
    assert!(w.state().microsoft_removed.is_empty());
    assert!(w.query_by_label_contains("Microsoft keeps it").is_none());
}

#[test]
fn ok_puts_the_line_away_and_opens_nothing() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, id);
    w.get_by_label("OK").click();
    w.step();
    assert!(opened(&w).is_empty());
    assert!(w.state().microsoft_removed.is_empty());
}

#[test]
fn a_personal_account_offers_its_app_permissions_page() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("someone@outlook.com"));
    remove(&mut w, id);
    assert_eq!(page(w.state()), Some(PERSONAL_PAGE));
}

#[test]
fn a_personal_directory_named_by_the_sign_in_is_believed_over_the_address() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("someone@family.example"));
    let tenant = mailcraft_model::Directory::PERSONAL_TENANT.to_string();
    w.state_mut().tokens.insert(id, Tokens { access: "a".into(), refresh: "r".into(), tenant, ..Default::default() });
    remove(&mut w, id);
    assert_eq!(page(w.state()), Some(PERSONAL_PAGE));
}

#[test]
fn google_password_and_own_provider_accounts_say_nothing_of_microsoft() {
    let mut w = testing::window("view.mail");
    let google = add(
        &mut w,
        json!({"email": "one@example.org", "auth": "oauth2", "provider": "google",
            "incoming": {"host": "imap.gmail.com", "port": 993, "security": "tls"},
            "outgoing": {"host": "smtp.gmail.com", "port": 465, "security": "tls"}}),
    );
    let imap = add(
        &mut w,
        json!({"email": "two@example.org", "auth": "password",
            "incoming": {"host": "imap.example.org", "port": 993, "security": "tls"},
            "outgoing": {"host": "smtp.example.org", "port": 465, "security": "tls"}}),
    );
    // An account that signs in with an identity provider of the owner's own.
    let issuer = "https://id.example.org/realms/mail";
    let own = add(
        &mut w,
        json!({"email": "three@example.org", "incoming": {"host": "mail.example.org"}, "outgoing": {"host": "mail.example.org"},
            "auth": "oauth2", "provider": "custom", "clientId": "mailcraft", "issuer": issuer,
            "authorizeUrl": format!("{issuer}/auth"), "tokenUrl": format!("{issuer}/token")}),
    );
    remove(&mut w, google);
    remove(&mut w, imap);
    remove(&mut w, own);
    assert!(w.state().microsoft_removed.is_empty());
    assert!(w.query_by_label_contains("Microsoft keeps it").is_none());
}

#[test]
fn a_sign_in_another_account_still_uses_is_not_offered_for_removal() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("owner@contoso.example"));
    // Another address of the same user, signing in as them.
    let mut alias = microsoft("alias@contoso.example");
    alias["username"] = json!("owner@contoso.example");
    let _kept = add(&mut w, alias);
    remove(&mut w, id);
    assert!(w.state().microsoft_removed.is_empty());
}

#[test]
fn the_line_goes_when_the_account_is_added_again() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, id);
    assert!(!w.state().microsoft_removed.is_empty());
    let again = add(&mut w, microsoft("owner@contoso.example"));
    w.run_steps(3);
    assert!(!w.state().microsoft_removed.is_empty(), "added but not signed in: the old grant may still be there");
    signed_in(&mut w, again);
    w.run_steps(3);
    assert!(w.state().microsoft_removed.is_empty());
    assert!(w.query_by_label_contains("Microsoft keeps it").is_none());
}

#[test]
fn a_graph_account_is_offered_the_page_too() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, json!({"email": "owner@contoso.example", "kind": "microsoft"}));
    remove(&mut w, id);
    assert_eq!(page(w.state()), Some(WORK_PAGE));
}

#[test]
fn two_removals_are_each_offered_in_turn() {
    let mut w = testing::window("view.mail");
    let personal = add(&mut w, microsoft("someone@outlook.com"));
    let work = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, personal);
    remove(&mut w, work);
    assert_eq!(page(w.state()), Some(PERSONAL_PAGE), "the first is shown first");
    w.get_by_label("Open Microsoft's page").click();
    w.step();
    assert_eq!(opened(&w), vec![PERSONAL_PAGE.to_string()]);
    w.run_steps(2);
    assert_eq!(page(w.state()), Some(WORK_PAGE), "the second is still owed");
    w.get_by_label("OK").click();
    w.run_steps(2);
    assert!(w.state().microsoft_removed.is_empty());
}

#[test]
fn the_same_sign_in_is_offered_once() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("owner@contoso.example"));
    let gone = w.state().session.mailbox.account(id).unwrap().clone();
    remove(&mut w, id);
    w.state_mut().note_microsoft_removed(&gone);
    assert_eq!(w.state().microsoft_removed.len(), 1);
}

#[test]
fn another_application_signing_in_as_the_same_user_does_not_hide_the_offer() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("owner@contoso.example"));
    // The same user, through another application registration: a grant of its own.
    let mut other = microsoft("owner@contoso.example");
    other["clientId"] = json!("00000000-0000-0000-0000-00000000abcd");
    other["email"] = json!("alias@contoso.example");
    other["username"] = json!("owner@contoso.example");
    let _kept = add(&mut w, other.clone());
    remove(&mut w, id);
    assert_eq!(page(w.state()), Some(WORK_PAGE));
    // Nor does adding it again so.
    other["email"] = json!("owner@contoso.example");
    other["username"] = json!("");
    let _again = add(&mut w, other);
    w.run_steps(2);
    assert_eq!(page(w.state()), Some(WORK_PAGE));
}

#[test]
fn each_line_names_its_own_address_in_turn() {
    let mut w = testing::window("view.mail");
    let first = add(&mut w, microsoft("someone@outlook.com"));
    let second = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, first);
    remove(&mut w, second);
    assert!(w.query_by_label_contains("sign-in of someone@outlook.com").is_some(), "the first removed is named first");
    assert!(w.query_by_label_contains("owner@contoso.example on this computer").is_none());
    w.get_by_label("OK").click();
    w.run_steps(3);
    assert!(w.query_by_label_contains("sign-in of owner@contoso.example").is_some(), "then the second");
}

/// A click the control channel sends (`ui.click`) on one of the line's buttons; what any frame
/// opened.
fn driven_click(w: &mut Window, kind: &str) -> Vec<String> {
    let ctx = w.ctx.clone();
    let (req, _reply) = crate::ControlRequest::new("ui.click", json!({"kind": kind, "id": 0}));
    let _ = crate::control::handle(w.state_mut(), &ctx, &req);
    // Frames as the window runs them, with what the control channel injected.
    let mut urls = Vec::new();
    for _ in 0..8 {
        let mut raw = std::mem::take(w.input_mut());
        w.state_mut().raw_input_hook(&mut raw);
        *w.input_mut() = raw;
        w.step();
        urls.extend(opened(w));
    }
    urls
}

#[test]
fn a_driven_click_neither_opens_the_page_nor_puts_the_line_away() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, id);
    for kind in ["microsoftRemovedOpen", "microsoftRemovedOk"] {
        assert!(w.state().hit.rect(kind, 0).is_some(), "{kind} is on screen");
        assert!(driven_click(&mut w, kind).is_empty(), "{kind}: a script's click opens nothing");
        assert_eq!(page(w.state()), Some(WORK_PAGE), "{kind}: the line stays for the owner");
    }
}

#[test]
fn a_later_removal_of_the_same_sign_in_updates_the_line_owed() {
    let mut w = testing::window("view.mail");
    let first = add(&mut w, microsoft("someone@outlook.com"));
    let other = add(&mut w, microsoft("owner@contoso.example"));
    let mut gone = w.state().session.mailbox.account(first).unwrap().clone();
    remove(&mut w, first);
    remove(&mut w, other);
    assert_eq!(page(w.state()), Some(PERSONAL_PAGE));
    // The same grant (user, application and kind), removed again under another address while
    // nothing was laid out: the line owed takes the latest, in its place in the queue.
    gone.username = gone.email.clone();
    gone.email = "alias@outlook.com".into();
    w.state_mut().note_microsoft_removed(&gone);
    let addresses: Vec<_> = w.state().microsoft_removed.iter().map(|r| r.grant.email.as_str()).collect();
    assert_eq!(addresses, vec!["alias@outlook.com", "owner@contoso.example"], "kept in order, not added again");
    // The same address as a work account is another identity: a line of its own.
    if let Some(oauth) = gone.oauth.as_mut() {
        oauth.directory = mailcraft_model::Directory::Organisation;
    }
    w.state_mut().note_microsoft_removed(&gone);
    let pages: Vec<_> = w.state().microsoft_removed.iter().map(|r| r.page).collect();
    assert_eq!(pages, vec![PERSONAL_PAGE, WORK_PAGE, WORK_PAGE]);
}

#[test]
fn an_account_added_again_takes_its_line_away_while_file_is_open() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, id);
    w.state_mut().ui.backstage = true;
    let again = add(&mut w, microsoft("owner@contoso.example"));
    signed_in(&mut w, again);
    w.run_steps(3);
    assert!(w.state().microsoft_removed.is_empty(), "taken away whatever is on screen");
}

#[test]
fn a_bare_user_name_alone_is_not_the_same_user() {
    let mut w = testing::window("view.mail");
    let mut one = microsoft("one@contoso.example");
    one["username"] = json!("admin");
    let mut two = microsoft("two@fabrikam.example");
    two["username"] = json!("Admin");
    let one = add(&mut w, one);
    let two = add(&mut w, two);
    signed_in(&mut w, two);
    remove(&mut w, one);
    assert_eq!(page(w.state()), Some(WORK_PAGE), "another directory's admin is another user");
}

#[test]
fn a_user_name_that_is_an_address_matches_whatever_its_case() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("owner@contoso.example"));
    let mut alias = microsoft("alias@contoso.example");
    alias["username"] = json!("Owner@Contoso.example");
    let _kept = add(&mut w, alias);
    remove(&mut w, id);
    assert!(w.state().microsoft_removed.is_empty());
}

#[test]
fn tokens_from_before_the_application_changed_are_not_a_new_sign_in() {
    let mut w = testing::window("view.mail");
    let mut removed = microsoft("owner@contoso.example");
    removed["clientId"] = json!("client-e");
    let id = add(&mut w, removed);
    // Another address of the same user, through this installation's application, signed in.
    let mut alias = microsoft("alias@contoso.example");
    alias["username"] = json!("owner@contoso.example");
    let alias = add(&mut w, alias);
    signed_in(&mut w, alias);
    remove(&mut w, id);
    assert_eq!(page(w.state()), Some(WORK_PAGE));
    // This installation's application becomes the removed account's: the alias's tokens are
    // still the old application's, so the removed grant may still be there.
    w.state_mut().execute("ui.microsoftClientId", json!({"value": "client-e"})).unwrap();
    w.run_steps(3);
    assert_eq!(page(w.state()), Some(WORK_PAGE), "old tokens are not a sign-in through client-e");
    // Signed in again, through client-e now: the line goes.
    signed_in_with(&mut w, alias, "new");
    w.run_steps(3);
    assert!(w.state().microsoft_removed.is_empty());
}

#[test]
fn tokens_held_or_a_failed_renewal_are_not_a_sign_in() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, id);
    let again = add(&mut w, microsoft("owner@contoso.example"));
    // Tokens held without a sign-in being seen (read back, say) say nothing of whose grant they are.
    w.state_mut().tokens.insert(again, Tokens { access: "held".into(), refresh: "held-r".into(), ..Default::default() });
    w.run_steps(3);
    assert_eq!(page(w.state()), Some(WORK_PAGE), "held tokens are not a sign-in");
    // A renewal that came to nothing clears the access token: still nobody signed in.
    if let Some(t) = w.state_mut().tokens.get_mut(&again) {
        t.access.clear();
    }
    w.run_steps(3);
    assert_eq!(page(w.state()), Some(WORK_PAGE), "a failed renewal is not a sign-in");
    signed_in(&mut w, again);
    w.run_steps(3);
    assert!(w.state().microsoft_removed.is_empty(), "a sign-in that came back is");
}

#[test]
fn a_grant_from_the_application_before_is_not_ended_by_a_sign_in_through_the_new_one() {
    let mut w = testing::window("view.mail");
    w.state_mut().execute("ui.microsoftClientId", json!({"value": "client-d"})).unwrap();
    let id = add(&mut w, microsoft("owner@contoso.example"));
    signed_in(&mut w, id);
    // This installation's application changes; the account's grant is still client-d's.
    w.state_mut().execute("ui.microsoftClientId", json!({"value": "client-c"})).unwrap();
    remove(&mut w, id);
    assert_eq!(page(w.state()), Some(WORK_PAGE));
    // Added again and signed in through client-c: client-d's grant may still be there.
    let again = add(&mut w, microsoft("owner@contoso.example"));
    signed_in(&mut w, again);
    w.run_steps(3);
    assert_eq!(page(w.state()), Some(WORK_PAGE), "a client-c sign-in doesn't end client-d's grant");
    // A configured alias through client-c doesn't either.
    let mut alias = microsoft("alias@contoso.example");
    alias["username"] = json!("owner@contoso.example");
    let _alias = add(&mut w, alias);
    w.run_steps(3);
    assert_eq!(page(w.state()), Some(WORK_PAGE));
}

/// A sign-in under way for `account`, through `client`, answered by what is sent.
fn pending(w: &mut Window, account: u64, client: &str) -> std::sync::mpsc::Sender<Result<Tokens, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let app = w.state_mut();
    let snapshot = app.session.mailbox.account(account).cloned();
    app.signing_in = Some(crate::SigningIn {
        refresh_refused: Default::default(),
        graph: false,
        favorites: false,
        quiet: true,
        account,
        snapshot,
        shared: None,
        sync: false,
        browser: false,
        opening: app.session.openings(),
        client: client.to_string(),
        rx,
        cancel: Default::default(),
    });
    tx
}

#[test]
fn only_a_sign_in_that_came_back_through_the_same_application_takes_the_line_away() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, id);
    let again = add(&mut w, microsoft("owner@contoso.example"));
    // A renewal that came to nothing.
    pending(&mut w, again, "").send(Err("the network is down".into())).unwrap();
    w.state_mut().poll_sign_in();
    w.run_steps(2);
    assert_eq!(page(w.state()), Some(WORK_PAGE));
    // One that came back, through another application.
    let tokens = Tokens { access: "x".into(), refresh: "x-r".into(), ..Default::default() };
    pending(&mut w, again, "client-other").send(Ok(tokens.clone())).unwrap();
    w.state_mut().poll_sign_in();
    w.run_steps(2);
    assert_eq!(page(w.state()), Some(WORK_PAGE));
    // Through the removed grant's application: the line goes.
    pending(&mut w, again, "").send(Ok(tokens)).unwrap();
    w.state_mut().poll_sign_in();
    w.run_steps(2);
    assert!(w.state().microsoft_removed.is_empty());
}

#[test]
fn a_work_sign_in_does_not_take_away_a_personal_accounts_line() {
    let mut w = testing::window("view.mail");
    // One address, two identities: a personal account and a work account.
    let mut personal = microsoft("owner@fabrikam.example");
    personal["directory"] = json!("personal");
    let id = add(&mut w, personal);
    remove(&mut w, id);
    assert_eq!(page(w.state()), Some(PERSONAL_PAGE));
    let work = add(&mut w, microsoft("owner@fabrikam.example"));
    w.run_steps(2);
    assert_eq!(page(w.state()), Some(PERSONAL_PAGE), "a work account doesn't hold the personal grant back");
    signed_in(&mut w, work);
    w.run_steps(2);
    assert_eq!(page(w.state()), Some(PERSONAL_PAGE), "a work sign-in doesn't end the personal grant");
    // A sign-in of a kind nobody named leaves it too.
    let mut unnamed = microsoft("owner@fabrikam.example");
    unnamed["directory"] = Value::Null;
    unnamed["email"] = json!("alias@fabrikam.example");
    unnamed["username"] = json!("owner@fabrikam.example");
    let unnamed = add(&mut w, unnamed);
    signed_in(&mut w, unnamed);
    w.run_steps(2);
    assert_eq!(page(w.state()), Some(PERSONAL_PAGE));
}

#[test]
fn a_sign_in_seen_in_another_mailbox_says_nothing_of_this_ones_account() {
    let mut w = testing::window("view.mail");
    let mut personal = microsoft("owner@fabrikam.example");
    personal["directory"] = json!("personal");
    let id = add(&mut w, personal);
    signed_in(&mut w, id);
    // Another mailbox, whose work account has the same id.
    let app = w.state_mut();
    let mut other = app.session.mailbox.clone();
    if let Some(a) = other.accounts.iter_mut().find(|a| a.id == id)
        && let Some(oauth) = a.oauth.as_mut()
    {
        oauth.directory = mailcraft_model::Directory::Organisation;
    }
    app.session.replace_mailbox(other, None);
    app.drop_secrets_if_replaced();
    remove(&mut w, id);
    assert_eq!(page(w.state()), Some(WORK_PAGE), "the page for this mailbox's account");
}

#[test]
fn a_line_stays_with_the_user_who_signed_in_whatever_the_account_is_called_since() {
    let mut w = testing::window("view.mail");
    let id = add(&mut w, microsoft("alice@contoso.example"));
    signed_in(&mut w, id);
    // Its user name changes; nobody signs in again before it is removed.
    w.state_mut().execute("account.edit", json!({"id": id, "username": "bob@contoso.example"})).unwrap();
    remove(&mut w, id);
    assert!(w.query_by_label_contains("sign-in of alice@contoso.example").is_some(), "the line names whose grant it is");
    // Bob signing in is not Alice signing in again.
    let mut bob = microsoft("bob@contoso.example");
    bob["username"] = json!("bob@contoso.example");
    let bob = add(&mut w, bob);
    signed_in(&mut w, bob);
    w.run_steps(2);
    assert_eq!(page(w.state()), Some(WORK_PAGE));
}

type Asked = std::sync::Arc<std::sync::Mutex<Vec<(String, Vec<String>)>>>;

/// A host that ends sign-ins as `answer` says, and what it was asked for.
fn ending(w: &mut Window, answer: Result<(), String>) -> Asked {
    let asked = Asked::default();
    let seen = asked.clone();
    w.state_mut().services.end_microsoft_sessions = Some(Box::new(move |oauth, who| {
        seen.lock().unwrap().push((oauth.client_id, who));
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(answer.clone()).unwrap();
        rx
    }));
    asked
}

/// Signing out everywhere (G1): offered for a work account alone, asks first and says what else it
/// ends, and the line goes only once it is done.
#[test]
fn a_work_account_can_be_signed_out_everywhere_after_a_question() {
    let mut w = testing::window("view.mail");
    let asked = ending(&mut w, Ok(()));
    let id = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, id);
    w.get_by_label_contains("Sign out everywhere").click();
    w.run_steps(3);
    let question = super::question(w.state()).unwrap();
    assert!(question.text.contains("not only MailCraft") && question.text.contains("owner@contoso.example"));
    assert!(asked.lock().unwrap().is_empty(), "nothing before the yes");
    w.state_mut().set_dialog(None);
    w.state_mut().end_microsoft_sessions().unwrap();
    w.run_steps(3);
    assert_eq!(asked.lock().unwrap()[0].1[0], "owner@contoso.example");
    assert_eq!(page(w.state()), None, "ended: nothing is owed");
}

#[test]
fn a_refusal_keeps_the_line_and_its_page() {
    let mut w = testing::window("view.mail");
    let _asked = ending(&mut w, Err("Your organisation's administrator has to approve this once".into()));
    let id = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, id);
    w.state_mut().end_microsoft_sessions().unwrap();
    w.run_steps(3);
    assert_eq!(page(w.state()), Some(WORK_PAGE));
    assert!(w.state().ending_sessions.is_none(), "it can be tried again");
}

#[test]
fn a_personal_account_or_a_script_can_not() {
    let mut w = testing::window("view.mail");
    let asked = ending(&mut w, Ok(()));
    assert!(super::question(w.state()).is_none(), "nothing was removed");
    let id = add(&mut w, microsoft("owner@outlook.com"));
    remove(&mut w, id);
    assert_eq!(page(w.state()), Some(PERSONAL_PAGE));
    assert!(super::question(w.state()).is_none() && w.state_mut().end_microsoft_sessions().is_err());
    let mut w = testing::window("view.mail");
    let by_script = ending(&mut w, Ok(()));
    let id = add(&mut w, microsoft("owner@contoso.example"));
    remove(&mut w, id);
    w.state_mut().driven = true;
    assert!(w.state_mut().execute("ui.endMicrosoftSessions", json!({})).is_err());
    assert!(asked.lock().unwrap().is_empty() && by_script.lock().unwrap().is_empty());
}
