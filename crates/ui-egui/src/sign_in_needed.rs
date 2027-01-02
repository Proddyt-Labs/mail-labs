// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An account that has to be signed in again (#1556): its server turned the sign-in down, or the
//! sign-in ran out, and its mail stops arriving until the owner signs in.
//!
//! - **One mark for every kind of account**, [`mailcraft_model::Account::sign_in_needed`], kept in
//!   the mailbox file so that a restart still says it. Each way of keeping an account in step sets
//!   it where it already knew the sign-in was refused, and clears it at the first run or sign-in
//!   that goes through: IMAP and SMTP (a password, or a Google or Microsoft token), Microsoft
//!   Graph, JMAP, Exchange Web Services, and a sign-in on the provider's page (`poll_sign_in`).
//! - **Shown in two places, never as a dialog**: Account Problems at the top right of the window
//!   (`indicator`), whose menu lists each account with Sign in again, and a mark beside the
//!   account in the folder pane (`marker`). A round by itself that is refused again changes
//!   nothing on screen.
//! - **Sign in again** is the account's own Send/Receive (`ui.sync {"account"}`), which asks for
//!   the password or opens the provider's page, as it always did.

use egui::{Align, Align2, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use mailcraft_model::Id;
use serde_json::json;

use crate::chrome::{pill_font, pill_width};
use crate::theme::{Tokens, regular, semibold};
use crate::{MailApp, icons};

/// How wide the folder pane's mark is, its icon and the room before it.
pub(crate) const MARK_ROOM: f32 = 18.0;
const MARK: f32 = 13.0;
/// The most Account Problems' menu is tall before its accounts scroll.
const MENU_MOST: f32 = 360.0;

impl MailApp {
    /// Note that `account` has to be signed in again (`needed`), or has just signed in: the
    /// mark every kind of account shares ([`mailcraft_engine::cmd::account::note_sign_in_needed`]).
    /// (The log line names no account, as since #566.)
    pub(crate) fn note_sign_in_needed(&mut self, account: Id, needed: bool) {
        if mailcraft_engine::cmd::account::note_sign_in_needed(&mut self.session, account, needed) {
            log::info!("sign-in: {}", if needed { "an account has to be signed in again" } else { "an account signed in again" });
        }
    }

    /// Who `account` signs in as now ([`mailcraft_engine::cmd::account::signer`]), and through which
    /// application when it names none of its own (the one in File › Options, or built in): whatever
    /// goes to its server records it when it starts, and what it finds of the sign-in counts only
    /// while it is the same.
    pub(crate) fn signer(&self, account: Id) -> Option<String> {
        let mb = &self.session.mailbox;
        let signer = mailcraft_engine::cmd::account::signer(mb, account)?;
        let oauth = mb.owner_of(account).or_else(|| mb.account(account)).and_then(|a| a.oauth.clone());
        Some(match oauth {
            Some(oauth) => format!("{signer} {}", self.effective_oauth(oauth).client_id),
            None => signer,
        })
    }

    /// [`Self::note_sign_in_needed`] for what a run that signed in as `signer` found: nothing
    /// changes once the account signs in as somebody else (edited while the run was under way),
    /// whose sign-in the run says nothing of.
    pub(crate) fn note_sign_in_needed_as(&mut self, account: Id, signer: Option<&str>, needed: bool) {
        if signer.is_some() && self.signer(account).as_deref() == signer {
            self.note_sign_in_needed(account, needed);
        }
    }

    /// Whether `account` still signs in as the Send/Receive in flight did when it started (IMAP,
    /// JMAP or Exchange; `sync_signer`).
    pub(crate) fn runs_sign_in(&self, account: Id) -> bool {
        self.sync_signer.is_some() && self.signer(account) == self.sync_signer
    }

    /// Whether the access token a run of `account` was turned down with is one this program can
    /// renew without the owner: the account signs in on a provider's page and its refresh token is
    /// kept. Tokens run out within the hour as a matter of course, so such a refusal marks nothing
    /// by itself. Not once this Send/Receive has renewed it (`token_retried`) and the new one, still
    /// good by its own clock, is turned down as well: renewing again won't mend that.
    pub(crate) fn token_may_be_renewed(&self, account: Id) -> bool {
        if self.services.sign_in.is_none() || !self.session.mailbox.account(account).is_some_and(|a| a.oauth.is_some() && a.goa.is_none()) {
            return false;
        }
        let tokens = self.tokens.get(&account);
        let kept = tokens.is_some_and(|t| !t.refresh.is_empty()) || self.remembered("refresh", account).is_some();
        let renewed = self.token_retried.contains(&account) && tokens.is_some_and(|t| t.fresh(mailcraft_time::now()));
        kept && !renewed
    }

    /// The run in flight (IMAP, JMAP or Exchange) is over: who it signed in as and the password it
    /// went with are let go of, so that nothing after it reads them as its own (#1556 review).
    pub(crate) fn sync_sign_in_over(&mut self) {
        (self.sync_signer, self.sync_password) = (None, None);
    }

    /// Whether the owner typed another password for `account` since `used`, the one a run went with.
    pub(crate) fn password_typed_since(&self, account: Id, used: Option<&str>) -> bool {
        used.zip(self.passwords.get(&account)).is_some_and(|(used, now)| now != used)
    }

    /// The server turned down `used`, the password of `account` a run went with: it is forgotten
    /// from memory, unless the owner typed another since, which hasn't been tried and is kept for
    /// the next run (#1556 review). `None` (not known which went): the one in memory goes. Answers
    /// whether the refusal is the account's: with another typed since it isn't, so nothing is
    /// marked or held back for it.
    pub(crate) fn forget_password_turned_down(&mut self, account: Id, used: Option<&str>) -> bool {
        if self.password_typed_since(account, used) {
            log::info!("sign-in: a password typed after the one turned down is kept, to be tried next");
            return false;
        }
        self.passwords.remove(&account);
        true
    }

    /// The accounts that have to be signed in again, in the folder pane's order, with the name
    /// the folder pane gives each.
    pub(crate) fn to_sign_in(&self) -> Vec<(Id, String)> {
        let named = |a: &mailcraft_model::Account| if a.name.trim().is_empty() { a.name_by_default() } else { a.name.clone() };
        self.session.mailbox.needing_sign_in().into_iter().map(|a| (a.id, named(a))).collect()
    }

    /// Sign in again: the account's own Send/Receive, which asks for its password or opens its
    /// provider's page. What stops it is said in the status bar.
    fn sign_in_again_from_problems(&mut self, account: Id) {
        if let Err(e) = self.run("ui.sync", json!({"account": account})) {
            self.status(e);
        }
    }
}

/// Account Problems, at the top right of the window while an account has to be signed in again
/// (item kind `accountProblems`): a click lists each of them with Sign in again
/// (`accountProblemsSignIn`, by account id). Nothing when every account is signed in. Its icon
/// alone where its words take more than `room`, which the search box needs; the tooltip then names it.
pub(crate) fn indicator(app: &mut MailApp, ui: &mut Ui, h: f32, room: f32) {
    let accounts = app.to_sign_in();
    if accounts.is_empty() {
        return;
    }
    let t = Tokens::get(ui.ctx());
    let label = tl!("Account Problems");
    let w = pill_width(ui, label);
    let words = w <= room;
    let (r, resp) = ui.allocate_exact_size(vec2(if words { w } else { h }, h), Sense::click());
    app.hit.add("accountProblems", 0, r);
    let fill = if resp.is_pointer_button_down_on() {
        t.pressed
    } else if resp.hovered() {
        t.hover
    } else {
        t.title_bar
    };
    ui.painter().rect(r, h / 2.0, fill, Stroke::new(1.0, t.orange), egui::StrokeKind::Inside);
    // Mirrored in Hebrew, as the pills beside it; the icon alone stands in the middle of its circle.
    let (icon_x, text_x, align) = if !words {
        (r.center().x, r.center().x, Align2::CENTER_CENTER)
    } else if crate::rtl::is_rtl() {
        (r.max.x - 15.0, r.max.x - 26.0, Align2::RIGHT_CENTER)
    } else {
        (r.min.x + 15.0, r.min.x + 26.0, Align2::LEFT_CENTER)
    };
    icons::paint(ui.painter(), Rect::from_center_size(pos2(icon_x, r.center().y), vec2(16.0, 16.0)), "warning", t.orange, t.orange);
    if words {
        ui.painter().text(pos2(text_x, r.center().y), align, label, pill_font(), t.text);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let tip = tln!(accounts.len(), "{n} account has to be signed in again", "{n} accounts have to be signed in again");
    let resp = resp.on_hover_text(if words { tip } else { format!("{label}\n{tip}") });
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_min_width(280.0);
        crate::rtl::body(ui, |ui| {
            ui.label(egui::RichText::new(label).font(semibold(13.0)).color(t.text));
            ui.label(
                egui::RichText::new(tl!("Mail doesn't arrive for these accounts until you sign in again.")).font(regular(12.0)).color(t.text_dim),
            );
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical().max_height(MENU_MOST).show(ui, |ui| {
            for (account, name) in accounts {
                crate::rtl::line(ui, |ui| {
                    let (mark, _) = ui.allocate_exact_size(vec2(16.0, 20.0), Sense::hover());
                    icons::paint(ui.painter(), Rect::from_center_size(mark.center(), vec2(MARK, MARK)), "warning", t.orange, t.orange);
                    ui.label(egui::RichText::new(crate::forms::kit::shown(&name, 60)).font(regular(13.0)).color(t.text));
                    ui.with_layout(crate::rtl::trailing_layout(Align::Center), |ui| {
                        let again = ui.button(tl!("Sign in again"));
                        app.hit.add("accountProblemsSignIn", account, again.rect);
                        if again.clicked() {
                            ui.close();
                            app.sign_in_again_from_problems(account);
                        }
                    });
                });
            }
        });
    });
}

/// The folder pane's mark beside an account that has to be signed in again (item kind
/// `accountSignInNeeded`, by account id), its left edge at `left` and centred on `y`: a click is
/// Sign in again. Answers how wide it is (nothing for an account that is signed in).
pub(crate) fn marker(app: &mut MailApp, ui: &mut Ui, account: Id, left: f32, y: f32) -> f32 {
    if !app.session.mailbox.account(account).is_some_and(mailcraft_model::Account::needs_sign_in) {
        return 0.0;
    }
    let t = Tokens::get(ui.ctx());
    let r = Rect::from_center_size(Pos2::new(left + MARK_ROOM - MARK / 2.0, y), vec2(MARK, MARK));
    let resp = ui.interact(r.expand(2.0), ui.scope_id().with(("signInNeeded", account)), Sense::click());
    app.hit.add("accountSignInNeeded", account, r);
    icons::paint(ui.painter(), r, "warning", t.orange, t.orange);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("Sign in again")));
    if resp.on_hover_text(tl!("This account has to be signed in again: its mail doesn't arrive until you do. Click to sign in.")).clicked() {
        app.sign_in_again_from_problems(account);
    }
    MARK_ROOM
}
