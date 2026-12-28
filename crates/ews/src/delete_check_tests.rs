// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A folder deleted for good here is deleted on the Exchange server only when the server holds
//! nothing in it or under it that the owner wasn't shown (AU3-H7), in the mailbox and in its
//! online archive (#3141), against the strict stand-in. Every name and id is invented.

use std::future::Future;
use std::sync::atomic::AtomicBool;

use mailcraft_model::sync::{ChangeOutcome, EwsMailRequest, EwsMailResult, FolderChange, GraphFolder, Shown};

use crate::hierarchy::hierarchy_tests::{Flagged, UNSAID};
use crate::items_tests::{ItemFlags, StartsOver};
use crate::standin::{AUTHORIZATION, StandIn, State, block_on};
use crate::*;

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";

fn client() -> Client {
    Client::new(URL, Secret::new(AUTHORIZATION)).unwrap()
}

pub(crate) fn request(changes: Vec<FolderChange>) -> EwsMailRequest {
    EwsMailRequest { email: "ada@example.org".into(), url: URL.into(), inbox_pass: false, changes, ..Default::default() }
}

fn run_with<E: HttpExchange>(exchange: &E, changes: Vec<FolderChange>) -> EwsMailResult {
    run_of(exchange, &request(changes))
}

pub(crate) fn run_of<E: HttpExchange>(exchange: &E, request: &EwsMailRequest) -> EwsMailResult {
    run_waiting(exchange, request, &mut |_| true)
}

/// [`run_of`], where `wait` is what a busy server's wait is.
pub(crate) fn run_waiting<E: HttpExchange>(exchange: &E, request: &EwsMailRequest, wait: &mut dyn FnMut(u32) -> bool) -> EwsMailResult {
    let mut all = EwsMailResult::default();
    block_on(sync_mail(&client(), exchange, request, &AtomicBool::new(false), wait, &mut |piece| all.absorb(piece))).unwrap();
    all
}

/// A stand-in with "Old projects" and "2025" in it: the ids of those two folders, and of the messages
/// in them that the owner is shown.
pub(crate) type Made = (StandIn, String, String, Vec<String>);

/// A stand-in with "Old projects" in Deleted Items, a subfolder "2025" in it, and two messages in
/// each; the ids of the two folders and of the four messages.
fn standin() -> Made {
    let standin = StandIn::new();
    let mut s = standin.state();
    let deleted = s.folder_id("deleteditems").unwrap();
    let top = s.add_folder("Old projects");
    let sub = s.add_folder("2025");
    for (id, parent) in [(&top, &deleted), (&sub, &top)] {
        if let Some(f) = s.folders.iter_mut().find(|f| f.id == *id) {
            f.parent = parent.clone();
        }
    }
    let messages = (0..4).map(|n| s.deliver(if n < 2 { &top } else { &sub }, &format!("Plan {n}"), true)).collect();
    drop(s);
    (standin, top, sub, messages)
}

/// [`standin`], whose mailbox has an online archive too, with the folders in the Deleted Items of
/// that when `archive`, and else in the mailbox's.
pub(crate) fn standin_in(archive: bool) -> Made {
    let made = standin();
    let mut s = made.0.state();
    s.add_archive(true);
    let deleted = s.folder_id(if archive { "archivedeleteditems" } else { "deleteditems" }).unwrap();
    put(&mut s, &made.1, &deleted);
    drop(s);
    made
}

/// What `make` makes for the mailbox and for the online archive, on each kind of server whose lists the
/// check reads (#3189): the case in words, whether it is of the archive, and what was made. (Zimbra
/// answers in Exchange 2010's version. That the newer version is refused first is left out here, as
/// the tests count requests: `zimbra_tests.rs` has it.)
pub(crate) fn on_each_server(make: impl Fn(bool) -> Made) -> Vec<(String, bool, Made)> {
    let servers = [("a newer server", false, false), ("Exchange 2010", true, false), ("Zimbra", true, true)];
    let cases = servers.into_iter().flat_map(|server| [(server, false), (server, true)]);
    let on = |((name, exchange2010, zimbra_ids), archive): ((&str, bool, bool), bool)| {
        let made = make(archive);
        let mut s = made.0.state();
        (s.exchange2010, s.takes_any_version, s.zimbra_ids) = (exchange2010, exchange2010, zimbra_ids);
        drop(s);
        (format!("{name}, archive {archive}"), archive, made)
    };
    cases.map(on).collect()
}

/// Puts the folder `id` in the folder `parent`.
pub(crate) fn put(s: &mut State, id: &str, parent: &str) {
    s.folders.iter_mut().filter(|f| f.id == id).for_each(|f| f.parent = parent.to_owned());
}

/// Makes a folder of the class `class` in the folder `parent`; its id.
pub(crate) fn add(s: &mut State, name: &str, class: &str, parent: &str) -> String {
    let id = s.add_folder(name);
    put(s, &id, parent);
    s.folders.iter_mut().filter(|f| f.id == id).for_each(|f| f.class = class.to_owned());
    id
}

pub(crate) fn delete(top: &str, folders: &[&String], messages: &[String]) -> FolderChange {
    let shown = Shown::of("Old projects", folders.iter().map(|f| f.as_str()), messages.iter().map(String::as_str));
    FolderChange::Delete { id: top.to_owned(), shown }
}

