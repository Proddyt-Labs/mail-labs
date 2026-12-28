// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Account Settings › Sender addresses (#797): the other addresses an IMAP account sends from
//! over the same sign-in, each with the name recipients see and the signature it starts with, in
//! two lists by kind (#1313): the owner's own aliases, and the addresses of others' the owner may
//! send as. Saved by `account.setSenderAddresses`, which checks them. A JMAP account's are the
//! identities its server lists (#2377), each an alias: shown, not edited, as they come with
//! Send/Receive.

use egui::{RichText, TextEdit, Ui};
use mailcraft_model::{Account, Id, MAX_ADDRESS, MAX_NAME, MAX_SENDER_ADDRESSES, SenderAddress, SenderKind, SenderProblem, clean_sender_addresses};
use serde_json::{Value, json};

use super::{FIELD_MARGIN, caption, field_id};
use crate::forms::kit::shown;
use crate::i18n::fmt;
use crate::theme::Tokens;

/// One address as the page has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) email: String,
    pub(crate) name: String,
    /// A signature's name; empty for the account's.
    pub(crate) signature: String,
    pub(crate) kind: SenderKind,
}

/// The addresses as they were, and as the page has them now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Senders {
    pub(crate) rows: Vec<Row>,
    was: Vec<Row>,
    /// The server's list (a JMAP account's identities): shown only, never saved from here.
    pub(crate) from_server: bool,
}

impl Senders {
    /// For an account that sends from other addresses, typed in or its server's; `None` for any other.
    pub(crate) fn of(a: &Account) -> Option<Senders> {
        let from_server = a.sender_addresses_from_server();
        if !a.takes_sender_addresses() && !from_server {
            return None;
        }
        let rows: Vec<Row> = a
            .sender_addresses
            .iter()
            .map(|s| Row { email: s.email.clone(), name: s.display_name.clone(), signature: s.signature.clone(), kind: s.kind })
            .collect();
        Some(Senders { was: rows.clone(), rows, from_server })
    }

    /// The rows that say something: an empty one the owner added and left is no address (one with
    /// only a signature chosen says something, and is refused for its missing address).
    fn filled(&self) -> Vec<&Row> {
        self.rows.iter().filter(|r| !(r.email.trim().is_empty() && r.name.trim().is_empty() && r.signature.is_empty())).collect()
    }

    /// `account.setSenderAddresses` for account `id`, when the page changed them.
    pub(crate) fn command(&self, id: Id) -> Option<(&'static str, Value)> {
        if self.from_server {
            return None;
        }
        let now = self.filled();
        if now.len() == self.was.len() && now.iter().zip(&self.was).all(|(a, b)| *a == b) {
            return None;
        }
        let list: Vec<Value> =
            now.iter().map(|r| json!({"email": r.email.trim(), "displayName": r.name.trim(), "signature": r.signature, "kind": r.kind})).collect();
        Some(("account.setSenderAddresses", json!({"id": id, "addresses": list})))
    }

    /// Whether the page changed them since they were opened or last saved.
    pub(crate) fn changed(&self) -> bool {
        self.command(0).is_some()
    }

    /// Why `account.setSenderAddresses` would refuse what the page has, checked before Save
    /// changes anything else, so that a refusal leaves the account as it was. `main` is the
    /// account's own address; `signatures` the names of the signatures there are.
    pub(crate) fn problem(&self, main: &str, signatures: &[String]) -> Option<String> {
        if !self.changed() {
            return None;
        }
        let typed: Vec<SenderAddress> = self
            .filled()
            .iter()
            .map(|r| SenderAddress { email: r.email.clone(), display_name: r.name.clone(), signature: r.signature.clone(), kind: r.kind })
            .collect();
        let kept = match clean_sender_addresses(main, &typed) {
            Ok(kept) => kept,
            Err(SenderProblem::NotAnAddress(address)) if address.trim().is_empty() => {
                return Some(tl!("a sender address has no e-mail address").to_string());
            }
            Err(SenderProblem::NotAnAddress(address)) => {
                return Some(fmt(tl!("\"{address}\" isn't an e-mail address"), &[("address", &shown(&address, 80))]));
            }
            Err(SenderProblem::TooMany) => {
                return Some(fmt(tl!("an account has {max} sender addresses at most"), &[("max", &MAX_SENDER_ADDRESSES.to_string())]));
            }
        };
        // (A signature removed since the page was opened.)
        kept.iter()
            .map(|x| x.signature.trim())
            .find(|name| !name.is_empty() && !signatures.iter().any(|s| s.eq_ignore_ascii_case(name)))
            .map(|name| fmt(tl!("no signature named \"{name}\""), &[("name", &shown(name, 80))]))
    }

    /// Saved: what the page has is what the account has.
    pub(crate) fn saved(&mut self) {
        self.rows.retain(|r| !(r.email.trim().is_empty() && r.name.trim().is_empty() && r.signature.is_empty()));
        self.was = self.rows.clone();
    }

