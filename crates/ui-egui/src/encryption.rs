// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Encrypt in the window (#30 part 7): what a message being written will be at Send, shown before it
//! (R16a), and the stop when Encrypt is on and a recipient has no Public key (R18): Send
//! unencrypted, Remove, or Cancel; and the same stop when several different keys arrived with mail
//! for a recipient and none is the owner's (which one is theirs to say).
//!
//! The window only asks and shows: the engine decides ([`mailcraft_engine::cmd::encrypting`]) and
//! the host encrypts. Sending in the clear is the owner's choice, made here with a click:
//! Send unencrypted turns Encrypt off for that message (`compose.encrypt`, which an agent can't do)
//! and sends it. Nothing here is ever a command's params that an agent could send, and input the
//! control channel injected (`MailApp::driven`) is never the owner's word for it, as it isn't for
//! marking a key Verified (`security.rs`): the buttons that send in the clear or choose a key do
//! nothing for it, and neither does the ribbon's Encrypt turning Encrypt off.

use std::hash::{Hash, Hasher};

use egui::Ui;
use mailcraft_engine::cmd::encrypting::{self, KeyConflict, Will};
use mailcraft_model::digital_signature::SignatureFormat;
use serde_json::json;

use crate::MailApp;
use crate::dialogs::button_row;
use crate::theme::Tokens;

/// How wide the stop is.
pub(crate) const WIDTH: f32 = 460.0;
/// The most recipients the stop names.
const MAX_NAMED: usize = 12;

/// What Encrypt will do to the message being written at Send, as the window shows it.
pub(crate) fn shown(app: &mut MailApp) -> Option<Will> {
    let c = app.session.compose.as_ref()?;
    let account = app.session.mailbox.account(c.account).or(app.session.mailbox.default_account())?;
    // (Nothing to work out, and nothing shown, for a message that isn't asked to be Encrypted.)
    if c.encrypt.is_none() && !account.encryption.when_possible {
        app.encryption_shown = None;
        return None;
    }
    if c.encrypt == Some(false) {
        app.encryption_shown = None;
        return None;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    // (Signing too: what goes is planned from whether it is signed, #2222.)
    (&c.to, &c.cc, &c.bcc, c.account, c.sign, c.encrypt, account.encryption.when_possible, &account.email, account.signing.always).hash(&mut hasher);
    account.signing.key.as_ref().map(|k| (&k.fingerprint, k.format as u8)).hash(&mut hasher);
    app.session.mailbox.public_keys.revision().hash(&mut hasher);
    // (A key may expire at any second: worked out again each second, the keys' answers kept
    // where they stay the same for the hour, CodeRabbit on #1116.)
    app.session.now().hash(&mut hasher);
    let key = hasher.finish();
    if let Some((k, will)) = &app.encryption_shown
        && *k == key
    {
        return Some(will.clone());
    }
    // (Looked for from now on, so that the first draft saved finds it: away from this thread.)
    let _ = encrypting::looking_up(&app.session, account);
    let will = encrypting::will_encrypt(&app.session, c);
    // (Known in a moment: the host draws the window again then.)
    app.encryption_shown = (will != Will::LookingUp).then(|| (key, will.clone()));
    Some(will)
}

/// The words for a [`Will`] and whether it is a problem: nothing for one that goes as it is.
pub(crate) fn words(will: &Will) -> Option<(String, bool)> {
    let form = |f: SignatureFormat| match f {
        SignatureFormat::Smime => "S/MIME",
        SignatureFormat::OpenPgp => "OpenPGP",
    };
    match will {
        Will::Clear => None,
        // The account's setting leaves it as it is: said, and why, in the warning colour.
        Will::ClearBecause { addresses } => {
            Some((crate::i18n::fmt(tl!("Goes unencrypted: no single Public key for {names}"), &[("names", &named(addresses))]), true))
        }
        Will::Encrypted { to, unverified, unconfirmed, blind } => {
            let others = to.recipients.iter().filter(|r| !r.own).count();
            let mut text = format!(
                "{} ({})",
                tln!(others, "Encrypted at Send to {n} recipient and you", "Encrypted at Send to {n} recipients and you"),
                form(to.format)
            );
            if !unverified.is_empty() {
                text.push_str(" · ");
                text.push_str(&crate::i18n::fmt(
                    tl!("keys of {names} came with their mail and weren't checked by you"),
                    &[("names", &named(unverified))],
                ));
            }
            if !unconfirmed.is_empty() {
                text.push_str(" · ");
                text.push_str(&crate::i18n::fmt(
                    tl!("keys of {names} came from a file you imported, and you haven't confirmed that they are theirs"),
                    &[("names", &named(unconfirmed))],
                ));
            }
            if !blind.is_empty() {
                text.push_str(" · ");
                text.push_str(tl!("each Bcc recipient gets a message of their own"));
            }
            // (The lines of the header go as they are: nothing of them is hidden by encrypting.)
            text.push_str(" · ");
            text.push_str(tl!("the subject and the addresses aren't encrypted"));
            Some((text, false))
        }
        Will::Missing { addresses, .. } => {
            Some((crate::i18n::fmt(tl!("Can't be Encrypted: no Public key for {names}"), &[("names", &named(addresses))]), true))
        }
        Will::Conflict { conflicts, .. } => {
            let addresses: Vec<String> = conflicts.iter().map(|c| c.address.clone()).collect();
            Some((crate::i18n::fmt(tl!("Can't be Encrypted yet: you say which key is theirs for {names}"), &[("names", &named(&addresses))]), true))
        }
        Will::LookingUp => Some((tl!("To be Encrypted: your own key is being looked up").to_string(), false)),
        Will::Refused(why) => Some((crate::i18n::t(why).to_string(), true)),
    }
}

/// Said of a clear copy of a draft that a server still has.
pub(crate) fn copy_left_note() -> &'static str {
    tl!("a copy saved on the server before, not Encrypted, is still there, in Drafts: delete it there")
}

