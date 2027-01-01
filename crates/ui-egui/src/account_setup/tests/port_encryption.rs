// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The encryption shown beside a server follows the port typed.

use super::*;

fn servers() -> Harness<'static, MailApp> {
    let mut app = app(true);
    let added = app.execute(
        "account.add",
        json!({"email": "noor@lumen.example",
            "incoming": {"host": "imap.lumen.example", "port": 143, "security": "starttls"},
            "outgoing": {"host": "smtp.lumen.example", "port": 587, "security": "starttls"}}),
    );
    let id = added.unwrap()["id"].as_u64().unwrap();
    let mut h = open(app, json!({"id": id}));
    h.run();
    h
}

fn type_port(h: &mut Harness<'static, MailApp>, key: &'static str, port: &str) {
    h.ctx.memory_mut(|m| m.request_focus(field_id(("account", key, "port"))));
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::Key { key: Key::A, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::COMMAND });
    }
    h.run_steps(2);
    type_text(h, port);
    h.run_steps(2);
}

#[test]
fn typing_a_port_for_tls_chooses_tls_and_a_click_after_it_stands() {
    let mut h = servers();
    type_port(&mut h, "incoming", "993");
    type_port(&mut h, "outgoing", "465");
    let w = wizard(&h).unwrap();
    assert_eq!((w.incoming.port.as_str(), w.incoming.security), ("993", Security::Tls));
    assert_eq!((w.outgoing.port.as_str(), w.outgoing.security), ("465", Security::Tls));
    assert_eq!(w.account().unwrap().incoming.unwrap().security, Security::Tls);

    // The owner's own choice after that is kept.
    let starttls = h.get_all_by_role_and_label(Role::RadioButton, "STARTTLS").next().unwrap();
    starttls.click();
    h.run_steps(3);
    let w = wizard(&h).unwrap();
    assert_eq!((w.incoming.port.as_str(), w.incoming.security), ("993", Security::StartTls));
    assert_eq!(w.outgoing.security, Security::Tls);
}

/// Opening the settings of an account changes nothing in them.
#[test]
fn an_account_whose_port_and_encryption_dont_go_together_is_left_as_it_was_set() {
    let mut app = app(true);
    let added = app.execute(
        "account.add",
        json!({"email": "noor@lumen.example", "incoming": {"host": "imap.lumen.example", "port": 993, "security": "starttls"}}),
    );
    let id = added.unwrap()["id"].as_u64().unwrap();
    let mut h = open(app, json!({"id": id}));
    h.run();
    let w = wizard(&h).unwrap();
    assert_eq!((w.incoming.security, w.edit_command()), (Security::StartTls, None));
}
