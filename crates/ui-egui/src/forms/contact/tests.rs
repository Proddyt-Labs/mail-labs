// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The contact form.

use super::*;

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

fn session() -> Session {
    Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0)
}

fn contact_id(s: &Session, name: &str) -> Id {
    s.mailbox.contacts.values().find(|c| c.name() == name).map(|c| c.id).unwrap()
}

#[test]
fn a_new_contact_sends_what_was_filled_in() {
    let mut f = ContactForm::new(&json!({"first": "Ada", "last": "Lovelace", "email": "ada@example.org"}));
    assert_eq!((f.name(), f.title().as_str()), ("contact", "New Contact"));
    assert_eq!(f.command(), ("people.new", json!({"first": "Ada", "last": "Lovelace", "emails": [{"label": "work", "value": "ada@example.org"}]})));
    f.display = "Countess of Lovelace".into();
    f.company = "Analytical Engines".into();
    f.title = "Programmer".into();
    f.department = "Research".into();
    f.emails.push(Labeled::new("home", "ada@home.example"));
    // A row left empty isn't sent.
    f.emails.push(Labeled::new("other", "  "));
    f.phones = vec![Labeled::new("mobile", "+44 20 7946 0000")];
    f.addresses[0] = PostalAddress {
        label: "home".into(),
        street: "12 St James's Square\nSecond floor".into(),
        city: "London".into(),
        region: String::new(),
        postal_code: "SW1Y 4JH".into(),
        country: "UK".into(),
        ..Default::default()
    };
    f.website = "https://example.org/ada".into();
    f.birthday = "1815-12-10".into();
    f.notes = "Met at the lecture.".into();
    f.categories = vec!["Blue category".into()];
    f.favorite = true;
    let (command, params) = f.command();
    assert_eq!(
        params,
        json!({
            "first": "Ada", "last": "Lovelace", "displayName": "Countess of Lovelace",
            "company": "Analytical Engines", "title": "Programmer", "department": "Research",
            "emails": [{"label": "work", "value": "ada@example.org"}, {"label": "home", "value": "ada@home.example"}],
            "phones": [{"label": "mobile", "value": "+44 20 7946 0000"}],
            "addresses": [{"label": "home", "street": "12 St James's Square\nSecond floor", "city": "London", "region": "", "postalCode": "SW1Y 4JH", "country": "UK"}],
            "website": "https://example.org/ada", "birthday": "1815-12-10", "notes": "Met at the lecture.",
            "categories": ["Blue category"], "favorite": true,
        })
    );
    // And the command takes it.
    let mut s = session();
    let id = s.run(command, &params).unwrap()["id"].as_u64().unwrap();
    let c = s.mailbox.contact(id).unwrap();
    assert_eq!((c.name().as_str(), c.emails.len(), c.birthday, c.favorite), ("Countess of Lovelace", 2, Date::new(1815, 12, 10), true));
    assert_eq!(c.addresses.first().map(|a| a.one_line()).as_deref(), Some("12 St James's Square\nSecond floor, London SW1Y 4JH, UK"));
}