/// What the last save of the message being written as a draft kept, when it was to be Encrypted
/// (#30 part 7): said in the line under its header.
pub(crate) fn draft_note(app: &MailApp) -> Option<String> {
    let c = app.session.compose.as_ref()?;
    let kept = match c.draft_sealed? {
        true => tl!("the draft is kept Encrypted on this computer, and can't be reopened to edit until MailCraft can decrypt"),
        false => tl!("the draft is kept on this computer only, as you wrote it, not Encrypted"),
    };
    // What became of a copy a server had of it in the clear: never said to be gone while it isn't.
    let earlier = match c.clear_copy_deleted {
        Some(true) => {
            tl!("the copy saved on the server before, not Encrypted, is being deleted there, and may stay among its deleted items for a while")
        }
        Some(false) => copy_left_note(),
        None => return Some(kept.to_string()),
    };
    Some(format!("{kept}; {earlier}"))
}

/// Some addresses, as many as fit, with how many more.
fn named(addresses: &[String]) -> String {
    let mut shown: Vec<&str> = addresses.iter().take(MAX_NAMED).map(String::as_str).collect();
    let more = addresses.len().saturating_sub(shown.len());
    if shown.is_empty() {
        shown.push("");
    }
    let mut text = shown.join(", ");
    if more > 0 {
        text.push_str(&format!(" +{more}"));
    }
    text
}

/// The stop: Encrypt is on and these recipients have no Public key, or several keys arrived for
/// them and none is the owner's.
pub struct Stop {
    pub(crate) addresses: Vec<String>,
    pub(crate) conflicts: Vec<KeyConflict>,
    /// The form the keys to choose from are of.
    pub(crate) format: SignatureFormat,
    /// The message being written that Send was pressed for: the owner's answer is for it alone.
    pub(crate) compose: u64,
    /// The message as it was when the stop came up: changed since, in whom it goes to or in what it
    /// says, the owner's Send unencrypted isn't for it (review of #1116).
    pub(crate) shown: Box<mailcraft_engine::Compose>,
}

/// The stop for the message being written, when pressing Send would be stopped by a recipient with
/// no key (R18) or with keys to choose from: `None` when it isn't (the engine would send it, or
/// refuse for another reason).
pub(crate) fn before_send(app: &MailApp) -> Option<Stop> {
    let c = app.session.compose.as_ref()?;
    match encrypting::will_encrypt(&app.session, c) {
        Will::Missing { format, addresses } => Some(Stop { addresses, conflicts: Vec::new(), format, compose: c.id, shown: Box::new(c.clone()) }),
        Will::Conflict { format, conflicts } => Some(Stop { addresses: Vec::new(), conflicts, format, compose: c.id, shown: Box::new(c.clone()) }),
        _ => None,
    }
}

