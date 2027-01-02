// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An Exchange server's folder list as `SyncFolderHierarchy` answers it: the name of a folder as
//! its hierarchy says it (#454), where a line break or a tab parts words, as in every name coming
//! in; the flag that says a page is the last (#3001); and how far a read afresh of it reads
//! (#3087).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use mailcraft_model::sync::{EwsMailRequest, EwsMailResult};

use super::*;
use crate::delete_check_end_tests::{Rewritten, SUCCESS, WARNING};
use crate::delete_check_tests::{on_each_server, request, run_of, standin_in};
use crate::http::{HttpExchange, HttpRequest, HttpResponse, TransportError};
use crate::items_tests::StartsOver;
use crate::standin::{AUTHORIZATION, StandIn, block_on};
use crate::{Client, Secret, sync_mail};

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";

/// An answer with a folder of each name, whose `IncludesLastFolderInRange` says `flag` (`None`:
/// the answer has no such element).
fn page_with(flag: Option<&str>, names: &[&str]) -> HierarchyPage {
    page_asked_from("", flag, names)
}

/// [`page_with`], asked for from the state `from`; its own is "s1".
fn page_asked_from(from: &str, flag: Option<&str>, names: &[&str]) -> HierarchyPage {
    let folders: String = names
        .iter()
        .enumerate()
        .map(|(n, name)| format!("<t:Create><t:Folder><t:FolderId Id=\"F{n}\"/><t:ParentFolderId Id=\"Root\"/><t:DisplayName>{name}</t:DisplayName></t:Folder></t:Create>"))
        .collect();
    let flag = flag.map(|flag| format!("<m:IncludesLastFolderInRange>{flag}</m:IncludesLastFolderInRange>")).unwrap_or_default();
    let body = format!(
        "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><m:SyncFolderHierarchyResponse xmlns:m=\"http://schemas.microsoft.com/exchange/services/2006/messages\" xmlns:t=\"http://schemas.microsoft.com/exchange/services/2006/types\"><m:ResponseMessages>\
         <m:SyncFolderHierarchyResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:SyncState>s1</m:SyncState>{flag}<m:Changes>{folders}</m:Changes></m:SyncFolderHierarchyResponseMessage>\
         </m:ResponseMessages></m:SyncFolderHierarchyResponse></s:Body></s:Envelope>"
    );
    SyncFolderHierarchy::new(from).answer(&Reply::parse(body.as_bytes()).unwrap()).unwrap()
}

fn page_of(names: &[&str]) -> HierarchyPage {
    page_with(Some("true"), names)
}

#[test]
fn a_line_break_or_a_tab_in_a_folders_name_parts_its_words() {
    let page = page_of(&["Team\tProjects&#10;2026", " \t ", "Q3  Reports ", "A\u{7f}B", "\u{200b}"]);
    let names: Vec<&str> = page.changed.iter().map(|f| f.name.as_str()).collect();
    // (A name of nothing is no folder, as before.)
    // (Another control character goes, as from Microsoft and JMAP; a name that shows nothing is a
    // folder still.)
    assert_eq!(names, ["Team Projects 2026", "Q3 Reports", "AB", "Folder"]);
    assert_eq!(page.unreadable.len(), 1);
    // Each says the server names it otherwise; one named plainly doesn't (#454).
    assert!(page.changed.iter().all(|f| f.name_cleaned));
    assert!(page_of(&["Team Projects"]).changed.iter().all(|f| !f.name_cleaned));
}

/// `IncludesLastFolderInRange` is an `xs:boolean` (#3001): `0` says more pages follow, as `false`
/// does, and `1` that this page is the last, as `true` does. Its white space collapses, so spaces
/// around either are trimmed; the letter case is ignored, as a leniency.
#[test]
fn the_last_page_flag_is_read_as_an_xs_boolean() {
    for flag in ["false", "0", " 0 ", "FALSE", "\n\tfalse "] {
        assert!(!page_with(Some(flag), &["Plans"]).last, "{flag:?}");
    }
    for flag in ["true", "1", " 1 ", "TRUE"] {
        assert!(page_with(Some(flag), &["Plans"]).last, "{flag:?}");
    }
}

