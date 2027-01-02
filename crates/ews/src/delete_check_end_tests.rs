// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The check before a folder is deleted for good on an Exchange server (AU3-H7) needs the server's
//! lists to their end (#3189): a folder isn't taken for gone, nor deleted, where there may be more than
//! was read, or where a folder of the list lies in one that the list doesn't have. In the mailbox and in
//! its online archive, against the strict stand-in as each kind of server. Every name and id is invented.

use mailcraft_model::sync::{ChangeOutcome, EwsMailRequest, GraphFolder, MAX_SHOWN_MESSAGES};

use crate::delete_check::MAX_PLACE_ASKS;
use crate::delete_check_tests::{
    Heavy, Made, add, asked, delete, entry, on_each_server, put, request, run_of, run_waiting, standin_in, still_there, unchecked,
};
use crate::hierarchy::hierarchy_tests::{Flagged, UNSAID};
use crate::items_tests::ItemFlags;
use crate::run::{MAX_HIERARCHY_PAGES, PAGE};
use crate::standin::{AUTHORIZATION, StandIn, State, error_message, response};
use crate::standin_mail::ok_message;
use crate::*;

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";
/// A folder and a message that the owner isn't shown, as an answer names them.
const FOLDER: &str = "<t:Folder><t:FolderId Id=\"NEW\"/><t:DisplayName>Made on the phone</t:DisplayName></t:Folder>";
const MESSAGE: &str = "<t:Message><t:ItemId Id=\"NEW\"/></t:Message>";
/// How an answer says that it was done, and that it was stopped before its end.
pub(crate) const SUCCESS: &str = "ResponseClass=\"Success\"><m:ResponseCode>NoError<";
pub(crate) const WARNING: &str = "ResponseClass=\"Warning\"><m:ResponseCode>ErrorBatchProcessingStopped<";

/// Deletes the folder for good, in a run that only goes up, on `server`, which has the stand-in of `made`
/// behind it: what becomes of the deletion, and whether the stand-in still has the folder.
fn deleted_on(server: &impl HttpExchange, archive: bool, (standin, top, sub, messages): &Made) -> (ChangeOutcome, bool) {
    let changes = vec![delete(top, &[top, sub], messages)];
    let mut result = run_of(server, &EwsMailRequest { archive, push_only: true, ..request(changes) });
    let outcome = result.changes.remove(0).outcome;
    assert_eq!(standin.state().deletes.len(), usize::from(matches!(outcome, ChangeOutcome::Done { .. })), "{outcome:?}");
    (outcome, still_there(standin, top))
}

/// What [`deleted_on`] says of a folder that was deleted.
fn done() -> (ChangeOutcome, bool) {
    (ChangeOutcome::Done { folder: GraphFolder::default() }, false)
}

/// The server `.0`, with its answers to the operation `.1` as `.2` makes them.
pub(crate) struct Rewritten<'a, E>(pub(crate) &'a E, pub(crate) &'a str, pub(crate) &'a dyn Fn(&str) -> String);

impl<E: HttpExchange> HttpExchange for Rewritten<'_, E> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let reply = self.0.exchange(request).await?;
        let text = String::from_utf8_lossy(reply.body()).into_owned();
        let of_it = text.contains(&format!("<m:{}Response", self.1)) && text.contains("<m:Changes>");
        Ok(if of_it { HttpResponse::new(reply.status(), self.2(&text).into_bytes()) } else { reply })
    }
}

/// The answer `text`, with `changes` for all that it brings.
fn bringing(text: &str, changes: &str) -> String {
    let (before, rest) = text.split_once("<m:Changes>").unwrap();
    let (_, after) = rest.split_once("</m:Changes>").unwrap();
    format!("{before}<m:Changes>{changes}</m:Changes>{after}")
}

