// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File > Options > Mail > Your organisation: the domains that count as the owner's organisation
//! for the External tag and the send warnings (`mailcraft_model::organisation`).
//!
//! Those of the owner's own addresses (each account's, an IMAP account's aliases,
//! and what an Exchange server says the mailbox takes mail at) are shown as fixed chips, each
//! with the addresses it comes from in its tooltip; those the owner added
//! (`mail.setOrganisationDomains`) as chips with a cross, and a field to add more. For an
//! Exchange server account, Read from server (`ui.readOrganisation`) asks its server again: its
//! Offline Address Book is downloaded at once ([`crate::address_book`]).

use std::collections::BTreeMap;

use egui::{Rect, Sense, Stroke, Ui, vec2};
use mailcraft_model::sender_warnings::sender_domain;
use mailcraft_model::{AccountKind, Id};
use serde_json::{Value, json};

use crate::theme::{Tokens, regular, semibold};
use crate::{MailApp, icons};

/// The Exchange server accounts whose server can be asked what else their mailbox takes mail at.
fn exchange_accounts(app: &MailApp) -> Vec<Id> {
    let mailbox = &app.session.mailbox;
    mailbox
        .account_rows()
        .iter()
        .filter(|a| a.kind == AccountKind::Exchange && !a.is_shared())
        .filter(|a| mailcraft_engine::cmd::ews_mail::has_address_list(mailbox, a.id))
        .map(|a| a.id)
        .collect()
}

/// The organisation's domains that come from the owner's own addresses, each with those
/// addresses; and the domains the owner added (one may be both: it is shown both ways, so that
/// what the owner added can still be taken away).
fn domains(app: &mut MailApp) -> (BTreeMap<String, Vec<String>>, Vec<String>) {
    let answer = app.session.run("mail.organisation", &json!({})).unwrap_or_default();
    let texts = |v: &Value| v.as_array().map(|l| l.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>()).unwrap_or_default();
    let added = texts(&answer["domains"]);
    let organisation = texts(&answer["organisation"]);
    let mut from_addresses: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for account in app.session.mailbox.account_rows() {
        for address in account.takes_mail_at() {
            let address = address.trim().to_lowercase();
            // (A public mail provider's domain is no organisation's.)
            let Some(domain) = sender_domain(&address).filter(|d| organisation.contains(d)) else { continue };
            let list = from_addresses.entry(domain).or_default();
            if !list.contains(&address) {
                list.push(address);
            }
        }
    }
    (from_addresses, added)
}

/// A chip of `text`, with a cross that removes it when `removable`: `true` when the cross was
/// clicked. `tip` says what it is.
fn chip(ui: &mut Ui, t: &Tokens, text: &str, tip: &str, removable: bool, remove_tip: &str) -> bool {
    let mut removed = false;
    let fill = if removable { t.accent_soft } else { t.pill_quiet };
    let ink = if removable { t.accent_soft_text } else { t.text };
    // (A frame doesn't go to the next line by itself: one that has no room left here starts it.)
    let cross = if removable { 18.0 } else { 0.0 };
    let wide = ui.painter().layout_no_wrap(text.to_string(), regular(12.0), ink).size().x + cross + 20.0;
    let left = ui.available_size_before_wrap().x;
    if wide > left && left + 1.0 < ui.max_rect().width() {
        ui.end_row();
    }
    let too_long = wide > ui.available_size_before_wrap().x;
    egui::Frame::new().fill(fill).stroke(Stroke::new(1.0, t.border_faint)).corner_radius(11.0).inner_margin(egui::Margin::symmetric(9, 3)).show(
        ui,
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            crate::rtl::line(ui, |ui| {
                let name = egui::Label::new(egui::RichText::new(text).font(regular(12.0)).color(ink));
                if too_long {
                    ui.set_max_width((ui.available_width() - cross).max(20.0));
                    ui.add(name.truncate()).on_hover_text(format!("{text}\n{tip}"));
                } else {
                    ui.add(name).on_hover_text(tip);
                }
                if removable {
                    let (r, resp) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 7.0, t.hover);
                    }
                    icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(9.0, 9.0)), "close", ink, t.accent);
                    let label = remove_tip.to_string();
                    resp.widget_info(move || egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
                    removed = resp.on_hover_text(remove_tip).clicked();
                }
            });
        },
    );
    removed
}