/// A flag with something in it that is neither true nor false isn't taken for the end of the
/// list (#3001): the list is read on, up to its most pages, rather than cut short.
#[test]
fn a_flag_that_says_neither_true_nor_false_is_not_the_last_page() {
    for flag in ["", " ", "yes", "00", "-1"] {
        assert!(!page_with(Some(flag), &["Plans"]).last, "{flag:?}");
    }
}

/// An answer without the flag is taken as the last page, as before. This pins today's reading:
/// whether it should be is what #2589 settles for `IncludesLastItemInRange` in `SyncFolderItems`,
/// and the folder list follows its answer in a change of its own (#3001). For the check before a folder
/// is deleted for good it is no proof of that (#3141): more may follow, unless it brings nothing and has
/// the state it was asked from, "s1". Then no more can be read, but the server still didn't say (#3189).
#[test]
fn an_answer_without_the_flag_is_still_the_last_page() {
    let plans = &["Plans"][..];
    for (from, flag, names, reach) in [
        ("", None, plans, Reach::More),
        ("s1", None, plans, Reach::More),
        ("", None, &[], Reach::More),
        ("s0", None, &[], Reach::More),
        ("s1", None, &[], Reach::Still),
        ("", Some("1"), plans, Reach::End),
        ("s1", Some("true"), &[], Reach::End),
        ("", Some(""), plans, Reach::More),
        ("s1", Some("0"), &[], Reach::More),
    ] {
        let page = page_asked_from(from, flag, names);
        assert_eq!((page.last, page.reach), (!matches!(flag, Some("" | "0")), reach), "{from:?}, {flag:?}, {names:?}");
    }
}

/// In [`Flagged`]'s flags: the answer doesn't have the flag.
pub(crate) const UNSAID: &str = "unsaid";

/// The stand-in, with the last-page flag of its folder list's answers rewritten, as a server that
/// speaks EWS other than Exchange may write it: answer `n` (from 0) of each read from the start (no
/// `SyncState`) says `flags[n]` (nothing for [`UNSAID`]), and every answer after them the last of
/// `flags`, so that each such read is as many pages long.
pub(crate) struct Flagged<'a> {
    stand_in: &'a StandIn,
    flags: &'a [&'a str],
    /// A folder made on the server once the first answer has gone (its name, and the id of the
    /// folder it is made in; `None`: the top of the mailbox): only a later page has it.
    later: Option<(&'a str, Option<&'a str>)>,
    answers: AtomicUsize,
    /// The answer the latest read from the start began with.
    read_from: AtomicUsize,
}

