// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The reader of `SyncFolderItems`' answer, over answers made by hand: which changes make a page
//! and which make it no page (#252, E6). A page is whole or it is an error; what an item lacks is
//! read as nothing said. And the flag that says a page is the last (#3141), in an answer and in a
//! run.

use std::sync::atomic::AtomicBool;

use mailcraft_model::sync::{EwsMailRequest, EwsMailResult, EwsScope};

use crate::standin::{AUTHORIZATION, StandIn, block_on, response};
use crate::standin_mail::ok_message;
use crate::*;

fn page(changes: &str, max: u32) -> Result<ItemsPage, Error> {
    page_with(Some("true"), changes, max)
}

/// An answer whose `IncludesLastItemInRange` says `flag` (`None`: it has no such element).
fn page_with(flag: Option<&str>, changes: &str, max: u32) -> Result<ItemsPage, Error> {
    let flag = flag.map(last_item).unwrap_or_default();
    let inner = format!("<m:SyncState>S-NEW</m:SyncState>{flag}<m:Changes>{changes}</m:Changes>");
    let body = response("SyncFolderItems", &ok_message("SyncFolderItems", &inner));
    let reply = Reply::parse(body.as_bytes()).unwrap();
    SyncFolderItems::new("FOLDER", "S-OLD", max, Shape::Full).answer(&reply)
}

fn last_item(flag: &str) -> String {
    format!("<m:IncludesLastItemInRange>{flag}</m:IncludesLastItemInRange>")
}

fn bare(id: &str) -> String {
    format!("<t:Message><t:ItemId Id=\"{id}\" ChangeKey=\"CK\"/></t:Message>")
}

#[test]
fn more_changes_than_were_asked_for_are_taken_in_when_every_one_is_readable() {
    let changes: String = (0..50).map(|n| format!("<t:Create>{}</t:Create>", bare(&format!("ID{n}")))).collect();
    let got = page(&changes, 5).unwrap();
    assert_eq!((got.messages.len(), got.state.as_str(), got.last), (50, "S-NEW", true));
}

#[test]
fn an_item_that_lacks_what_is_not_essential_is_read_with_nothing_said() {
    // Only an id: no read state, importance, categories, preview, sender, times or size.
    let got = page(&format!("<t:Create>{}</t:Create><t:Update>{}</t:Update>", bare("ID1"), bare("ID2")), 10).unwrap();
    assert_eq!(got.messages.len(), 2);
    let one = &got.messages[0];
    assert_eq!((one.server.id.as_str(), one.server.read, one.server.categories.len(), one.subject.as_str()), ("ID1", None, 0, ""));
    assert!(one.preview.is_empty() && one.to.is_empty() && one.received == 0);
    // An id with any character but a control one is an id (the server's, and opaque).
    let odd = page(&format!("<t:Create>{}</t:Create>", bare("a b&lt;c&gt;/+=-_")), 10).unwrap();
    assert_eq!(odd.messages[0].server.id, "a b<c>/+=-_");
    // A read-state change that doesn't say which state carries nothing to lose: passed over.
    let none = page("<t:ReadFlagChange><t:ItemId Id=\"ID1\" ChangeKey=\"CK\"/></t:ReadFlagChange>", 10).unwrap();
    assert!(none.read.is_empty() && none.messages.is_empty() && none.read_unsaid == 1);
    // A kind of change this program doesn't know is passed over as well, and so is one of another
    // namespace.
    for change in ["<t:Frobnicate><t:ItemId Id=\"ID1\"/></t:Frobnicate>", "<m:Create><t:Message><t:ItemId Id=\"ID1\"/></t:Message></m:Create>"] {
        let unknown = page(change, 10).unwrap();
        assert!(unknown.messages.is_empty() && unknown.removed.is_empty() && unknown.read.is_empty(), "{change}");
        assert_eq!((unknown.reach, unknown.last), (Reach::Unread, true), "{change}");
    }
    // The page says what was passed over, for the check before a folder is deleted for good (#3189).
    assert_eq!((got.reach, none.reach), (Reach::End, Reach::Unread));
}

