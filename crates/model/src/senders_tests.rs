// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An account's other sender addresses (#797): kept in its file, checked, and which of them a
//! reply is from.

use crate::senders::{SenderProblem, clean_sender_addresses};
use crate::{Account, AccountKind, Address, MAX_SENDER_ADDRESSES, Mailbox, Message, SenderAddress, SenderKind};

fn sender(email: &str, name: &str) -> SenderAddress {
    SenderAddress { email: email.into(), display_name: name.into(), ..Default::default() }
}

/// An IMAP account (`ada@example.org`, "Ada Lovelace") with two other sender addresses.
fn ada() -> Account {
    Account {
        id: 1,
        email: "ada@example.org".into(),
        display_name: "Ada Lovelace".into(),
        kind: AccountKind::Imap,
        sender_addresses: vec![sender("Support@Product.example", "Product Support"), sender("ada@company.example", "")],
        ..Default::default()
    }
}

fn to(list: &[&str]) -> Vec<Address> {
    list.iter().map(|a| Address::new("", *a)).collect()
}

#[test]
fn a_file_from_before_has_none_and_an_account_without_any_writes_none() {
    let old = Mailbox::with_local_account("Ada", "ada@example.org");
    let json = serde_json::to_string(&old).unwrap();
    assert!(!json.contains("senderAddresses"), "{json}");
    let again: Mailbox = serde_json::from_str(&json).unwrap();
    assert!(again.accounts[0].sender_addresses.is_empty());
}