impl<'a> Flagged<'a> {
    pub(crate) fn new(stand_in: &'a StandIn, flags: &'a [&'a str]) -> Self {
        Self { stand_in, flags, later: None, answers: AtomicUsize::new(0), read_from: AtomicUsize::new(0) }
    }

    /// With a folder named `name` made in `parent` (`None`: the top of the mailbox) once the first
    /// answer has gone.
    pub(crate) fn later(self, name: &'a str, parent: Option<&'a str>) -> Self {
        Self { later: Some((name, parent)), ..self }
    }

    /// How many answers to `SyncFolderHierarchy` were given.
    pub(crate) fn answers(&self) -> usize {
        self.answers.load(Ordering::SeqCst)
    }
}

impl HttpExchange for Flagged<'_> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let reply = self.stand_in.exchange(request).await?;
        let body = String::from_utf8_lossy(request.body()).into_owned();
        if !body.contains("<m:SyncFolderHierarchy") {
            return Ok(reply);
        }
        let answer = self.answers.fetch_add(1, Ordering::SeqCst);
        if !body.contains("<m:SyncState") {
            self.read_from.store(answer, Ordering::SeqCst);
        }
        // (An answer that refuses the request, as a state the server doesn't know, is no page.)
        if String::from_utf8_lossy(reply.body()).contains("ResponseClass=\"Error\"") {
            return Ok(reply);
        }
        if let Some((name, parent)) = self.later.filter(|_| answer == 0) {
            let mut s = self.stand_in.state();
            let made = s.add_folder(name);
            if let Some(parent) = parent
                && let Some(f) = s.folders.iter_mut().find(|f| f.id == made)
            {
                f.parent = parent.to_owned();
            }
        }
        let page = answer.saturating_sub(self.read_from.load(Ordering::SeqCst));
        let says = self.flags.get(page).or(self.flags.last()).copied().unwrap_or_default();
        let flag = |says: &str| format!("<m:IncludesLastFolderInRange>{says}</m:IncludesLastFolderInRange>");
        let text = String::from_utf8_lossy(reply.body()).into_owned();
        assert!(text.contains(&flag("true")), "the stand-in's answer has the flag");
        let text = text.replace(&flag("true"), &if says == UNSAID { String::new() } else { flag(says) });
        Ok(HttpResponse::new(reply.status(), text.into_bytes()))
    }
}

/// A run that lists the folders, from the start.
fn run(server: &Flagged) -> EwsMailResult {
    run_from(server, "")
}

/// A run that lists the folders, from the folder list's state `hierarchy` (empty: from the start).
fn run_from<E: HttpExchange>(server: &E, hierarchy: &str) -> EwsMailResult {
    let client = Client::new(URL, Secret::new(AUTHORIZATION)).unwrap();
    let request =
        EwsMailRequest { email: "ada@example.org".into(), url: URL.into(), list_folders: true, hierarchy: hierarchy.into(), ..Default::default() };
    let mut all = EwsMailResult::default();
    block_on(sync_mail(&client, server, &request, &AtomicBool::new(false), &mut |_| true, &mut |piece| all.absorb(piece))).unwrap();
    all
}

/// A stand-in with a message in its Inbox.
fn with_mail() -> StandIn {
    let stand_in = StandIn::new();
    stand_in.state().deliver("inbox", "Plans for May", false);
    stand_in
}

/// A server whose first page of the folder list says `0`, or text that is neither true nor false,
/// has its next page read too, and a folder only that page brings is in the list (#3001); before,
/// the list ended at the first page.
#[test]
fn a_folder_list_whose_first_page_says_0_is_read_to_its_end() {
    for first in ["0", "yes"] {
        let stand_in = with_mail();
        let flags = [first, "1"];
        let server = Flagged::new(&stand_in, &flags).later("Later", None);
        let all = run(&server);
        assert_eq!(server.answers(), 2, "{first:?}: {:?}", all.errors);
        let deltas = all.folders.unwrap();
        assert!(deltas.afresh, "{first:?}: {deltas:?}");
        let names: Vec<&str> = deltas.changed.iter().map(|f| f.name.as_str()).collect();
        assert!(names.contains(&"Inbox") && names.contains(&"Later"), "{first:?}: {names:?}");
        // And the Inbox's mail is read.
        assert!(!all.pages.is_empty(), "{first:?}");
    }
}