#[test]
fn an_existing_contact_fills_the_form_and_sends_its_changes() {
    let mut s = session();
    // Nobody selected and nobody named: no form.
    assert!(ContactForm::edit(&s, &json!({})).is_none());
    assert!(ContactForm::edit(&s, &json!({"id": 999_999})).is_none());
    let dev = contact_id(&s, "Dev Patel");
    s.sel.contact = Some(dev);
    let mut f = ContactForm::edit(&s, &json!({})).unwrap();
    assert_eq!((f.name(), f.title().as_str(), f.id), ("editContact", "Contact", Some(dev)));
    assert_eq!(
        (f.first.as_str(), f.last.as_str(), f.company.as_str(), f.title.as_str(), f.birthday.as_str()),
        ("Dev", "Patel", "Patel & Rowe", "Architect", "1988-03-14")
    );
    assert_eq!(f.emails, [Labeled::new("work", "dev.patel@example.org"), Labeled::new("home", "dev@patel.example")]);
    assert_eq!(f.phones, [Labeled::new("mobile", "+1 555 0142")]);
    // Untouched, nothing is sent but who it is.
    assert_eq!(f.command(), ("people.edit", json!({"id": dev})));
    f.birthday.clear();
    f.phones[0].value = "+1 555 0199".into();
    f.phones.push(Labeled::new("work", "+1 555 0100"));
    f.favorite = true;
    let (command, params) = f.command();
    assert_eq!(
        params,
        json!({"id": dev, "birthday": null, "favorite": true,
            "phones": [{"label": "mobile", "value": "+1 555 0199"}, {"label": "work", "value": "+1 555 0100"}]})
    );
    s.run(command, &params).unwrap();
    let c = s.mailbox.contact(dev).unwrap();
    assert_eq!((c.birthday, c.phones.len(), c.favorite, c.emails.len(), c.company.as_str()), (None, 2, true, 2, "Patel & Rowe"));
    // An address and a website; `id` wins over the selection.
    let lin = contact_id(&s, "Lin Zhao");
    let mut f = ContactForm::edit(&s, &json!({"id": lin})).unwrap();
    assert_eq!(
        (f.addresses[0].street.as_str(), f.addresses[0].city.as_str(), f.addresses[0].postal_code.as_str(), f.website.as_str()),
        ("40 Dock Road", "Port Haven", "20417", "https://harborworks.example")
    );
    assert_eq!(f.categories, ["Orange category"]);
    f.addresses[0].country = "Freedonia".into();
    assert_eq!(
        f.command().1,
        json!({"id": lin, "addresses": [{"label": "work", "street": "40 Dock Road", "city": "Port Haven", "region": "", "postalCode": "20417", "country": "Freedonia"}]})
    );
    // A contact without a phone still gets a row to type one in.
    let books = contact_id(&s, "Harbor Books");
    let f = ContactForm::edit(&s, &json!({"id": books})).unwrap();
    assert_eq!((f.phones.as_slice(), f.addresses[0].label.as_str()), ([Labeled::new("mobile", "")].as_slice(), "work"));
    assert_eq!(f.command().1, json!({"id": books}));
}

/// A contact's second address is in the form, is changed there, and goes when it is emptied; the
/// others stay as they were, word for word (#3036).
#[test]
fn each_of_a_contacts_addresses_is_edited_on_its_own() {
    let mut s = session();
    let lin = contact_id(&s, "Lin Zhao");
    // Longer than one typed here may be, as a card from elsewhere can have it.
    let long = PostalAddress { label: "Holiday home".into(), street: "Long Lane ".repeat(60), city: " Two\nlines".into(), ..Default::default() };
    let home = PostalAddress { label: "home".into(), street: "1 Hill Street".into(), city: "Riverton".into(), ..Default::default() };
    let work = s.mailbox.contact(lin).unwrap().addresses[0].clone();
    s.mailbox.contact_mut(lin).unwrap().addresses = vec![work.clone(), home.clone(), long.clone()];
    let mut f = ContactForm::edit(&s, &json!({"id": lin})).unwrap();
    assert_eq!(f.command().1, json!({"id": lin}));
    f.addresses[1].city = "Port Haven".into();
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    let moved = PostalAddress { city: "Port Haven".into(), ..home };
    assert_eq!(s.mailbox.contact(lin).unwrap().addresses, [work.clone(), moved, long.clone()]);
    // Emptied, it goes, and no other one.
    let mut f = ContactForm::edit(&s, &json!({"id": lin})).unwrap();
    f.addresses[1] = no_address("home");
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    assert_eq!(s.mailbox.contact(lin).unwrap().addresses, [work.clone(), long.clone()]);
    // One field changed, the others of that address stay as they were too.
    let mut f = ContactForm::edit(&s, &json!({"id": lin})).unwrap();
    f.addresses[1].country = "Norland".into();
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    assert_eq!(s.mailbox.contact(lin).unwrap().addresses, [work, PostalAddress { country: "Norland".into(), ..long }]);
}

/// An address a synchronisation brings while the form is open is kept when another is changed and
/// saved, and one it takes away doesn't come back (#3036).
#[test]
fn addresses_that_came_or_went_while_the_form_was_open_are_followed() {
    use egui_kittest::kittest::Queryable as _;
    let mut w = crate::people_view::testing::window("view.people");
    w.state_mut().execute("ui.dismissReminder", json!({"all": true})).unwrap();
    let lin = contact_id(&w.state().session, "Lin Zhao");
    let at = |street: &str| PostalAddress { label: "other".into(), street: street.into(), ..Default::default() };
    let addresses = |w: &crate::people_view::testing::Window| w.state().session.mailbox.contact(lin).unwrap().addresses.clone();
    w.state_mut().session.mailbox.contact_mut(lin).unwrap().addresses = vec![at("1 Hill Street"), at("2 Dock Road")];
    w.state_mut().execute("ui.dialog", json!({"name": "editContact", "id": lin})).unwrap();
    w.run_steps(5);
    let Some(crate::dialogs::Dialog::Form(crate::forms::Form::Contact(f))) = &mut w.state_mut().dialog else { panic!("no contact form") };
    f.addresses[0].street = "3 Mill Lane".into();
    w.state_mut().session.mailbox.contact_mut(lin).unwrap().addresses = vec![at("1 Hill Street"), at("4 New Street")];
    w.get_by_label("Save").click();
    w.run_steps(5);
    assert!(w.state().dialog.is_none());
    assert_eq!(addresses(&w), [at("3 Mill Lane"), at("4 New Street")]);
}

