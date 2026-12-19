// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A personal Microsoft account kept in step through Graph sends over SMTP (#2603): its pages ask
//! for `SMTP.Send`, a work or school account's never do, and a token for it alone is asked for
//! with the refresh token, a no about the permission being the owner's to turn into a yes.
//! Nothing here leaves this machine.

use mailcraft_model::Directory;

use super::*;
use crate::fake::{FakeHttp, json_answer};

const SMTP_SEND: &str = "https://outlook.office.com/SMTP.Send";

fn work() -> OAuth {
    OAuth { provider: OAuthProvider::Microsoft, client_id: "client-1".into(), directory: Directory::Organisation, ..Default::default() }
}

fn personal() -> OAuth {
    OAuth { directory: Directory::Personal, ..work() }
}

fn has(scope: &str, permission: &str) -> bool {
    scope.split_whitespace().any(|s| s == permission)
}

fn at(server: &FakeHttp, resource: Resource) -> Endpoints {
    Endpoints { authorize: server.url("/authorize"), token: server.url("/token"), ..Endpoints::for_resource(&personal(), resource) }
}

fn form_of(server: &FakeHttp, n: usize) -> std::collections::HashMap<String, String> {
    let request = server.request(n);
    let body = request.split_once("\r\n\r\n").map_or("", |(_, body)| body);
    http::pairs(body).into_iter().collect()
}

#[test]
fn a_personal_accounts_graph_page_asks_for_sending_over_smtp_and_falls_back_without_it() {
    for page in [Endpoints::for_resource(&personal(), Resource::GraphMail), Endpoints::for_resource_without_sync(&personal(), Resource::GraphMail)] {
        assert!(has(&page.consent, SMTP_SEND), "{}", page.consent);
        // A page that won't have it is asked again for less, without it.
        assert!(!has(&page.fewer, SMTP_SEND) && !has(&page.lesser, SMTP_SEND), "{page:?}");
        assert!(!page.lesser.is_empty(), "{page:?}");
        // The tokens of the sign-in are Graph's alone.
        assert!(!has(&page.scope, SMTP_SEND), "{}", page.scope);
    }
    // A work or school account's pages never ask for it, nor a personal account's on IMAP (its
    // sign-in for mail covers SMTP already).
    for resource in [Resource::Mail, Resource::Graph, Resource::GraphMail] {
        let page = Endpoints::for_resource(&work(), resource);
        assert!(!has(&page.consent, SMTP_SEND), "{resource:?}: {page:?}");
    }
    for resource in [Resource::Mail, Resource::Graph] {
        assert!(!has(&Endpoints::for_resource(&personal(), resource).consent, SMTP_SEND), "{resource:?}");
    }
    // The one page for an older sign-in: a personal account kept in step through Graph is asked
    // for it, and nothing of shared mailboxes; a work account never.
    assert!(has(&sync_endpoints(&personal(), "ada@example.org", true).consent, SMTP_SEND));
    assert!(!has(&sync_endpoints(&personal(), "ada@example.org", false).consent, SMTP_SEND));
    let page = sync_endpoints(&work(), "ada@example.org", true);
    assert!(!has(&page.consent, SMTP_SEND) && page.consent.contains("Shared"), "{}", page.consent);
    // An Outlook.com address whose directory isn't known yet is a personal account.
    let unknown = OAuth { directory: Directory::Unknown, ..work() };
    assert!(has(&sync_endpoints(&unknown, "ada@outlook.com", true).consent, SMTP_SEND));
}

#[test]
fn a_token_for_sending_over_smtp_asks_for_that_alone() {
    let granted = r#"{"token_type":"Bearer","expires_in":3600,"access_token":"smtp-access","refresh_token":"re-fresh-2"}"#;
    let server = FakeHttp::answering(json_answer("200 OK", granted));
    let got = refresh_smtp_at(&at(&server, Resource::Smtp), &at(&server, Resource::GraphMail), &personal(), "re-fresh").token.unwrap();
    assert_eq!((got.access.as_str(), got.refresh.as_str(), server.asked()), ("smtp-access", "re-fresh-2", 1));
    let scope = form_of(&server, 0)["scope"].clone();
    assert!(has(&scope, SMTP_SEND) && has(&scope, "offline_access"), "{scope}");
    assert!(!scope.contains("graph.microsoft.com") && !scope.contains("IMAP"), "{scope}");
    // A server that says what it gave, and gave something else: the owner is to be asked.
    let other = r#"{"token_type":"Bearer","expires_in":3600,"access_token":"a","scope":"https://outlook.office.com/IMAP.AccessAsUser.All"}"#;
    let server = FakeHttp::answering(json_answer("200 OK", other));
    assert!(
        refresh_smtp_at(&at(&server, Resource::Smtp), &at(&server, Resource::GraphMail), &personal(), "re-fresh")
            .token
            .unwrap_err()
            .is_consent_needed()
    );
}