/// A folder list read afresh that isn't whole doesn't say that the server lacks what it leaves out: its
/// class is `Warning`, or its reader passes over something in one of its pages. Nor does one with more
/// folders that aren't mail folders than are held to see where they lie. Nothing here is removed for not
/// being in it (CodeRabbit on #3241): the folders it left out went, with their mail. The rest is as after a
/// whole one: its state is kept, so the next run goes on from there, and the list isn't read afresh for that.
#[test]
fn a_folder_list_read_afresh_that_isnt_whole_removes_nothing() {
    let calendars = |many| format!("<m:Changes>{}", "<t:Create><t:CalendarFolder/></t:Create>".repeat(many));
    let most = mailcraft_model::sync::MAX_LISTED_FOLDERS;
    let cases = [
        ("whole", "", "", true),
        // (The stand-in has a few of its own.)
        ("nearly as many calendars as are held", "<m:Changes>", &calendars(most - 100), true),
        ("one more than are held", "<m:Changes>", &calendars(most + 1), false),
        ("a warning", SUCCESS, WARNING, false),
        ("a kind of change it doesn't know", "<m:Changes>", "<m:Changes><t:Restore/>", false),
        ("a change with nothing in it", "<m:Changes>", "<m:Changes><t:Create/>", false),
        ("a change of another namespace's", "<m:Changes>", "<m:Changes><t:Create><o:Folder xmlns:o=\"urn:example:other\"/></t:Create>", false),
    ];
    for (case, from, to, whole) in cases {
        for of_page in [0, 1] {
            for (server, archive, made) in on_each_server(standin_in) {
                let case = format!("{server}, {case}, page {of_page}");
                let list = Flagged::new(&made.0, &["false", "true"]);
                // (Each read from the start, and the delta after it, is of two pages.)
                let page = std::cell::Cell::new(0);
                let says = |text: &str| if page.replace(page.get() + 1) % 2 == of_page { text.replacen(from, to, 1) } else { text.to_owned() };
                let server = Rewritten(&list, "SyncFolderHierarchy", &says);
                let read = |hierarchy: &str| {
                    let result = run_of(&server, &EwsMailRequest { archive, list_folders: true, hierarchy: hierarchy.into(), ..request(Vec::new()) });
                    assert!(!result.hierarchy.is_empty(), "{case}: {:?}", result.errors);
                    let folders = result.folders.unwrap();
                    // (What it has is taken in, whole or not.)
                    assert!(!folders.afresh || folders.changed.iter().any(|f| f.id == made.1), "{case}");
                    ((folders.afresh, folders.unreadable_anywhere), result.hierarchy)
                };
                // From the start, and for a state the server no longer knows.
                assert_eq!(read("").0, (true, !whole), "{case}");
                let (lost, state) = read("S9|h|1");
                assert_eq!(lost, (true, !whole), "{case}, for a lost state");
                assert_eq!(list.answers(), 5, "{case}");
                // The next goes on from there, and a delta removes nothing for not being in it anyway.
                assert_eq!(read(&state).0, (false, false), "{case}, the next");
            }
        }
    }
}

/// What a list says of a folder made or changed: one of the element `kind`, with the id `id`, in `place`.
fn made(kind: &str, id: &str, place: &str) -> String {
    format!(
        "<t:Create><t:{kind}><t:FolderId Id=\"{id}\"/><t:ParentFolderId Id=\"{place}\"/><t:DisplayName>Plans</t:DisplayName></t:{kind}></t:Create>"
    )
}