/// A folder is gone when the server said that its folder list ended and the folder isn't in it. Where
/// the server never says that, the folder may be in what it left out: its deletion was dropped as done,
/// without a word (Martin's review of #3188). Now it is refused, and that ends it: a folder that really
/// is gone doesn't come back, and isn't asked about again (`ews_up_tests.rs` in the engine). Nor is a
/// list with no mail folder in it at all a whole one, whatever it says, nor one without the folder that
/// names a folder lying in it.
#[test]
fn a_folder_is_gone_only_from_a_list_that_is_said_to_end() {
    type Listed = fn(&str, &str) -> String;
    let as_it_is: Listed = |text, _| text.to_owned();
    let without: Listed = |text, top| text.split("<t:Create>").filter(|f| !f.contains(&entry(top))).collect::<Vec<_>>().join("<t:Create>");
    let nothing: Listed = |text, _| bringing(text, "");
    let calendar: Listed = |text, _| {
        let calendar = "<t:CalendarFolder><t:FolderId Id=\"C\"/><t:ParentFolderId Id=\"Root\"/></t:CalendarFolder>";
        bringing(text, &format!("<t:Create>{calendar}</t:Create>"))
    };
    let calendar_in_it: Listed = |text, top| {
        let calendar = format!("<t:CalendarFolder><t:FolderId Id=\"C\"/><t:ParentFolderId Id=\"{top}\"/></t:CalendarFolder>");
        bringing(text, &format!("<t:Create>{FOLDER}</t:Create><t:Create>{calendar}</t:Create>"))
    };
    let cases = [
        ("gone", "true", true, as_it_is, ChangeOutcome::Gone),
        ("gone", UNSAID, true, as_it_is, unchecked()),
        ("left out", UNSAID, false, without, unchecked()),
        ("no folder at all", UNSAID, false, nothing, unchecked()),
        ("no folder at all", "true", false, nothing, unchecked()),
        ("no mail folder", "true", false, calendar, unchecked()),
        ("left out, with the folder in it listed", "true", false, without, unchecked()),
        ("left out, with a calendar in it listed", "true", false, calendar_in_it, unchecked()),
    ];
    for (case, flag, gone, listed, outcome) in cases {
        for (server, archive, made) in on_each_server(standin_in) {
            if gone {
                assert!(made.0.state().delete_folder(&made.1));
            }
            let flags = [flag];
            let list = Flagged::new(&made.0, &flags);
            let got = deleted_on(&Rewritten(&list, "SyncFolderHierarchy", &|text| listed(text, &made.1)), archive, &made);
            assert_eq!(got, (outcome.clone(), !gone), "{server}, {case}, {flag:?}");
        }
    }
}

/// The server `server`, which puts `pages` pages that bring nothing before the first page of each list
/// of the operation `op` (`at_start`), or before each page after the first. They don't say whether they
/// are the last, and each has a new state.
struct EmptyPages<'a, E> {
    server: &'a E,
    op: &'a str,
    pages: usize,
    at_start: bool,
}

impl<E: HttpExchange> HttpExchange for EmptyPages<'_, E> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        if !body.contains(&format!("<m:{}", self.op)) {
            return self.server.exchange(request).await;
        }
        let state = body.split_once("<m:SyncState>").and_then(|(_, rest)| rest.split_once("</m:SyncState>")).map_or("", |(state, _)| state);
        // (Theirs says how many of them have come, and the server's own state.)
        let (come, own) = state.strip_prefix("empty ").and_then(|s| s.split_once('/')).map_or((0, state), |(n, own)| (n.parse().unwrap(), own));
        let element = |state: &str| if state.is_empty() { String::new() } else { format!("<m:SyncState>{state}</m:SyncState>") };
        let asked = body.replace(&element(state), &element(own));
        let reply = self.server.exchange(&HttpRequest::soap(URL, &Secret::new(AUTHORIZATION), asked).unwrap()).await?;
        if come >= self.pages || own.is_empty() != self.at_start {
            return Ok(reply);
        }
        let inner = format!("{}<m:Changes/>", element(&format!("empty {}/{own}", come + 1)));
        Ok(HttpResponse::new(200, response(self.op, &ok_message(self.op, &inner)).into_bytes()))
    }
}

/// Where the empty pages come, how many, and whether the owner was shown all that comes after them.
const EMPTY: [(bool, usize, bool); 5] = [(true, 1, false), (true, 3, true), (false, 1, false), (false, 3, false), (false, 3, true)];

/// What [`deleted_on`] says of a folder in the rows of [`EMPTY`], where one thing may not be shown.
fn after_empty_pages(all_shown: bool) -> (ChangeOutcome, bool) {
    if all_shown { done() } else { (ChangeOutcome::NotShown { items: 1 }, true) }
}

/// A page that brings nothing, doesn't say whether it is the last and has a new state isn't the end of
/// a folder's items: mail the owner wasn't shown that comes after it keeps the folder (CodeRabbit on
/// #3188). The check ended there, and the deletion took that mail. With all of it shown, the folder goes.
#[test]
fn mail_that_comes_after_an_empty_page_keeps_the_folder() {
    for (at_start, pages, all_shown) in EMPTY {
        let of_two_pages = |archive| {
            let mut made = standin_in(archive);
            // (The folder has two already.)
            made.3.extend((2..PAGE).map(|n| made.0.state().deliver(&made.1, &format!("Plan {n}"), true)));
            let last = made.0.state().deliver(&made.1, "On the second page", false);
            made.3.extend(all_shown.then_some(last));
            made
        };
        for (server, archive, made) in on_each_server(of_two_pages) {
            let items = ItemFlags(&made.0, None, Some("true"));
            let got = deleted_on(&EmptyPages { server: &items, op: "SyncFolderItems", pages, at_start }, archive, &made);
            assert_eq!(got, after_empty_pages(all_shown), "{server}, {pages} at the start {at_start}, all shown {all_shown}");
        }
    }
}