    /// The section: the aliases, then the addresses the owner may send as, each a list with a
    /// row a line, a way to take one out, and one to add another.
    pub(crate) fn show(&mut self, ui: &mut Ui, t: &Tokens, signatures: &[String]) {
        caption(ui, tl!("Your other addresses (aliases)"), t);
        // A JMAP account's are its server's identities, each an alias (#2377): shown only.
        if self.from_server {
            self.show_server(ui, t);
            return;
        }
        ui.label(
            RichText::new(tl!(
                "Other addresses of this mailbox that its mail server lets it send from. They count as yours: a reply to mail sent to one is sent from it."
            ))
            .color(t.text_dim),
        );
        let alias = self.list(ui, signatures, SenderKind::Alias);
        caption(ui, tl!("Addresses you may send as"), t);
        ui.label(
            RichText::new(tl!(
                "Addresses that belong to others, such as a group or a distribution list, that the server lets you send as. They never count as yours: others may send from them too."
            ))
            .color(t.text_dim),
        );
        let send_as = self.list(ui, signatures, SenderKind::SendAs);
        // Moves and removals once both lists are drawn, so no row is drawn twice in a frame or
        // takes another's widget ids. The higher row goes first, so the lower stays where it is.
        let (mut moves, mut gone): (Vec<_>, Vec<_>) = (Vec::new(), Vec::new());
        for (moved, removed) in [alias, send_as] {
            moves.extend(moved);
            gone.extend(removed);
        }
        for at in moves {
            if let Some(row) = self.rows.get_mut(at) {
                row.kind = match row.kind {
                    SenderKind::Alias => SenderKind::SendAs,
                    SenderKind::SendAs => SenderKind::Alias,
                };
            }
        }
        gone.sort_unstable_by(|a, b| b.cmp(a));
        for at in gone {
            if at < self.rows.len() {
                self.rows.remove(at);
            }
        }
    }

    /// The rows of one kind, each with a way to move it to the other list, and a way to add
    /// another of it. Gives back the row asked to move and the one asked to go, for `show` to do.
    fn list(&mut self, ui: &mut Ui, signatures: &[String], kind: SenderKind) -> (Option<usize>, Option<usize>) {
        let (add, move_to, arrow) = match kind {
            SenderKind::Alias => (tl!("Add alias"), tl!("Move to Addresses you may send as"), "↓"),
            SenderKind::SendAs => (tl!("Add send-as address"), tl!("Move to Your other addresses (aliases)"), "↑"),
        };
        let mut gone = None;
        let mut moved = None;
        for (at, row) in self.rows.iter_mut().enumerate().filter(|(_, r)| r.kind == kind) {
            ui.horizontal(|ui| {
                let gap = ui.spacing().item_spacing.x;
                let room = (ui.available_width() - 150.0 - 2.0 * 28.0 - 4.0 * gap).max(160.0);
                let email = TextEdit::singleline(&mut row.email)
                    .id(field_id(("account", "sender", at, "email")))
                    .desired_width(room * 0.6)
                    .margin(FIELD_MARGIN)
                    .char_limit(MAX_ADDRESS)
                    .hint_text(tl!("Address"));
                crate::text_menu::field(ui.add(email)).on_hover_text(tl!("An address this account may send from"));
                let name = TextEdit::singleline(&mut row.name)
                    .id(field_id(("account", "sender", at, "name")))
                    .desired_width(room * 0.4)
                    .margin(FIELD_MARGIN)
                    .char_limit(MAX_NAME)
                    .hint_text(tl!("Name (optional)"));
                crate::text_menu::field(ui.add(name)).on_hover_text(tl!("The name recipients see; your own when empty"));
                let shown = if row.signature.is_empty() { tl!("Account's signature").to_string() } else { row.signature.clone() };
                egui::ComboBox::from_id_salt(("account", "sender", at, "signature")).width(150.0).selected_text(shown).show_ui(ui, |ui| {
                    ui.selectable_value(&mut row.signature, String::new(), tl!("Account's signature"));
                    for name in signatures {
                        ui.selectable_value(&mut row.signature, name.clone(), name.as_str());
                    }
                });
                if ui.small_button(arrow).on_hover_text(move_to).clicked() {
                    moved = Some(at);
                }
                if ui.small_button("✕").on_hover_text(tl!("Remove this address")).clicked() {
                    gone = Some(at);
                }
            });
        }
        if self.rows.len() < MAX_SENDER_ADDRESSES && ui.button(add).clicked() {
            self.rows.push(Row { kind, ..Row::default() });
        }
        (moved, gone)
    }

    /// The server's list, read only: each address with its name, and where it comes from.
    fn show_server(&self, ui: &mut Ui, t: &Tokens) {
        ui.label(
            RichText::new(tl!(
                "The addresses your JMAP server lets this account send from. They come from the server with Send/Receive and are changed there."
            ))
            .color(t.text_dim),
        );
        if self.rows.is_empty() {
            ui.label(RichText::new(tl!("The server lists no other address.")).color(t.text_dim));
        }
        for row in &self.rows {
            let line = if row.name.trim().is_empty() { row.email.clone() } else { format!("{} <{}>", row.name, row.email) };
            ui.label(shown(&line, 200));
        }
        // At the bound the server may list more than are offered: those after it are left out.
        if self.rows.len() >= MAX_SENDER_ADDRESSES {
            ui.label(
                RichText::new(fmt(
                    tl!("MailCraft offers at most {n} of the addresses the server lists; any after them are left out."),
                    &[("n", &MAX_SENDER_ADDRESSES.to_string())],
                ))
                .color(t.text_dim),
            );
        }
    }
}