#[test]
fn the_list_round_trips_and_junk_in_a_file_is_dropped() {
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let id = mb.add_account(ada());
    let json = serde_json::to_string(&mb).unwrap();
    assert!(
        json.contains(r#""senderAddresses":[{"email":"Support@Product.example","displayName":"Product Support","kind":"alias"},{"email":"ada@company.example","kind":"alias"}]"#),
        "{json}"
    );
    let again: Mailbox = serde_json::from_str(&json).unwrap();
    assert_eq!(again.account(id).unwrap().sender_addresses, ada().sender_addresses);
    // An entry that isn't one is left out; the rest of the account reads as it was.
    let junk = json.replace(r#"{"email":"ada@company.example","kind":"alias"}"#, r#"42,{"email":["x"]},{"email":"ada@company.example"}"#);
    let again: Mailbox = serde_json::from_str(&junk).unwrap();
    assert_eq!(again.account(id).unwrap().sender_addresses, ada().sender_addresses);
    // Something that isn't a list at all is none.
    let junk = json.replace(r#""senderAddresses":["#, r#""senderAddresses":"no","x":["#);
    let again: Mailbox = serde_json::from_str(&junk).unwrap();
    assert!(again.account(id).unwrap().sender_addresses.is_empty());
}

#[test]
fn a_list_is_checked_before_it_is_kept() {
    let typed = [
        sender("  ada@product.example ", " Ada at\nProduct "),
        sender("ADA@product.example", "twice"),
        sender("Ada@Example.org", "the account's own"),
        sender("help@product.example", ""),
    ];
    let kept = clean_sender_addresses("ada@example.org", &typed).unwrap();
    assert_eq!(kept, [sender("ada@product.example", "Ada at Product"), sender("help@product.example", "")]);
    for bad in ["", "ada", "ada@", "two words@example.org", "ada@example.org\r\nBcc: x@evil.example", "<ada@example.org>", "ädä@example.org"] {
        assert!(matches!(clean_sender_addresses("ada@example.org", &[sender(bad, "")]), Err(SenderProblem::NotAnAddress(_))), "{bad:?}");
    }
    let many: Vec<SenderAddress> = (0..=crate::MAX_SENDER_ADDRESSES).map(|n| sender(&format!("a{n}@example.org"), "")).collect();
    assert_eq!(clean_sender_addresses("ada@example.org", &many), Err(SenderProblem::TooMany));
    assert_eq!(clean_sender_addresses("ada@example.org", &many[1..]).unwrap().len(), crate::MAX_SENDER_ADDRESSES);
}

#[test]
fn only_an_imap_account_uses_them_and_only_those_that_are_addresses() {
    let mut a = ada();
    assert_eq!(a.sender_addresses().count(), 2);
    assert_eq!(a.from_address("support@product.example"), Address::new("Product Support", "Support@Product.example"));
    // Without a name of its own, the account's.
    assert_eq!(a.from_address("ada@company.example"), Address::new("Ada Lovelace", "ada@company.example"));
    for main in ["", "ada@example.org", "someone@else.example"] {
        assert_eq!(a.from_address(main), a.address(), "{main}");
    }
    assert!(a.is_own("ADA@example.org") && a.is_own("support@product.example") && !a.is_own("") && !a.is_own("x@example.org"));
    // One a file wrote that isn't an address is never used.
    a.sender_addresses.push(sender("bad\r\n@example.org", ""));
    assert_eq!(a.sender_addresses().count(), 2);
    // A JMAP account uses them too, as its server lists them (#2377), never typed in.
    let jmap = Account { kind: AccountKind::Jmap, ..a.clone() };
    assert!(!jmap.takes_sender_addresses() && jmap.sender_addresses_from_server());
    assert_eq!(jmap.sender_addresses().count(), 2);
    for kind in [AccountKind::Local, AccountKind::Microsoft, AccountKind::Exchange, AccountKind::Unknown] {
        let other = Account { kind, ..ada() };
        assert_eq!(other.sender_addresses().count(), 0, "{kind:?}");
        assert_eq!(other.from_address("support@product.example"), other.address());
    }
    let shared = Account { shared_of: Some(9), ..ada() };
    assert!(!shared.takes_sender_addresses());
}

#[test]
fn a_reply_is_from_the_address_the_original_was_sent_to() {
    let a = ada();
    let from = |m: &Message| a.reply_from(m);
    let customer = Address::new("Customer", "customer@example.net");
    // To, in any letter case.
    let m = Message { from: customer.clone(), to: to(&["SUPPORT@product.example"]), ..Default::default() };
    assert_eq!(from(&m), "Support@Product.example");
    // Cc.
    let m = Message { from: customer.clone(), to: to(&["someone@example.net"]), cc: to(&["ada@company.example"]), ..Default::default() };
    assert_eq!(from(&m), "ada@company.example");
    // The first of the account's addresses found: To before Cc, the account's own included.
    let m = Message { from: customer.clone(), to: to(&["ada@example.org", "support@product.example"]), ..Default::default() };
    assert_eq!(from(&m), "");
    let m = Message { from: customer.clone(), to: to(&["support@product.example"]), cc: to(&["ada@example.org"]), ..Default::default() };
    assert_eq!(from(&m), "Support@Product.example");
    // A message the owner sent from one is answered from it.
    let m = Message { from: Address::new("", "ada@company.example"), to: to(&["customer@example.net"]), ..Default::default() };
    assert_eq!(from(&m), "ada@company.example");
    // Plus-addressing matches only as it is kept.
    let m = Message { from: customer.clone(), to: to(&["support+urgent@product.example"]), ..Default::default() };
    assert_eq!(from(&m), "");
    // Nothing of the account's: its own address.
    let m = Message { from: customer.clone(), to: to(&["list@example.net"]), ..Default::default() };
    assert_eq!(from(&m), "");
}

#[test]
fn mail_to_an_alias_in_bcc_is_answered_from_it_by_its_delivery_headers() {
    let a = ada();
    let customer = Address::new("Customer", "customer@example.net");
    let headers = |list: &[(&str, &str)]| list.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect::<Vec<_>>();
    // The mailbox's own address in Delivered-To says nothing; the address it was sent to does.
    let m = Message {
        from: customer.clone(),
        to: to(&["list@example.net"]),
        headers: headers(&[("X-Original-To", "support@product.example"), ("Delivered-To", "ada@example.org")]),
        ..Default::default()
    };
    assert_eq!(a.reply_from(&m), "Support@Product.example");
    let m = Message { from: customer.clone(), headers: headers(&[("delivered-to", "<ada@company.example>")]), ..Default::default() };
    assert_eq!(a.reply_from(&m), "ada@company.example");
    // To and Cc come first.
    let m = Message {
        from: customer.clone(),
        to: to(&["ada@example.org"]),
        headers: headers(&[("Delivered-To", "ada@company.example")]),
        ..Default::default()
    };
    assert_eq!(a.reply_from(&m), "");
    // Only those two headers, and a plus address only as it is.
    let m = Message {
        from: customer,
        headers: headers(&[("Received", "for support@product.example"), ("Delivered-To", "support+x@product.example")]),
        ..Default::default()
    };
    assert_eq!(a.reply_from(&m), "");
    // An account without sender addresses always answers from its own.
    let plain = Account { sender_addresses: Vec::new(), ..ada() };
    let m = Message { to: to(&["support@product.example"]), ..Default::default() };
    assert_eq!(plain.reply_from(&m), "");
}

#[test]
fn a_planted_delivery_header_lower_down_never_picks_the_reply_address() {
    let a = ada();
    let headers = |list: &[(&str, &str)]| list.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect::<Vec<_>>();
    let customer = Address::new("Customer", "customer@example.net");
    // The server wrote the main address on top; a value the sender planted below must not win.
    let m = Message {
        from: customer.clone(),
        headers: headers(&[
            ("X-Original-To", "ada@example.org"),
            ("X-Original-To", "ada@company.example"),
            ("Delivered-To", "support@product.example"),
        ]),
        ..Default::default()
    };
    assert_eq!(a.reply_from(&m), "");
    // The same for Delivered-To alone.
    let m = Message {
        from: customer.clone(),
        headers: headers(&[("Delivered-To", "ada@example.org"), ("delivered-to", "ada@company.example")]),
        ..Default::default()
    };
    assert_eq!(a.reply_from(&m), "");
    // A topmost value that is no sender address of the account is not looked past either.
    let m = Message {
        from: customer.clone(),
        headers: headers(&[("X-Original-To", "list@example.net"), ("X-Original-To", "ada@company.example")]),
        ..Default::default()
    };
    assert_eq!(a.reply_from(&m), "");
    // A server that writes only Delivered-To (the main address, on top): an X-Original-To below it
    // came with the message.
    let m = Message {
        from: customer.clone(),
        headers: headers(&[("Delivered-To", "ada@example.org"), ("X-Original-To", "ada@company.example")]),
        ..Default::default()
    };
    assert_eq!(a.reply_from(&m), "");
    // The topmost alias still wins.
    let m = Message {
        from: customer,
        headers: headers(&[("X-Original-To", "support@product.example"), ("X-Original-To", "ada@company.example")]),
        ..Default::default()
    };
    assert_eq!(a.reply_from(&m), "Support@Product.example");
}

#[test]
fn delivery_headers_below_a_received_header_are_never_read() {
    let a = ada();
    let headers = |list: &[(&str, &str)]| list.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect::<Vec<_>>();
    let customer = Address::new("Customer", "customer@example.net");
    // A server that writes no delivery header: the one below the Received lines came with the message.
    let m = Message {
        from: customer.clone(),
        headers: headers(&[("Received", "from a"), ("Received", "from b"), ("X-Original-To", "ada@company.example")]),
        ..Default::default()
    };
    assert_eq!(a.reply_from(&m), "");
    // A server that writes only Delivered-To, with an internal address that is neither the main
    // nor a sender address: the X-Original-To below its Received line is not looked at.
    let m = Message {
        from: customer.clone(),
        headers: headers(&[("Delivered-To", "ada@mail.internal.example"), ("Received", "from a"), ("X-Original-To", "ada@company.example")]),
        ..Default::default()
    };
    assert_eq!(a.reply_from(&m), "");
    // Above the first Received, an alias is still found.
    let m = Message {
        from: customer,
        headers: headers(&[("X-Original-To", "support@product.example"), ("Received", "from a"), ("X-Original-To", "ada@company.example")]),
        ..Default::default()
    };
    assert_eq!(a.reply_from(&m), "Support@Product.example");
}

#[test]
fn a_list_read_from_a_file_is_clamped_when_the_mailbox_is_repaired() {
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let mut many: Vec<SenderAddress> = vec![
        sender(
            "bad
@example.org",
            "",
        ),
        sender("ADA@example.org", ""),
        sender(
            "x@example.org",
            "Line
one",
        ),
    ];
    many.extend((0..80).map(|n| sender(&format!("a{n}@example.org"), &"n".repeat(500))));
    let id = mb.add_account(Account { sender_addresses: many, ..ada() });
    let local = mb.accounts[0].id;
    mb.account_mut(local).unwrap().sender_addresses = (0..80).map(|n| sender(&format!("kept{n}"), "")).collect();
    mb.repair();
    let kept = &mb.account(id).unwrap().sender_addresses;
    assert_eq!(kept.len(), crate::MAX_SENDER_ADDRESSES);
    assert_eq!(kept[0], sender("x@example.org", "Line one"));
    assert!(kept.iter().all(|s| s.display_name.chars().count() <= crate::MAX_NAME));
    assert!(kept.iter().all(|s| s.signature.chars().count() <= crate::MAX_NAME && !s.signature.chars().any(char::is_control)));
    // Another kind's list is kept as its file had it, but for the bound.
    // (cut to the bound, never unbounded).
    let other = &mb.account(local).unwrap().sender_addresses;
    assert_eq!(other.len(), crate::MAX_SENDER_ADDRESSES);
    assert_eq!(other[0], sender("kept0", ""));
}

#[test]
fn a_senders_signature_is_named_as_it_is_written_within_bounds() {
    // A signature is found by its name, which one made by an earlier version may have with two
    // spaces or a character that shows nothing (#454): those stay; what no name has goes.
    let with = |signature: &str| SenderAddress { signature: signature.into(), ..sender("x@example.org", "") };
    let kept = |entry: SenderAddress| clean_sender_addresses("ada@example.org", &[entry]).unwrap().remove(0).signature;
    assert_eq!(kept(with(" Old  name\u{200b}\r\n")), "Old  name\u{200b}");
    assert_eq!(kept(with("Line\none")), "Lineone");
    assert_eq!(kept(with(&"s".repeat(500))).chars().count(), crate::MAX_NAME);
}

#[test]
fn a_jmap_account_takes_the_identities_its_server_lists_and_keeps_a_signature_chosen_for_one() {
    let mut a = Account { kind: AccountKind::Jmap, ..ada() };
    a.sender_addresses.clear();
    let listed = [
        sender("ada@example.org", "Ada"),
        sender("Support@Product.example", "Product\r\nSupport"),
        sender("support@product.example", "Twice"),
        sender("*@example.org", ""),
        sender("bad\r\n@example.org", ""),
    ];
    assert!(a.take_server_senders(&listed));
    let kept: Vec<(&str, &str)> = a.sender_addresses.iter().map(|s| (s.email.as_str(), s.display_name.as_str())).collect();
    assert_eq!(kept, [("Support@Product.example", "Product Support")]);
    // The server's identities count as the owner's own, as IMAP aliases do (#1313).
    assert!(a.sender_addresses.iter().all(|s| s.kind == SenderKind::Alias) && a.is_own("support@product.example"));
    // One a file made a send-as address is an alias again with the next list.
    a.sender_addresses[0].kind = SenderKind::SendAs;
    assert!(a.take_server_senders(&listed) && a.sender_addresses[0].kind == SenderKind::Alias);
    a.sender_addresses[0].signature = "Work".into();
    assert!(!a.take_server_senders(&listed), "the same list changes nothing");
    assert_eq!(a.sender_addresses[0].signature, "Work");
    let many: Vec<SenderAddress> = (0..MAX_SENDER_ADDRESSES + 5).map(|n| sender(&format!("a{n}@example.net"), "")).collect();
    assert!(a.take_server_senders(&many));
    assert_eq!(a.sender_addresses.len(), MAX_SENDER_ADDRESSES);
    // A JMAP account's list written into its file by hand: one for a whole domain is never used,
    // so never offered in From.
    a.sender_addresses = vec![sender("*@example.org", ""), sender("info@example.org", "")];
    let used: Vec<&str> = a.sender_addresses().map(|s| s.email.as_str()).collect();
    assert_eq!(used, ["info@example.org"]);
    assert!(a.sender_address("*@example.org").is_none() && !a.is_own("*@example.org"));
    // An IMAP account's list is the owner's: a server's is not taken.
    let mut imap = ada();
    let before = imap.sender_addresses.clone();
    assert!(!imap.take_server_senders(&many));
    assert_eq!(imap.sender_addresses, before);
}

fn send_as(email: &str) -> SenderAddress {
    SenderAddress { email: email.into(), kind: SenderKind::SendAs, ..Default::default() }
}

/// Ada with an alias and a send-as address (#1313): a list her colleagues send from too.
fn ada_with_a_list() -> Account {
    Account { sender_addresses: vec![sender("ada@company.example", ""), send_as("team@company.example")], ..ada() }
}

#[test]
fn an_address_kept_before_there_were_kinds_is_an_alias_and_an_unknown_kind_is_not() {
    // The shape a file had before #1313: no kind.
    let old = r#"{"email":"ada@example.org","kind":"imap","senderAddresses":[{"email":"support@product.example","displayName":"Product Support"},{"email":"team@company.example","kind":"sendAs"},{"email":"boss@company.example","kind":"owner"},{"email":"null@company.example","kind":null},{"email":"five@company.example","kind":5},{"email":"deep@company.example","kind":{"deep":[[]]}}]}"#;
    let a: Account = serde_json::from_str(old).unwrap();
    let kinds: Vec<SenderKind> = a.sender_addresses.iter().map(|s| s.kind).collect();
    // Every one is kept (in From); only the one with no kind is the owner's own.
    assert_eq!(kinds, [SenderKind::Alias, SenderKind::SendAs, SenderKind::SendAs, SenderKind::SendAs, SenderKind::SendAs, SenderKind::SendAs]);
    assert_eq!(a.own_addresses().collect::<Vec<_>>(), ["ada@example.org", "support@product.example"]);
    // The kind is kept as it was through the check and a file.
    let kept = clean_sender_addresses("ada@example.org", &a.sender_addresses).unwrap();
    assert_eq!(kept.iter().map(|s| s.kind).collect::<Vec<_>>(), kinds);
    let again: Account = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
    assert_eq!(again.sender_addresses, a.sender_addresses);
}

#[test]
fn only_aliases_are_the_owners_own_and_both_kinds_are_offered_in_from() {
    let a = ada_with_a_list();
    assert_eq!(a.sender_addresses().count(), 2);
    assert_eq!(a.from_address("team@company.example").email, "team@company.example");
    assert_eq!(a.own_addresses().collect::<Vec<_>>(), ["ada@example.org", "ada@company.example"]);
    assert!(a.is_own("ADA@company.example") && !a.is_own("team@company.example"));
    // A shared mailbox has its own address only.
    let shared = Account { shared_of: Some(9), ..ada_with_a_list() };
    assert_eq!(shared.own_addresses().collect::<Vec<_>>(), ["ada@example.org"]);
}

#[test]
fn mail_to_a_send_as_address_is_answered_from_the_accounts_own() {
    let a = ada_with_a_list();
    let customer = Address::new("Customer", "customer@example.net");
    let m = Message { from: customer.clone(), to: to(&["team@company.example"]), ..Default::default() };
    assert_eq!(a.reply_from(&m), "");
    // An alias further on is still found.
    let m = Message { from: customer.clone(), to: to(&["team@company.example"]), cc: to(&["ada@company.example"]), ..Default::default() };
    assert_eq!(a.reply_from(&m), "ada@company.example");
    // From a colleague who sent as the list, and by the delivery headers.
    let m = Message { from: Address::new("", "team@company.example"), to: to(&["customer@example.net"]), ..Default::default() };
    assert_eq!(a.reply_from(&m), "");
    let m = Message { from: customer, headers: vec![("X-Original-To".into(), "team@company.example".into())], ..Default::default() };
    assert_eq!(a.reply_from(&m), "");
    // An account with send-as addresses only.
    let only = Account { sender_addresses: vec![send_as("team@company.example")], ..ada() };
    assert_eq!(only.reply_from(&Message { to: to(&["team@company.example"]), ..Default::default() }), "");
}