/// Nor is such a page the end of the folder list. A folder under the one to delete that comes after it
/// keeps that one; the check ended there, and it was deleted unseen. And the folder to delete, when it
/// comes after it itself, isn't gone: its deletion was dropped as done, with it still on the server.
#[test]
fn a_folder_that_comes_after_an_empty_page_of_the_list_is_seen() {
    for (at_start, pages, all_shown) in EMPTY {
        for (server, archive, made) in on_each_server(standin_in) {
            if at_start && !all_shown {
                add(&mut made.0.state(), "Made on the phone", "IPF.Note", &made.2);
            }
            // (Else it is made once the first page of the list has gone.)
            let list = Flagged::new(&made.0, &[UNSAID, "true"]);
            let list = if at_start || all_shown { list } else { list.later("Made on the phone", Some(&made.2)) };
            let got = deleted_on(&EmptyPages { server: &list, op: "SyncFolderHierarchy", pages, at_start }, archive, &made);
            assert_eq!(got, after_empty_pages(all_shown), "{server}, {pages} at the start {at_start}, all shown {all_shown}");
        }
    }
}

/// Empty pages without end, each with a new state, are read up to the cap, and the folder stays.
#[test]
fn a_list_of_empty_pages_without_end_keeps_the_folder() {
    let most = MAX_SHOWN_MESSAGES / PAGE as usize + 1;
    for archive in [false, true] {
        for (op, pages) in [("SyncFolderHierarchy", (MAX_HIERARCHY_PAGES, 0)), ("SyncFolderItems", (1, most))] {
            let made = standin_in(archive);
            let server = EmptyPages { server: &made.0, op, pages: usize::MAX, at_start: true };
            assert_eq!(deleted_on(&server, archive, &made), (unchecked(), true), "archive {archive}, {op}");
            assert_eq!((asked(&made.0, "SyncFolderHierarchy"), asked(&made.0, "SyncFolderItems")), pages, "archive {archive}, {op}");
        }
    }
}

/// An answer, of either list, with something in it that its reader passes over may name a folder or a
/// message the owner wasn't shown: the folder is kept (#3189). It was deleted. So may what an answer of
/// the class `Warning` left out: its request wasn't carried through to its end. A run's read passes over
/// it as before, so the folder is in the list that a run that reads then reads afresh, and that list takes
/// away nothing it doesn't have (`hierarchy_tests.rs`).
#[test]
fn an_answer_with_something_passed_over_keeps_the_folder() {
    let lists =
        [("SyncFolderHierarchy", FOLDER, "FolderId", "IncludesLastFolderInRange"), ("SyncFolderItems", MESSAGE, "ItemId", "IncludesLastItemInRange")];
    for (op, what, id, flag) in lists {
        let other = "xmlns:o=\"urn:example:other\"";
        let cases = [
            ("a kind of change it doesn't know", "<m:Changes>", format!("<m:Changes><t:Restore>{what}</t:Restore>")),
            ("a change of another namespace", "<m:Changes>", format!("<m:Changes><o:Create {other}>{what}</o:Create>")),
            ("two in one change", "</t:Create>", format!("{what}</t:Create>")),
            ("one beside the id of one deleted", "</m:Changes>", format!("<t:Delete><t:{id} Id=\"GONE\"/>{what}</t:Delete></m:Changes>")),
            ("changes twice", "</m:Changes>", format!("</m:Changes><m:Changes><t:Create>{what}</t:Create></m:Changes>")),
            ("changes of another namespace", "<m:Changes>", format!("<o:Changes {other}><t:Create>{what}</t:Create></o:Changes><m:Changes>")),
            ("the last-page flag twice", "<m:Changes>", format!("<m:{flag}>false</m:{flag}><m:Changes>")),
            ("a warning", SUCCESS, WARNING.to_owned()),
        ];
        for (case, from, to) in &cases {
            for (server, archive, made) in on_each_server(standin_in) {
                let got = deleted_on(&Rewritten(&made.0, op, &|text| text.replacen(from, to, 1)), archive, &made);
                assert_eq!(got, (unchecked(), true), "{server}, {op}, {case}");
            }
            let (standin, top, sub, messages) = standin_in(false);
            let result = run_of(&Rewritten(&standin, op, &|text| text.replacen(from, to, 1)), &request(vec![delete(&top, &[&top, &sub], &messages)]));
            let (whole, folders) = (op != "SyncFolderHierarchy", result.folders.unwrap());
            assert!(folders.afresh && folders.unreadable_anywhere != whole && folders.changed.iter().any(|f| f.id == top), "{op}, {case}");
            assert!(result.errors.is_empty() && !result.pages.is_empty(), "{op}, {case}: {:?}", result.errors);
        }
    }
}