/// Nothing changed among the addresses: what came meanwhile is left to be, and isn't sent.
#[test]
fn unchanged_addresses_are_not_sent_for_one_that_came() {
    let mut s = session();
    let lin = contact_id(&s, "Lin Zhao");
    let mut f = ContactForm::edit(&s, &json!({"id": lin})).unwrap();
    s.mailbox.contact_mut(lin).unwrap().addresses.push(PostalAddress { street: "4 New Street".into(), ..no_address("home") });
    f.follow_addresses(&s);
    assert_eq!(f.command().1, json!({"id": lin}));
}

/// One that came and is in the form after a save that failed can be deleted there.
#[test]
fn an_address_that_came_stays_deleted_at_the_next_save() {
    let mut s = session();
    let lin = contact_id(&s, "Lin Zhao");
    let mut f = ContactForm::edit(&s, &json!({"id": lin})).unwrap();
    f.addresses[0].street = "3 Mill Lane".into();
    let mine = f.addresses.clone();
    s.mailbox.contact_mut(lin).unwrap().addresses.push(PostalAddress { street: "4 New Street".into(), ..no_address("home") });
    f.follow_addresses(&s);
    assert_eq!(f.addresses.pop().unwrap().street, "4 New Street");
    f.follow_addresses(&s);
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    assert_eq!(s.mailbox.contact(lin).unwrap().addresses, mine);
}

/// #3036: an address keeps, through the form, which of its server's entries it was read as, however
/// much of it is changed; one added there has none.
#[test]
fn an_address_keeps_which_server_entry_it_is_through_the_form() {
    let mut s = session();
    let lin = contact_id(&s, "Lin Zhao");
    let at = |street: &str, key: &str| PostalAddress { label: "home".into(), street: street.into(), key: key.into(), ..Default::default() };
    s.mailbox.contact_mut(lin).unwrap().addresses = vec![at("1 Hill Street", "a1"), at("2 Dock Road", "a2")];
    let mut f = ContactForm::edit(&s, &json!({"id": lin})).unwrap();
    f.addresses.remove(0);
    (f.addresses[0].street, f.addresses[0].city) = ("9 Quay".into(), "Bath".into());
    f.addresses.push(at("2 Dock Road", ""));
    f.follow_addresses(&s);
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    let got: Vec<_> = s.mailbox.contact(lin).unwrap().addresses.iter().map(|a| (a.street.clone(), a.key.clone())).collect();
    assert_eq!(got, [("9 Quay".to_string(), "a2".to_string()), ("2 Dock Road".to_string(), String::new())]);
}

/// #3036: where its entry changed while the form was open (a synchronisation), or another address
/// came under its key, which entry an edited address is isn't known any more: it goes as text alone.
#[test]
fn an_address_whose_entry_changed_under_the_form_forgets_it() {
    let mut s = session();
    let lin = contact_id(&s, "Lin Zhao");
    let at = |street: &str, key: &str| PostalAddress { label: "home".into(), street: street.into(), key: key.into(), ..Default::default() };
    let keys = |s: &Session| s.mailbox.contact(lin).unwrap().addresses.iter().map(|a| (a.street.clone(), a.key.clone())).collect::<Vec<_>>();
    let pair = |street: &str, key: &str| (street.to_string(), key.to_string());
    for (then, now) in [
        // Changed there.
        (vec![at("1 Hill Street", "a1"), at("2 Dock Road", "a2")], vec![at("1 Hill Street", "a1"), at("2 Dock Rd", "a2")]),
        // Gone there, and another under its key.
        (vec![at("1 Hill Street", "a1"), at("2 Dock Road", "a2")], vec![at("1 Hill Street", "a1"), at("5 New Street", "a2")]),
    ] {
        s.mailbox.contact_mut(lin).unwrap().addresses = then;
        let mut f = ContactForm::edit(&s, &json!({"id": lin})).unwrap();
        f.addresses[1].street = "9 Quay".into();
        s.mailbox.contact_mut(lin).unwrap().addresses = now.clone();
        f.follow_addresses(&s);
        let (command, params) = f.command();
        s.run(command, &params).unwrap();
        // The one unchanged on both sides keeps its own; what came there stays as it is.
        assert_eq!(keys(&s), [pair("1 Hill Street", "a1"), pair("9 Quay", ""), pair(&now[1].street, "a2")]);
    }
}