#[test]
fn a_change_with_no_usable_id_or_item_makes_the_page_no_page() {
    let long = "x".repeat(2_000);
    let bad: Vec<(&str, String)> = vec![
        ("a delete with no id", "<t:Delete><t:ItemId ChangeKey=\"CK\"/></t:Delete>".into()),
        ("a delete with an empty id", "<t:Delete><t:ItemId Id=\"\"/></t:Delete>".into()),
        ("a delete with a long id", format!("<t:Delete><t:ItemId Id=\"{long}\"/></t:Delete>")),
        ("a delete with a control character in the id", "<t:Delete><t:ItemId Id=\"A&#9;B\"/></t:Delete>".into()),
        ("a delete with no item", "<t:Delete/>".into()),
        ("a read-state change with a long id", format!("<t:ReadFlagChange><t:ItemId Id=\"{long}\"/><t:IsRead>true</t:IsRead></t:ReadFlagChange>")),
        ("a read-state change with no id", "<t:ReadFlagChange><t:IsRead>true</t:IsRead></t:ReadFlagChange>".into()),
        ("a create with nothing in it", "<t:Create/>".into()),
        ("a create with an item that has no id", "<t:Create><t:Message><t:Subject>Hello</t:Subject></t:Message></t:Create>".into()),
        ("an update with a long id", format!("<t:Update>{}</t:Update>", bare(&long))),
        ("an update with an empty id", format!("<t:Update>{}</t:Update>", bare(""))),
    ];
    for (what, change) in bad {
        // Alone, and after changes that are fine: either way nothing of the page is handed on.
        assert_eq!(page(&change, 10).unwrap_err(), Error::Unreadable, "{what}");
        let after = format!("<t:Create>{}</t:Create>{change}", bare("ID1"));
        assert_eq!(page(&after, 10).unwrap_err(), Error::Unreadable, "{what}, after a good one");
    }
    // A delete with a good id is a removal.
    let good = page("<t:Delete><t:ItemId Id=\"ID9\" ChangeKey=\"CK\"/></t:Delete>", 10).unwrap();
    assert_eq!(good.removed, ["ID9"]);
}

#[test]
fn a_page_larger_than_the_model_takes_in_is_no_page() {
    let changes: String =
        (0..mailcraft_model::sync::MAX_EWS_PAGE_MESSAGES + 1).map(|n| format!("<t:Create>{}</t:Create>", bare(&format!("ID{n}")))).collect();
    assert_eq!(page(&changes, 512).unwrap_err(), Error::Unreadable);
}

/// An item with more recipients or categories than the reader keeps says so (#566): a rule then
/// can't tell from the listing what was left out.
#[test]
fn an_item_with_more_recipients_or_categories_than_are_kept_says_it_cut_them() {
    let read = |to: usize, categories: usize| {
        let to: String = (0..to).map(|n| format!("<t:Mailbox><t:EmailAddress>p{n}@example.org</t:EmailAddress></t:Mailbox>")).collect();
        let categories: String = (0..categories).map(|n| format!("<t:String>C{n}</t:String>")).collect();
        let item = format!(
            "<t:Create><t:Message><t:ItemId Id=\"ID1\" ChangeKey=\"CK\"/><t:Categories>{categories}</t:Categories><t:ToRecipients>{to}</t:ToRecipients></t:Message></t:Create>"
        );
        page(&item, 10).unwrap().messages.remove(0)
    };
    let whole = read(200, 50);
    assert!(!whole.cut && whole.to.len() == 200 && whole.server.categories.len() == 50);
    let cut = read(201, 0);
    assert!(cut.cut && cut.to.len() == 200);
    let categories = read(0, 51);
    assert!(categories.categories_cut && !categories.cut && !whole.categories_cut);
}