/// A folder list read afresh says which folders it has only as the place of another, a mail folder or not, or as
/// a mail folder that can't be read: the server has those, so they aren't removed here for not being in it
/// (CodeRabbit on #3241; `ews_mail_tests.rs` in the engine). One that the list has as no mail folder isn't left
/// out. An ordinary list has none, and a delta says none.
#[test]
fn a_folder_list_read_afresh_says_which_folders_it_names_and_doesnt_have() {
    use crate::standin::{error_message, response};
    let (mail, calendar) = (|id: &str, place: &str| made("Folder", id, place), |id: &str, place: &str| made("CalendarFolder", id, place));
    let unnamed = |id: &str, place: &str| mail(id, place).replace("Plans", "");
    let lost = response("SyncFolderHierarchy", &error_message("SyncFolderHierarchy", "ErrorInvalidSyncStateData"));
    // What the first page has more, and the second: that, or another answer.
    let cases: [(&str, String, String, &[&str]); 12] = [
        ("an ordinary list", String::new(), String::new(), &[]),
        ("a mail folder in it", mail("A", "P"), String::new(), &["P"]),
        ("a mail folder in it that can't be read", unnamed("A", "P"), String::new(), &["A", "P"]),
        ("a mail folder in it, and it can't be read", mail("A", "P"), unnamed("P", "Q"), &["P", "Q"]),
        ("a calendar in it", String::new(), calendar("C", "P"), &["P"]),
        ("some with no id, in two", calendar("", "Q") + &calendar("", "P") + &calendar("", "P"), String::new(), &["P", "Q"]),
        ("one in the other, both left out but one", mail("A", "P") + &mail("B", "A"), String::new(), &["P"]),
        ("it comes later", mail("A", "P"), mail("P", "A"), &[]),
        ("it isn't a mail folder", mail("A", "P") + &calendar("P", "A"), String::new(), &[]),
        ("the one in it is moved", mail("A", "P"), mail("Q", "A") + &mail("A", "Q"), &[]),
        (
            "those in it are deleted",
            mail("A", "P") + &calendar("C", "P"),
            ["A", "C"].map(|id| format!("<t:Delete><t:FolderId Id=\"{id}\"/></t:Delete>")).concat(),
            &[],
        ),
        ("the state is lost on the way", mail("A", "P"), lost, &[]),
    ];
    for (case, first, second, named_only) in cases {
        for (server, archive, made) in on_each_server(standin_in) {
            let list = Flagged::new(&made.0, &["false", "true"]);
            let page = std::cell::Cell::new(0);
            let says = |text: &str| match page.replace(page.get() + 1) {
                0 => text.replacen("<m:Changes>", &format!("<m:Changes>{first}"), 1),
                1 if second.contains("Envelope") => second.clone(),
                1 => text.replacen("<m:Changes>", &format!("<m:Changes>{second}"), 1),
                _ => text.to_owned(),
            };
            let server_says = Rewritten(&list, "SyncFolderHierarchy", &says);
            let read = |hierarchy: &str| {
                let request = EwsMailRequest { archive, list_folders: true, hierarchy: hierarchy.into(), ..request(Vec::new()) };
                let result = run_of(&server_says, &request);
                (result.folders.unwrap(), result.hierarchy)
            };
            let (folders, state) = read("");
            assert!(folders.afresh && !folders.changed.is_empty() && !folders.unreadable_anywhere, "{server}, {case}: {folders:?}");
            assert_eq!(folders.named_only, named_only, "{server}, {case}");
            page.set(0);
            let (folders, _) = read(&state);
            assert!(!folders.afresh && folders.named_only.is_empty(), "{server}, {case}, the next: {folders:?}");
        }
    }
}