pub(crate) fn still_there(standin: &StandIn, id: &str) -> bool {
    standin.state().folders.iter().any(|f| f.id == id)
}

#[test]
fn a_folder_as_it_was_shown_is_deleted() {
    let (standin, top, sub, messages) = standin();
    let result = run_with(&standin, vec![delete(&top, &[&top, &sub], &messages)]);
    assert!(matches!(result.changes[0].outcome, ChangeOutcome::Done { .. }), "{:?}", result.changes);
    assert!(!result.reread_folders, "nothing is left of it to list");
    assert_eq!(standin.state().deletes, ["SoftDelete"]);
    assert!(!still_there(&standin, &top));
}

#[test]
fn mail_that_arrived_since_keeps_the_folder_and_says_how_much() {
    let (standin, top, sub, messages) = standin();
    standin.state().deliver(&top, "Arrived since", false);
    standin.state().deliver(&sub, "Arrived since too", false);
    let result = run_with(&standin, vec![delete(&top, &[&top, &sub], &messages)]);
    assert_eq!(result.changes[0].outcome, ChangeOutcome::NotShown { items: 2 }, "{:?}", result.changes);
    assert!(standin.state().deletes.is_empty(), "nothing was deleted");
    assert!(still_there(&standin, &top) && still_there(&standin, &sub));
    // The folder list is read afresh, so that the folder comes back.
    assert!(result.folders.as_ref().is_some_and(|f| f.afresh && f.changed.iter().any(|f| f.id == top)));
}

#[test]
fn a_folder_made_elsewhere_under_it_keeps_it() {
    let (standin, top, sub, messages) = standin();
    {
        let mut s = standin.state();
        let made = s.add_folder("Made on the phone");
        if let Some(f) = s.folders.iter_mut().find(|f| f.id == made) {
            f.parent = sub.clone();
        }
    }
    let result = run_with(&standin, vec![delete(&top, &[&top, &sub], &messages)]);
    assert_eq!(result.changes[0].outcome, ChangeOutcome::NotShown { items: 1 }, "{:?}", result.changes);
    assert!(standin.state().deletes.is_empty());
    assert!(still_there(&standin, &top));
}

#[test]
fn a_folder_under_it_the_list_cant_read_keeps_it() {
    let (standin, top, sub, messages) = standin();
    {
        // A folder of mail with no name to read, made elsewhere under the subfolder.
        let mut s = standin.state();
        let made = s.add_folder("   ");
        if let Some(f) = s.folders.iter_mut().find(|f| f.id == made) {
            f.parent = sub.clone();
        }
    }
    let result = run_with(&standin, vec![delete(&top, &[&top, &sub], &messages)]);
    assert!(matches!(&result.changes[0].outcome, ChangeOutcome::Refused { why } if why.contains("check")), "{:?}", result.changes);
    assert!(standin.state().deletes.is_empty());
    assert!(still_there(&standin, &top));
}

#[test]
fn a_deletion_from_before_that_says_nothing_shown_goes_only_for_an_empty_folder() {
    let (standin, top, _, _) = standin();
    let result = run_with(&standin, vec![FolderChange::Delete { id: top.clone(), shown: Shown::default() }]);
    assert_eq!(result.changes[0].outcome, ChangeOutcome::NotShown { items: 5 }, "{:?}", result.changes);
    assert!(standin.state().deletes.is_empty());
}

/// Answers every request of the operation with a fault: the check can't be made.
struct Failing<'a>(&'a StandIn, &'a str);

impl HttpExchange for Failing<'_> {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        let body = String::from_utf8_lossy(request.body()).into_owned();
        let done = block_on(self.0.exchange(request)).unwrap();
        let fail = body.contains(&format!("<m:{}", self.1));
        std::future::ready(if fail { Ok(HttpResponse::new(500, b"<oops/>".to_vec())) } else { done })
    }
}

#[test]
fn a_check_that_fails_deletes_nothing() {
    for archive in [false, true] {
        for op in ["SyncFolderHierarchy", "SyncFolderItems"] {
            let (standin, top, sub, messages) = standin_in(archive);
            let changes = vec![delete(&top, &[&top, &sub], &messages)];
            let result = run_of(&Failing(&standin, op), &EwsMailRequest { archive, ..request(changes) });
            let outcome = &result.changes[0].outcome;
            assert!(matches!(outcome, ChangeOutcome::Refused { why } if why.contains("check")), "archive {archive}, {op}: {outcome:?}");
            assert!(standin.state().deletes.is_empty(), "archive {archive}, {op}");
            assert!(still_there(&standin, &top), "archive {archive}, {op}");
        }
    }
}

/// A server that can't be reached.
struct Away;

impl HttpExchange for Away {
    fn exchange(&self, _: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        std::future::ready(Err(TransportError::Unreachable))
    }
}

#[test]
fn a_server_that_cant_be_reached_takes_nothing_for_done() {
    let (_, top, sub, messages) = standin();
    let result = run_with(&Away, vec![delete(&top, &[&top, &sub], &messages)]);
    assert!(result.changes.is_empty(), "the deletion waits: {:?}", result.changes);
}