/// #3036: a download that only told which server entry each address is, while the form was open,
/// changes none of them: the one edited there goes as edited, and its old text doesn't come back.
#[test]
fn keys_that_came_while_the_form_was_open_bring_back_no_address() {
    let mut s = session();
    let lin = contact_id(&s, "Lin Zhao");
    let at = |street: &str| PostalAddress { label: "home".into(), street: street.into(), ..Default::default() };
    let keyed = |street: &str, key: &str| PostalAddress { key: key.into(), read_as: at(street).said(), ..at(street) };
    s.mailbox.contact_mut(lin).unwrap().addresses = vec![at("1 Hill Street"), at("2 Dock Road")];
    let mut f = ContactForm::edit(&s, &json!({"id": lin})).unwrap();
    f.addresses[1].street = "9 Quay".into();
    s.mailbox.contact_mut(lin).unwrap().addresses = vec![keyed("1 Hill Street", "a1"), keyed("2 Dock Road", "a2")];
    f.follow_addresses(&s);
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    let got: Vec<_> = s.mailbox.contact(lin).unwrap().addresses.iter().map(|a| (a.street.clone(), a.key.clone())).collect();
    // (The unchanged one is the entry it says just what of.)
    assert_eq!(got, [("1 Hill Street".to_string(), "a1".to_string()), ("9 Quay".to_string(), String::new())]);
}

/// The button after the last address adds one, under the next label nobody has, up to three.
#[test]
fn another_address_is_added_with_the_button() {
    use egui_kittest::kittest::Queryable as _;
    let mut w = crate::people_view::testing::window("view.people");
    w.state_mut().execute("ui.dismissReminder", json!({"all": true})).unwrap();
    let lin = contact_id(&w.state().session, "Lin Zhao");
    w.state_mut().execute("ui.dialog", json!({"name": "editContact", "id": lin})).unwrap();
    w.run_steps(5);
    let labels = |w: &crate::people_view::testing::Window| match &w.state().dialog {
        Some(crate::dialogs::Dialog::Form(crate::forms::Form::Contact(f))) => f.addresses.iter().map(|a| a.label.clone()).collect::<Vec<_>>(),
        _ => panic!("no contact form"),
    };
    assert_eq!(labels(&w), ["work"]);
    for _ in 0..2 {
        w.get_by_label("Add another address").scroll_to_me();
        w.run_steps(5);
        w.get_by_label("Add another address").click();
        w.run_steps(5);
    }
    assert_eq!(labels(&w), ["work", "home", "other"]);
    assert!(w.query_by_label("Add another address").is_none());
}

type Window = crate::people_view::testing::Window;

const HANDLE: &str = "Move: drag, or press Up or Down";

/// Lin Zhao's form open on the e-mail addresses `a`, `b`, `c` (as many as `mails` says), two phone
/// numbers and two postal addresses.
fn open_with(w: &mut Window, mails: usize, phones: usize, addresses: usize) -> Id {
    w.state_mut().execute("ui.dismissReminder", json!({"all": true})).unwrap();
    let lin = contact_id(&w.state().session, "Lin Zhao");
    let mails: Vec<_> = ["a", "b", "c"]
        .iter()
        .take(mails)
        .zip(["work", "home", "other"])
        .map(|(n, l)| json!({"label": l, "value": format!("{n}@example.org")}))
        .collect();
    let phones: Vec<_> = ["111", "222"].iter().take(phones).zip(["mobile", "work"]).map(|(n, l)| json!({"label": l, "value": n})).collect();
    w.state_mut().execute("people.edit", json!({"id": lin, "emails": mails, "phones": phones})).unwrap();
    let places = ["1 Hill Street", "2 Dale Road"];
    w.state_mut().session.mailbox.contact_mut(lin).unwrap().addresses = places
        .iter()
        .take(addresses)
        .map(|s| PostalAddress { label: "home".into(), street: (*s).into(), city: "Riverton".into(), ..Default::default() })
        .collect();
    w.state_mut().execute("ui.dialog", json!({"name": "editContact", "id": lin})).unwrap();
    w.run_steps(5);
    lin
}