/// Whether `id` with `params`, run from input the control channel injected into the window
/// (`app.driven`), would turn Encrypt off for the message being written or say whose a Public key is:
/// refused, for it is the owner's choice alone (as sending in the clear is). A command the control channel or an agent
/// runs directly is refused the same in [`refused_from_outside`].
pub(crate) fn refused_when_driven(app: &MailApp, id: &str, params: &serde_json::Value) -> Option<String> {
    if !app.driven {
        return None;
    }
    refused_from_outside(app, id, params)
}

/// Whether `id` with `params`, from anything but the owner's own hand (a script on the control
/// channel, an agent, injected input), would turn Encrypt off for the message being written or say whose a
/// Public key is: the refusal, said. Fails closed: a toggle with no value counts as turning it off when it is on.
///
/// An account's Encrypt when every recipient has a key is turned off only by the owner's hand too:
/// a message whose Encrypt comes from it would go in the clear (review of #1116). (A change of the
/// message's account keeps it to be Encrypted: `compose.set`.)
pub(crate) fn refused_from_outside(app: &MailApp, id: &str, params: &serde_json::Value) -> Option<String> {
    if id == "keys.confirm" {
        return Some(tl!("Whose key it is is said only by you, not by input sent to the window").to_string());
    }
    if id == "account.setEncryption" {
        let off = params.get("whenPossible").is_none_or(|v| v.as_bool() != Some(true));
        return off.then(|| tl!("Encrypt is turned off only by you, not by input sent to the window").to_string());
    }
    if id != "compose.encrypt" {
        return None;
    }
    // (The message the command acts on: the one it names, else the current one.)
    let c = app.session.compose_named(params)?;
    let on = c.encrypt.unwrap_or_else(|| {
        app.session.mailbox.account(c.account).or(app.session.mailbox.default_account()).is_some_and(|a| a.encryption.when_possible)
    });
    let wanted = params.get("value").and_then(serde_json::Value::as_bool).unwrap_or(!on);
    (on && !wanted).then(|| tl!("Encrypt is turned off only by you, not by input sent to the window").to_string())
}

impl Stop {
    /// Send the message Send was pressed for without encryption: the owner's own choice, made with a
    /// click here. Encrypt is turned off for it and it goes. Input the control channel injected is
    /// never their word for it, and nor is it for another message made current meanwhile: nothing
    /// happens.
    pub(crate) fn send_unencrypted(&self, app: &mut MailApp) {
        if app.driven || app.session.compose_id() != Some(self.compose) {
            return;
        }
        if app.session.compose.as_ref().is_none_or(|c| !crate::dialogs::same_message(c, &self.shown)) {
            let goes_to = |c: &mailcraft_engine::Compose| (c.account, [&c.from, &c.to, &c.cc, &c.bcc].map(String::clone));
            let elsewhere = app.session.compose.as_ref().is_none_or(|c| goes_to(c) != goes_to(&self.shown));
            app.status(if elsewhere {
                tl!("The recipients changed while you were asked: it wasn't sent. Press Send again.")
            } else {
                tl!("Nothing was done: what you were asked about has changed since. Ask again.")
            });
            if let Some(stop) = before_send(app) {
                crate::dialogs::ask_again(app, crate::dialogs::Dialog::EncryptStop(Box::new(stop)));
            }
            return;
        }
        if app.execute("compose.encrypt", json!({"value": false, "compose": self.compose})).is_ok() {
            let _ = app.run("compose.send", json!({"compose": self.compose}));
        }
    }

    /// Say which of the keys that came for `address` is theirs: the owner's word, in the window (never
    /// input the control channel injected), the same as Confirm address. Whether it was taken.
    pub(crate) fn choose(&self, app: &mut MailApp, address: &str, fingerprint: &str) -> bool {
        crate::security::confirm_key(app, address, self.format, fingerprint).is_ok()
    }

    /// The owner clicked the key `fingerprint` for `address`: taken, or said why not (the keys kept
    /// for them changed since the stop opened), never let go of silently (CodeRabbit on #1116).
    /// Send plans again from the keys kept then.
    pub(crate) fn chose(&self, app: &mut MailApp, address: &str, fingerprint: &str) {
        if !self.choose(app, address, fingerprint) && !app.driven {
            app.status(tl!("That key wasn't taken: the keys kept for this recipient changed. Press Send again to see them."));
        }
    }