#[test]
fn a_folder_already_gone_on_the_server_is_gone() {
    let (standin, top, sub, messages) = standin();
    standin.state().delete_folder(&top);
    standin.state().deletes.clear();
    let result = run_with(&standin, vec![delete(&top, &[&top, &sub], &messages)]);
    assert_eq!(result.changes[0].outcome, ChangeOutcome::Gone, "{:?}", result.changes);
    assert!(standin.state().deletes.is_empty());
}

/// A server whose answer to a page of more than one change is too heavy to read (#964's kind).
pub(crate) struct Heavy<'a>(pub(crate) &'a StandIn);

impl HttpExchange for Heavy<'_> {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        let body = String::from_utf8_lossy(request.body());
        if body.contains("SyncFolderItems") && !body.contains("<m:MaxChangesReturned>1</m:MaxChangesReturned>") {
            return std::future::ready(Err(TransportError::BodyTooLarge));
        }
        std::future::ready(block_on(self.0.exchange(request)).unwrap())
    }
}

/// The check reads a folder whose pages are too heavy in smaller ones, as a run does, rather
/// than refusing the deletion every run (#2417).
#[test]
fn a_folder_whose_pages_are_too_heavy_is_checked_in_smaller_ones() {
    let (standin, top, sub, messages) = standin();
    let result = run_with(&Heavy(&standin), vec![delete(&top, &[&top, &sub], &messages)]);
    assert!(matches!(result.changes[0].outcome, ChangeOutcome::Done { .. }), "{:?}", result.changes);
    assert!(!still_there(&standin, &top));
    // And mail that arrived since still keeps it.
    let (standin, top, sub, messages) = self::standin();
    let result = run_with(&Heavy(&standin), vec![delete(&top, &[&top, &sub], &messages[..3])]);
    assert!(!matches!(result.changes[0].outcome, ChangeOutcome::Done { .. }), "{:?}", result.changes);
    assert!(still_there(&standin, &top));
}

/// The check reads the folder list on past a page that says `0`, or text that is neither true nor
/// false (#3001), so a folder made elsewhere under the one to delete, which only the next page
/// has, keeps it. Before, the list ended at that page, the folder went unseen, and the deletion
/// took it on the server. In the online archive too, whose every page is asked of the archive's
/// list (#3141). And past a page that doesn't say the flag at all: a run's read takes that one for
/// the last, but it is no proof that the whole list was seen.
#[test]
fn a_folder_under_it_that_only_the_lists_next_page_has_keeps_it() {
    for (archive, first) in [false, true].into_iter().flat_map(|archive| ["0", "yes", UNSAID].map(|first| (archive, first))) {
        let case = format!("archive {archive}, {first:?}");
        let (standin, top, sub, messages) = standin_in(archive);
        let flags = [first, "1"];
        let server = Flagged::new(&standin, &flags).later("Made on the phone", Some(&sub));
        let changes = vec![delete(&top, &[&top, &sub], &messages)];
        let result = run_of(&server, &EwsMailRequest { archive, ..request(changes) });
        assert_eq!(result.changes[0].outcome, ChangeOutcome::NotShown { items: 1 }, "{case}: {:?}", result.changes);
        assert!(standin.state().deletes.is_empty(), "{case}: nothing was deleted");
        let made = standin.state().folders.iter().find(|f| f.name == "Made on the phone").map(|f| f.id.clone()).unwrap();
        assert!(still_there(&standin, &top) && still_there(&standin, &made), "{case}");
        // The folder list is read afresh, and has it.
        assert!(result.folders.as_ref().is_some_and(|f| f.afresh && f.changed.iter().any(|f| f.id == made)), "{case}: {:?}", result.folders);
    }
}

/// A server whose folder list says `0` on every page is asked for at most `MAX_HIERARCHY_PAGES` of
/// them by the check: then the check is no check, and the folder stays on the server (#3001). The
/// folder list read afresh after it stops there too, and no list is taken in.
#[test]
fn a_folder_list_that_always_says_0_keeps_the_folder() {
    let (standin, top, sub, messages) = standin();
    let server = Flagged::new(&standin, &["0"]);
    let result = run_with(&server, vec![delete(&top, &[&top, &sub], &messages)]);
    assert!(matches!(&result.changes[0].outcome, ChangeOutcome::Refused { why } if why.contains("check")), "{:?}", result.changes);
    assert!(standin.state().deletes.is_empty());
    assert!(still_there(&standin, &top) && still_there(&standin, &sub));
    assert_eq!(server.answers(), 2 * crate::run::MAX_HIERARCHY_PAGES);
    assert!(result.folders.is_none());
    assert!(result.errors.iter().any(|line| line == "Couldn't read the folders from the server"), "{:?}", result.errors);
}