fn form(w: &Window) -> &ContactForm {
    match &w.state().dialog {
        Some(crate::dialogs::Dialog::Form(crate::forms::Form::Contact(f))) => f,
        _ => panic!("no contact form"),
    }
}

fn mails(w: &Window) -> Vec<String> {
    form(w).emails.iter().map(|e| e.value.split('@').next().unwrap().to_string()).collect()
}

fn streets(w: &Window) -> Vec<String> {
    form(w).addresses.iter().map(|a| a.street.clone()).collect()
}

/// The handle `n` of the form, top to bottom (e-mail rows, phone rows, then addresses). The
/// window is tall enough for the whole form ([`tall`]), so nothing scrolls between two of them.
fn handle(w: &mut Window, n: usize) -> egui::Rect {
    use egui_kittest::kittest::Queryable as _;
    w.get_all_by_label(HANDLE).nth(n).unwrap().rect()
}

/// The People window, tall enough that the whole contact form shows.
fn tall() -> Window {
    let mut w = crate::people_view::testing::window("view.people");
    w.set_size(egui::vec2(1280.0, 1600.0));
    w.run_steps(3);
    w
}

fn pointer(w: &mut Window, at: egui::Pos2, down: Option<bool>) {
    w.event(egui::Event::PointerMoved(at));
    if let Some(pressed) = down {
        w.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
    }
    w.step();
}

/// The handle `n` pressed and moved to `to` a step a frame, still held.
fn drag(w: &mut Window, n: usize, to: egui::Pos2) {
    let from = handle(w, n).center();
    pointer(w, from, None);
    pointer(w, from, Some(true));
    for k in 1..=8 {
        pointer(w, from + (to - from) * (k as f32 / 8.0), None);
    }
}

fn let_go(w: &mut Window, at: egui::Pos2) {
    pointer(w, at, Some(false));
    w.run_steps(3);
}

fn save(w: &mut Window) {
    use egui_kittest::kittest::Queryable as _;
    w.get_by_label("Save").click();
    w.run_steps(5);
}

/// A point below the middle of the handle `n`'s row: letting go there puts a dragged row after it.
fn below(w: &mut Window, n: usize) -> egui::Pos2 {
    handle(w, n).center() + egui::vec2(0.0, 9.0)
}

/// A point above the middle of the handle `n`'s row: a row dragged there goes before it.
fn above(w: &mut Window, n: usize) -> egui::Pos2 {
    handle(w, n).center() - egui::vec2(0.0, 9.0)
}

/// A row is dragged by its handle, down or up, within its own list; the line shows where it lands (#3041).
#[test]
fn a_row_is_dragged_down_and_up_by_its_handle() {
    let mut w = tall();
    let lin = open_with(&mut w, 3, 2, 2);
    // Down: the first goes after the last, with its label.
    let to = below(&mut w, 2);
    drag(&mut w, 0, to);
    // (On the way, a line says where it lands; nothing has moved yet.)
    assert_eq!(mails(&w), ["a", "b", "c"]);
    let_go(&mut w, to);
    assert_eq!(mails(&w), ["b", "c", "a"]);
    assert_eq!(form(&w).emails[2].label, "work");
    // Up: the last goes before the first.
    let to = above(&mut w, 0);
    drag(&mut w, 2, to);
    let_go(&mut w, to);
    assert_eq!(mails(&w), ["a", "b", "c"]);
    // Dragged to the middle.
    let to = below(&mut w, 1);
    drag(&mut w, 0, to);
    let_go(&mut w, to);
    assert_eq!(mails(&w), ["b", "a", "c"]);
    // The phone numbers are a list of their own.
    let to = below(&mut w, 4);
    drag(&mut w, 3, to);
    let_go(&mut w, to);
    assert_eq!(form(&w).phones.iter().map(|p| p.value.as_str()).collect::<Vec<_>>(), ["222", "111"]);
    assert_eq!(mails(&w), ["b", "a", "c"]);
    // Saving keeps the order, and the first e-mail address is the one mail goes to.
    save(&mut w);
    let c = w.state().session.mailbox.contact(lin).unwrap();
    assert_eq!(c.emails.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), ["b@example.org", "a@example.org", "c@example.org"]);
    assert_eq!(c.address().map(|a| a.email), Some("b@example.org".to_string()));
    assert_eq!(c.phones.iter().map(|p| p.value.as_str()).collect::<Vec<_>>(), ["222", "111"]);
}

