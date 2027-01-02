// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;

/// Always Cc is on the page of an account and of a shared mailbox, is saved with Save and shown
/// again; an address that isn't one is said on the page and saves nothing (#1996).
#[test]
fn always_cc_is_set_in_account_settings() {
    for theme in ["light", "dark"] {
        let mut a = app(true);
        a.execute("ui.theme", json!({"value": theme})).unwrap();
        let owner = a.execute("account.add", json!({"email": "ada@lumen.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
        let shared =
            a.execute("account.addSharedMailbox", json!({"account": owner, "address": "team@lumen.example"})).unwrap()["id"].as_u64().unwrap();
        for id in [owner, shared] {
            let mut h = open(std::mem::replace(&mut a, app(true)), json!({"id": id}));
            h.run_steps(2);
            assert!(says(&h, "Always Cc"));
            assert!(says(&h, "Put on the Cc line of each new message, reply and forward from this account. You can take them out before sending."));
            if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
                h.render().unwrap().save(std::path::Path::new(&dir).join(format!("always-cc-{id}-{theme}.png"))).unwrap();
            }
            wizard_mut(&mut h).always_cc = "Sales <sales@lumen.example>, nobody".into();
            click(&mut h, "Save");
            assert!(says(&h, "\"nobody\" isn't an e-mail address"));
            assert!(h.state().session.mailbox.account(id).unwrap().always_cc.is_empty());
            wizard_mut(&mut h).always_cc = "Sales <sales@lumen.example>".into();
            click(&mut h, "Save");
            assert_eq!(page(&h), None);
            assert_eq!(h.state().session.mailbox.account(id).unwrap().always_cc[0].email, "sales@lumen.example");
            let again = AccountSetup::open(h.state(), &json!({"id": id})).unwrap();
            assert_eq!((again.always_cc.as_str(), again.edit_command()), ("Sales <sales@lumen.example>", None));
            a = std::mem::replace(h.state_mut(), app(true));
        }
    }
}

/// The longest list the account takes is shown whole, so that a change of one address in it loses
/// none of the others.
#[test]
fn the_longest_list_is_shown_whole() {
    let mut a = app(true);
    let id = a.execute("account.add", json!({"email": "ada@lumen.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let domain = format!("{}.example", ["b".repeat(60).as_str(); 4].join(".").split_at(230).0);
    let name = "\\\\".repeat(mailcraft_model::MAX_NAME);
    let list: Vec<String> = (0..20).map(|n| format!("\"{name}\" <a{n:02}@{domain}>")).collect();
    a.execute("account.edit", json!({"id": id, "alwaysCc": list.join("; ")})).unwrap();
    let kept = &a.session.mailbox.account(id).unwrap().always_cc;
    assert_eq!((kept.len(), kept[0].name.chars().count()), (20, mailcraft_model::MAX_NAME));
    let page = AccountSetup::open(&a, &json!({"id": id})).unwrap();
    assert_eq!(mailcraft_model::Address::parse_list(&page.always_cc), *kept);
}