/// An item that a folder's list names only because its read state changed is on the server too: one the
/// owner wasn't shown keeps the folder (#3189), counted once however often it is named. It was passed
/// over. One whose change doesn't say the state keeps it as well, or says it of two, or has a message
/// beside it, as its reader passes over that.
#[test]
fn an_item_named_only_by_its_read_state_is_looked_at() {
    for (case, state, outcome) in [
        ("shown", "<t:IsRead>true</t:IsRead>", done()),
        ("shown, with no state", "", (unchecked(), true)),
        ("shown, with another", "<t:ItemId Id=\"NEW\"/><t:IsRead>true</t:IsRead>", (unchecked(), true)),
        ("shown, with a message", &format!("<t:IsRead>true</t:IsRead>{MESSAGE}"), (unchecked(), true)),
        ("not shown", "<t:IsRead>true</t:IsRead>", (ChangeOutcome::NotShown { items: 1 }, true)),
        ("not shown, and listed too", "<t:IsRead>true</t:IsRead>", (ChangeOutcome::NotShown { items: 1 }, true)),
    ] {
        for (server, archive, made) in on_each_server(standin_in) {
            let id = match case {
                "not shown" => "NEW".to_owned(),
                "not shown, and listed too" => made.0.state().deliver(&made.1, "Arrived since", false),
                _ => made.3[0].clone(),
            };
            let change = format!("<t:ReadFlagChange><t:ItemId Id=\"{id}\"/>{state}</t:ReadFlagChange></m:Changes>");
            let got = deleted_on(&Rewritten(&made.0, "SyncFolderItems", &|text| text.replacen("</m:Changes>", &change, 1)), archive, &made);
            assert_eq!(got, outcome, "{server}, {case}");
        }
    }
}

/// An answer too heavy to read had something in it. When the smaller pages asked for after it bring
/// nothing, or only say that an item is gone, their end is no end of the folder, said or not, and the
/// folder is kept (#3189). When they bring it, it is.
#[test]
fn nothing_after_a_page_too_heavy_to_read_keeps_the_folder() {
    let gone = "<t:Delete><t:ItemId Id=\"GONE\"/></t:Delete>";
    for (more, last, changes) in [(Some("false"), Some("true"), ""), (None, None, ""), (Some("false"), Some("true"), gone)] {
        for (server, archive, made) in on_each_server(standin_in) {
            let heavy = Heavy(&made.0);
            let only = |text: &str| bringing(text, changes);
            let got = deleted_on(&ItemFlags(&Rewritten(&heavy, "SyncFolderItems", &only), more, last), archive, &made);
            assert_eq!(got, (unchecked(), true), "{server}, {last:?}, {changes}");
            assert_eq!(deleted_on(&ItemFlags(&heavy, more, last), archive, &made), done(), "{server}, {last:?}");
        }
    }
}

/// The answer `text` without the entries of the folders `hidden`.
fn without(text: &str, hidden: &[String]) -> String {
    hidden.iter().fold(text.to_owned(), |text, id| {
        let Some(at) = text.find(&entry(id)) else { return text };
        let (from, to) = (text[..at].rfind("<t:Create>").unwrap(), text[at..].find("</t:Create>").unwrap());
        format!("{}{}", &text[..from], &text[at + to + "</t:Create>".len()..])
    })
}

/// Makes `deep` folders in one another, the first in `parent`, for the list to leave out, and in the last
/// of them a mail folder that it has, with a message the owner isn't shown; the ids of those left out.
fn hide(s: &mut State, parent: &str, deep: usize) -> Vec<String> {
    let mut hidden: Vec<String> = Vec::new();
    for _ in 0..deep {
        let made = add(s, "Hidden", "IPF.Note", hidden.last().map_or(parent, String::as_str));
        hidden.push(made);
    }
    let listed = add(s, "Listed", "IPF.Note", hidden.last().map_or(parent, String::as_str));
    s.deliver(&listed, "Never shown there", false);
    hidden
}