/// A listing asks for `IsDeliveryReceiptRequested` and reads it when the server says it.
/// An element left out is no answer, so a draft already here keeps what it has.
#[test]
fn a_listing_reads_whether_a_draft_asks_for_a_delivery_receipt() {
    for shape in [Shape::Full, Shape::Lean, Shape::Bare] {
        let request = SyncFolderItems::new("FOLDER", "", 10, shape).element().write();
        assert_eq!(request.matches("FieldURI=\"message:IsDeliveryReceiptRequested\"").count(), 1, "{request}");
    }
    let read = |flag: &str| {
        let element = if flag.is_empty() { String::new() } else { format!("<t:IsDeliveryReceiptRequested>{flag}</t:IsDeliveryReceiptRequested>") };
        let item = format!("<t:Create><t:Message><t:ItemId Id=\"ID1\" ChangeKey=\"CK\"/>{element}<t:IsDraft>true</t:IsDraft></t:Message></t:Create>");
        page(&item, 10).unwrap().messages.remove(0).delivery_receipt
    };
    assert_eq!(read("true"), Some(true));
    assert_eq!(read("false"), Some(false));
    assert_eq!(read(""), None);
}

/// A listing names the Message-ID among the fields it asks for, whatever the Default shape holds,
/// once and in every shape (#1457): mail moved back into a folder on another device comes with a
/// new item id and is known by its Message-ID (#566).
#[test]
fn a_listing_asks_for_the_message_id_by_name() {
    for shape in [Shape::Full, Shape::Lean, Shape::Bare] {
        let request = SyncFolderItems::new("FOLDER", "", 10, shape).element().write();
        assert_eq!(request.matches("FieldURI=\"message:InternetMessageId\"").count(), 1, "{request}");
    }
}

/// A recipient the reader can't keep and a subject longer than it keeps make the item cut as well
/// (#566): a rule can't tell from it what they said.
#[test]
fn an_item_that_leaves_a_recipient_or_the_end_of_its_subject_out_says_it_cut_them() {
    let read = |subject: &str, cc: &str| {
        let item = format!(
            "<t:Create><t:Message><t:ItemId Id=\"ID1\" ChangeKey=\"CK\"/><t:Subject>{subject}</t:Subject><t:CcRecipients>{cc}</t:CcRecipients></t:Message></t:Create>"
        );
        page(&item, 10).unwrap().messages.remove(0)
    };
    let bo = "<t:Mailbox><t:EmailAddress>bo@example.org</t:EmailAddress></t:Mailbox>";
    let plain = read("Plan", bo);
    assert!(!plain.cut && plain.cc.len() == 1);
    let nobody = read("Plan", &format!("{bo}<t:Mailbox></t:Mailbox>"));
    assert!(nobody.cut && nobody.cc.len() == 1, "{nobody:?}");
    let long = format!("{} confidential", "a".repeat(1_000));
    let cut = read(&long, "");
    assert!(cut.cut && cut.subject.chars().count() == 998);
    assert!(!read(&"a".repeat(998), "").cut, "a subject that fits is whole");
}

/// A subject over the 8 KB the XML reader keeps of an element's text comes out empty: the item
/// says it was cut, as one over 998 characters does (#566).
#[test]
fn a_subject_over_the_xml_readers_room_says_it_was_cut() {
    let item = format!(
        "<t:Create><t:Message><t:ItemId Id=\"ID1\" ChangeKey=\"CK\"/><t:Subject>{} confidential</t:Subject></t:Message></t:Create>",
        "a".repeat(9_000)
    );
    let m = page(&item, 10).unwrap().messages.remove(0);
    assert_eq!((m.subject.chars().count(), m.cut), (0, true), "(kept, cut)");
}

/// A Subject of exactly the 8,192 bytes the XML reader keeps is whole; one byte more is cut (#566).
#[test]
fn a_subject_that_exactly_fills_the_xml_readers_room_is_whole() {
    let read = |subject: &str| {
        let item = format!("<t:Create><t:Message><t:ItemId Id=\"ID1\" ChangeKey=\"CK\"/><t:Subject>{subject}</t:Subject></t:Message></t:Create>");
        let m = page(&item, 10).unwrap().messages.remove(0);
        (m.subject, m.cut)
    };
    let fits = format!("a{}b", " ".repeat(8_190));
    assert_eq!(fits.len(), 8_192);
    assert_eq!(read(&fits), ("a b".to_string(), false), "exact");
    assert_eq!(read(&format!("{fits}c")), (String::new(), true), "one byte more");
}