/// Of a folder that a list read afresh names again, as moved, deleted, back again or of another kind, the last
/// counts, on one page as on two, and in a list that isn't whole too (CodeRabbit on #3241). One that was a mail
/// folder and then a calendar counted as in its first place when one page had both, and one that was deleted
/// and then back went here. (Of two in `changed` the engine takes the last; `ews_mail_tests.rs`.) One that can't
/// be read the second time stays as it was read, so the folder that it was read in is named too: that one went
/// here, with its mail. A delta gives all as it came.
#[test]
fn of_a_folder_that_a_list_read_afresh_names_again_the_last_counts() {
    let (mail, calendar) = (|place: &str| made("Folder", "A", place), |place: &str| made("CalendarFolder", "A", place));
    let unnamed = |place: &str| mail(place).replace("Plans", "");
    let gone = || "<t:Delete><t:FolderId Id=\"A\"/></t:Delete>".to_owned();
    // What the list says of it, one after the other; then where it is as a mail folder, whether it is deleted, and
    // which folder is named only.
    let cases: [(Vec<String>, Option<&str>, bool, &[&str]); 10] = [
        (vec![mail("P"), mail("Q")], Some("Q"), false, &["Q"]),
        (vec![mail("P"), calendar("Q")], None, false, &["Q"]),
        (vec![calendar("P"), mail("Q")], Some("Q"), false, &["Q"]),
        (vec![mail("P"), unnamed("Q")], Some("P"), false, &["P", "Q"]),
        (vec![mail("P"), gone(), unnamed("Q")], Some("P"), false, &["P", "Q"]),
        (vec![mail("P"), gone()], None, true, &[]),
        (vec![gone(), mail("P")], Some("P"), false, &["P"]),
        (vec![gone(), calendar("P")], None, false, &["P"]),
        (vec![calendar("P"), gone()], None, true, &[]),
        (vec![mail("P"), gone(), mail("Q")], Some("Q"), false, &["Q"]),
    ];
    for (n, (entries, place, deleted, named_only)) in cases.iter().enumerate() {
        for (on_the_first, whole) in (0..=entries.len()).flat_map(|n| [(n, true), (n, false)]) {
            for (server, archive, made) in on_each_server(standin_in) {
                let case = format!("{server}, case {n}, {on_the_first} on the first page, whole {whole}");
                let list = Flagged::new(&made.0, &["false", "true"]);
                let (page, parted) = (std::cell::Cell::new(0), std::cell::Cell::new(on_the_first));
                let says = |text: &str| {
                    let first = page.replace(page.get() + 1) == 0;
                    let brings = if first { &entries[..parted.get()] } else { &entries[parted.get()..] };
                    let text = text.replacen("<m:Changes>", &format!("<m:Changes>{}", brings.concat()), 1);
                    if first && !whole { text.replacen(SUCCESS, WARNING, 1) } else { text }
                };
                let server_says = Rewritten(&list, "SyncFolderHierarchy", &says);
                let read = |hierarchy: &str| {
                    page.set(0);
                    let request = EwsMailRequest { archive, list_folders: true, hierarchy: hierarchy.into(), ..request(Vec::new()) };
                    let result = run_of(&server_says, &request);
                    (result.folders.unwrap(), result.hierarchy)
                };
                let (folders, state) = read("");
                assert_eq!((folders.afresh, folders.unreadable_anywhere), (true, !whole), "{case}");
                assert_eq!(folders.changed.iter().rfind(|f| f.id == "A").map(|f| f.parent.as_str()), *place, "{case}");
                assert_eq!(folders.deleted.contains(&"A".to_owned()), *deleted, "{case}");
                // (Nothing is removed for missing in a list that isn't whole, so what it names only doesn't matter.)
                assert!(!whole || folders.named_only == *named_only, "{case}: {:?}", folders.named_only);
                assert!(folders.changed.len() > 1, "{case}: the others");
                // (The delta is one page.)
                parted.set(entries.len());
                let (folders, _) = read(&state);
                let count = |what: &str| entries.iter().filter(|e| e.contains(what)).count();
                let read = count("<t:Folder>") - count("<t:DisplayName></t:DisplayName>");
                let of_it = (folders.changed.iter().filter(|f| f.id == "A").count(), folders.deleted.iter().filter(|id| *id == "A").count());
                assert_eq!((folders.afresh, of_it), (false, (read, count("<t:Delete>"))), "{case}, the next");
            }
        }
    }
}