/// A row let go outside its list, or called off with Escape, stays where it was; so does one let go where it is.
#[test]
fn a_drop_outside_the_list_or_escape_changes_nothing() {
    let mut w = tall();
    open_with(&mut w, 3, 2, 2);
    // Over the phone numbers: another list.
    let to = below(&mut w, 4);
    drag(&mut w, 0, to);
    let_go(&mut w, to);
    assert_eq!(mails(&w), ["a", "b", "c"]);
    assert_eq!(form(&w).phones.len(), 2);
    // Where it is.
    let at = handle(&mut w, 1).center();
    drag(&mut w, 1, at);
    let_go(&mut w, at);
    assert_eq!(mails(&w), ["a", "b", "c"]);
    // Escape on the way: the form stays open, and letting go moves nothing.
    let to = below(&mut w, 2);
    drag(&mut w, 0, to);
    w.event(egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
    w.step();
    let_go(&mut w, to);
    assert_eq!(mails(&w), ["a", "b", "c"]);
    assert!(w.state().dialog.is_some());
    // And out of the window.
    let to = below(&mut w, 2);
    drag(&mut w, 0, to);
    let out = egui::pos2(-40.0, -40.0);
    pointer(&mut w, out, None);
    let_go(&mut w, out);
    assert_eq!(mails(&w), ["a", "b", "c"]);
}

/// The handle takes the keyboard: Up and Down move the row and the focus goes with it (#3041).
#[test]
fn the_arrow_keys_move_a_row_by_its_handle() {
    use egui_kittest::kittest::Queryable as _;
    let mut w = tall();
    let lin = open_with(&mut w, 3, 0, 0);
    w.get_all_by_label(HANDLE).next().unwrap().focus();
    w.run_steps(2);
    for (key, now) in [
        (egui::Key::ArrowDown, ["b", "a", "c"]),
        (egui::Key::ArrowDown, ["b", "c", "a"]),
        // At the end it stays.
        (egui::Key::ArrowDown, ["b", "c", "a"]),
        (egui::Key::ArrowUp, ["b", "a", "c"]),
    ] {
        w.key_press(key);
        w.run_steps(4);
        assert_eq!(mails(&w), now);
    }
    // Held, the key goes on moving it.
    w.key_press(egui::Key::ArrowUp);
    w.run_steps(4);
    assert_eq!(mails(&w), ["a", "b", "c"]);
    save(&mut w);
    assert_eq!(w.state().session.mailbox.contact(lin).unwrap().primary_email(), Some("a@example.org"));
}

/// A star makes the row the first, which is the primary; the first row's star is filled and stays (#3041).
#[test]
fn a_star_makes_a_row_the_primary_one() {
    use egui_kittest::kittest::Queryable as _;
    let mut w = tall();
    let lin = open_with(&mut w, 3, 2, 0);
    // One "Primary" for each list, the rest "Make primary".
    assert_eq!((w.get_all_by_label("Primary").count(), w.get_all_by_label("Make primary").count()), (2, 3));
    w.get_all_by_label("Make primary").nth(1).unwrap().click();
    w.run_steps(4);
    assert_eq!(mails(&w), ["c", "a", "b"]);
    // The first row's star turns nothing off.
    w.get_all_by_label("Primary").next().unwrap().click();
    w.run_steps(4);
    assert_eq!(mails(&w), ["c", "a", "b"]);
    assert_eq!(w.get_all_by_label("Primary").count(), 2);
    // By the keyboard the focus goes with the row, on its handle.
    w.get_all_by_label("Make primary").next().unwrap().focus();
    w.run_steps(2);
    w.key_press(egui::Key::Enter);
    w.run_steps(4);
    assert_eq!(mails(&w), ["a", "c", "b"]);
    // Dragging another row to the top moves the star with it.
    let to = above(&mut w, 0);
    drag(&mut w, 2, to);
    let_go(&mut w, to);
    assert_eq!(mails(&w), ["b", "a", "c"]);
    save(&mut w);
    assert_eq!(w.state().session.mailbox.contact(lin).unwrap().primary_email(), Some("b@example.org"));
}

/// A postal address moves as a whole, with all of its fields, within the addresses (#3041).
#[test]
fn an_address_block_moves_by_its_handle() {
    let mut w = tall();
    let lin = open_with(&mut w, 2, 1, 2);
    // (Two e-mail addresses, one phone number: two handles, then the two of the addresses.)
    let to = above(&mut w, 2);
    drag(&mut w, 3, to);
    let_go(&mut w, to);
    assert_eq!(streets(&w), ["2 Dale Road", "1 Hill Street"]);
    assert_eq!(mails(&w), ["a", "b"]);
    save(&mut w);
    let c = w.state().session.mailbox.contact(lin).unwrap();
    assert_eq!(
        c.addresses.iter().map(|a| (a.street.as_str(), a.city.as_str())).collect::<Vec<_>>(),
        [("2 Dale Road", "Riverton"), ("1 Hill Street", "Riverton")]
    );
}

/// A list of one row has no handle and no star, but its fields line up with those of a list of several.
#[test]
fn a_list_of_one_row_has_no_handle_and_keeps_its_room() {
    use egui_kittest::kittest::Queryable as _;
    let mut w = tall();
    open_with(&mut w, 1, 1, 1);
    assert!(w.query_by_label(HANDLE).is_none() && w.query_by_label("Primary").is_none() && w.query_by_label("Make primary").is_none());
    let left = |w: &Window| w.ctx.read_response(field_id(("email", 0usize))).unwrap().rect.min.x;
    let one = left(&w);
    w.state_mut().execute("ui.closeDialog", json!({})).unwrap();
    open_with(&mut w, 2, 1, 1);
    assert_eq!(left(&w), one);
}

/// Undo in a field of a row that moved doesn't bring back what the other row said (#3041).
#[test]
fn undo_after_a_move_keeps_both_entries() {
    use egui_kittest::kittest::Queryable as _;
    let mut w = tall();
    open_with(&mut w, 2, 0, 0);
    let id = field_id(("email", 0usize));
    w.ctx.memory_mut(|m| m.request_focus(id));
    w.run_steps(3);
    w.key_press(egui::Key::End);
    w.event(egui::Event::Text("x".into()));
    w.run_steps(3);
    assert_eq!(form(&w).emails[0].value, "a@example.orgx");
    w.get_all_by_label("Make primary").next().unwrap().click();
    w.run_steps(5);
    w.ctx.memory_mut(|m| m.request_focus(id));
    w.run_steps(3);
    w.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    w.run_steps(3);
    assert_eq!(form(&w).emails.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), ["b@example.org", "a@example.orgx"]);
}