#[test]
fn a_no_about_the_permission_is_a_question_for_the_owner_and_a_dead_sign_in_is_not() {
    let unasked = r#"{"error":"invalid_grant","error_description":"AADSTS65001: The user or administrator has not consented to use the application with ID 'client-1' named 'MailCraft'.","error_codes":[65001],"suberror":"consent_required"}"#;
    let server = FakeHttp::answering(json_answer("400 Bad Request", unasked));
    let error = refresh_smtp_at(&at(&server, Resource::Smtp), &at(&server, Resource::GraphMail), &personal(), "re-fresh").token.unwrap_err();
    assert!(error.is_consent_needed() && !error.is_refused_sign_in(), "{error}");
    assert_eq!(server.asked(), 1);
    // #520: a bare no. Graph mail still takes the sign-in: it is the permission.
    let mail = r#"{"token_type":"Bearer","expires_in":3600,"access_token":"graph-access"}"#;
    let bare = r#"{"error":"invalid_grant"}"#;
    let server = FakeHttp::start(move |n, _| if n == 0 { json_answer("400 Bad Request", bare) } else { json_answer("200 OK", mail) });
    let error = refresh_smtp_at(&at(&server, Resource::Smtp), &at(&server, Resource::GraphMail), &personal(), "re-fresh").token.unwrap_err();
    assert!(error.is_consent_needed(), "{error}");
    assert!(has(&form_of(&server, 1)["scope"], "https://graph.microsoft.com/Mail.ReadWrite"));
    // Graph mail doesn't either: the sign-in is over.
    let server = FakeHttp::answering(json_answer("400 Bad Request", bare));
    let error = refresh_smtp_at(&at(&server, Resource::Smtp), &at(&server, Resource::GraphMail), &personal(), "re-fresh").token.unwrap_err();
    assert!(error.is_refused_sign_in() && !error.is_consent_needed(), "{error}");
    // Graph couldn't say: neither, and the mail waits.
    let busy = r#"{"error":"temporarily_unavailable","error_description":"Busy."}"#;
    let server =
        FakeHttp::start(move |n, _| if n == 0 { json_answer("400 Bad Request", bare) } else { json_answer("503 Service Unavailable", busy) });
    let error = refresh_smtp_at(&at(&server, Resource::Smtp), &at(&server, Resource::GraphMail), &personal(), "re-fresh").token.unwrap_err();
    assert!(!error.is_refused_sign_in() && !error.is_consent_needed(), "{error}");
}

#[test]
fn only_a_microsoft_sign_in_sends_this_way() {
    for provider in [OAuthProvider::Google, OAuthProvider::Custom] {
        let oauth = OAuth { provider, ..personal() };
        assert!(refresh_smtp(&oauth, "re-fresh").token.is_err());
    }
}

/// A refresh token the provider rotated on the way to a no is kept, never lost with the no.
#[test]
fn a_refresh_token_given_on_the_way_to_a_no_is_kept() {
    // The probe of the Graph mail after a bare no.
    let mail = r#"{"token_type":"Bearer","expires_in":3600,"access_token":"graph-access","refresh_token":"re-fresh-3"}"#;
    let bare = r#"{"error":"invalid_grant"}"#;
    let server = FakeHttp::start(move |n, _| if n == 0 { json_answer("400 Bad Request", bare) } else { json_answer("200 OK", mail) });
    let got = refresh_smtp_at(&at(&server, Resource::Smtp), &at(&server, Resource::GraphMail), &personal(), "re-fresh");
    assert!(got.token.unwrap_err().is_consent_needed());
    assert_eq!(got.newest.map(|t| t.refresh), Some("re-fresh-3".into()));
    // A token that doesn't cover sending.
    let other = r#"{"token_type":"Bearer","expires_in":3600,"access_token":"a","refresh_token":"re-fresh-4","scope":"https://outlook.office.com/IMAP.AccessAsUser.All"}"#;
    let server = FakeHttp::answering(json_answer("200 OK", other));
    let got = refresh_smtp_at(&at(&server, Resource::Smtp), &at(&server, Resource::GraphMail), &personal(), "re-fresh");
    assert!(got.token.unwrap_err().is_consent_needed());
    assert_eq!(got.newest.map(|t| t.refresh), Some("re-fresh-4".into()));
}

/// A page whose hint is an Outlook.com address asks for sending over SMTP whatever the settings
/// know yet (the phone's sign-in, the desktop's), a work address's never.
#[test]
fn a_page_for_an_outlook_com_hint_asks_for_sending_over_smtp() {
    let unknown = OAuth { directory: Directory::Unknown, ..work() };
    let page = Endpoints::for_resource_without_sync(&unknown, Resource::GraphMail).for_hint(&unknown, "ada@outlook.com", Resource::GraphMail);
    assert!(has(&page.consent, SMTP_SEND) && !page.consent.contains("Shared"), "{}", page.consent);
    let page = Endpoints::for_resource_without_sync(&unknown, Resource::GraphMail).for_hint(&unknown, "ada@example.org", Resource::GraphMail);
    assert!(!has(&page.consent, SMTP_SEND), "{}", page.consent);
    // Mail over IMAP: never.
    let page = Endpoints::for_resource(&unknown, Resource::Mail).for_hint(&unknown, "ada@outlook.com", Resource::Mail);
    assert!(!has(&page.consent, SMTP_SEND), "{}", page.consent);
}

/// How long the address of a personal account's Graph sign-in page is, with and without sending
/// over SMTP: well under the 2,048 characters a browser and Microsoft's page take in a URL.
#[test]
fn a_personal_accounts_sign_in_page_address_stays_short() {
    let oauth = OAuth { client_id: "00000000-0000-0000-0000-000000000000".into(), ..personal() };
    let (state, challenge) = ("s".repeat(43), "c".repeat(43));
    let redirect = "http://localhost:49152";
    for (what, sync) in [("desktop", true), ("phone", false)] {
        let page = if sync {
            Endpoints::for_resource(&oauth, Resource::GraphMail)
        } else {
            Endpoints::for_resource_without_sync(&oauth, Resource::GraphMail)
        };
        let with = authorize_url(&page, &page.consent, &oauth.client_id, redirect, &state, &challenge, "ada@outlook.com").len();
        let without_consent = page.consent.split(' ').filter(|s| *s != SMTP_SEND).collect::<Vec<_>>().join(" ");
        let without = authorize_url(&page, &without_consent, &oauth.client_id, redirect, &state, &challenge, "ada@outlook.com").len();
        println!("{what}: {without} characters without SMTP.Send, {with} with");
        assert!(with < 2_048 && with > without);
    }
}