/// Every page shape names the read state exactly once: no base shape promises it (measured, one
/// server answers the `Default` base without it, and an answer without it parses as unread), and
/// a field named twice is a schema risk of its own on the strict validators.
#[test]
fn every_shape_names_the_read_state_exactly_once() {
    for (shape, label) in [(Shape::Full, "the full shape"), (Shape::Lean, "the lean shape"), (Shape::Bare, "the bare shape")] {
        let xml = SyncFolderItems::new("an-item-id", "", 100, shape).element().write();
        assert_eq!(xml.matches("message:IsRead").count(), 1, "{label} asked the read state otherwise than once");
    }
}

/// `IncludesLastItemInRange` is an `xs:boolean`, read as the folder list's `IncludesLastFolderInRange`
/// is (#3001): only `true` or `1` ends the list, with spaces around it and in any case. Any other text
/// says more pages follow; before, any but the exact `false` was the end (#3141). An answer without
/// the flag is the last page of a run's read, as before.
#[test]
fn the_last_page_flag_of_a_folders_items_is_read_as_an_xs_boolean() {
    for flag in ["false", "0", " 0 ", "FALSE", "\n\tfalse ", "", " ", "yes", "00", "-1"] {
        assert!(!page_with(Some(flag), "", 10).unwrap().last, "{flag:?}");
    }
    for flag in [Some("true"), Some("1"), Some(" 1 "), Some("TRUE"), None] {
        assert!(page_with(flag, "", 10).unwrap().last, "{flag:?}");
    }
}

/// The server `.0`, with the last-page flag of a folder's items written otherwise, as a server that
/// speaks EWS other than Exchange may write it: `.1` for `false` and `.2` for `true` (`None`: the
/// answer has no such element).
pub(crate) struct ItemFlags<'a, E>(pub(crate) &'a E, pub(crate) Option<&'a str>, pub(crate) Option<&'a str>);

impl<E: HttpExchange> HttpExchange for ItemFlags<'_, E> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let reply = self.0.exchange(request).await?;
        let text = String::from_utf8_lossy(reply.body()).into_owned();
        let (from, to) = if text.contains(&last_item("false")) { ("false", self.1) } else { ("true", self.2) };
        let text = text.replace(&last_item(from), &to.map(last_item).unwrap_or_default());
        Ok(HttpResponse::new(reply.status(), text.into_bytes()))
    }
}

/// The server `.0`, beginning each list again from its start, whatever state it is asked from.
pub(crate) struct StartsOver<'a, E>(pub(crate) &'a E);

impl<E: HttpExchange> HttpExchange for StartsOver<'_, E> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        let without = match (body.find("<m:SyncState>"), body.split_once("</m:SyncState>")) {
            (Some(at), Some((_, after))) => format!("{}{after}", &body[..at]),
            _ => body,
        };
        self.0.exchange(&HttpRequest::soap(URL, &Secret::new(AUTHORIZATION), without).unwrap()).await
    }
}

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";

/// A run that reads the Inbox alone, from its start, of `server` in front of `standin`; and how many
/// pages of it were asked for.
fn read_inbox(standin: &StandIn, server: &impl HttpExchange) -> (EwsMailResult, usize) {
    let scope = EwsScope::Light { also: Vec::new() };
    let request = EwsMailRequest { email: "ada@example.org".into(), url: URL.into(), scope, ..Default::default() };
    let client = Client::new(URL, Secret::new(AUTHORIZATION)).unwrap();
    let mut all = EwsMailResult::default();
    block_on(sync_mail(&client, server, &request, &AtomicBool::new(false), &mut |_| true, &mut |piece| all.absorb(piece))).unwrap();
    let asked = standin.state().requests.iter().filter(|r| r.operation == "SyncFolderItems").count();
    (all, asked)
}