    /// Draw it; whether it is done.
    pub(crate) fn show(&mut self, app: &mut MailApp, ui: &mut Ui, _enter: bool) -> bool {
        let t = Tokens::get(ui.ctx());
        let owners = !app.driven;
        let ready = crate::agent_gate::question_ready(app, ui.ctx(), crate::keys::dialog_layer());
        let mut places = Vec::new();
        if !self.addresses.is_empty() {
            ui.label(tl!("These recipients have no Public key, so the message can't be Encrypted for them:"));
            ui.add_space(4.0);
            for a in self.addresses.iter().take(MAX_NAMED) {
                ui.label(egui::RichText::new(a.as_str()).strong());
            }
            if self.addresses.len() > MAX_NAMED {
                ui.label(egui::RichText::new(format!("+{}", self.addresses.len() - MAX_NAMED)).color(t.text_dim));
            }
            ui.add_space(6.0);
        }
        let mut chosen: Option<(String, String)> = None;
        if !self.conflicts.is_empty() {
            ui.label(tl!("Nothing says for sure which key is theirs for these recipients. Choose the one that is, or send without encryption:"));
            ui.add_space(4.0);
            // (Scrolled, so that the buttons below stay in reach however many there are, #2222.)
            egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                for conflict in self.conflicts.iter().take(MAX_NAMED) {
                    ui.label(egui::RichText::new(conflict.address.as_str()).strong());
                    for candidate in conflict.candidates.iter().take(MAX_NAMED) {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(group(&candidate.fingerprint)).font(egui::FontId::monospace(11.0)).color(t.text_dim));
                            ui.label(
                                egui::RichText::new(crate::i18n::fmt(
                                    if candidate.from_file { tl!("imported {date}") } else { tl!("arrived {date}") },
                                    &[(
                                        "date",
                                        &crate::dates::medium(
                                            mailcraft_time::DateTime::from_timestamp(candidate.seen, app.session.offset_at(candidate.seen)).date,
                                        ),
                                    )],
                                ))
                                .color(t.text_dim)
                                .size(11.5),
                            );
                            if ui.add_enabled(owners && ready, egui::Button::new(tl!("Use this key"))).clicked() && owners {
                                chosen = Some((conflict.address.clone(), candidate.fingerprint.clone()));
                            }
                        });
                    }
                    // (Counted, not hidden: #2422.)
                    let more = conflict.candidates.len().saturating_sub(MAX_NAMED);
                    if more > 0 {
                        ui.label(egui::RichText::new(tln!(more, "+{n} more key", "+{n} more keys")).color(t.text_dim).size(11.5));
                    }
                }
            });
            // Remove takes these too, so they are counted (#2422).
            let more = self.conflicts.len().saturating_sub(MAX_NAMED);
            if more > 0 {
                ui.label(egui::RichText::new(tln!(more, "+{n} more recipient", "+{n} more recipients")).color(t.text_dim));
            }
            ui.add_space(6.0);
        }
        ui.label(
            egui::RichText::new(tl!("Remove them, or send the message without encryption: anybody on the way can read it."))
                .color(t.text_dim)
                .size(11.5),
        );
        ui.add_space(6.0);
        let (mut done, mut unencrypted, mut remove) = (false, false, false);
        // Cancel is the one Enter and Escape reach: sending in the clear takes a deliberate click.
        button_row(ui, |ui| {
            if ui.add(egui::Button::new(tl!("Cancel")).min_size(egui::vec2(72.0, 26.0))).clicked() {
                done = true;
            }
            let takes = ui.add_enabled(ready, egui::Button::new(tl!("Remove")).min_size(egui::vec2(72.0, 26.0)));
            let sends = ui.add_enabled(ready, egui::Button::new(tl!("Send unencrypted")).min_size(egui::vec2(72.0, 26.0)));
            places = vec![takes.rect, sends.rect];
            (remove, unencrypted) = (takes.clicked(), sends.clicked());
        });
        if !crate::agent_gate::question_stood(app, places) {
            (remove, unencrypted, chosen) = (false, false, None);
        }
        if let Some((address, fingerprint)) = chosen {
            self.chose(app, &address, &fingerprint);
            done = true;
        }
        if remove {
            let gone: Vec<String> = self.addresses.iter().cloned().chain(self.conflicts.iter().map(|c| c.address.clone())).collect();
            if app.session.compose_id() == Some(self.compose) {
                let _ = app.execute("compose.removeRecipients", json!({"addresses": gone, "compose": self.compose}));
            }
            done = true;
        }
        if unencrypted {
            self.send_unencrypted(app);
            done = true;
        }
        done
    }
}

/// A fingerprint in groups of four, as the owner compares it.
fn group(fingerprint: &str) -> String {
    let digits: Vec<char> = fingerprint.chars().filter(char::is_ascii_hexdigit).collect();
    digits.chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}