/// A folder the check keeps on the server comes back in the folder list the same run reads afresh,
/// however many pages that list takes, as long as the check could read them all (#3087): both
/// follow it up to `MAX_HIERARCHY_PAGES`. Before, the check read up to 50 pages and the run up to
/// 20, so on a list of 26 whose second page had a folder under the one to delete, the folder was
/// kept and said to come back, and the run couldn't read the list: it didn't come back, and with
/// the list's state let go, no later full run read any folder's mail. (A run that only goes up
/// takes no list in: the folder comes back in the next run that reads the folder list.)
#[test]
fn a_folder_kept_on_a_long_folder_list_comes_back_in_the_same_run() {
    for more in ["false", "0"] {
        for pages in [26, crate::run::MAX_HIERARCHY_PAGES] {
            let case = format!("{more:?}, {pages} pages");
            let (standin, top, sub, messages) = standin();
            let flags: Vec<&str> = std::iter::repeat_n(more, pages - 1).chain(["1"]).collect();
            let server = Flagged::new(&standin, &flags).later("Made on the phone", Some(&sub));
            let result = run_with(&server, vec![delete(&top, &[&top, &sub], &messages)]);
            assert_eq!(result.changes[0].outcome, ChangeOutcome::NotShown { items: 1 }, "{case}: {:?}", result.changes);
            assert!(standin.state().deletes.is_empty(), "{case}: nothing was deleted");
            let made = standin.state().folders.iter().find(|f| f.name == "Made on the phone").map(|f| f.id.clone()).unwrap();
            let listed = |id: &String| result.folders.as_ref().is_some_and(|f| f.afresh && f.changed.iter().any(|f| f.id == *id));
            assert!(listed(&top) && listed(&sub) && listed(&made), "{case}: {:?}, {:?}", result.errors, result.folders);
            assert!(!result.errors.iter().any(|line| line == "Couldn't read the folders from the server"), "{case}: {:?}", result.errors);
            // The check read the list to its end, and so did the run.
            assert_eq!(server.answers(), 2 * pages, "{case}");
        }
    }
}

/// Another program moved a folder out of the one deleted here before the run: it comes back with the
/// folder in it, which a list that goes on from where it was wouldn't name.
#[test]
fn a_folder_moved_out_of_it_comes_back_with_what_lies_in_it() {
    for (gone, push_only) in [(false, false), (false, true), (true, false), (true, true)] {
        let (standin, top, sub, messages) = standin();
        let under = standin.state().add_folder("Under it");
        put(&mut standin.state(), &under, &sub);
        let first = run_of(&standin, &EwsMailRequest { list_folders: true, ..request(Vec::new()) });
        assert!(!first.hierarchy.is_empty());
        let inbox = standin.state().folder_id("inbox").unwrap();
        put(&mut standin.state(), &sub, &inbox);
        if gone {
            assert!(standin.state().delete_folder(&top));
        }
        let changes = vec![delete(&top, &[&top, &sub, &under], &messages)];
        if push_only {
            // (It reads nothing: the answer says that the next is to.)
            assert!(run_of(&standin, &EwsMailRequest { push_only, ..request(changes) }).reread_folders, "{gone}");
            continue;
        }
        let result = run_of(&standin, &EwsMailRequest { list_folders: true, hierarchy: first.hierarchy, ..request(changes) });
        assert!(!still_there(&standin, &top) && still_there(&standin, &under));
        let folders = result.folders.unwrap();
        assert!(folders.afresh && folders.changed.iter().any(|f| f.id == under), "{gone}: {folders:?}");
    }
}

/// What happens on the server between the deletion here and the run: to the folder and to the one
/// under it, by their ids.
type Since = fn(&mut State, &str, &str);

