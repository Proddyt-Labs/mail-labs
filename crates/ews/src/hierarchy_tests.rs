// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An Exchange server's folder list as `SyncFolderHierarchy` answers it: the name of a folder as
//! its hierarchy says it (#454), where a line break or a tab parts words, as in every name coming
//! in; the flag that says a page is the last (#3001); and how far a read afresh of it reads
//! (#3087).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use mailcraft_model::sync::{EwsMailRequest, EwsMailResult};

use super::*;
use crate::http::{HttpExchange, HttpRequest, HttpResponse, TransportError};
use crate::items_tests::StartsOver;
use crate::standin::{AUTHORIZATION, StandIn, block_on};
use crate::{Client, Secret, sync_mail};

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";

/// An answer with a folder of each name, whose `IncludesLastFolderInRange` says `flag` (`None`:
/// the answer has no such element).
fn page_with(flag: Option<&str>, names: &[&str]) -> HierarchyPage {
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
    SyncFolderHierarchy::new("").answer(&Reply::parse(body.as_bytes()).unwrap()).unwrap()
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
/// and the folder list follows its answer in a change of its own (#3001). One that brings a folder
/// says that it didn't say, for the check before a folder is deleted for good (#3141).
#[test]
fn an_answer_without_the_flag_is_still_the_last_page() {
    for (flag, names, unsaid) in [(None, &["Plans"][..], true), (None, &[], false), (Some("1"), &["Plans"], false), (Some(""), &["Plans"], false)] {
        let page = page_with(flag, names);
        assert_eq!((page.last, page.unsaid), (flag != Some(""), unsaid), "{flag:?}, {names:?}");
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
/// pages, to be refused then.
#[test]
fn a_folder_list_longer_than_is_taken_in_is_read_no_further() {
    let stand_in = with_mail();
    for n in 0..2_600 {
        stand_in.state().add_folder(&format!("Folder {n}"));
    }
    let server = Flagged::new(&stand_in, &["false"]);
    let all = run_from(&StartsOver(&server), "");
    assert_eq!(server.answers(), mailcraft_model::sync::MAX_LISTED_FOLDERS / 2_600 + 1);
    assert!(all.folders.is_none() && all.hierarchy.is_empty() && !all.whole && all.pages.is_empty());
    assert!(all.errors.iter().any(|line| line == "Couldn't read the folders from the server"), "{:?}", all.errors);
}