#[test]
fn ok_waits_for_someone_to_save() {
    let mut f = ContactForm::new(&json!({}));
    assert!(!f.ready());
    assert_eq!(f.command(), ("people.new", json!({})));
    f.notes = "Only a note".into();
    assert!(!f.ready());
    f.company = "Harbor Books".into();
    assert!(f.ready());
    f.company.clear();
    f.emails[0].value = "x@example.org".into();
    assert!(f.ready());
    // A birthday that isn't a date holds OK back.
    f.birthday = "14 March".into();
    assert!(!f.ready());
    f.birthday = "1988-03-14".into();
    assert!(f.ready());
    assert_eq!((label_text("WORK").as_str(), label_text("pager").as_str(), label_text("").as_str()), ("Work", "pager", ""));
}

#[test]
fn a_home_number_reads_as_home_in_the_label_menu() {
    let _restore = crate::i18n::RestoreLanguage::hold();
    crate::i18n::set_current(crate::i18n::Lang::German);
    assert_eq!(label_text("home"), "Privat");
}

#[test]
fn hostile_text_goes_through_without_harm() {
    let junk = "\u{0}\u{202e}é\n".repeat(40_000);
    let p = json!({"first": junk, "last": 7, "email": junk, "phone": junk, "displayName": junk, "company": [junk]});
    let mut f = ContactForm::new(&p);
    assert!(f.ready() && f.last.is_empty() && f.company.is_empty());
    (f.addresses[0].street, f.addresses[0].label, f.website, f.notes) = (junk.clone(), junk.clone(), junk.clone(), junk.clone());
    f.categories = vec![junk.clone(); 50];
    f.birthday.clone_from(&junk);
    assert!(!f.ready());
    // A birthday that isn't a date goes as typed, and the command refuses it.
    let mut s = session();
    let (command, params) = f.command();
    assert!(s.run(command, &params).unwrap_err().to_string().contains("`birthday` must be a date"));
    f.birthday.clear();
    let (command, params) = f.command();
    let id = s.run(command, &params).unwrap()["id"].as_u64().unwrap();
    // The command cut the one-line fields down.
    assert!(s.mailbox.contact(id).unwrap().first.chars().count() <= 300);
    assert!(label_text(&junk).chars().count() <= 41);
}