/// Deletes the folder for good after each of `cases`, in the mailbox and in its online archive, in
/// a run that reads and in one that only goes up, and holds each to its outcome: deleted when it
/// is `Done`; kept when the check keeps it, and back in the folder list the same run reads afresh
/// when it reads; and every folder list asked for the store's own.
fn in_each_store(cases: &[(&str, Since, ChangeOutcome)]) {
    let mut wrong = Vec::new();
    for (root, archive) in [("msgfolderroot", false), ("archivemsgfolderroot", true)] {
        for push_only in [false, true] {
            for (case, since, outcome) in cases {
                let (standin, top, sub, messages) = standin_in(archive);
                since(&mut standin.state(), &top, &sub);
                let changes = vec![delete(&top, &[&top, &sub], &messages)];
                let result = run_of(&standin, &EwsMailRequest { archive, push_only, ..request(changes) });
                // The tops of the folder lists asked for: the check's, and the read afresh of a run
                // that reads, which has a folder that was kept.
                let kept = matches!(outcome, ChangeOutcome::NotShown { .. } | ChangeOutcome::Refused { .. });
                let back = kept && !push_only;
                let state = standin.state();
                let lists = state.requests.iter().filter(|r| r.operation == "SyncFolderHierarchy");
                let of_its_own = lists.map(|r| r.body.contains(&format!("Id=\"{root}\""))).collect::<Vec<_>>();
                let is_back = result.folders.as_ref().is_some_and(|f| f.afresh && f.changed.iter().any(|f| f.id == top));
                let got = (&result.changes[0].outcome, state.deletes.len(), state.folders.iter().any(|f| f.id == top), of_its_own, is_back);
                let want = (outcome, usize::from(matches!(outcome, ChangeOutcome::Done { .. })), kept, vec![true; 1 + usize::from(back)], back);
                if got != want {
                    wrong.push(format!("{root}, only up {push_only}, {case}: {got:?}, not {want:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// A folder of the online archive is checked against the archive's folder list, and one of the
/// mailbox against the mailbox's (#3141). Before, the check read the mailbox's list for both: a
/// folder of the archive is never in it, so it was taken for gone, and its deletion was dropped
/// with the folder still on the server.
#[test]
fn a_folder_is_checked_against_the_folder_list_of_its_own_store() {
    in_each_store(&[
        ("as it was shown", |_, _, _| {}, ChangeOutcome::Done { folder: GraphFolder::default() }),
        (
            "mail since",
            |s, top, sub| {
                s.deliver(top, "Arrived since", false);
                s.deliver(sub, "Arrived since too", false);
            },
            ChangeOutcome::NotShown { items: 2 },
        ),
        (
            "a folder made elsewhere",
            |s, _, sub| {
                add(s, "Made on the phone", "IPF.Note", sub);
            },
            ChangeOutcome::NotShown { items: 1 },
        ),
        (
            "gone already",
            |s, top, _| {
                s.delete_folder(top);
            },
            ChangeOutcome::Gone,
        ),
        (
            "gone already, with a calendar where it was",
            |s, top, _| {
                let deleted = s.folders.iter().find(|f| f.id == top).map(|f| f.parent.clone()).unwrap();
                add(s, "Team calendar", "IPF.Appointment", &deleted);
                s.delete_folder(top);
            },
            ChangeOutcome::Gone,
        ),
    ]);
}

/// The outcome of a check that couldn't be finished.
pub(crate) fn unchecked() -> ChangeOutcome {
    ChangeOutcome::Refused { why: "what the server holds in it couldn't be checked first, so nothing was deleted".into() }
}

/// A folder that isn't a mail folder isn't shown here, and may hold mail, or a mail folder (which
/// is shown elsewhere): one under the folder keeps it (#3141). Before, the check passed over it,
/// and the deletion took it, and what lay in it, on the server.
#[test]
fn a_folder_under_it_that_isnt_a_mail_folder_keeps_it() {
    in_each_store(&[
        (
            "mail in a folder of another class",
            |s, _, sub| {
                let imported = add(s, "Clients", "IPF.Imap", sub);
                s.deliver(&imported, "Never shown", false);
            },
            unchecked(),
        ),
        (
            "a mail folder in a folder of another class",
            |s, top, _| {
                let journal = add(s, "Journal", "IPF.Journal", top);
                let letters = add(s, "Letters", "IPF.Note", &journal);
                s.deliver(&letters, "Shown elsewhere", false);
            },
            unchecked(),
        ),
        (
            "a calendar",
            |s, top, _| {
                add(s, "Team calendar", "IPF.Appointment", top);
            },
            unchecked(),
        ),
        (
            "a calendar beside it",
            |s, top, _| {
                let deleted = s.folders.iter().find(|f| f.id == top).map(|f| f.parent.clone()).unwrap();
                add(s, "Team calendar", "IPF.Appointment", &deleted);
            },
            ChangeOutcome::Done { folder: GraphFolder::default() },
        ),
    ]);
}

/// A server whose folder list says one folder otherwise: after `.1`, the first `.2` is `.3`.
struct Said<'a>(&'a StandIn, String, &'a str, &'a str);

/// A folder's entry in the list, from its id on.
pub(crate) fn entry(id: &str) -> String {
    format!("<t:FolderId Id=\"{id}\"")
}

/// The folder above, left out of an entry (another element is in its place).
const NO_PLACE: (&str, &str) = ("<t:ParentFolderId ", "<t:Elsewhere ");

impl HttpExchange for Said<'_> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let reply = self.0.exchange(request).await?;
        let text = String::from_utf8_lossy(reply.body()).into_owned();
        let Some(at) = text.find(&self.1).filter(|_| text.contains("<m:SyncFolderHierarchyResponse")) else { return Ok(reply) };
        let (before, after) = text.split_at(at);
        Ok(HttpResponse::new(reply.status(), format!("{before}{}", after.replacen(self.2, self.3, 1)).into_bytes()))
    }
}

/// One that isn't a mail folder and whose place the list doesn't say may lie under the folder, as
/// a mail folder that can't be read may: it keeps it (#3141).
#[test]
fn a_folder_that_isnt_a_mail_folder_and_has_no_place_keeps_it() {
    let (standin, top, sub, messages) = standin();
    let server = Said(&standin, "<t:CalendarFolder>".into(), NO_PLACE.0, NO_PLACE.1);
    let result = run_with(&server, vec![delete(&top, &[&top, &sub], &messages)]);
    assert_eq!(result.changes[0].outcome, unchecked());
    assert!(standin.state().deletes.is_empty());
    assert!(still_there(&standin, &top));
}

/// So may a mail folder the list can read but doesn't place (#3141): the walk down from the folder
/// never came to it, and it was deleted unseen. The folder to delete may have no place itself.
#[test]
fn a_mail_folder_that_has_no_place_keeps_it() {
    let unusable = ("<t:ParentFolderId Id=\"", "<t:ParentFolderId Id=\"\" Was=\"");
    for archive in [false, true] {
        for (from, to) in [NO_PLACE, unusable] {
            let (standin, top, sub, messages) = standin_in(archive);
            let made = add(&mut standin.state(), "Made on the phone", "IPF.Note", &sub);
            let deletion = EwsMailRequest { archive, ..request(vec![delete(&top, &[&top, &sub], &messages)]) };
            let result = run_of(&Said(&standin, entry(&made), from, to), &deletion);
            assert_eq!(result.changes[0].outcome, unchecked(), "archive {archive}, {to}");
            assert!(standin.state().deletes.is_empty(), "archive {archive}, {to}");
            // The same of the folder itself, with that one gone.
            standin.state().delete_folder(&made);
            let result = run_of(&Said(&standin, entry(&top), from, to), &deletion);
            assert!(matches!(result.changes[0].outcome, ChangeOutcome::Done { .. }), "archive {archive}, {to}: {:?}", result.changes);
        }
    }
}

/// The folder to delete isn't gone when the list names it and only can't take it in, nor when an
/// entry says no id, as that one may be it (#3141). It was taken for gone, and the deletion for done,
/// with the folder still on the server.
#[test]
fn a_folder_the_list_passes_over_isnt_gone() {
    type Now = fn(&mut State, &str);
    let cases: [(&str, Now, (&str, &str)); 3] = [
        ("no name to read", |s, top| assert!(s.rename_folder(top, "   ")), ("", "")),
        ("another class", |s, top| s.folders.iter_mut().filter(|f| f.id == top).for_each(|f| f.class = "IPF.Imap".into()), ("", "")),
        ("no id", |_, _| {}, ("<t:FolderId ", "<t:Elsewhere ")),
    ];
    for archive in [false, true] {
        for (case, now, (from, to)) in cases {
            let (standin, top, sub, messages) = standin_in(archive);
            now(&mut standin.state(), &top);
            let changes = vec![delete(&top, &[&top, &sub], &messages)];
            let result = run_of(&Said(&standin, entry(&top), from, to), &EwsMailRequest { archive, ..request(changes) });
            assert_eq!(result.changes[0].outcome, unchecked(), "archive {archive}, {case}");
            assert!(standin.state().deletes.is_empty(), "archive {archive}, {case}");
            assert!(still_there(&standin, &top), "archive {archive}, {case}");
        }
    }
}

/// A server on which the folder `.1` is moved into the folder `.2` once the first page of a folder
/// list read from the start has gone: that page says that more follow, and the next one has it moved.
struct MovedMeanwhile<'a>(&'a StandIn, &'a str, &'a str);

impl HttpExchange for MovedMeanwhile<'_> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let reply = self.0.exchange(request).await?;
        let asked = String::from_utf8_lossy(request.body()).into_owned();
        if !asked.contains("<m:SyncFolderHierarchy") || asked.contains("<m:SyncState") {
            return Ok(reply);
        }
        let mut s = self.0.state();
        put(&mut s, self.1, self.2);
        assert!(s.rename_folder(self.1, "Contracts"), "an `Update` in the list");
        let text = String::from_utf8_lossy(reply.body()).replace("<m:IncludesLastFolderInRange>true<", "<m:IncludesLastFolderInRange>false<");
        Ok(HttpResponse::new(reply.status(), text.into_bytes()))
    }
}

/// A folder moved under the one to delete while its list is read comes twice, where it was and where
/// it is now, and keeps it (#3141). Only its first place was taken in, and it was deleted unseen.
#[test]
fn a_folder_moved_under_it_while_the_list_is_read_keeps_it() {
    for archive in [false, true] {
        let (standin, top, sub, messages) = standin_in(archive);
        let moved = {
            let mut s = standin.state();
            let deleted = s.folders.iter().find(|f| f.id == top).map(|f| f.parent.clone()).unwrap();
            let moved = add(&mut s, "Contracts", "IPF.Note", &deleted);
            s.deliver(&moved, "Never shown there", false);
            moved
        };
        let changes = vec![delete(&top, &[&top, &sub], &messages)];
        let result = run_of(&MovedMeanwhile(&standin, &moved, &sub), &EwsMailRequest { archive, ..request(changes) });
        assert_eq!(result.changes[0].outcome, ChangeOutcome::NotShown { items: 2 }, "archive {archive}");
        assert!(standin.state().deletes.is_empty(), "archive {archive}");
        assert!(still_there(&standin, &top) && still_there(&standin, &moved), "archive {archive}");
    }
}

/// The wait a busy server asks for: five minutes, the most a run gives it.
const WAIT: u32 = 300_000;

/// A server too busy for some of the requests a deletion is, by their place among them (from 0): the
/// check's, `SyncFolderHierarchy` (one for each page of the list) and a `SyncFolderItems` for each of the
/// two folders, and then `DeleteFolder`.
struct Busy<'a>(Flagged<'a>, &'a StandIn, &'a [usize], std::cell::Cell<usize>);