/// The row in File > Options > Mail.
pub(crate) fn options(app: &mut MailApp, ui: &mut Ui, t: &Tokens) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(tl!("Your organisation")).font(semibold(12.5)).color(t.text));
    let (from_addresses, added) = domains(app);
    let mut remove: Option<String> = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (domain, addresses) in &from_addresses {
            let tip = crate::i18n::fmt(tl!("Your addresses here: {addresses}"), &[("addresses", &addresses.join(", "))]);
            chip(ui, t, domain, &tip, false, "");
        }
        for domain in &added {
            let remove_tip = crate::i18n::fmt(tl!("Remove {domain}"), &[("domain", domain)]);
            if chip(ui, t, domain, tl!("Added by you"), true, &remove_tip) {
                remove = Some(domain.clone());
            }
        }
    });
    if let Some(gone) = remove {
        let kept: Vec<&String> = added.iter().filter(|d| **d != gone).collect();
        let _ = app.run("mail.setOrganisationDomains", json!({"domains": kept}));
    }
    let draft_id = ui.scope_id().with("organisation_domain_draft");
    let mut draft = ui.ctx().data(|data| data.get_temp::<String>(draft_id)).unwrap_or_default();
    crate::rtl::line(ui, |ui| {
        let edit = ui.add(egui::TextEdit::singleline(&mut draft).hint_text(tl!("Domain, such as example.org")).desired_width(240.0));
        let enter = edit.lost_focus() && crate::keys::enter(ui.ctx(), ui.layer_id());
        let add = ui
            .add_enabled(!draft.trim().is_empty(), egui::Button::new(tl!("Add")))
            .on_hover_text(tl!("Count mail from this domain as from inside your organisation"));
        if (add.clicked() || enter) && !draft.trim().is_empty() {
            let mut list: Vec<String> = added.clone();
            list.extend(draft.split([',', ' ', ';']).map(str::trim).filter(|d| !d.is_empty()).map(str::to_string));
            // Refused (not a domain, a public provider's): the status bar says why, and what
            // was typed stays to be put right.
            if app.run("mail.setOrganisationDomains", json!({"domains": list})).is_ok() {
                draft.clear();
            }
        }
        let exchange = exchange_accounts(app);
        if !exchange.is_empty() {
            if app.downloading_address_list() {
                ui.add(egui::Spinner::new().size(14.0)).on_hover_text(tl!("Reading from the server"));
            } else if ui
                .button(tl!("Read from server"))
                .on_hover_text(tl!("Ask your Exchange server again which addresses your mailbox takes mail at"))
                .clicked()
            {
                let _ = app.run("ui.readOrganisation", json!({}));
            }
        }
    });
    ui.ctx().data_mut(|data| data.insert_temp(draft_id, draft));
    // Why the last read came to nothing, whatever an earlier one said (what it said is kept).
    for error in organisation_errors(app) {
        ui.label(egui::RichText::new(error).font(regular(11.5)).color(t.red));
    }
}

/// Why the last read of each Exchange server account's server came back without what its mailbox
/// takes mail at, for those it did.
fn organisation_errors(app: &MailApp) -> Vec<String> {
    exchange_accounts(app)
        .into_iter()
        .filter_map(|account| app.address_lists.iter().find(|h| h.account() == account).and_then(|h| h.organisation_error.clone()))
        .collect()
}

/// `ui.readOrganisation`: the Exchange server accounts (or the one `account` names) are asked
/// again what else their mailbox takes mail at.
pub(crate) fn ui_command(app: &mut MailApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    (id == "ui.readOrganisation").then(|| {
        let mut accounts = exchange_accounts(app);
        // (An `account` that names no account is refused, not taken for all of them.)
        if let Some(only) = mailcraft_engine::p::id_strict(p, "account").map_err(|e| e.to_string())? {
            accounts.retain(|a| *a == only);
            if accounts.is_empty() {
                return Err(format!("account {only} isn't an Exchange server account"));
            }
        }
        for account in &accounts {
            app.ask_organisation(*account);
        }
        Ok(json!({"accounts": accounts}))
    })
}

#[cfg(test)]
#[path = "organisation_tests.rs"]
mod organisation_tests;
