// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! "Your name" is asked on the password page of a new account, not only under Advanced options
//! (#1628). Addresses are synthetic.

use super::*;

fn password_page(size: (f32, f32), theme: &str) -> Harness<'static, MailApp> {
    let mut a = app(false);
    a.execute("ui.theme", json!({"value": theme})).unwrap();
    a.execute("ui.dialog", json!({"name": "account"})).unwrap();
    checks(&mut a, Some(Ok(())));
    let mut h = window(a, size);
    connect(&mut h, "noor@lumen.example");
    assert_eq!(page(&h), Some(Page::Password));
    h
}

/// The From header of a message written and sent from the only account.
fn sent_from(h: &mut Harness<'static, MailApp>) -> String {
    let app = h.state_mut();
    app.execute("ui.closeDialog", json!({})).unwrap();
    app.execute("mail.new", json!({"to": "maya@lumen.example", "subject": "Hello", "body": "Hi."})).unwrap();
    app.execute("compose.send", json!({"confirmed": true})).unwrap();
    let message = app.session.mailbox.messages.values().find(|m| m.subject == "Hello").unwrap();
    let written = mailcraft_mime_model::write(message, &Default::default());
    String::from_utf8_lossy(&written).lines().find(|line| line.starts_with("From:")).unwrap().to_string()
}

fn name_id() -> egui::Id {
    field_id(("account", "name"))
}

fn type_name(h: &mut Harness<'static, MailApp>, name: &str) {
    h.ctx.memory_mut(|m| m.request_focus(name_id()));
    h.run_steps(2);
    type_text(h, name);
}

#[test]
fn the_name_typed_on_the_password_page_is_on_the_mail_the_account_sends() {
    let mut h = password_page((1280.0, 800.0), "light");
    assert!(says(&h, "Your name"));
    // The keyboard is in the password, as it was: what is typed on arrival is never shown.
    type_text(&mut h, TYPED);
    assert_eq!(wizard(&h).map(|w| (w.password.0.as_str(), w.name.as_str())), Some((TYPED, "")));
    // The name is the next field, after the password's eye.
    for _ in 0..2 {
        press(&mut h, Key::Tab);
    }
    assert!(h.ctx.memory(|m| m.has_focus(name_id())));
    type_text(&mut h, "Noor Haddad");
    // Enter in it connects.
    press(&mut h, Key::Enter);
    assert_eq!(page(&h), Some(Page::Done));
    assert_eq!(h.state().session.mailbox.accounts[0].display_name, "Noor Haddad");
    let from = sent_from(&mut h);
    assert!(from.contains("Noor Haddad") && from.contains("noor@lumen.example"), "{from}");
}

#[test]
fn a_name_typed_under_advanced_options_is_shown_and_kept() {
    let mut a = app(false);
    checks(&mut a, Some(Ok(())));
    let mut h = open(a, json!({}));
    type_text(&mut h, "noor@lumen.example");
    click(&mut h, "Advanced options");
    type_name(&mut h, "Noor Haddad");
    click(&mut h, "Connect");
    assert_eq!(page(&h), Some(Page::Password));
    assert!(says(&h, "Your name"));
    assert!(h.query_all_by_role(Role::TextInput).any(|node| node.value().as_deref() == Some("Noor Haddad")));
    type_password(&mut h);
    press(&mut h, Key::Enter);
    assert_eq!(h.state().session.mailbox.accounts[0].display_name, "Noor Haddad");
}

#[test]
fn the_name_may_be_left_empty() {
    let mut h = password_page((1280.0, 800.0), "light");
    assert!(says(&h, "Your name"));
    type_password(&mut h);
    press(&mut h, Key::Enter);
    assert_eq!(page(&h), Some(Page::Done));
    assert_eq!(h.state().session.mailbox.accounts[0].display_name, "");
}

/// Google's page gives the name itself; an app password taken instead is a password account.
#[test]
fn googles_page_asks_no_name_until_an_app_password_is_chosen() {
    let mut a = app(false);
    a.services.google_client_id = "mailcraft-example.apps.googleusercontent.com".into();
    a.services.google_client_secret = "synthetic-public-desktop-registration".into();
    sign_ins(&mut a, None);
    checks(&mut a, None);
    let mut h = open(a, json!({}));
    connect(&mut h, "noor@gmail.com");
    assert_eq!(page(&h), Some(Page::Password));
    assert!(says(&h, "Sign in with Google") && !says(&h, "Your name"));
    click(&mut h, "Use an app password instead");
    assert!(says(&h, "Your name"));
}

#[test]
fn an_own_identity_provider_and_an_existing_account_are_not_asked() {
    let mut h = password_page((1280.0, 800.0), "light");
    wizard_mut(&mut h).oauth = Some(OAuth { provider: OAuthProvider::Custom, ..Default::default() });
    h.run_steps(3);
    assert!(!says(&h, "Your name"));
    let w = wizard_mut(&mut h);
    w.oauth = None;
    w.edit = Some(Editing { id: 1, baseline: Default::default() });
    h.run_steps(3);
    assert!(!says(&h, "Your name"));
}

/// In both themes: in the default window the password and the name are in view above Connect; in
/// the smallest one Connect stays in the window and the page scrolls to the name as it gets the keyboard.
#[test]
fn the_password_and_the_name_are_in_view() {
    for theme in ["light", "dark"] {
        for (size, shot) in [((1280.0, 800.0), "large"), ((760.0, 480.0), "smallest")] {
            let mut h = password_page(size, theme);
            let button = h.get_by_role_and_label(Role::Button, "Connect").rect();
            assert!(button.max.y <= size.1 && button.max.x <= size.0, "{button:?} {theme} {shot}");
            if shot == "large" {
                let [password, name] = ["password", "name"].map(|key| h.ctx.read_response(field_id(("account", key))).unwrap().rect);
                assert!(password.max.y < name.min.y && name.max.y < button.min.y, "{password:?} {name:?} {button:?} {theme}");
            }
            if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
                h.render().unwrap().save(std::path::Path::new(&dir).join(format!("your-name-{shot}-{theme}.png"))).unwrap();
            }
            for _ in 0..2 {
                press(&mut h, Key::Tab);
            }
            h.run_steps(30);
            assert!(h.ctx.memory(|m| m.has_focus(name_id())), "{theme} {shot}");
            let (name, button) = (h.ctx.read_response(name_id()).unwrap().rect, h.get_by_role_and_label(Role::Button, "Connect").rect());
            assert!(name.min.y > 0.0 && name.center().y < button.min.y, "{name:?} {button:?} {theme} {shot}");
        }
    }
}