impl HttpExchange for Busy<'_> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let asked = String::from_utf8_lossy(request.body()).into_owned();
        if ["SyncFolderHierarchy", "SyncFolderItems", "DeleteFolder"].iter().any(|op| asked.contains(&format!("<m:{op}"))) {
            let at = self.3.replace(self.3.get() + 1);
            if self.2.contains(&at) {
                self.1.state().busy = (1, u64::from(WAIT));
            }
        }
        self.0.exchange(request).await
    }
}

/// Deletes the folder in a run that only goes up, on a server whose folder list has `pages` pages (one or
/// two) and that is too busy for the requests `busy`; `wait` is what each wait is. The run's result, the
/// waits asked for, and how many requests the deletion took.
fn delete_when_busy(
    (standin, top, sub, messages): &Made,
    archive: bool,
    pages: usize,
    busy: &[usize],
    wait: &mut dyn FnMut() -> bool,
) -> (EwsMailResult, Vec<u32>, usize) {
    let flags: &[&str] = if pages == 1 { &["true"] } else { &["false", "true"] };
    let server = Busy(Flagged::new(standin, flags), standin, busy, std::cell::Cell::new(0));
    let deletion = EwsMailRequest { archive, push_only: true, ..request(vec![delete(top, &[top, sub], messages)]) };
    let mut waited = Vec::new();
    let result = run_waiting(&server, &deletion, &mut |ms| {
        waited.push(ms);
        wait()
    });
    (result, waited, server.3.get())
}