/// A list read afresh that names more folders that it doesn't have than the engine takes says that any may be
/// missing, not which: else the engine would refuse the whole list, run after run (CodeRabbit on #3241).
#[test]
fn a_folder_list_that_names_more_folders_than_are_taken_in_is_still_taken_in() {
    let most = mailcraft_model::sync::MAX_LISTED_FOLDERS;
    for (names, whole) in [(most, true), (most + 1, false)] {
        let stand_in = with_mail();
        let list = Flagged::new(&stand_in, &["true"]);
        // (Half of them are of mail folders: more of the others than are held would say it too.)
        let more: String =
            (0..names).map(|n| made(if n % 2 == 0 { "Folder" } else { "CalendarFolder" }, &format!("F{n}"), &format!("P{n}"))).collect();
        let says = |text: &str| text.replacen("<m:Changes>", &format!("<m:Changes>{more}"), 1);
        let result = run_of(&Rewritten(&list, "SyncFolderHierarchy", &says), &EwsMailRequest { list_folders: true, ..request(Vec::new()) });
        assert_eq!(result.check(), Ok(()), "{names}");
        let folders = result.folders.unwrap();
        assert_eq!((folders.named_only.len(), folders.unreadable_anywhere), (if whole { names } else { 0 }, !whole), "{names}");
    }
}

/// A server that says `0` on every page is asked for at most `MAX_HIERARCHY_PAGES` of them: then
/// the run says it couldn't read the folders, takes no list in, and reads no folder's mail, the
/// Inbox's included, as for any folder list that goes on for ever (#3001).
#[test]
fn a_folder_list_that_always_says_0_stops_at_the_most_pages_read() {
    let stand_in = with_mail();
    let server = Flagged::new(&stand_in, &["0"]);
    let all = run(&server);
    assert_eq!(server.answers(), crate::run::MAX_HIERARCHY_PAGES);
    assert!(all.folders.is_none() && all.hierarchy.is_empty() && !all.whole);
    assert!(all.pages.is_empty(), "{:?}", all.pages);
    assert!(all.errors.iter().any(|line| line == "Couldn't read the folders from the server"), "{:?}", all.errors);
}

/// A folder list whose state the server no longer knows is read afresh as far as any read from
/// the start: the answer that refused the state is not one of its pages (CodeRabbit on #3142).
/// Before, the two shared `MAX_HIERARCHY_PAGES`, so a list of that many pages wasn't read.
#[test]
fn a_folder_list_read_afresh_for_a_lost_state_reads_the_most_pages() {
    let stand_in = with_mail();
    let mut flags = vec!["false"; crate::run::MAX_HIERARCHY_PAGES - 1];
    flags.push("true");
    let server = Flagged::new(&stand_in, &flags);
    // (A state of another epoch: the stand-in doesn't know it.)
    let all = run_from(&server, "S9|h|1");
    assert_eq!(server.answers(), crate::run::MAX_HIERARCHY_PAGES + 1, "{:?}", all.errors);
    let deltas = all.folders.unwrap();
    assert!(deltas.afresh && deltas.changed.iter().any(|f| f.name == "Inbox"), "{deltas:?}");
    assert!(all.errors.is_empty() && !all.pages.is_empty(), "{:?}", all.errors);
}

/// A server whose folder list never ends, each page full of folders, is read no further than what
/// can be taken in (`MAX_LISTED_FOLDERS`): what it sends isn't held page after page, up to the most
/// pages. What came is a list in part (#3144): a folder it names again is one folder, and nothing is
/// gone for not being in it.
#[test]
fn a_folder_list_longer_than_is_taken_in_is_read_no_further() {
    let stand_in = with_mail();
    for n in 0..2_600 {
        stand_in.state().add_folder(&format!("Folder {n}"));
    }
    let server = Flagged::new(&stand_in, &["false"]);
    let all = run_from(&StartsOver(&server), "");
    assert_eq!(server.answers(), mailcraft_model::sync::MAX_LISTED_FOLDERS / 2_600 + 1);
    let list = all.folders.unwrap();
    assert!(!list.afresh && all.hierarchy.is_empty() && !all.whole);
    let ids: std::collections::HashSet<&str> = list.changed.iter().map(|f| f.id.as_str()).collect();
    assert!(ids.len() == list.changed.len() && ids.len() > 2_600, "{}", ids.len());
    assert!(all.errors.iter().any(|line| line.contains("more folders than MailCraft lists")), "{:?}", all.errors);
}