/// Puts the folder `id` in one made in the folder `beside`, for the list to leave out; the id of that one.
fn hide_over(s: &mut State, id: &str, beside: &str) -> Vec<String> {
    let hidden = add(s, "Hidden", "IPF.Note", beside);
    put(s, id, &hidden);
    vec![hidden]
}

/// The folder that the folder `id` lies in.
fn place_of(s: &State, id: &str) -> String {
    s.folders.iter().find(|f| f.id == id).map(|f| f.parent.clone()).unwrap()
}

/// Whether the request `body` asks where folders lie.
fn asks_places(body: &str) -> bool {
    body.contains("<m:GetFolder>") && body.contains("folder:ParentFolderId")
}

/// The requests of `standin` that ask where folders lie.
fn places_asked(standin: &StandIn) -> Vec<String> {
    standin.state().requests.iter().map(|r| r.body.clone()).filter(|body| asks_places(body)).collect()
}

/// The list may name a folder as the place of another and not have it: a server may hide one and list
/// those in it. The server is asked where it lies (CodeRabbit on #3241). In the folder to delete, it
/// keeps that one, as any folder there does that the owner isn't shown: the folder was deleted, with mail
/// never seen. Elsewhere, the folder is deleted as before. Where every folder lies in another of the list
/// or beside the folder to delete, nothing more is asked.
#[test]
fn a_folder_in_one_the_list_doesnt_have_is_looked_for() {
    // Makes folders, given the one to delete, the one in it and the one it lies in: those the list leaves out.
    type Now = fn(&mut State, [&str; 3]) -> Vec<String>;
    let kept = || (unchecked(), true);
    let cases: [(&str, Now, (ChangeOutcome, bool), usize); 13] = [
        ("in the folder", |s, [top, ..]| hide(s, top, 1), kept(), 1),
        ("in the one in it", |s, [_, sub, _]| hide(s, sub, 1), kept(), 1),
        ("in the folder, two deep", |s, [top, ..]| hide(s, top, 2), kept(), 2),
        ("one in it and one beside it", |s, [top, _, beside]| [hide(s, beside, 1), hide(s, top, 1)].concat(), kept(), 1),
        ("beside it", |s, [.., beside]| hide(s, beside, 1), done(), 1),
        ("beside it, two deep", |s, [.., beside]| hide(s, beside, 2), done(), 2),
        ("at the top of the mail", |s, [.., beside]| hide(s, &place_of(s, beside), 1), done(), 1),
        ("the folder lies in it", |s, [top, _, beside]| hide_over(s, top, beside), done(), 1),
        (
            "the folder lies in it, and nothing is said of the top",
            |s, [top, _, beside]| {
                let root = place_of(s, beside);
                put(s, &root, "");
                hide_over(s, top, beside)
            },
            done(),
            1,
        ),
        (
            "with a calendar in it too",
            |s, [top, ..]| {
                let hidden = hide(s, top, 1);
                add(s, "Team calendar", "IPF.Appointment", &hidden[0]);
                hidden
            },
            kept(),
            1,
        ),
        (
            "with a mail folder in a calendar in it",
            |s, [top, ..]| {
                let hidden = add(s, "Hidden", "IPF.Note", top);
                let calendar = add(s, "Team calendar", "IPF.Appointment", &hidden);
                add(s, "Minutes", "IPF.Note", &calendar);
                vec![hidden]
            },
            kept(),
            1,
        ),
        (
            "none, and a mail folder in a calendar beside it",
            |s, [.., beside]| {
                let calendar = add(s, "Team calendar", "IPF.Appointment", beside);
                add(s, "Minutes", "IPF.Note", &calendar);
                Vec::new()
            },
            done(),
            0,
        ),
        ("none", |_, _| Vec::new(), done(), 0),
    ];
    let mut wrong = Vec::new();
    for (case, now, outcome, asked) in cases {
        for (server, archive, made) in on_each_server(standin_in) {
            let hidden = {
                let mut s = made.0.state();
                let beside = place_of(&s, &made.1);
                now(&mut s, [&made.1, &made.2, &beside])
            };
            let got = deleted_on(&Rewritten(&made.0, "SyncFolderHierarchy", &|text| without(text, &hidden)), archive, &made);
            let places = places_asked(&made.0);
            // (Each is asked for once.)
            let once = hidden.iter().all(|id| places.concat().matches(&entry(id)).count() <= 1);
            if (&got, places.len(), once) != (&outcome, asked, true) {
                wrong.push(format!("{server}, {case}: {got:?}, asked {} times, each once {once}", places.len()));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// The server `.0`, with its answers that say where folders lie as `.1` makes them.
struct Places<'a, E>(&'a E, &'a dyn Fn(&str) -> String);

impl<E: HttpExchange> HttpExchange for Places<'_, E> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let reply = self.0.exchange(request).await?;
        let of_it = asks_places(&String::from_utf8_lossy(request.body()));
        Ok(if of_it { HttpResponse::new(200, self.1(&String::from_utf8_lossy(reply.body())).into_bytes()) } else { reply })
    }
}

/// The answer `text`, where the last folder asked for isn't found.
fn last_not_found(text: &str) -> String {
    let (before, rest) = text.rsplit_once("<m:GetFolderResponseMessage ").unwrap();
    let (_, after) = rest.split_once("</m:GetFolderResponseMessage>").unwrap();
    format!("{before}{}{after}", error_message("GetFolder", "ErrorFolderNotFound"))
}

/// Where the server doesn't say where such a folder lies, or says that it lies in itself, in one that the
/// list has in it, or two in each other, it may lie in the folder to delete, and that one is kept. So it is
/// where there are more of them than are asked for.
#[test]
fn a_folder_the_list_doesnt_have_that_the_server_doesnt_place_keeps_the_folder() {
    // How many the list leaves out in one another, and what the server says of them, given what it would say,
    // the folder the first lies in, the last of them, and the one of the list in that.
    type Says = fn(&str, [&str; 3]) -> String;
    let as_it_is: Says = |text, _| text.to_owned();
    let kept = || (unchecked(), true);
    let cases: [(&str, usize, Says, (ChangeOutcome, bool), usize); 11] = [
        ("no answer of the service", 1, |_, _| "<oops/>".to_owned(), kept(), 1),
        ("no answer for it", 1, |_, _| response("GetFolder", &error_message("GetFolder", "ErrorAccessDenied")), kept(), 1),
        ("it can't be had", 1, |text, _| last_not_found(text), kept(), 1),
        ("it has no place", 1, |text, [beside, ..]| text.replace(&format!("<t:ParentFolderId Id=\"{beside}\""), "<t:Elsewhere Id=\"X\""), kept(), 1),
        ("its place has no id", 1, |text, [beside, ..]| text.replace(beside, ""), kept(), 1),
        // (Its ids aren't those of the list, so what it says of a place can't be set against that.)
        ("it is given another id", 1, |text, [_, last, _]| text.replace(last, "OTHER"), kept(), 1),
        ("it lies in itself", 1, |text, [beside, last, _]| text.replace(beside, last), kept(), 1),
        ("it lies in the one of the list in it", 1, |text, [beside, _, listed]| text.replace(beside, listed), kept(), 1),
        ("two lie in each other", 2, |text, [beside, last, _]| text.replace(beside, last), kept(), 2),
        ("as many as are asked for", MAX_PLACE_ASKS, as_it_is, done(), MAX_PLACE_ASKS),
        ("one more", MAX_PLACE_ASKS + 1, as_it_is, kept(), MAX_PLACE_ASKS),
    ];
    for (case, deep, says, outcome, asked) in cases {
        for (server, archive, made) in on_each_server(standin_in) {
            let (hidden, beside, listed) = {
                let mut s = made.0.state();
                let beside = place_of(&s, &made.1);
                let hidden = hide(&mut s, &beside, deep);
                let listed = s.folders.iter().find(|f| Some(&f.parent) == hidden.last()).map(|f| f.id.clone()).unwrap();
                (hidden, beside, listed)
            };
            let places = |text: &str| says(text, [&beside, hidden.last().unwrap(), &listed]);
            let list = Rewritten(&made.0, "SyncFolderHierarchy", &|text| without(text, &hidden));
            assert_eq!(deleted_on(&Places(&list, &places), archive, &made), outcome, "{server}, {case}");
            assert_eq!(places_asked(&made.0).len(), asked, "{server}, {case}");
        }
    }
    // (With the top of the mail, as many as one request asks for, and one more.)
    for (many, outcome, asked) in [(crate::folder::MAX_FOLDERS - 1, done(), 1), (crate::folder::MAX_FOLDERS, kept(), 0)] {
        for (server, archive, made) in on_each_server(standin_in) {
            let hidden = {
                let mut s = made.0.state();
                let beside = place_of(&s, &made.1);
                (0..many).flat_map(|_| hide(&mut s, &beside, 1)).collect::<Vec<_>>()
            };
            let list = Rewritten(&made.0, "SyncFolderHierarchy", &|text| without(text, &hidden));
            assert_eq!(deleted_on(&list, archive, &made), outcome, "{server}, {many} of them");
            assert_eq!(places_asked(&made.0).len(), asked, "{server}, {many} of them");
        }
    }
}

/// A list that leaves the folder to delete out may leave out one in it too, and have a folder in that one.
/// The folder isn't gone then, though the list doesn't name it (CodeRabbit on #3241): its deletion was dropped
/// as done, without a word. So the server is asked where those lie that the list doesn't have, the top of the
/// mail always among them. Where it doesn't say, the deletion is refused, as one of them may lie in the folder.
/// Else a folder that is gone is gone.
#[test]
fn a_folder_the_list_leaves_out_isnt_gone_while_one_it_names_may_lie_in_it() {
    // Makes folders, given the one to delete, the one in it and the one it lies in: those the list leaves out too.
    type Now = fn(&mut State, [&str; 3]) -> Vec<String>;
    // What the server says of where they lie, given what it would say and the last of them.
    type Says = fn(&str, &str) -> String;
    let none: Now = |_, _| Vec::new();
    let elsewhere: Now = |s, [.., beside]| hide(s, beside, 1);
    let as_it_is: Says = |text, _| text.to_owned();
    let cases: [(&str, bool, Now, Says, ChangeOutcome, usize); 10] = [
        ("one in it", false, |s, [top, ..]| hide(s, top, 1), as_it_is, unchecked(), 1),
        ("one in it, two deep", false, |s, [top, ..]| hide(s, top, 2), as_it_is, unchecked(), 2),
        ("one in the one in it", false, |s, [_, sub, _]| hide(s, sub, 1), as_it_is, unchecked(), 2),
        ("one that it doesn't place", false, |s, [top, ..]| hide(s, top, 1), |text, last| text.replace(last, "OTHER"), unchecked(), 1),
        ("gone, and one elsewhere that it doesn't place", true, elsewhere, |text, last| text.replace(last, "OTHER"), unchecked(), 1),
        ("gone, and no answer", true, none, |_, _| "<oops/>".to_owned(), unchecked(), 1),
        ("gone, and one elsewhere", true, elsewhere, as_it_is, ChangeOutcome::Gone, 1),
        ("gone, and one elsewhere, two deep", true, |s, [.., beside]| hide(s, beside, 2), as_it_is, ChangeOutcome::Gone, 2),
        ("gone", true, none, as_it_is, ChangeOutcome::Gone, 1),
        // (It is asked for by its name too.)
        ("gone, and the top isn't found by its id", true, none, |text, _| last_not_found(text), ChangeOutcome::Gone, 1),
    ];
    let mut wrong = Vec::new();
    for (case, gone, now, says, outcome, asked) in cases {
        for (server, archive, made) in on_each_server(standin_in) {
            let hidden = {
                let mut s = made.0.state();
                let beside = place_of(&s, &made.1);
                let hidden = now(&mut s, [&made.1, &made.2, &beside]);
                assert!(!gone || s.delete_folder(&made.1));
                hidden
            };
            let left_out = [&hidden[..], &[made.1.clone(), made.2.clone()]].concat();
            let list = Rewritten(&made.0, "SyncFolderHierarchy", &|text| without(text, &left_out));
            let places = |text: &str| says(text, hidden.last().map_or("", String::as_str));
            let got = deleted_on(&Places(&list, &places), archive, &made);
            let places = places_asked(&made.0).len();
            if (&got, places) != (&(outcome.clone(), !gone), asked) {
                wrong.push(format!("{server}, {case}: {got:?}, asked {places} times"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
    // Nor is it gone when the list has it as one that can't be read, or may, or has one in it that isn't a mail
    // folder, or one whose place it doesn't say.
    for (own, place, asked) in [("top", "beside", 0), ("", "beside", 0), ("C", "top", 1), ("C", "", 0)] {
        for (server, archive, made) in on_each_server(standin_in) {
            let beside = place_of(&made.0.state(), &made.1);
            assert!(made.0.state().delete_folder(&made.1));
            let id = |of: &str| if of == "top" { made.1.clone() } else { of.replace("beside", &beside) };
            let kind = if own == "C" { "CalendarFolder" } else { "Folder" };
            let entry = format!("<t:{kind}><t:FolderId Id=\"{}\"/><t:ParentFolderId Id=\"{}\"/></t:{kind}>", id(own), id(place));
            let more = |text: &str| text.replacen("<m:Changes>", &format!("<m:Changes><t:Create>{entry}</t:Create>"), 1);
            let got = deleted_on(&Rewritten(&made.0, "SyncFolderHierarchy", &more), archive, &made);
            assert_eq!((got, places_asked(&made.0).len()), ((unchecked(), false), asked), "{server}, {entry}");
        }
    }
}

/// The list may have a folder in the mailbox's root, which the top of the mail lies in. The root lies in
/// nothing, and needn't be found: such a folder isn't in the one to delete, which goes, also when that one
/// lies in a folder that the list doesn't have.
#[test]
fn a_folder_in_the_root_of_the_mailbox_keeps_nothing() {
    for (found, in_hidden) in [(true, false), (true, true), (false, false)] {
        for (server, archive, made) in on_each_server(standin_in) {
            let (root, hidden) = {
                let mut s = made.0.state();
                let beside = place_of(&s, &made.1);
                let root = place_of(&s, &place_of(&s, &beside));
                (root, if in_hidden { hide_over(&mut s, &made.1, &beside) } else { Vec::new() })
            };
            let (own, place) = (entry("OUTSIDE"), format!("<t:ParentFolderId Id=\"{root}\"/>"));
            let outside = format!("<m:Changes><t:Create><t:Folder>{own}/>{place}<t:DisplayName>Outside</t:DisplayName></t:Folder></t:Create>");
            let list = Rewritten(&made.0, "SyncFolderHierarchy", &|text| without(text, &hidden).replacen("<m:Changes>", &outside, 1));
            let places = |text: &str| if found { text.to_owned() } else { last_not_found(text) };
            let case = format!("{server}, the root found {found}, in a hidden folder {in_hidden}");
            assert_eq!(deleted_on(&Places(&list, &places), archive, &made), done(), "{case}");
            assert_eq!(places_asked(&made.0).len(), 1, "{case}");
        }
    }
}

/// The folders that aren't mail folders count towards the most of the list that are looked at.
#[test]
fn a_list_of_too_many_folders_that_arent_mail_folders_keeps_the_folder() {
    let calendar =
        |n: usize| format!("<t:Create><t:CalendarFolder><t:FolderId Id=\"C{n}\"/><t:ParentFolderId Id=\"E\"/></t:CalendarFolder></t:Create>");
    let calendars: String = (0..15_000).map(calendar).collect();
    for (pages, outcome) in [(&["false", "true"][..], done()), (&["false", "false", "true"], (unchecked(), true))] {
        let made = standin_in(false);
        // (They lie in a folder of the list that isn't the one to delete, nor in it.)
        let elsewhere = made.0.state().folder_id("inbox").unwrap();
        let more = calendars.replace("\"E\"", &format!("\"{elsewhere}\""));
        let list = Flagged::new(&made.0, pages);
        let server = Rewritten(&list, "SyncFolderHierarchy", &|text| text.replacen("</m:Changes>", &format!("{more}</m:Changes>"), 1));
        assert_eq!(deleted_on(&server, false, &made), outcome, "{} pages", pages.len());
    }
}

/// The server `.0`, too busy for the first `.3` requests that ask where folders lie.
struct BusyForPlaces<'a, E>(&'a E, &'a StandIn, std::cell::Cell<bool>, u32);

impl<E: HttpExchange> HttpExchange for BusyForPlaces<'_, E> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        if asks_places(&String::from_utf8_lossy(request.body())) && !self.2.replace(true) {
            self.1.state().busy = (self.3, 300_000);
        }
        self.0.exchange(request).await
    }
}

/// A server too busy to say where such a folder lies is waited for, and then the list may have changed: the
/// check is made again, as after any wait (#3141). One that stays too busy says nothing of the folder: the
/// deletion isn't refused for it, but waits for the next run.
#[test]
fn a_wait_for_where_a_folder_lies_has_the_check_made_again() {
    for (busy, made_meanwhile) in [(1, false), (1, true), (u32::MAX, false)] {
        for (server, archive, made) in on_each_server(standin_in) {
            let hidden = {
                let mut s = made.0.state();
                let beside = place_of(&s, &made.1);
                hide(&mut s, &beside, 1)
            };
            let list = Rewritten(&made.0, "SyncFolderHierarchy", &|text| without(text, &hidden));
            let deletion = EwsMailRequest { archive, push_only: true, ..request(vec![delete(&made.1, &[&made.1, &made.2], &made.3)]) };
            let result = run_waiting(&BusyForPlaces(&list, &made.0, Default::default(), busy), &deletion, &mut |_| {
                if made_meanwhile {
                    add(&mut made.0.state(), "Made on the phone", "IPF.Note", &made.1);
                }
                true
            });
            let outcome = if made_meanwhile { ChangeOutcome::NotShown { items: 1 } } else { done().0 };
            let outcomes: Vec<_> = result.changes.iter().map(|c| &c.outcome).collect();
            let (expected, kept) = if busy == 1 { (vec![&outcome], made_meanwhile) } else { (Vec::new(), true) };
            assert_eq!((outcomes, still_there(&made.0, &made.1)), (expected, kept), "{server}, busy {busy}");
        }
    }
}