/// A busy server is waited for, up to five minutes a time, and what came into the folder in a wait
/// keeps it, whichever request of the deletion the wait was for (#3141): after one that came later
/// than the check's first answer, the check is made again. The folder was deleted on what was read
/// before the wait.
#[test]
fn a_folder_is_checked_again_after_a_wait_before_it_is_deleted() {
    // What happens in the wait, and what then becomes of the deletion.
    let cases: [(&str, Since, ChangeOutcome); 5] = [
        ("nothing", |_, _, _| {}, ChangeOutcome::Done { folder: GraphFolder::default() }),
        ("mail in it", |s, top, _| drop(s.deliver(top, "Arrived in the wait", false)), ChangeOutcome::NotShown { items: 1 }),
        ("mail under it", |s, _, sub| drop(s.deliver(sub, "Arrived in the wait", false)), ChangeOutcome::NotShown { items: 1 }),
        ("a folder", |s, top, _| drop(add(s, "Made on the phone", "IPF.Note", top)), ChangeOutcome::NotShown { items: 1 }),
        ("deleted elsewhere", |s, top, _| assert!(s.delete_folder(top)), ChangeOutcome::Gone),
    ];
    // The pages of the folder list, the request the server is too busy for, and how many the deletion
    // takes when nothing happens: nothing was read before a wait for the first, so the check isn't made
    // again. After one for the list's second page it is: the first was read before it.
    for (pages, at, asked) in [(1, 0, 5), (1, 1, 7), (1, 2, 8), (1, 3, 8), (2, 0, 6), (2, 1, 9)] {
        for (case, since, outcome) in &cases {
            for (server, archive, made) in on_each_server(standin_in) {
                let case = format!("{server}, {pages} pages, request {at}, {case}");
                let (result, waited, requests) = delete_when_busy(&made, archive, pages, &[at], &mut || {
                    since(&mut made.0.state(), &made.1, &made.2);
                    true
                });
                assert_eq!((&result.changes[0].outcome, waited), (outcome, vec![WAIT]), "{case}");
                let deleted = matches!(outcome, ChangeOutcome::Done { .. });
                assert_eq!(made.0.state().deletes.len(), usize::from(deleted), "{case}");
                assert!(!deleted || requests == asked, "{case}: {requests} requests");
            }
        }
    }
}

/// The check is made again three times at most (#3141). Then a server too busy for the deletion
/// itself has it wait for the next run, as before, and one that had to be waited for in every check
/// keeps the folder: none of them says what it holds now. So does one stopped in the wait.
#[test]
fn a_folder_is_checked_four_times_at_most() {
    let refused = Some(unchecked());
    let done = Some(ChangeOutcome::Done { folder: GraphFolder::default() });
    // The requests the server is too busy for, what becomes of the deletion, and how many requests
    // it takes. (A check that waited for its second request ends with that folder: three requests.)
    let cases: [(&[usize], Option<ChangeOutcome>, usize); 6] = [
        (&[3, 7, 11], done.clone(), 16),
        (&[3, 7, 11, 15], None, 16),
        (&[1, 4, 7], done, 13),
        (&[1, 4, 7, 10], refused, 12),
        (&[1, 4, 7, 12], None, 13),
        (&[1, 6, 8, 13], None, 14),
    ];
    for archive in [false, true] {
        for (busy, outcome, asked) in &cases {
            let case = format!("archive {archive}, busy for {busy:?}");
            let made = standin_in(archive);
            let (result, waited, requests) = delete_when_busy(&made, archive, 1, busy, &mut || true);
            assert_eq!(result.changes.first().map(|c| &c.outcome), outcome.as_ref(), "{case}");
            // (The wait after the last try is the next run's.)
            let waits = if outcome.is_none() { busy.len() - 1 } else { busy.len() };
            assert_eq!((waited, requests), (vec![WAIT; waits], *asked), "{case}");
            assert_eq!(result.busy_for, outcome.is_none().then_some(WAIT / 1000), "{case}");
            assert_eq!(still_there(&made.0, &made.1), !matches!(outcome, Some(ChangeOutcome::Done { .. })), "{case}");
        }
        for at in 0..4 {
            let made = standin_in(archive);
            let (result, waited, requests) = delete_when_busy(&made, archive, 1, &[at], &mut || false);
            assert!(result.stopped && result.changes.is_empty(), "archive {archive}, request {at}: {:?}", result.changes);
            assert_eq!((waited, requests), (vec![WAIT], at + 1), "archive {archive}, request {at}");
            assert!(still_there(&made.0, &made.1), "archive {archive}, request {at}");
        }
    }
}