/// A new contact goes to the folder picked, or where `people.new` puts it, and takes that
/// account's categories (#1917).
#[test]
fn a_new_contact_takes_the_account_of_the_folder_it_goes_to() {
    use mailcraft_model::remote::{ContactsDownload, RemoteContact};
    let mut s = session();
    let params = json!({"email": "ada@example.org", "incoming": {"host": "outlook.example.org"}, "auth": "oauth2"});
    let ada = s.run("account.add", &params).unwrap()["id"].as_u64().unwrap();
    let contact = RemoteContact { id: "mo".into(), display_name: "Mo Main".into(), ..Default::default() };
    let download = ContactsDownload { account: ada, email: "ada@example.org".into(), complete: true, contacts: vec![contact], ..Default::default() };
    mailcraft_engine::cmd::remote::apply_contacts(&mut s, &download).unwrap();
    let main = s.mailbox.main_contact_folder(ada).unwrap();
    // One account: its main folder, by itself.
    assert_eq!(destination(&s, None), (Some(main), ada));
    assert_eq!(destination(&s, Some(main)), (Some(main), ada));
    assert_eq!(destination(&s, Some(0)), (Some(0), 0));
}

/// #3036: a refresh that changed only what an entry reads as (the server took an edit of it sent
/// earlier) changed nothing the form shows: an address edited there keeps which entry it is.
#[test]
fn an_entry_read_anew_as_the_same_text_keeps_its_key_in_the_form() {
    let mut s = session();
    let lin = contact_id(&s, "Lin Zhao");
    let at = |street: &str| PostalAddress { label: "home".into(), street: street.into(), ..Default::default() };
    let keyed = |street: &str, key: &str| PostalAddress { key: key.into(), read_as: at(street).said(), ..at(street) };
    s.mailbox.contact_mut(lin).unwrap().addresses = vec![keyed("1 Hill Street", "a1"), keyed("2 Dock Road", "a2")];
    let mut f = ContactForm::edit(&s, &json!({"id": lin})).unwrap();
    f.addresses[1].street = "9 Quay".into();
    s.mailbox.contact_mut(lin).unwrap().addresses[1].read_as = at("2 Dock Rd").said();
    f.follow_addresses(&s);
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    let got: Vec<_> = s.mailbox.contact(lin).unwrap().addresses.iter().map(|a| (a.street.clone(), a.key.clone())).collect();
    assert_eq!(got, [("1 Hill Street".to_string(), "a1".to_string()), ("9 Quay".to_string(), "a2".to_string())]);
}

/// #3036: copies of one address are counted, not just seen: one of two taken away while the form
/// was open stays away, and a second copy that came is kept, each with its own entry.
#[test]
fn copies_of_an_address_that_came_or_went_while_the_form_was_open_are_counted() {
    let mut s = session();
    let lin = contact_id(&s, "Lin Zhao");
    let at = |street: &str| PostalAddress { label: "home".into(), street: street.into(), ..Default::default() };
    let keyed = |street: &str, key: &str| PostalAddress { key: key.into(), read_as: at(street).said(), ..at(street) };
    let keys = |s: &Session| s.mailbox.contact(lin).unwrap().addresses.iter().map(|a| (a.street.clone(), a.key.clone())).collect::<Vec<_>>();
    let pair = |street: &str, key: &str| (street.to_string(), key.to_string());
    let two = vec![keyed("1 Hill Street", "a1"), keyed("2 Dock Road", "a3"), keyed("2 Dock Road", "a4")];
    let one = vec![keyed("1 Hill Street", "a1"), keyed("2 Dock Road", "a3")];
    for (then, now) in [(two.clone(), one.clone()), (one, two)] {
        s.mailbox.contact_mut(lin).unwrap().addresses = then;
        let mut f = ContactForm::edit(&s, &json!({"id": lin})).unwrap();
        f.addresses[0].street = "9 Quay".into();
        s.mailbox.contact_mut(lin).unwrap().addresses = now.clone();
        f.follow_addresses(&s);
        let (command, params) = f.command();
        s.run(command, &params).unwrap();
        let mut want = vec![pair("9 Quay", "a1")];
        want.extend(now.iter().skip(1).map(|a| pair(&a.street, &a.key)));
        assert_eq!(keys(&s), want);
    }
}