/// A folder of two pages whose first says `0`, or anything but `true` or `1`, is read to its end in
/// the same run (#3141); before, the run ended the folder at the first page. A server that doesn't
/// say the flag is asked for no more than before: the next run goes on from the first page's state.
#[test]
fn a_folder_whose_first_page_says_0_is_read_to_its_end() {
    let page = crate::run::PAGE as usize;
    for (more, last, pages) in [
        (Some("0"), Some("1"), 2),
        (Some(" 0 "), Some(" 1 "), 2),
        (Some("FALSE"), Some("TRUE"), 2),
        (Some("yes"), Some("1"), 2),
        (Some(""), Some("1"), 2),
        (None, None, 1),
    ] {
        let standin = StandIn::new();
        (0..=page).for_each(|n| drop(standin.state().deliver("inbox", &format!("Plan {n}"), true)));
        let (all, asked) = read_inbox(&standin, &ItemFlags(&standin, more, last));
        let read: usize = all.pages.iter().map(|p| p.messages.len()).sum();
        assert_eq!((asked, read), (pages, if pages == 2 { page + 1 } else { page }), "{more:?}: {:?}", all.errors);
        assert!(all.errors.is_empty() && all.pages.last().is_some_and(|p| p.last), "{more:?}: {:?}", all.errors);
    }
}

/// An empty page that doesn't say it is the last, with the state it was asked from, is no answer that
/// can be read on from: the next would be the same (#3141). One that brings something, has a new
/// state, says it is the last or doesn't say is a page. For the check before a folder is deleted for good
/// more may follow one that doesn't say, unless it brings nothing and has the state it was asked from.
#[test]
fn an_empty_page_that_goes_nowhere_is_no_page() {
    let ask = |state: &str, flag: Option<&str>, changes: &str| {
        let inner = format!("<m:SyncState>{state}</m:SyncState>{}{changes}", flag.map(last_item).unwrap_or_default());
        let body = response("SyncFolderItems", &ok_message("SyncFolderItems", &inner));
        SyncFolderItems::new("FOLDER", "S-OLD", 10, Shape::Full).answer(&Reply::parse(body.as_bytes()).unwrap())
    };
    let one = format!("<m:Changes><t:Create>{}</t:Create></m:Changes>", bare("ID1"));
    for flag in ["false", "0", "yes", ""] {
        for empty in ["", "<m:Changes/>"] {
            assert_eq!(ask("S-OLD", Some(flag), empty), Err(Error::Unexpected), "{flag:?}, {empty}");
            assert!(!ask("S-NEW", Some(flag), empty).unwrap().last, "{flag:?}, {empty}");
        }
        assert!(!ask("S-OLD", Some(flag), &one).unwrap().last, "{flag:?}");
    }
    for empty in ["", "<m:Changes/>"] {
        for (state, flag, reach) in
            [("S-OLD", None, Reach::Still), ("S-NEW", None, Reach::More), ("S-OLD", Some("true"), Reach::End), ("S-NEW", Some("1"), Reach::End)]
        {
            let page = ask(state, flag, empty).unwrap();
            assert_eq!((page.last, page.reach), (true, reach), "{state}, {flag:?}, {empty}");
        }
    }
    for (flag, reach) in [(None, Reach::More), (Some("1"), Reach::End), (Some("0"), Reach::More)] {
        assert!(["S-OLD", "S-NEW"].iter().all(|state| ask(state, flag, &one).unwrap().reach == reach), "{flag:?}");
    }
}

/// A server that says `0` on every page isn't read for ever (#3141). Once an empty page has the state
/// it was asked from, the run asks no more; where that never comes, it stops at the 5,000 pages it
/// read at most of a server that always says `false`. It then says that the folder couldn't be read,
/// and the mail it brought is taken in.
#[test]
fn a_folder_that_always_says_0_is_not_read_for_ever() {
    let standin = StandIn::new();
    standin.state().deliver("inbox", "Plans for May", false);
    let server = ItemFlags(&standin, Some("0"), Some("0"));
    let stopped = |(all, asked): (EwsMailResult, usize), pages: (usize, usize)| {
        assert_eq!((asked, all.pages.iter().map(|p| p.messages.len()).sum()), pages);
        assert!(!all.whole && all.pages.iter().all(|p| !p.last));
        assert_eq!(all.errors, ["Some folders couldn't be read from the server"]);
        standin.state().requests.clear();
    };
    stopped(read_inbox(&standin, &server), (2, 1));
    stopped(read_inbox(&standin, &StartsOver(&server)), (5_000, 5_000));
}