/// How many requests of the operation `op` the stand-in was asked.
pub(crate) fn asked(standin: &StandIn, op: &str) -> usize {
    standin.state().requests.iter().filter(|r| r.operation == op).count()
}

/// The check reads a folder's items on past a page that says `0`, or anything but `true` or `1`, and
/// past one that brings changes and doesn't say the flag at all, so mail the owner wasn't shown that
/// only the next page has keeps the folder (CodeRabbit on #3188). Before, the check ended at the
/// first page, and the deletion took that mail on the server. With all of it shown, the folder goes.
#[test]
fn mail_that_only_the_next_page_of_a_folder_has_keeps_it() {
    let page = crate::run::PAGE as usize;
    let mut wrong = Vec::new();
    for archive in [false, true] {
        for (more, last) in [
            (Some("0"), Some("1")),
            (Some(" 0 "), Some(" 1 ")),
            (Some("FALSE"), Some("TRUE")),
            (Some("yes"), Some("1")),
            (Some(""), Some("1")),
            (None, Some("true")),
            (None, None),
        ] {
            for all_shown in [false, true] {
                let (standin, top, sub, mut messages) = standin_in(archive);
                // (The folder has two already.)
                messages.extend((2..page).map(|n| standin.state().deliver(&top, &format!("Plan {n}"), true)));
                let on_page_two = standin.state().deliver(&top, "On the second page", false);
                if all_shown {
                    messages.push(on_page_two);
                }
                let changes = vec![delete(&top, &[&top, &sub], &messages)];
                let result = run_of(&ItemFlags(&standin, more, last), &EwsMailRequest { archive, push_only: true, ..request(changes) });
                let outcome = if all_shown { ChangeOutcome::Done { folder: GraphFolder::default() } } else { ChangeOutcome::NotShown { items: 1 } };
                let got = (&result.changes[0].outcome, still_there(&standin, &top), standin.state().deletes.len());
                if got != (&outcome, !all_shown, usize::from(all_shown)) {
                    wrong.push(format!("archive {archive}, {more:?} then {last:?}, all shown {all_shown}: {got:?}, not {outcome:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// On a server that never says which page is the last, of the folder list or of a folder's items, a
/// folder as it was shown is still deleted (#3141): the check asks on until a page brings nothing and has
/// the state it was asked from.
#[test]
fn a_folder_is_deleted_on_a_server_that_never_says_which_page_is_the_last() {
    for (server, archive, (standin, top, sub, messages)) in on_each_server(standin_in) {
        let empty = add(&mut standin.state(), "Empty", "IPF.Note", &top);
        let changes = vec![delete(&top, &[&top, &sub, &empty], &messages)];
        let silent = Flagged::new(&standin, &[UNSAID]);
        let result = run_of(&ItemFlags(&silent, None, None), &EwsMailRequest { archive, push_only: true, ..request(changes) });
        assert!(matches!(result.changes[0].outcome, ChangeOutcome::Done { .. }), "{server}: {:?}", result.changes);
        assert!(!still_there(&standin, &top), "{server}");
        // The list and each of the three folders twice, the empty one too: its first page is asked for
        // from no state, and has one.
        assert_eq!((asked(&standin, "SyncFolderHierarchy"), asked(&standin, "SyncFolderItems")), (2, 6), "{server}");
    }
}

/// A list that never ends doesn't keep the check going for ever, and the folder stays (#3141). A
/// folder's items on a server that says `0` on every page are read until an empty page has the state
/// it was asked from. The items, or the folder list, of a server that never says the flag and never
/// comes to an empty page are read up to the cap.
#[test]
fn a_check_of_a_list_that_never_ends_stops_and_keeps_the_folder() {
    let most = mailcraft_model::sync::MAX_SHOWN_MESSAGES / crate::run::PAGE as usize + 1;
    for archive in [false, true] {
        let made = standin_in(archive);
        let deletion = EwsMailRequest { archive, push_only: true, ..request(vec![delete(&made.1, &[&made.1, &made.2], &made.3)]) };
        let kept = |result: EwsMailResult, pages: (usize, usize), case: &str| {
            assert_eq!(result.changes[0].outcome, unchecked(), "archive {archive}, {case}");
            assert!(still_there(&made.0, &made.1) && made.0.state().deletes.is_empty(), "archive {archive}, {case}");
            assert_eq!((asked(&made.0, "SyncFolderHierarchy"), asked(&made.0, "SyncFolderItems")), pages, "archive {archive}, {case}");
            made.0.state().requests.clear();
        };
        kept(run_of(&ItemFlags(&made.0, Some("0"), Some("0")), &deletion), (1, 2), "items that always say 0");
        kept(run_of(&StartsOver(&ItemFlags(&made.0, None, None)), &deletion), (1, most), "items that start over");
        let list = Flagged::new(&made.0, &[UNSAID]);
        kept(run_of(&StartsOver(&list), &deletion), (crate::run::MAX_HIERARCHY_PAGES, 0), "a folder list that starts over");
    }
}
