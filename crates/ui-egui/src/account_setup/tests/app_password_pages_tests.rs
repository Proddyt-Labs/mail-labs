// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every provider whose preset asks for an app password has a row saying where one is made, the
//! password page shows its steps, and a refused password opens them. Addresses are synthetic.

use super::*;

/// An address at each provider that wants an app password, with the domain its page must be on.
const PROVIDERS: &[(&str, &str)] = &[
    ("noor@gmail.com", "google.com"),
    ("noor@yahoo.com", "yahoo.com"),
    ("noor@ymail.com", "yahoo.com"),
    ("noor@aol.com", "aol.com"),
    ("noor@icloud.com", "apple.com"),
    ("noor@fastmail.com", "fastmail.com"),
];

#[test]
fn every_app_password_preset_has_a_row_on_the_providers_own_https_domain() {
    for (address, domain) in PROVIDERS {
        let preset = mailcraft_model::provider::by_domain(address.rsplit('@').next().unwrap()).unwrap();
        assert!(!preset.note.is_empty(), "{address}");
        let row = APP_PASSWORD_PAGES.iter().find(|p| p.host == preset.incoming.host).unwrap_or_else(|| panic!("no row for {address}"));
        assert_eq!(row.smtp, preset.outgoing.host, "{address}");
        let host = row.url.strip_prefix("https://").unwrap_or_else(|| panic!("{} is not https", row.url)).split('/').next().unwrap();
        assert!(host == *domain || host.ends_with(&format!(".{domain}")), "{} is not on {domain}", row.url);
    }
    // Workspace and the Yahoo exchangers land on the same rows.
    for mx in ["aspmx.l.google.com", "mta5.am0.yahoodns.net", "mx1.mail.icloud.com", "in1-smtp.messagingengine.com"] {
        let host = mailcraft_model::provider::by_mx(mx).unwrap().incoming.host;
        assert!(APP_PASSWORD_PAGES.iter().any(|p| p.host == host), "{mx}");
    }
}

#[test]
fn yahoo_password_page_shows_the_steps_and_a_link() {
    let mut app = app(false);
    let _tried = checks(&mut app, None);
    let mut h = open(app, json!({}));
    connect(&mut h, "noor@yahoo.com");
    assert_eq!(page(&h), Some(Page::Password));
    assert!(says(&h, "This provider wants an app password"));
    assert!(!says(&h, "External connections"));
    click(&mut h, "How do I make an app password?");
    assert!(says(&h, "External connections"));
    assert!(h.query_by_role_and_label(Role::Link, "Open Yahoo's app password page").is_some());
}

#[test]
fn a_refused_password_says_so_and_opens_the_steps() {
    for (address, name) in [("noor@yahoo.com", "Yahoo"), ("noor@aol.com", "AOL"), ("noor@icloud.com", "iCloud"), ("noor@fastmail.com", "Fastmail")] {
        let mut a = app(false);
        let _tried = checks(&mut a, Some(Err("sign-in failed: [AUTHENTICATIONFAILED] Invalid credentials (Failure)")));
        let mut h = open(a, json!({}));
        connect(&mut h, address);
        type_password(&mut h);
        press(&mut h, Key::Enter);
        assert_eq!(page(&h), Some(Page::Password), "{address}");
        assert!(says(&h, "Invalid credentials"), "{address}");
        assert!(says(&h, &format!("If this is your usual {name} password")), "{address}");
        assert!(wizard(&h).unwrap().app_password_steps, "{address}");
        assert!(!wizard(&h).unwrap().app_passwords, "{address}");
    }
}

#[test]
fn a_refusal_elsewhere_opens_no_steps() {
    let mut a = app(false);
    let _tried = checks(&mut a, Some(Err("sign-in failed: nope")));
    let mut h = open(a, json!({}));
    connect(&mut h, "noor@zoho.com");
    type_password(&mut h);
    press(&mut h, Key::Enter);
    assert!(!says(&h, "wants an app password"));
    assert!(!wizard(&h).unwrap().app_password_steps);
}

#[test]
fn a_refusal_that_may_be_another_servers_names_no_provider() {
    // An outgoing server of someone else's, or the provider's own with a sign-in of its own, may
    // be the one that said no: the refusal is said as it came.
    let own_sign_in = |w: &mut AccountSetup| {
        w.outgoing_own_sign_in = true;
        w.outgoing_username = "noor@yahoo.com".into();
        w.outgoing_password.0 = "relay-secret".into();
    };
    for change in [|w: &mut AccountSetup| w.outgoing.host = "smtp.relay.example".into(), own_sign_in] {
        let mut a = app(false);
        let tried = checks(&mut a, Some(Err("sign-in failed: [AUTHENTICATIONFAILED] Invalid credentials (Failure)")));
        let mut h = open(a, json!({}));
        connect(&mut h, "noor@yahoo.com");
        change(wizard_mut(&mut h));
        type_password(&mut h);
        press(&mut h, Key::Enter);
        // The check ran, and its refusal is what is said.
        assert_eq!(tried.lock().unwrap().len(), 1);
        assert!(says(&h, "Invalid credentials"));
        assert!(!says(&h, "app password instead"));
        assert!(!wizard(&h).unwrap().app_password_steps);
    }
}

#[test]
fn a_long_refusal_is_cut_and_the_advice_still_shows() {
    let long = format!("sign-in failed: {}", "x".repeat(600));
    let mut a = app(false);
    let _tried = checks(&mut a, Some(Err(long.as_str())));
    let mut h = open(a, json!({}));
    connect(&mut h, "noor@yahoo.com");
    type_password(&mut h);
    press(&mut h, Key::Enter);
    let said = &wizard(&h).unwrap().error;
    assert!(said.chars().count() <= 400, "{}", said.chars().count());
    assert!(said.ends_with("then paste it here."));
    assert!(says(&h, "If this is your usual Yahoo password"));
}

#[test]
fn a_relay_without_sign_in_keeps_the_advice_and_an_own_sign_in_keeps_the_link() {
    // A relay that takes no password can't have refused one: the advice stands.
    let mut a = app(false);
    let _tried = checks(&mut a, Some(Err("sign-in failed: [AUTHENTICATIONFAILED] Invalid credentials (Failure)")));
    let mut h = open(a, json!({}));
    connect(&mut h, "noor@yahoo.com");
    let w = wizard_mut(&mut h);
    w.outgoing.host = "relay.lumen.example".into();
    w.outgoing_without_sign_in = true;
    type_password(&mut h);
    press(&mut h, Key::Enter);
    assert!(says(&h, "If this is your usual Yahoo password"));
    assert!(wizard(&h).unwrap().app_password_steps);

    // An outgoing server with its own sign-in never gets Yahoo's password: the steps are offered.
    let mut a = app(false);
    let _tried = checks(&mut a, None);
    let mut h = open(a, json!({}));
    connect(&mut h, "noor@yahoo.com");
    let w = wizard_mut(&mut h);
    w.outgoing.host = "smtp.relay.example".into();
    w.outgoing_own_sign_in = true;
    h.run();
    assert!(says(&h, "How do I make an app password?"));
}
