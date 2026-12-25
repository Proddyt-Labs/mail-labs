// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Account Settings › Digital Signatures… (#30): it closes the page without saving, so it waits
//! for every unsaved change, and looks again when it acts.

use super::*;

/// Review of #1036: an edit that comes in the same frame as the click on Digital
/// Signatures… is looked at again when the click is acted on: Account Settings stays open.
#[test]
fn digital_signatures_rechecks_unsaved_changes_when_it_acts() {
    let mut a = app(true);
    let imap = json!({"email": "noor@lumen.example", "incoming": {"host": "imap.lumen.example"}, "outgoing": {"host": "smtp.lumen.example"}});
    let imap = a.execute("account.add", imap).unwrap()["id"].as_u64().unwrap();
    a.execute("ui.dialog", json!({"name": "account", "id": imap})).unwrap();
    let Some(Dialog::Form(Form::Account(mut w))) = a.dialog.take() else { panic!("the wizard isn't open") };
    w.ask_conversation = w.ask_conversation.map(|(was, ask)| (was, !ask));
    assert!(!w.act(&mut a, Action::DigitalSignatures));
    assert!(a.dialog.is_none(), "Digital Signatures didn't open");
    w.ask_conversation = w.ask_conversation.map(|(was, _)| (was, was));
    assert!(w.act(&mut a, Action::DigitalSignatures), "nothing unsaved: it opens");
}

/// Digital Signatures… closes Account Settings without saving, so it waits while anything
/// Save would write is changed: the switches below the servers too (#30).
#[test]
fn digital_signatures_waits_for_every_unsaved_change() {
    let mut a = app(true);
    let imap = json!({"email": "noor@lumen.example", "incoming": {"host": "imap.lumen.example"}, "outgoing": {"host": "smtp.lumen.example"}});
    let imap = a.execute("account.add", imap).unwrap()["id"].as_u64().unwrap();
    let gmail = json!({"email": "noor@gmail.example", "incoming": {"host": "imap.gmail.com"}, "outgoing": {"host": "smtp.gmail.com"}});
    let gmail = a.execute("account.add", gmail).unwrap()["id"].as_u64().unwrap();
    let graph = a.execute("account.add", json!({"email": "ada@lumen.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let button = |h: &Harness<'static, MailApp>| {
        !egui_kittest::kittest::NodeT::accesskit_node(&h.get_by_role_and_label(Role::Button, "Digital Signatures…")).is_disabled()
    };
    let waits = |h: &Harness<'static, MailApp>| says(h, "Save or discard changes here before choosing how this account signs.");
    type Change = fn(&mut AccountSetup);
    let changes: [(u64, Change); 4] = [
        (imap, |w| w.ask_conversation = w.ask_conversation.map(|(was, ask)| (was, !ask))),
        (gmail, |w| w.gmail = w.gmail.map(|g| GmailSwitches { show: (g.show.0, !g.show.1), ..g })),
        (gmail, |w| w.gmail = w.gmail.map(|g| GmailSwitches { primary_only: (g.primary_only.0, !g.primary_only.1), ..g })),
        (graph, |w| {
            w.keep_offline = w.keep_offline.map(|(was, _)| (was, if was == KeepOffline::Months3 { KeepOffline::All } else { KeepOffline::Months3 }))
        }),
    ];
    let mut a = Some(a);
    for (id, change) in changes {
        let mut h = open(a.take().unwrap(), json!({"id": id}));
        assert!(button(&h) && !waits(&h), "nothing changed: it opens");
        change(wizard_mut(&mut h));
        h.run_steps(3);
        assert!(!button(&h) && waits(&h), "a change Save would write: it waits");
        click(&mut h, "Cancel");
        a = Some(std::mem::replace(h.state_mut(), app(false)));
    }
}
