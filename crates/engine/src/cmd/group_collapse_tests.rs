// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Collapsing the message list's groups (#929): a collapsed group is one row, its heading with how
//! many messages it has. That row is the switch that expands the group again and stands for no
//! message, so no command acts on it; the groups are kept for each folder, Left and Right
//! collapse and expand them, and a search shows every group whole.

use std::collections::BTreeSet;

use mailcraft_model::Id;
use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

use crate::list::Row;
use crate::{Prefs, Session, sample};

fn now() -> i64 {
    DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0)
}

/// How a date group headed `group` is kept when it is collapsed (#2289).
fn date(group: &str) -> String {
    Prefs::group_key("date", group)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// The sample's Inbox with nothing selected, and a group of it with two messages or more.
fn inbox() -> (Session, String) {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    run(&mut s, "folder.select", json!({"kind": "inbox"}));
    s.sel.clear_messages();
    let group = groups(&s.rows()).into_iter().find(|(_, n)| *n >= 2).map(|(g, _)| g).expect("a group of two messages or more");
    (s, group)
}

/// Each group of `rows` with how many messages its rows stand for.
fn groups(rows: &[Row]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for r in rows.iter().filter(|r| r.under.is_none()) {
        if let Some(g) = &r.group {
            out.push((g.clone(), 0));
        }
        if let Some(last) = out.last_mut() {
            last.1 += r.members.len();
        }
    }
    out
}

fn members(rows: &[Row]) -> BTreeSet<Id> {
    rows.iter().filter(|r| r.under.is_none()).flat_map(|r| r.members.iter().copied()).collect()
}

/// A collapsed group is one row: its heading, the number of its messages, and all of them as its
/// members; the other groups and every message of the list are as they were, and expanding gives
/// the same rows back.
#[test]
fn a_collapsed_group_is_one_row_for_all_its_messages() {
    let (mut s, group) = inbox();
    let before = s.rows().to_vec();
    let count = groups(&before).into_iter().find(|(g, _)| *g == group).unwrap().1;
    let answer = run(&mut s, "view.collapseGroup", json!({"group": group}));
    assert_eq!(answer["collapsed"], json!([group]));
    let rows = s.rows().to_vec();
    let folded: Vec<&Row> = rows.iter().filter(|r| r.folded.is_some()).collect();
    assert_eq!(folded.len(), 1);
    assert_eq!((folded[0].group.as_deref(), folded[0].folded, folded[0].members.len()), (Some(group.as_str()), Some(count), count));
    assert_eq!(members(&rows), members(&before), "every message is still listed, in the group's row");
    assert_eq!(groups(&rows), groups(&before), "the groups and their counts stay");
    assert_eq!(crate::list::listed(&rows), crate::list::listed(&before), "the list's count stays");

    run(&mut s, "view.expandGroup", json!({"group": group}));
    assert_eq!(s.rows().to_vec(), before);
    assert!(s.prefs.collapsed_groups.is_empty(), "nothing is kept for a folder with no collapsed group");
}

/// The groups are kept for each folder: another folder shows its own whole, and coming back finds
/// the group collapsed; the choice is in the settings that are saved.
#[test]
fn collapsed_groups_are_kept_for_each_folder() {
    let (mut s, group) = inbox();
    let inbox_id = s.view.folder;
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    run(&mut s, "folder.select", json!({"kind": "sent"}));
    assert!(s.rows().iter().all(|r| r.folded.is_none()));
    run(&mut s, "folder.select", json!({"id": inbox_id}));
    assert!(s.rows().iter().any(|r| r.folded.is_some()));

    let saved = serde_json::to_value(&s.prefs).unwrap();
    let key = date(&group);
    assert_eq!(saved["collapsedGroupKeys"][inbox_id.to_string()], json!([key]), "kept with its kind (#2289)");
    assert!(saved.get("collapsedGroups").is_none(), "where a MailCraft from before kinds reads headings, nothing is written");
    let back: Prefs = serde_json::from_value(saved).unwrap();
    assert!(back.is_collapsed(inbox_id, &key));
    // Settings from before there was any: nothing is collapsed.
    assert!(serde_json::from_value::<Prefs>(json!({})).unwrap().collapsed_groups.is_empty());
}

/// Left collapses the group the focus is in and the focus goes to the group's row; Down then
/// moves past the whole group; Right on the group's row opens it again.
#[test]
fn left_and_right_collapse_and_expand_the_focused_group() {
    let (mut s, group) = inbox();
    let before = s.rows().to_vec();
    let at = before.iter().position(|r| r.group.as_deref() == Some(group.as_str())).unwrap();
    let inside = before[at + 1].id;
    run(&mut s, "mail.select", json!({"id": inside}));
    let _ = s.rows();
    assert!(s.enabled("view.collapseGroup") && !s.enabled("view.expandGroup"));
    run(&mut s, "view.collapseGroup", json!({}));
    let rows = s.rows().to_vec();
    let head = rows.iter().position(|r| r.folded.is_some()).unwrap();
    assert_eq!(s.sel.focus_in(&rows), Some(head), "the focus is on the group's row");
    assert!(s.enabled("view.expandGroup") && !s.enabled("view.collapseGroup"));

    run(&mut s, "mail.next", json!({}));
    let rows = s.rows().to_vec();
    assert_eq!(s.sel.focus_in(&rows), Some(head + 1), "Down goes to the next group, past the collapsed one");
    run(&mut s, "mail.previous", json!({}));
    run(&mut s, "view.expandGroup", json!({}));
    // (The messages the focus went to are read now: the rows are the same, their counts aren't.)
    let shape = |rows: &[Row]| rows.iter().map(|r| (r.id, r.members.clone(), r.group.clone(), r.folded)).collect::<Vec<_>>();
    assert_eq!(shape(&s.rows()), shape(&before));
}

/// Every group at once, and back.
#[test]
fn every_group_collapses_and_expands_at_once() {
    let (mut s, _) = inbox();
    let before = s.rows().to_vec();
    run(&mut s, "view.collapseAllGroups", json!({}));
    let rows = s.rows().to_vec();
    assert_eq!(rows.len(), groups(&before).len());
    assert!(rows.iter().all(|r| r.folded.is_some()));
    assert_eq!(members(&rows), members(&before));
    run(&mut s, "view.expandAllGroups", json!({}));
    assert_eq!(s.rows().to_vec(), before);
}

/// A search lists every match whole, and so does a list without groups; the choice stays for
/// when the search ends or the groups come back.
#[test]
fn a_search_and_a_list_without_groups_show_everything() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    run(&mut s, "view.search", json!({"query": "the"}));
    assert!(s.rows().iter().all(|r| r.folded.is_none()));
    run(&mut s, "view.clearSearch", json!({}));
    assert!(s.rows().iter().any(|r| r.folded.is_some()));
    run(&mut s, "view.groups", json!({"value": false}));
    assert!(s.rows().iter().all(|r| r.folded.is_none()));
    run(&mut s, "view.groups", json!({"value": true}));
    assert!(s.rows().iter().any(|r| r.folded.is_some()));
}

/// A collapsed group's row is the switch that expands it again and stands for no message, its
/// own included: Delete on it is refused and takes nothing, not the group and not that message.
#[test]
fn delete_on_a_collapsed_group_takes_nothing() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let rows = s.rows().to_vec();
    let head = rows.iter().find(|r| r.folded.is_some()).unwrap().clone();
    let inbox_id = s.view.folder;
    let all: BTreeSet<Id> = members(&rows);
    run(&mut s, "mail.select", json!({"id": head.id}));
    assert!(s.on_collapsed_group(), "the row selected is the group's");
    assert!(s.acting_on().is_empty(), "no message is acted on");
    assert!(s.run("mail.delete", &json!({})).is_err(), "Delete is refused there");
    assert!(all.iter().all(|id| s.mailbox.message(*id).is_some_and(|m| m.folder == inbox_id)), "every message is still in the Inbox");
}

/// What isn't a group's heading is refused and keeps nothing; a settings file that keeps too
/// much, or headings too long, is read within the limits.
#[test]
fn junk_is_refused_and_the_limits_hold() {
    let (mut s, _) = inbox();
    for junk in [json!({"group": ""}), json!({"group": "   "}), json!({"group": 5}), json!({"group": null}), json!({"group": "x".repeat(300)})] {
        assert!(s.run("view.collapseGroup", &junk).is_err(), "{junk}");
    }
    assert!(s.prefs.collapsed_groups.is_empty());
    // With nothing selected and no group named, there is nothing to collapse.
    assert!(s.run("view.collapseGroup", &json!({})).is_err());

    let folder = s.view.folder;
    let many: BTreeSet<String> = (0..Prefs::COLLAPSED_GROUPS + 100).map(|i| format!("G{i}")).chain(["y".repeat(400)]).collect();
    s.prefs.collapsed_groups.insert(folder, many);
    assert_eq!(s.prefs.collapsed_in(folder).count(), Prefs::COLLAPSED_GROUPS);
    assert!(s.prefs.collapsed_in(folder).all(|g| g.chars().count() <= Prefs::GROUP_CHARS));
    // A folder past the limit of folders can't start a list of its own.
    s.prefs.collapsed_groups.clear();
    for f in 0..Prefs::COLLAPSED_FOLDERS as Id {
        s.prefs.collapsed_groups.insert(1_000_000 + f, BTreeSet::from(["Older".to_string()]));
    }
    assert!(s.run("view.collapseGroup", &json!({"group": "Older"})).is_err());
}

/// Arranged by date with older mail by month and year, Older becomes the months of this year and
/// then the years before; a group of either collapses like any other.
#[test]
fn older_mail_goes_in_a_group_for_each_month_and_year() {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    run(&mut s, "folder.select", json!({"kind": "inbox"}));
    // Three of the Inbox's messages made older, before the list is first built.
    let inbox_id = s.view.folder;
    let mut ids: Vec<Id> = s.mailbox.messages.values().filter(|m| m.folder == inbox_id && !m.pinned).map(|m| m.id).collect();
    ids.sort_unstable();
    let at = |y, m, d| DateTime::new(Date::new(y, m, d).unwrap(), 9, 0, 0).unwrap().to_timestamp(0);
    for (id, when) in ids.iter().zip([at(2026, 7, 2), at(2025, 3, 4), at(2024, 5, 6)]) {
        let m = s.mailbox.message_mut(*id).unwrap();
        (m.date, m.received) = (when, when);
    }
    let headings = |s: &mut Session| s.rows().iter().filter_map(|r| r.group.clone()).collect::<Vec<_>>();
    let one_older = headings(&mut s);
    assert!(one_older.contains(&"Older".to_string()) && !one_older.contains(&"July".to_string()));

    assert_eq!(run(&mut s, "view.olderByMonth", json!({}))["value"], true);
    let split = headings(&mut s);
    assert!(!split.contains(&"Older".to_string()), "{split:?}");
    let tail: Vec<&str> = split.iter().rev().take(3).rev().map(String::as_str).collect();
    assert_eq!(tail, ["July", "2025", "2024"], "the months of this year, then the years, newest first");

    run(&mut s, "view.collapseGroup", json!({"group": "2025"}));
    let rows = s.rows().to_vec();
    assert!(rows.iter().any(|r| r.group.as_deref() == Some("2025") && r.folded == Some(1)));
    assert_eq!(run(&mut s, "view.olderByMonth", json!({"value": false}))["value"], false);
    assert!(headings(&mut s).contains(&"Older".to_string()));
    // Kept with the settings, and off for settings from before.
    s.prefs.older_by_month = true;
    assert_eq!(serde_json::to_value(&s.prefs).unwrap()["olderByMonth"], true);
    assert!(!serde_json::from_value::<Prefs>(json!({})).unwrap().older_by_month);
}

/// In conversation view, Left and Right on a collapsed group's row are the group's, not the
/// conversation's under it; on a conversation in an open group they stay the conversation's.
#[test]
fn in_conversation_view_the_arrows_on_a_collapsed_group_are_the_groups() {
    let (mut s, _) = inbox();
    run(&mut s, "view.conversations", json!({"value": true}));
    let rows = s.rows().to_vec();
    let at = rows.iter().position(|r| r.conversation()).expect("a conversation in the Inbox");
    let conversation = rows[at].id;
    let group = rows[..=at].iter().rev().find_map(|r| r.group.clone()).unwrap();
    run(&mut s, "mail.select", json!({"id": conversation}));
    let _ = s.rows();
    assert!(s.enabled("mail.expandConversation"), "Right opens a closed conversation in an open group");

    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let rows = s.rows().to_vec();
    let head = rows.iter().find(|r| r.folded.is_some()).unwrap().clone();
    assert!(head.members.contains(&conversation));
    run(&mut s, "mail.select", json!({"id": head.id}));
    let _ = s.rows();
    assert!(!s.enabled("mail.expandConversation") && !s.enabled("mail.collapseConversation"));
    assert!(s.enabled("view.expandGroup"));
    // The list's count is of conversations, and stays: the group's row counts its rows.
    let open_count = {
        run(&mut s, "view.expandGroup", json!({"group": group}));
        let n = crate::list::listed(&s.rows());
        run(&mut s, "view.collapseGroup", json!({"group": group}));
        run(&mut s, "mail.select", json!({"id": head.id}));
        n
    };
    assert_eq!(crate::list::listed(&s.rows()), open_count);
    assert!(head.members.len() > head.folded.unwrap(), "a conversation is one row and more messages");
    // The row stands for no message: Delete takes nothing there, the conversation's messages with it.
    assert!(s.acting_on().is_empty(), "a collapsed group's row is the switch that expands it, and nothing more");
}

/// The group the focus is in, and its heading's row.
fn the_group_of(s: &mut Session, id: Id) -> Row {
    s.rows().iter().find(|r| r.folded.is_some() && r.members.contains(&id)).cloned().expect("a collapsed group with the message")
}

/// Collapsing a group takes what was selected in it out of the selection, wherever in the group
/// the focus was: the group's row takes the focus, so the keyboard carries on from there, and
/// Delete acts on what was selected outside the group and on nothing of the group itself.
#[test]
fn collapsing_takes_what_was_selected_in_the_group_out_of_the_selection() {
    let (mut s, group) = inbox();
    let rows = s.rows().to_vec();
    let at = rows.iter().position(|r| r.group.as_deref() == Some(group.as_str())).unwrap();
    let (second, outside) = (rows[at + 1].id, rows.iter().find(|r| r.group.is_some() && r.group.as_deref() != Some(group.as_str())).unwrap().id);
    run(&mut s, "mail.select", json!({"id": outside}));
    run(&mut s, "mail.select", json!({"id": second, "extend": true}));
    run(&mut s, "view.collapseGroup", json!({}));
    let head = the_group_of(&mut s, second);
    assert_eq!(s.sel.messages, vec![outside, head.id]);
    assert_eq!(s.sel.focus(), Some(head.id));
    let rows = s.rows();
    assert!(s.drawn(&rows).shows(&head), "the group's row is drawn selected");
    assert_eq!(s.acting_on(), vec![outside], "the message outside the group, and nothing of the group");
    assert_eq!(s.reading(), None, "the reading pane shows no message for it");
}

/// A message selected in a search that then ended, and whose group is collapsed, is the group's
/// row now: it is drawn selected as that row, and no command acts on it until its group is open
/// again.
#[test]
fn a_message_on_top_of_a_collapsed_group_is_the_rows_switch() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    let subject = s.mailbox.message(head.id).unwrap().subject.clone();
    let word = subject.split(|c: char| !c.is_alphanumeric()).max_by_key(|w| w.len()).unwrap().to_string();
    run(&mut s, "view.search", json!({"query": word}));
    run(&mut s, "mail.select", json!({"id": head.id}));
    run(&mut s, "view.clearSearch", json!({}));
    let rows = s.rows();
    let row = rows.iter().find(|r| r.id == head.id).unwrap();
    assert!(row.folded.is_some(), "the group is collapsed again");
    assert!(s.drawn(&rows).shows(row), "the row it is on is drawn selected");
    assert!(s.on_collapsed_group());
    assert!(s.acting_on().is_empty(), "Delete takes neither the message nor the group");
}

/// A collapsed group's row shows no message in the reading pane and marks none read.
#[test]
fn a_collapsed_groups_row_marks_nothing_read() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&head.id).unwrap()).read = false;
    s.prefs.mark_read_on_open = true;
    let unread = |s: &Session| !s.mailbox.message(head.id).unwrap().read;
    run(&mut s, "mail.select", json!({"id": head.id}));
    assert!(s.on_collapsed_group());
    assert_eq!(s.reading(), None, "the reading pane shows none of the group");
    assert!(unread(&s), "the row's message isn't marked read");
    // Down and back up land on it the same way.
    run(&mut s, "mail.next", json!({}));
    run(&mut s, "mail.previous", json!({}));
    assert!(s.on_collapsed_group());
    assert!(unread(&s));
    // Selected by itself (the group open), it is read as any message is.
    run(&mut s, "view.expandGroup", json!({"group": group}));
    run(&mut s, "mail.select", json!({"id": head.id}));
    assert!(!unread(&s));
}

/// A list arranged by category doesn't collapse: a message is under each of its categories.
#[test]
fn a_list_arranged_by_category_does_not_collapse() {
    let (mut s, _) = inbox();
    run(&mut s, "view.sort", json!({"by": "categories"}));
    let group = s.rows().iter().find_map(|r| r.group.clone()).unwrap();
    assert!(s.run("view.collapseGroup", &json!({"group": group})).is_err());
    assert!(!s.enabled("view.collapseAllGroups"));
    assert!(s.prefs.collapsed_groups.is_empty());
    assert!(s.rows().iter().all(|r| r.folded.is_none()));
}

/// Collapse All Groups is there while the list shows groups that collapse and nothing is
/// searched for; Expand All Groups while something is collapsed. A group past the limit is
/// refused, and nothing is collapsed then.
#[test]
fn the_commands_for_all_groups_and_the_limit() {
    let (mut s, group) = inbox();
    assert!(s.enabled("view.collapseAllGroups") && !s.enabled("view.expandAllGroups"));
    run(&mut s, "view.search", json!({"query": "the"}));
    assert!(!s.enabled("view.collapseAllGroups"));
    run(&mut s, "view.clearSearch", json!({}));
    run(&mut s, "view.groups", json!({"value": false}));
    assert!(!s.enabled("view.collapseAllGroups"));
    run(&mut s, "view.groups", json!({"value": true}));

    let folder = s.view.folder;
    let full: BTreeSet<String> = (0..Prefs::COLLAPSED_GROUPS).map(|i| format!("G{i}")).collect();
    s.prefs.collapsed_groups.insert(folder, full.clone());
    assert!(s.enabled("view.expandAllGroups"));
    assert!(s.run("view.collapseGroup", &json!({"group": group})).is_err());
    // Collapse All keeps what fits, and with the folder full nothing does: it says so instead of
    // refusing, so that the command is never a no-op the owner can't explain (#1318).
    let answer = run(&mut s, "view.collapseAllGroups", json!({}));
    assert!(answer["left"].as_u64().is_some_and(|left| left >= 1), "what stayed open is counted: {answer}");
    assert_eq!(s.prefs.collapsed_groups[&folder], full, "nothing more is kept");
    // One already kept is no new one.
    assert!(s.run("view.collapseGroup", &json!({"group": "G0"})).is_ok());
}

/// Collapse All in a folder with more groups than may be kept collapses the ones nearest the top
/// of the list and says how many stayed open (#1318). Arranged by sender an ordinary Inbox has
/// more senders than a few hundred, and a command that refused the lot would do nothing at all.
#[test]
fn collapse_all_keeps_what_fits_and_says_what_is_left() {
    let (mut s, _) = inbox();
    let folder = s.view.folder;
    let all: Vec<String> = s.rows().iter().filter_map(|r| r.group_key.clone()).collect();
    assert!(all.len() >= 2, "the sample's Inbox has groups: {all:?}");
    // One place left of what a folder may keep.
    let fill: BTreeSet<String> = (0..Prefs::COLLAPSED_GROUPS - 1).map(|i| format!("G{i}")).collect();
    s.prefs.collapsed_groups.insert(folder, fill);
    let answer = run(&mut s, "view.collapseAllGroups", json!({}));
    assert_eq!(answer["left"], json!(all.len() - 1), "{answer}");
    let kept = &s.prefs.collapsed_groups[&folder];
    assert_eq!(kept.len(), Prefs::COLLAPSED_GROUPS, "the folder is full and no fuller");
    assert!(kept.contains(&all[0]), "the group on top of the list is the one that collapsed: {:?}", all[0]);
    assert!(all[1..].iter().all(|g| !kept.contains(g)), "the rest stayed open: {:?}", &all[1..]);
}

/// The caps multiply in the settings file, so what bounds it is the budget over all the folders
/// (#1318): with that used up, no group collapses anywhere, however empty the folder in view is.
#[test]
fn the_budget_over_all_folders_holds() {
    let (mut s, group) = inbox();
    let here = s.view.folder;
    let account = s.mailbox.folder(here).unwrap().account;
    let other = s.mailbox.add_folder(account, None, "Budget").unwrap();
    s.mailbox_changed();
    let full: BTreeSet<String> = (0..Prefs::COLLAPSED_TOTAL).map(|i| format!("G{i}")).collect();
    s.prefs.collapsed_groups.insert(other, full);
    let e = s.run("view.collapseGroup", &json!({"group": group})).expect_err("no place left").to_string();
    assert!(e.contains("over all the folders"), "the refusal names the cap it met: {e}");
    let answer = run(&mut s, "view.collapseAllGroups", json!({}));
    assert!(answer["left"].as_u64().is_some_and(|left| left >= 1), "{answer}");
    assert!(!s.prefs.collapsed_groups.contains_key(&here), "nothing collapsed in the folder in view");
}

/// What a settings file holds is cut to the caps as it comes in (#1318): written by hand, or by a
/// MailCraft whose caps are higher, it would otherwise be carried in memory and written back
/// whole, and the folder's groups would be answered from more than the window can show.
#[test]
fn what_a_settings_file_holds_is_cut_to_the_caps() {
    let mut prefs = Prefs::default();
    let over: BTreeSet<String> = (0..Prefs::COLLAPSED_GROUPS + 50).map(|i| format!("G{i}")).collect();
    prefs.collapsed_groups.insert(1, over);
    prefs.collapsed_groups.insert(2, BTreeSet::from(["T".repeat(Prefs::GROUP_CHARS + 1)]));
    prefs.collapsed_groups.insert(3, BTreeSet::from(["Today".to_string()]));
    prefs.cap_collapsed();
    assert_eq!(prefs.collapsed_groups[&1].len(), Prefs::COLLAPSED_GROUPS, "the folder's own cap");
    assert!(!prefs.collapsed_groups.contains_key(&2), "a heading too long takes no place at all");
    assert_eq!(prefs.collapsed_groups[&3], BTreeSet::from(["Today".to_string()]), "and the rest is untouched");
    assert!(prefs.collapsed_count() <= Prefs::COLLAPSED_TOTAL);
}

/// A selection brought into the list from outside it (an import, Undo, a new-mail alert) brings
/// its group into sight (#1318). It would otherwise be let go of as a selection out of sight, and
/// the message the owner was sent to would be nowhere.
#[test]
fn a_selection_from_outside_the_list_expands_its_group() {
    let (mut s, _) = inbox();
    let (group, inside) = a_group_and_a_message_in_it(&mut s);
    run(&mut s, "view.collapseGroup", json!({"group": group.clone()}));
    assert!(s.prefs.is_collapsed(s.view.folder, &date(&group)));
    s.sel.messages = vec![inside];
    s.show_selected(false);
    assert!(!s.prefs.is_collapsed(s.view.folder, &date(&group)), "the group opened: {:?}", s.prefs.collapsed_groups);
    assert_eq!(s.sel.messages, vec![inside], "and the message stayed selected");

    // The row's own message heads the group, so picking it in the list expands nothing: that row
    // is the switch. Asked for from outside the list (Undo, an import, an alert), it is a message
    // like any other and its group opens, or the step taken back would land out of sight.
    run(&mut s, "view.collapseGroup", json!({"group": group.clone()}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().expect("the collapsed row");
    s.sel.messages = vec![head.id];
    s.show_selected(false);
    assert!(s.prefs.is_collapsed(s.view.folder, &date(&group)), "its own row is the switch, not a message to bring into sight");
    s.show_selected(true);
    assert!(!s.prefs.is_collapsed(s.view.folder, &date(&group)), "asked for from elsewhere, the group opens: {:?}", s.prefs.collapsed_groups);
    assert_eq!(s.reading(), Some(head.id), "and it can be read");

    // And on the way out that a selection the list only partly shows takes: one of another folder
    // beside one the fold hides is the selection that leaves through it.
    run(&mut s, "view.collapseGroup", json!({"group": group.clone()}));
    let here = s.view.folder;
    let other = s.mailbox.messages.values().find(|m| m.folder != here).map(|m| m.id).expect("a message of another folder");
    s.sel.messages = vec![other, inside];
    s.show_selected(false);
    assert!(!s.prefs.is_collapsed(here, &date(&group)), "the group opened on that way out as well: {:?}", s.prefs.collapsed_groups);
}

/// A session that has shown no list yet collapses the group the focus is in (#1318): the control
/// channel, the CLI and an agent never draw a list, and the menu's question reads only the one the
/// window last built. The command builds it and answers for itself.
#[test]
fn collapsing_the_focused_group_needs_no_list_request_first() {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    run(&mut s, "folder.select", json!({"kind": "inbox"}));
    let folder = s.view.folder;
    let id = s.mailbox.messages.values().find(|m| m.folder == folder).map(|m| m.id).expect("a message of the Inbox");
    run(&mut s, "mail.select", json!({"id": id}));
    assert!(s.rows_in_view().is_none(), "nothing has built the list yet");
    let answer = run(&mut s, "view.collapseGroup", json!({}));
    assert!(answer["collapsed"].as_array().is_some_and(|c| !c.is_empty()), "the group of the focus collapsed: {answer}");
}

/// `mail.list` names a collapsed group's messages as the group's, not as a conversation.
#[test]
fn mail_list_says_what_a_collapsed_group_holds() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    let listed = run(&mut s, "mail.list", json!({}));
    let item = listed["messages"].as_array().or(listed.as_array()).unwrap().iter().find(|m| m["id"] == json!(head.id)).unwrap().clone();
    assert_eq!(item["collapsed"], json!(head.members));
    assert!(item.get("conversation").is_none());
}

/// A folded row lists at most `limit` ids and says how many it holds, so a huge group is no huge answer.
#[test]
fn a_folded_row_lists_at_most_limit_ids() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let at = s.rows().iter().position(|r| r.folded.is_some()).unwrap();
    let head = s.rows()[at].clone();
    // The row is listed at `at`, so `limit` must reach it, and the group must hold more than that.
    let limit = at + 1;
    assert!(head.members.len() > limit, "a group of more members than the limit");
    let listed = run(&mut s, "mail.list", json!({"limit": limit}));
    let item = listed["messages"].as_array().or(listed.as_array()).unwrap().iter().find(|m| m["id"] == json!(head.id)).unwrap().clone();
    assert_eq!(item["collapsed"], json!(&head.members[..limit]));
    assert_eq!(item["collapsedCount"], json!(head.members.len()));
}

/// In conversation view, a conversation picked by its row in a group that collapses leaves the
/// selection with the rest of the group, the focus being elsewhere: Delete takes what stayed
/// selected outside the group and nothing that the group now hides.
#[test]
fn a_conversation_in_a_group_that_collapses_leaves_the_selection() {
    let (mut s, _) = inbox();
    run(&mut s, "view.conversations", json!({"value": true}));
    let rows = s.rows().to_vec();
    let at = rows.iter().position(|r| r.conversation()).expect("a conversation in the Inbox");
    let conversation = rows[at].clone();
    let group = rows[..=at].iter().rev().find_map(|r| r.group.clone()).unwrap();
    let outside = rows.iter().find(|r| r.under.is_none() && r.group.is_some() && r.group != Some(group.clone())).unwrap().id;
    run(&mut s, "mail.select", json!({"id": conversation.id}));
    run(&mut s, "mail.select", json!({"id": outside, "extend": true}));
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = the_group_of(&mut s, conversation.id);
    assert!(head.members.len() > conversation.members.len(), "the group holds more than the conversation");
    assert_eq!(s.acting_on(), vec![outside], "the message outside the group alone");
    let hidden: Vec<Id> = conversation.members.iter().copied().filter(|m| *m != head.id).collect();
    assert!(!hidden.is_empty() && hidden.iter().all(|m| !s.sel.messages.contains(m)), "nothing the group hides stays selected");
}

/// Delete on the last message above a collapsed group lands on the group's row, as it lands on any
/// next row, so that the keyboard carries on from there (#1318 review). That row stands for no
/// message: the next Delete takes nothing, and the group is all still here.
#[test]
fn deleting_up_to_a_collapsed_group_stops_before_it() {
    let (mut s, _) = inbox();
    let rows = s.rows().to_vec();
    // A group whose heading has a message row right above it.
    let at = rows.iter().enumerate().skip(1).find(|(i, r)| r.group.is_some() && rows[i - 1].under.is_none()).map(|(i, _)| i).unwrap();
    let (above, group) = (rows[at - 1].id, rows[at].group.clone().unwrap());
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    run(&mut s, "mail.select", json!({"id": above}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, vec![head.id], "{:?}", s.sel);
    assert!(s.on_collapsed_group() && s.sel.whole.is_empty(), "the group's row, as the switch it is");
    assert!(s.run("mail.delete", &json!({})).is_err(), "nothing is selected to delete");
    let inbox = s.view.folder;
    assert!(head.members.iter().all(|id| s.mailbox.message(*id).is_some_and(|m| m.folder == inbox)));
}

/// Collapsing one group leaves alone a group collapsed before: the row selected there is still
/// that row, a switch that no command acts on, and collapsing elsewhere changes nothing about it.
#[test]
fn collapsing_another_group_leaves_the_first_as_it_is() {
    let (mut s, _) = inbox();
    let names: Vec<String> = groups(&s.rows()).into_iter().filter(|(_, n)| *n >= 2).map(|(g, _)| g).collect();
    let (first, second) = (names[0].clone(), names.iter().find(|g| **g != names[0]).cloned().unwrap_or_else(|| "Older".into()));
    run(&mut s, "view.collapseGroup", json!({"group": first}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    let subject = s.mailbox.message(head.id).unwrap().subject.clone();
    let word = subject.split(|c: char| !c.is_alphanumeric()).max_by_key(|w| w.len()).unwrap().to_string();
    run(&mut s, "view.search", json!({"query": word}));
    run(&mut s, "mail.select", json!({"id": head.id}));
    run(&mut s, "view.clearSearch", json!({}));
    run(&mut s, "view.collapseGroup", json!({"group": second}));
    assert_eq!(s.sel.messages, vec![head.id], "the row selected stays the one it was");
    assert!(s.on_collapsed_group());
    assert!(s.acting_on().is_empty());
}

/// A message opened from elsewhere (a task, a contact, an alert) is shown: its group expands,
/// so that nothing is selected out of sight, and the message is itself.
#[test]
fn a_message_opened_from_elsewhere_expands_its_group() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    let inside = *head.members.iter().find(|m| **m != head.id).expect("a group of more than one");
    run(&mut s, "mail.select", json!({"id": inside, "elsewhere": true}));
    assert!(s.rows().iter().all(|r| r.folded.is_none()), "the group is open again");
    assert!(!s.on_collapsed_group());
    assert_eq!(s.acting_on(), vec![inside]);
    assert_eq!(s.reading(), Some(inside), "the reading pane shows it");

    // The group's first message is a message like any other when it is asked for from elsewhere.
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    run(&mut s, "mail.select", json!({"id": head.id, "elsewhere": true}));
    assert!(s.rows().iter().all(|r| r.folded.is_none()), "the group is open again");
    assert_eq!(s.acting_on(), vec![head.id]);
}

/// Arranged by subject (or size), the rows after Pinned have no heading: collapsing Pinned takes
/// the pinned messages and no other, and the list's count stays.
#[test]
fn collapsing_pinned_takes_only_what_is_pinned() {
    let (mut s, _) = inbox();
    run(&mut s, "view.sort", json!({"by": "subject"}));
    let before = s.rows().to_vec();
    assert_eq!(before.first().and_then(|r| r.group.as_deref()), Some("Pinned"), "the sample's Inbox has a pinned message");
    let pinned: BTreeSet<Id> = s.mailbox.messages.values().filter(|m| m.pinned && m.folder == s.view.folder).map(|m| m.id).collect();
    run(&mut s, "view.collapseGroup", json!({"group": "Pinned"}));
    let rows = s.rows().to_vec();
    let head = rows.iter().find(|r| r.folded.is_some()).cloned().unwrap();
    assert_eq!(head.members.iter().copied().collect::<BTreeSet<_>>(), pinned);
    assert_eq!(rows.iter().filter(|r| r.folded.is_none()).count(), before.len() - pinned.len(), "every other row is listed");
    assert_eq!(crate::list::listed(&rows), crate::list::listed(&before));
    run(&mut s, "mail.select", json!({"id": head.id}));
    assert!(s.acting_on().is_empty(), "the row is the switch that expands Pinned, and stands for no message");
}

/// Select All takes the rows the list shows (#929): a collapsed group is one of them, the switch
/// that expands it, so none of the messages it hides joins the selection and nothing is selected
/// out of sight.
#[test]
fn select_all_leaves_a_collapsed_groups_messages_out() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let rows = s.rows().to_vec();
    let head = rows.iter().find(|r| r.folded.is_some()).cloned().unwrap();
    let hidden: BTreeSet<Id> = head.members.iter().copied().collect();
    assert!(hidden.len() > 1, "the group holds more than the row it is now");
    let shown: BTreeSet<Id> = rows.iter().filter(|r| r.under.is_none() && r.folded.is_none()).map(|r| r.id).collect();
    for from in ["nothing selected", "the group's own row focused"] {
        if from.starts_with("the group") {
            run(&mut s, "mail.select", json!({"id": head.id}));
            assert_eq!(s.sel.focus(), Some(head.id));
        }
        run(&mut s, "mail.selectAll", json!({}));
        let selected: BTreeSet<Id> = s.sel.messages.iter().copied().collect();
        assert!(selected.is_disjoint(&hidden), "{from}: nothing of the collapsed group is selected: {selected:?}");
        assert_eq!(selected, shown, "{from}: every other row of the list, and only those");
        assert!(s.acting_on().iter().all(|id| !hidden.contains(id)), "{from}: and Delete takes none of the group");
    }
}

/// A message that leaves the selection because its group collapses is acted on by nothing: the
/// reading pane shows none of the collapsed group, Delete is refused, and the commands come back
/// once the group is open and the message selected again.
#[test]
fn nothing_acts_on_a_message_its_group_took_out_of_the_selection() {
    let (mut s, group) = inbox();
    let rows = s.rows().to_vec();
    let at = rows.iter().position(|r| r.group.as_deref() == Some(group.as_str())).unwrap();
    let inside = rows[at + 1].id;
    run(&mut s, "mail.select", json!({"id": inside}));
    assert_eq!(s.reading(), Some(inside), "it is in the reading pane to begin with");

    run(&mut s, "view.collapseGroup", json!({"group": group}));
    assert!(!s.sel.messages.contains(&inside), "it left the selection: {:?}", s.sel.messages);
    assert!(s.acting_on().is_empty(), "no command acts on it");
    assert_eq!(s.reading(), None, "and the reading pane shows no message of the collapsed group");
    assert!(s.run("mail.delete", &json!({})).is_err(), "Delete is refused");
    assert!(s.mailbox.message(inside).is_some_and(|m| m.folder == s.view.folder), "it is still where it was");

    run(&mut s, "view.expandGroup", json!({"group": group}));
    run(&mut s, "mail.select", json!({"id": inside}));
    assert_eq!(s.acting_on(), vec![inside], "selected again, it is acted on as any message is");
}

/// What a collapsed group hides, if anything of it is selected: nothing, ever (#929).
fn hidden_selection(s: &mut Session) -> Vec<Id> {
    let rows = s.rows().to_vec();
    let selected = s.sel.messages.clone();
    selected.into_iter().filter(|id| rows.iter().any(|r| r.folded.is_some() && r.id != *id && r.members.contains(id))).collect()
}

/// A group of the Inbox with three messages or more, and a message of it that isn't its first
/// row: the one a fold hides when the group collapses.
fn a_group_and_a_message_in_it(s: &mut Session) -> (String, Id) {
    let rows = s.rows().to_vec();
    let at = rows
        .iter()
        .position(|r| r.group.is_some() && rows.iter().skip_while(|x| !std::ptr::eq(*x, r)).skip(1).take_while(|x| x.group.is_none()).count() >= 2)
        .expect("a group of three rows or more");
    let group = rows[at].group.clone().unwrap();
    (group, rows[at + 1].id)
}

/// Nothing a collapsed group hides stays selected, however the fold came to hide it (#929).
/// Collapsing is only one of the ways: the groups turned off and on again, another arrangement
/// and back, Older Mail by Month and Year, or a search that ends all put a message out of sight
/// without anyone collapsing anything, and each is a way to have Delete take a message the list
/// doesn't show.
#[test]
fn nothing_a_fold_comes_to_hide_stays_selected() {
    // The groups turned off, a message of the collapsed group picked, and the groups back on.
    let (mut s, _) = inbox();
    let (group, inside) = a_group_and_a_message_in_it(&mut s);
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    run(&mut s, "view.groups", json!({"value": false}));
    run(&mut s, "mail.select", json!({"id": inside}));
    run(&mut s, "view.groups", json!({"value": true}));
    assert!(hidden_selection(&mut s).is_empty(), "the groups off and on again");
    assert!(s.acting_on().iter().all(|id| *id != inside), "and no command takes it");

    // Another arrangement and back: the groups are kept for the folder, not for the arrangement.
    let (mut s, _) = inbox();
    let (group, inside) = a_group_and_a_message_in_it(&mut s);
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    run(&mut s, "view.sort", json!({"by": "from"}));
    run(&mut s, "mail.select", json!({"id": inside}));
    run(&mut s, "view.sort", json!({"by": "date"}));
    assert!(hidden_selection(&mut s).is_empty(), "another arrangement and back");

    // A search shows every group whole; ending it folds them again.
    let (mut s, _) = inbox();
    let (group, inside) = a_group_and_a_message_in_it(&mut s);
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let subject = s.mailbox.message(inside).unwrap().subject.clone();
    let word = subject.split(|c: char| !c.is_alphanumeric()).max_by_key(|w| w.len()).unwrap().to_string();
    run(&mut s, "view.search", json!({"query": word}));
    run(&mut s, "mail.select", json!({"id": inside}));
    run(&mut s, "view.clearSearch", json!({}));
    assert!(hidden_selection(&mut s).is_empty(), "a search that ends");

    // Undo: the message comes back selected, and its group has been collapsed meanwhile.
    let (mut s, _) = inbox();
    let (group, inside) = a_group_and_a_message_in_it(&mut s);
    run(&mut s, "mail.select", json!({"id": inside}));
    run(&mut s, "mail.delete", json!({}));
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let _ = s.run("edit.undo", &json!({}));
    assert!(hidden_selection(&mut s).is_empty(), "an undo into a collapsed group");
}

/// Mail arriving in a collapsed group takes its row, and the message that was the row is one of
/// the hidden ones from then on (#929): without the rule it would stay selected with nothing on
/// screen to show it, and the next Delete would take it.
#[test]
fn mail_arriving_in_a_collapsed_group_takes_nothing_with_it() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    run(&mut s, "mail.select", json!({"id": head.id}));
    assert_eq!(s.sel.messages, vec![head.id], "the group's row is what is selected");

    let folder = s.mailbox.message(head.id).unwrap().folder;
    let account = s.mailbox.message(head.id).unwrap().account;
    let at = s.mailbox.message(head.id).unwrap().received;
    let newer = mailcraft_model::Message { folder, account, received: at + 1, subject: "Newer".into(), ..Default::default() };
    let newer = s.mailbox.add_message(newer).unwrap();
    s.mailbox_changed();

    let now = s.rows().iter().find(|r| r.folded.is_some()).cloned().expect("the group is still collapsed");
    assert_eq!(now.id, newer, "the new message is the group's row");
    assert!(hidden_selection(&mut s).is_empty(), "and nothing it hides is selected: {:?}", s.sel.messages);
    assert!(s.acting_on().iter().all(|id| *id != head.id), "no command takes the message that was the row");
}

/// No command acts on a collapsed group's row, not only Delete (#929): what reads the selection
/// one message at a time (Mark Read, Flag, Categorize, Pin, Copy to Folder) and what reads the
/// focus (Reply, Forward) all stand on the same ground, so the row marks nothing read and
/// answers nothing.
#[test]
fn no_command_acts_on_a_collapsed_groups_row() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    let theirs: BTreeSet<Id> = head.members.iter().copied().collect();
    std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&head.id).unwrap()).read = false;
    run(&mut s, "mail.select", json!({"id": head.id}));
    assert!(s.on_collapsed_group());

    // Those that take the selection, and those that take the one message in the reading pane:
    // the row stands for neither, so each of them has nothing to work on.
    let commands = [
        "mail.delete",
        "mail.markRead",
        "mail.markUnread",
        "mail.toggleFlag",
        "mail.pin",
        "mail.reply",
        "mail.replyAll",
        "mail.forward",
        "mail.get",
        "mail.viewSource",
        "mail.details",
        "mail.findRelated",
        "mail.findFromSender",
        "mail.saveAllAttachments",
        "mail.digitalSignature",
        "tasks.fromMessage",
        "rules.fromMessage",
        "people.fromMessage",
    ];
    let inbox_id = s.view.folder;
    for id in commands {
        // (The few that want a target of their own get it, so that what refuses them is the row.)
        let params = match id {
            "rules.fromMessage" => json!({"folder": inbox_id}),
            _ => json!({}),
        };
        let e = s.run(id, &params).expect_err(id).to_string();
        assert!(e.contains("select a message"), "{id}: {e}");
    }
    // And they are off while that row is what is selected, not only refused once they run
    // (#1318): the row stands for no message, so it leaves them as grey as nothing selected does.
    // (Those that are on with nothing selected take a target of their own and are on here too.)
    let on_the_row: Vec<&str> = commands.iter().copied().filter(|id| s.enabled(id)).collect();
    let was = std::mem::take(&mut s.sel.messages);
    s.sel.clear_messages();
    let on_nothing: Vec<&str> = commands.iter().copied().filter(|id| s.enabled(id)).collect();
    assert_eq!(on_the_row, on_nothing, "a collapsed group's row is no better than nothing selected");
    s.sel.messages = was;
    assert!(!s.mailbox.message(head.id).unwrap().read, "the row's message is still unread");
    assert!(s.compose.is_none(), "and nothing is being written");
    assert!(theirs.iter().all(|id| s.mailbox.message(*id).is_some_and(|m| m.folder == inbox_id)), "every message of the group is where it was");
}

/// Arranged by subject or by size the rows after Pinned carry no heading of their own, and the
/// heading above them is Pinned's (#929). Left on one of them must not collapse the pinned
/// messages: the group a message is in is the message's own, not whichever heading stands above
/// its row.
#[test]
fn a_message_after_pinned_is_in_no_group() {
    let (mut s, _) = inbox();
    run(&mut s, "view.sort", json!({"by": "subject"}));
    let rows = s.rows().to_vec();
    assert_eq!(rows.first().and_then(|r| r.group.as_deref()), Some("Pinned"), "the sample's Inbox has a pinned message");
    let pinned: BTreeSet<Id> = s.mailbox.messages.values().filter(|m| m.pinned && m.folder == s.view.folder).map(|m| m.id).collect();
    let after = rows.iter().find(|r| r.under.is_none() && !pinned.contains(&r.id)).map(|r| r.id).expect("a row after the pinned ones");

    run(&mut s, "mail.select", json!({"id": after}));
    let _ = s.rows();
    assert!(!s.enabled("view.collapseGroup"), "Collapse This Group is off where the command refuses (#1318 review)");
    assert!(s.run("view.collapseGroup", &json!({})).is_err(), "the message selected is in no group");
    assert!(s.rows().iter().all(|r| r.folded.is_none()), "and nothing is collapsed: {:?}", s.prefs.collapsed_groups);
}

/// A heading too long to be kept is refused when it is named (#929): stored, it would be skipped
/// when the groups are read back and the group would stay open, while still taking one of the
/// places the folder has. A sender's name too long to be kept heads its group as its row shows
/// it, cut to fit (#454), so Collapse All collapses that group with the rest (#1318).
#[test]
fn a_heading_too_long_is_refused_and_a_sender_s_long_name_is_cut_to_fit() {
    let (mut s, _) = inbox();
    let long = "N".repeat(crate::Prefs::GROUP_CHARS + 1);
    let folder = s.view.folder;
    let account = s.mailbox.folder(folder).unwrap().account;
    let from = mailcraft_model::Address::new(long.clone(), "long@example.org");
    let m = mailcraft_model::Message { folder, account, from, subject: "Long".into(), ..Default::default() };
    s.mailbox.add_message(m).unwrap();
    s.mailbox_changed();
    run(&mut s, "view.sort", json!({"by": "from"}));
    let cut = format!("{}…", "N".repeat(crate::columns::SHOWN_NAME - 1));
    assert!(s.rows().iter().any(|r| r.group.as_deref() == Some(cut.as_str())), "the long name heads its group cut to fit");
    assert!(s.rows().iter().all(|r| r.group.as_deref() != Some(long.as_str())), "never whole");

    let answer = run(&mut s, "view.collapseAllGroups", json!({}));
    assert_eq!(answer["left"], json!(0), "every group collapsed: {answer}");
    let kept = &s.prefs.collapsed_groups[&folder];
    assert!(kept.contains(&Prefs::group_key("from", &cut)), "the cut heading is kept: {kept:?}");
    assert!(kept.iter().all(|g| Prefs::split_group_key(g).1.chars().count() <= Prefs::GROUP_CHARS), "and nothing too long: {kept:?}");
    assert!(s.run("view.collapseGroup", &json!({"group": long})).is_err(), "naming a heading too long is still refused");
}

/// A fold comes over a selection with no command running (#1318): at midnight Today becomes
/// Yesterday, the list is built again for the new day, and what was selected in Today is inside a
/// collapsed group. `normalize` takes it out of the selection after a command, so the command
/// itself is the one that would act on it first, and Delete would take mail out of sight.
#[test]
fn nothing_acts_on_what_a_fold_hid_before_the_next_command() {
    let (mut s, _) = inbox();
    let (group, inside) = a_group_and_a_message_in_it(&mut s);
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    // The selection as the day's end leaves it: of before the fold, and no command since.
    s.sel.messages = vec![inside];
    assert!(!s.rows().iter().any(|r| r.id == inside), "the list of the new day doesn't show it");

    assert!(s.selected_alone().is_empty(), "the commands that take the selection take nothing");
    assert!(s.acting_on().is_empty(), "Delete and Move take nothing");
    assert!(s.reading().is_none(), "and the reading pane shows no message");
    let was = s.mailbox.message(inside).unwrap().folder;
    let _ = s.run("mail.delete", &json!({}));
    assert_eq!(s.mailbox.message(inside).unwrap().folder, was, "the message stayed where it was");
}

/// A list arranged by categories never folds, whatever is kept for the folder (#929): a message
/// is listed under each of its categories, so folding one heading there would take rows out of
/// sight that belong under another. A group collapsed under a different arrangement whose name a
/// category happens to share is the case that would do it.
#[test]
fn a_category_whose_name_a_collapsed_group_shares_does_not_fold() {
    let (mut s, _) = inbox();
    run(&mut s, "view.sort", json!({"by": "from"}));
    let rows = s.rows().to_vec();
    let group = rows.iter().find_map(|r| r.group.clone()).expect("a sender's group");
    // A message under another heading, so that collapsing the first doesn't take it with it.
    let other = rows
        .iter()
        .skip_while(|r| r.group.as_ref() != Some(&group))
        .skip(1)
        .find(|r| r.under.is_none() && r.group.is_some())
        .map(|r| r.id)
        .expect("a second group");
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    assert!(s.rows().iter().any(|r| r.folded.is_some()), "it folds under From");

    // That name as a category of a message the fold doesn't hide.
    run(&mut s, "mail.select", json!({"id": other}));
    run(&mut s, "mail.categorize", json!({"category": group.clone(), "value": true}));
    run(&mut s, "view.sort", json!({"by": "categories"}));
    assert!(
        s.rows().iter().any(|r| r.group.as_deref() == Some(group.as_str())),
        "the category is a heading there: {:?}",
        s.rows().iter().filter_map(|r| r.group.clone()).collect::<Vec<_>>()
    );
    assert!(s.rows().iter().all(|r| r.folded.is_none()), "and nothing folds under categories");
}

/// A message listed under an open conversation is shown under that conversation's heading, not
/// under its own date's (#503), so Left on it collapses the group the owner sees it in (#929).
/// Without that, a reply from last month under a conversation in Today would collapse Last Month
/// and the row the focus is on would stay where it is.
#[test]
fn left_under_an_open_conversation_collapses_the_conversations_group() {
    let (mut s, _) = inbox();
    run(&mut s, "view.conversations", json!({"value": true}));
    let rows = s.rows().to_vec();
    let at = rows.iter().position(|r| r.conversation()).expect("a conversation in the Inbox");
    let (head, group) = (rows[at].id, rows[..=at].iter().rev().find_map(|r| r.group_key.clone()).unwrap());

    // A message of it from another date group, so that its own heading would be a different one.
    let older = *rows[at].members.iter().find(|m| **m != head).expect("a conversation of more than one");
    let day = 24 * 60 * 60;
    let moved = s.mailbox.message(head).unwrap().received - 40 * day;
    std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&older).unwrap()).received = moved;
    s.mailbox_changed();
    assert_ne!(crate::list::group_of(&s, older), Some(group.clone()), "its own date is another group's");

    run(&mut s, "mail.select", json!({"id": head}));
    run(&mut s, "mail.expandConversation", json!({}));
    run(&mut s, "mail.select", json!({"id": older}));
    assert!(s.rows().iter().any(|r| r.id == older && r.under == Some(head)), "it is listed under the conversation");

    run(&mut s, "view.collapseGroup", json!({}));
    assert!(s.prefs.is_collapsed(s.view.folder, &group), "the conversation's group collapsed: {:?}", s.prefs.collapsed_groups);
}

/// Naming the `group` makes `view.collapseGroup` run while the menu has it greyed, because a
/// command with a target of its own isn't held back by the selection. It has to refuse the same
/// states the menu refuses in (#929): a heading kept for a list that doesn't fold would wait
/// there for the day the list folds again, and an agent would collapse a group the owner can't
/// see collapse.
#[test]
fn naming_the_group_does_not_get_past_the_states_that_refuse_it() {
    let (mut s, group) = inbox();

    // While something is searched for, every group shows whole.
    run(&mut s, "view.search", json!({"query": "is:unread"}));
    assert!(s.run("view.collapseGroup", &json!({"group": group.clone()})).is_err(), "during a search");
    assert!(s.run("view.collapseAllGroups", &json!({})).is_err());
    run(&mut s, "view.clearSearch", json!({}));

    // With the groups turned off there are no headings to collapse.
    run(&mut s, "view.groups", json!({"value": false}));
    assert!(s.run("view.collapseGroup", &json!({"group": group.clone()})).is_err(), "with the groups off");
    run(&mut s, "view.groups", json!({"value": true}));

    // Arranged by categories a message is listed under each of its categories.
    run(&mut s, "view.sort", json!({"by": "categories"}));
    assert!(s.run("view.collapseGroup", &json!({"group": group.clone()})).is_err(), "under categories");
    run(&mut s, "view.sort", json!({"by": "date"}));

    assert!(s.prefs.collapsed_groups.is_empty(), "and none of them kept anything: {:?}", s.prefs.collapsed_groups);
    // It still works where the menu offers it.
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    assert!(s.rows().iter().any(|r| r.folded.is_some()));
}

/// The groups kept for a folder are let go of where the folder is gone for good (#929), as the
/// working hours of a removed account are. Not before: a deleted folder comes back with an undo
/// while the preferences do not, so letting go of them at the delete would lose them for a step
/// the owner can take back. And another mailbox file gives the same ids to folders of its own,
/// so they go with the mailbox they belong to.
#[test]
fn the_groups_of_a_folder_that_is_gone_are_let_go_of() {
    let (mut s, group) = inbox();
    let inbox_id = s.view.folder;
    let account = s.mailbox.folder(inbox_id).unwrap().account;
    let other = s.mailbox.add_folder(account, None, "Projects").unwrap();
    s.mailbox_changed();
    s.prefs.collapsed_groups.entry(other).or_default().insert("Today".into());
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    assert_eq!(s.prefs.collapsed_groups.len(), 2, "both folders keep something");

    // Deleted, and deleted again out of Deleted Items: an undo still brings it back, so the
    // groups stay until something says they can't.
    s.mailbox.delete_folder(other).expect("into Deleted Items");
    s.mailbox.delete_folder(other).expect("and gone");
    s.mailbox_changed();
    assert!(s.prefs.collapsed_groups.contains_key(&other), "kept while an undo could bring the folder back");

    s.forget_gone_groups();
    assert!(!s.prefs.collapsed_groups.contains_key(&other), "and let go of once nothing can: {:?}", s.prefs.collapsed_groups);
    assert!(s.prefs.collapsed_groups.contains_key(&inbox_id), "the Inbox keeps its own");

    // Reading the same file again is not another file: Save reads its own file back that way,
    // and the groups are the owner's, not the file's.
    let dir = std::env::temp_dir().join(format!("mailcraft-929-groups-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mine, theirs) = (dir.join("mine.mailcraft"), dir.join("theirs.mailcraft"));
    run(&mut s, "file.save", json!({"path": mine}));
    run(&mut s, "file.save", json!({"path": theirs}));
    s.run("file.save", &json!({"path": mine})).unwrap();
    run(&mut s, "file.open", json!({"path": mine}));
    assert!(s.prefs.collapsed_groups.contains_key(&inbox_id), "the same file keeps them: {:?}", s.prefs.collapsed_groups);

    // Another file gives those ids to folders of its own.
    run(&mut s, "file.open", json!({"path": theirs}));
    assert!(s.prefs.collapsed_groups.is_empty(), "another file carries none of them: {:?}", s.prefs.collapsed_groups);

    // And File › New is a mailbox of its own as well, though it comes from no file at all: kept,
    // its folders would open with groups collapsed by the headings of the mailbox before it.
    let group = groups(&s.rows()).into_iter().find(|(_, n)| *n >= 2).map(|(g, _)| g).expect("a group of two messages or more");
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    assert!(!s.prefs.collapsed_groups.is_empty(), "something is kept to lose");
    run(&mut s, "file.new", json!({}));
    assert!(s.prefs.collapsed_groups.is_empty(), "File › New carries none of them: {:?}", s.prefs.collapsed_groups);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The group Left collapses is the row's, not the selected message's (#929). In conversation
/// view a row is headed by the message on top of it, which needn't be the one selected: a reply
/// comes in and the conversation moves to Today while the message picked is still last month's.
/// Collapsing the older message's group would fold a group the owner isn't looking at and leave
/// the row where it is.
#[test]
fn the_group_is_the_rows_even_when_another_message_heads_it() {
    let (mut s, _) = inbox();
    run(&mut s, "view.conversations", json!({"value": true}));
    let rows = s.rows().to_vec();
    let at = rows.iter().position(|r| r.conversation()).expect("a conversation in the Inbox");
    let (head, older) = (rows[at].id, *rows[at].members.iter().find(|m| **m != rows[at].id).expect("more than one message"));

    // The message picked is moved well back, so its own heading is another group's.
    let day = 24 * 60 * 60;
    let moved = s.mailbox.message(head).unwrap().received - 40 * day;
    std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&older).unwrap()).received = moved;
    s.mailbox_changed();
    let shown = crate::list::group_of(&s, head).expect("the row's own group");
    assert_ne!(crate::list::group_of(&s, older), Some(shown.clone()), "the two messages are in different groups now");

    // Picked by its own id while the conversation is closed: the row stays the conversation's.
    run(&mut s, "mail.select", json!({"id": older}));
    assert_eq!(s.sel.focus(), Some(older));
    run(&mut s, "view.collapseGroup", json!({}));
    assert!(s.prefs.is_collapsed(s.view.folder, &shown), "the group the row is in: {:?}", s.prefs.collapsed_groups);
}

/// Putting another mailbox in place never changes the file the session keeps its mailbox in
/// (#929 review): `replace_mailbox` only decides from the file it is given whether the collapsed
/// groups go. A host that saves by other means (the phone's Remove account and data) keeps its
/// own path, and everything keyed on it (letting go of bodies, the word index) stays on.
#[test]
fn replacing_the_mailbox_leaves_the_path_as_it_was() {
    let (mut s, group) = inbox();
    let kept = std::env::temp_dir().join("mailcraft-929-kept.mailcraft");
    s.path = Some(kept.clone());
    run(&mut s, "view.collapseGroup", json!({"group": group}));

    s.replace_mailbox(mailcraft_model::Mailbox::with_local_account("", ""), None);
    assert_eq!(s.path.as_deref(), Some(kept.as_path()), "a mailbox from no file leaves the path alone");
    assert!(s.prefs.collapsed_groups.is_empty(), "and its groups go with the mailbox before it");

    s.replace_mailbox(mailcraft_model::Mailbox::with_local_account("", ""), Some(std::env::temp_dir().join("elsewhere.mailcraft")));
    assert_eq!(s.path.as_deref(), Some(kept.as_path()), "nor does one from another file");
}

/// A visible message and a collapsed group's row selected together (#1318 review): what an agent's
/// Forward and Categorize are approved for is what they take, the visible message alone. Named
/// in the question, the group's row would be a message the owner is told goes and that doesn't.
#[test]
fn an_agents_question_names_only_what_the_command_takes() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let rows = s.rows().to_vec();
    let head = rows.iter().find(|r| r.folded.is_some()).cloned().unwrap();
    let seen = rows.iter().find(|r| r.folded.is_none() && r.under.is_none() && !head.members.contains(&r.id)).map(|r| r.id).unwrap();
    s.sel.messages = vec![seen, head.id];

    let (taken, _) = crate::cmd::compose::forwarded(&mut s, &json!({})).unwrap();
    assert_eq!(taken, vec![seen], "the command forwards the visible message alone");
    for id in ["mail.forward", "mail.forwardAsAttachment"] {
        let said = crate::agent::describe(&s, id, &json!({}));
        assert!(said.contains("1 message ("), "{id}: {said}");
    }
}

/// Select All with a focus a fold came over (midnight: Today's message now in a collapsed
/// Yesterday, and no command since) leaves the group out (#1318 review): the focus is kept only
/// when the row it resolves to is not a collapsed group's.
#[test]
fn select_all_keeps_no_focus_a_fold_hid() {
    let (mut s, _) = inbox();
    let (group, inside) = a_group_and_a_message_in_it(&mut s);
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    s.sel.messages = vec![inside];

    run(&mut s, "mail.selectAll", json!({}));
    assert!(!s.sel.messages.contains(&head.id), "the group's row is not selected: {:?}", s.sel.messages);
    assert!(!s.sel.messages.contains(&inside), "nor the message it hides");
    assert!(!s.sel.messages.is_empty(), "the rest of the list is");
}

/// Arranged by sender, a sender who calls themselves "Pinned" is a group of their own (#1318
/// review): the program's Pinned group is never joined to it, so its heading holds pinned mail
/// alone.
#[test]
fn a_sender_named_pinned_is_not_the_pinned_group() {
    let (mut s, _) = inbox();
    let folder = s.view.folder;
    let unpinned: Vec<Id> = s.mailbox.messages.values().filter(|m| m.folder == folder && !m.pinned).map(|m| m.id).collect();
    assert!(s.mailbox.messages.values().any(|m| m.folder == folder && m.pinned), "the sample's Inbox has a pinned message");
    for id in &unpinned {
        let m = std::sync::Arc::make_mut(s.mailbox.messages.get_mut(id).unwrap());
        m.from = mailcraft_model::Address::new("Pinned".to_string(), m.from.email.clone());
    }
    s.mailbox_changed();
    run(&mut s, "view.sort", json!({"by": "from"}));
    let headings = s.rows().iter().filter(|r| r.group.as_deref() == Some("Pinned")).count();
    assert_eq!(headings, 2, "the pinned mail and the sender are two groups");
}

/// Every message of the folder in view that isn't pinned comes from a sender who calls themselves
/// `name`.
fn every_sender_called(s: &mut Session, name: &str) {
    let folder = s.view.folder;
    let unpinned: Vec<Id> = s.mailbox.messages.values().filter(|m| m.folder == folder && !m.pinned).map(|m| m.id).collect();
    for id in &unpinned {
        let m = std::sync::Arc::make_mut(s.mailbox.messages.get_mut(id).unwrap());
        m.from = mailcraft_model::Address::new(name.to_string(), m.from.email.clone());
    }
    s.mailbox_changed();
}

/// The collapsed groups' messages, and whether each is pinned.
fn folded_pinned(s: &mut Session) -> Vec<bool> {
    let rows = s.rows().to_vec();
    rows.iter().filter(|r| r.folded.is_some()).flat_map(|r| r.members.iter()).map(|m| s.mailbox.message(*m).is_some_and(|m| m.pinned)).collect()
}

/// Arranged by sender, collapsing the program's Pinned group leaves a sender called "Pinned"
/// open, and collapsing that sender leaves Pinned open (#2289): the two have one heading and
/// are kept as two groups. The window's heading names its group by its own row.
#[test]
fn collapsing_pinned_leaves_a_sender_called_pinned_open() {
    let (mut s, _) = inbox();
    every_sender_called(&mut s, "Pinned");
    run(&mut s, "view.sort", json!({"by": "from"}));
    let rows = s.rows().to_vec();
    let head = |pinned: bool| {
        rows.iter()
            .find(|r| r.group.as_deref() == Some("Pinned") && s.mailbox.message(r.id).is_some_and(|m| m.pinned == pinned))
            .map(|r| r.id)
            .unwrap()
    };
    let (pinned, sender) = (head(true), head(false));

    run(&mut s, "view.collapseGroup", json!({"id": pinned}));
    let folded = folded_pinned(&mut s);
    assert!(!folded.is_empty() && folded.iter().all(|p| *p), "only the pinned mail is folded: {folded:?}");
    run(&mut s, "view.expandGroup", json!({"id": pinned}));
    assert!(s.prefs.collapsed_groups.is_empty(), "{:?}", s.prefs.collapsed_groups);

    run(&mut s, "view.collapseGroup", json!({"id": sender}));
    let folded = folded_pinned(&mut s);
    assert!(!folded.is_empty() && folded.iter().all(|p| !*p), "only the sender's mail is folded: {folded:?}");
    run(&mut s, "view.expandAllGroups", json!({}));

    // Named by its heading, "Pinned" is the first group of the list with it: the program's own.
    run(&mut s, "view.collapseGroup", json!({"group": "Pinned"}));
    let folded = folded_pinned(&mut s);
    assert!(!folded.is_empty() && folded.iter().all(|p| *p), "{folded:?}");
}

/// A date group collapsed in a list arranged by date folds no sender of the same name in the
/// same folder arranged by sender, and is still collapsed when the list is arranged by date
/// again (#2289).
#[test]
fn a_collapsed_date_group_folds_no_sender_of_its_name() {
    let (mut s, group) = inbox();
    every_sender_called(&mut s, &group);
    let answer = run(&mut s, "view.collapseGroup", json!({"group": group}));
    assert_eq!(answer["collapsed"], json!([group]));
    assert!(s.rows().iter().any(|r| r.folded.is_some()));

    run(&mut s, "view.sort", json!({"by": "from"}));
    assert!(s.rows().iter().any(|r| r.group.as_deref() == Some(group.as_str())), "a sender called {group} has a group");
    assert!(s.rows().iter().all(|r| r.folded.is_none()), "the sender's group is open");
    let answer = run(&mut s, "view.expandGroup", json!({"group": group}));
    assert_eq!(answer["collapsed"], json!([]), "nothing is collapsed arranged by sender");

    run(&mut s, "view.sort", json!({"by": "date"}));
    let folded: Vec<Row> = s.rows().iter().filter(|r| r.folded.is_some()).cloned().collect();
    assert_eq!(folded.len(), 1, "the date group is collapsed still");
    assert_eq!(folded[0].group.as_deref(), Some(group.as_str()));
    assert_eq!(s.prefs.collapsed_in(s.view.folder).collect::<Vec<_>>(), vec![date(&group).as_str()]);
}

/// The settings of a MailCraft from before groups were kept with their kind (#2289), read as a
/// settings file is: every heading it kept collapsed still folds its group, so nothing the owner
/// left collapsed opens on the update, and expanding the group lets it go.
#[test]
fn a_heading_kept_by_a_mailcraft_from_before_kinds_still_folds_its_group() {
    let (mut s, group) = inbox();
    let folder = s.view.folder;
    let mut read: Prefs = serde_json::from_value(json!({"collapsedGroups": {folder.to_string(): [group]}})).unwrap();
    read.cap_collapsed();
    assert!(read.collapsed_before_kinds.is_empty());
    assert_eq!(read.collapsed_groups[&folder], BTreeSet::from([Prefs::group_key("any", &group)]));
    s.prefs.collapsed_groups = read.collapsed_groups;
    assert!(s.rows().iter().any(|r| r.folded.is_some() && r.group.as_deref() == Some(group.as_str())));
    assert!(s.prefs.is_collapsed(folder, &date(&group)));

    let answer = run(&mut s, "view.expandGroup", json!({"group": group}));
    assert_eq!(answer["collapsed"], json!([]), "{answer}");
    assert!(s.prefs.collapsed_groups.is_empty(), "the heading kept from before is let go: {:?}", s.prefs.collapsed_groups);
    assert!(s.rows().iter().all(|r| r.folded.is_none()));
}

/// A heading a MailCraft from before kinds kept is that heading whatever it looks like (#2289,
/// review of #2728): a sender who was called "date:Today" is still that sender's group, and never
/// the Today group kept with its kind.
#[test]
fn a_heading_from_before_kinds_that_reads_as_a_kind_is_still_its_own_group() {
    let mut read: Prefs = serde_json::from_value(json!({"collapsedGroups": {"1": ["date:Today"]}})).unwrap();
    read.cap_collapsed();
    assert!(read.is_collapsed(1, &Prefs::group_key("from", "date:Today")), "{:?}", read.collapsed_groups);
    assert!(!read.is_collapsed(1, &date("Today")), "the Today group is open");
    assert!(!read.is_collapsed(1, &Prefs::group_key("from", "Today")));

    let mut kept = Prefs::default();
    kept.collapsed_groups.insert(1, BTreeSet::from([date("Today")]));
    assert!(kept.is_collapsed(1, &date("Today")));
    assert!(!kept.is_collapsed(1, &Prefs::group_key("from", "date:Today")), "a sender called date:Today is not the Today group");
    assert_eq!(Prefs::split_group_key("from:date:Today"), (Some("from"), "date:Today"));
    assert_eq!(Prefs::split_group_key(&Prefs::group_key("read", "Unread")), (Some("read"), "Unread"));
    assert_eq!(Prefs::split_group_key("Re: lunch"), (None, "Re: lunch"), "a heading alone with a colon in it");
}

/// A settings file whose first folders keep only headings too long takes no place from a folder
/// that keeps one that fits (#1318 review): what can't be kept is let go of before the folders
/// are counted.
#[test]
fn headings_too_long_take_no_folders_place() {
    let mut prefs = Prefs::default();
    for f in 0..Prefs::COLLAPSED_FOLDERS as Id {
        prefs.collapsed_groups.insert(f + 1, BTreeSet::from(["T".repeat(Prefs::GROUP_CHARS + 1)]));
    }
    let last = Prefs::COLLAPSED_FOLDERS as Id + 10;
    prefs.collapsed_groups.insert(last, BTreeSet::from(["Today".to_string()]));
    prefs.cap_collapsed();
    assert_eq!(prefs.collapsed_groups.get(&last), Some(&BTreeSet::from(["Today".to_string()])), "{:?}", prefs.collapsed_groups.len());
    assert_eq!(prefs.collapsed_groups.len(), 1);
}

/// A named heading that isn't one of the list's is refused (#1318 review): kept, it would be
/// answered as collapsed while nothing changed, and take a place of the folder's. Expanding one
/// kept from before still lets it go.
#[test]
fn naming_a_heading_the_list_does_not_have_is_refused() {
    let (mut s, _) = inbox();
    assert!(s.run("view.collapseGroup", &json!({"group": "Not a current heading"})).is_err());
    assert!(s.prefs.collapsed_groups.is_empty(), "{:?}", s.prefs.collapsed_groups);

    let folder = s.view.folder;
    s.prefs.collapsed_groups.insert(folder, BTreeSet::from(["Gone".to_string()]));
    run(&mut s, "view.expandGroup", json!({"group": "Gone"}));
    assert!(s.prefs.collapsed_groups.is_empty(), "{:?}", s.prefs.collapsed_groups);
}

/// Reading another folder through `mail.list` leaves the message being read as it was (#1318
/// review): the list read for it is not the one in view, and the selected message is still the
/// one `mail.get` answers with.
#[test]
fn listing_another_folder_leaves_the_message_being_read() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let rows = s.rows().to_vec();
    let seen = rows.iter().find(|r| r.folded.is_none() && r.under.is_none()).map(|r| r.id).unwrap();
    run(&mut s, "mail.select", json!({"id": seen}));
    run(&mut s, "mail.list", json!({"folder": "sent"}));
    assert_eq!(s.reading(), Some(seen));
    let got = run(&mut s, "mail.get", json!({}));
    assert_eq!(got["id"], json!(seen), "{got}");
}

/// The commands that read the selection for themselves skip a collapsed group's row too (#1318
/// review): with the row alone, or a visible message and then the row, Print, React, Unsubscribe,
/// Item from Message and Decrypt Again never take the message the row shows.
#[test]
fn commands_that_read_the_selection_themselves_skip_a_collapsed_groups_row() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let rows = s.rows().to_vec();
    let head = rows.iter().find(|r| r.folded.is_some()).cloned().unwrap();
    let seen = rows.iter().find(|r| r.folded.is_none() && r.under.is_none() && !head.members.contains(&r.id)).map(|r| r.id).unwrap();
    for selection in [vec![head.id], vec![seen, head.id]] {
        s.sel.messages = selection.clone();
        let printed = s.print_targets(&[]).unwrap_or_default();
        assert!(!printed.contains(&head.id), "{selection:?}: printed {printed:?}");
        assert!(!s.enabled("mail.react"), "{selection:?}: React is off on the row");
        for (id, params) in [
            ("mail.react", json!({"emoji": "👍"})),
            ("mail.unsubscribe", json!({})),
            ("mail.itemFromMessage", json!({"as": "task"})),
            ("mail.decryptAgain", json!({})),
        ] {
            s.sel.messages = selection.clone();
            let e = s.run(id, &params).expect_err(id).to_string();
            assert!(e.contains("elect a message"), "{selection:?} {id}: {e}");
        }
    }
}

/// Arranged by flag or by files (#575), the rows have no heading of their own, so Pinned is the
/// one group (#929): collapsing it takes the pinned messages and no other, the rows after it are
/// in no group, and Left on one of them collapses nothing.
#[test]
fn by_flag_and_by_attachments_only_pinned_collapses() {
    for by in ["flag", "attachments"] {
        let (mut s, _) = inbox();
        run(&mut s, "view.sort", json!({"by": by}));
        let before = s.rows().to_vec();
        assert_eq!(before.first().and_then(|r| r.group.as_deref()), Some("Pinned"), "{by}: the sample's Inbox has a pinned message");
        assert_eq!(before.iter().filter(|r| r.group.is_some()).count(), 1, "{by}: Pinned is the only heading");
        let pinned: BTreeSet<Id> = s.mailbox.messages.values().filter(|m| m.pinned && m.folder == s.view.folder).map(|m| m.id).collect();
        let after = before.iter().find(|r| r.under.is_none() && !pinned.contains(&r.id)).map(|r| r.id).expect("a row after the pinned ones");

        run(&mut s, "view.collapseGroup", json!({"group": "Pinned"}));
        let rows = s.rows().to_vec();
        let head = rows.iter().find(|r| r.folded.is_some()).cloned().unwrap();
        assert_eq!(head.members.iter().copied().collect::<BTreeSet<_>>(), pinned, "{by}");
        assert_eq!(rows.iter().filter(|r| r.folded.is_none()).count(), before.len() - pinned.len(), "{by}: every other row is listed");
        assert_eq!(crate::list::listed(&rows), crate::list::listed(&before), "{by}");

        run(&mut s, "mail.select", json!({"id": after}));
        let _ = s.rows();
        assert!(s.run("view.collapseGroup", &json!({})).is_err(), "{by}: the message selected is in no group");
        // The key is the heading, whatever the arrangement: back by date, Pinned is still folded.
        run(&mut s, "view.sort", json!({"by": "date"}));
        assert!(s.rows().iter().any(|r| r.folded.is_some() && r.group.as_deref() == Some("Pinned")), "{by}");
    }
}

/// In Sent Items arranged by From, the headings name who the mail went to (#575), and that name
/// is the key a collapsed group is kept by (#929): the group folds the messages to that person,
/// and stays folded after another arrangement and back.
#[test]
fn sent_items_by_from_folds_the_group_of_a_recipient() {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    run(&mut s, "folder.select", json!({"kind": "sent"}));
    s.sel.clear_messages();
    run(&mut s, "view.sort", json!({"by": "from"}));
    let rows = s.rows().to_vec();
    let (group, _) = groups(&rows).into_iter().find(|(g, _)| g != "Pinned").expect("a heading in Sent Items");
    let to: BTreeSet<Id> = s
        .mailbox
        .messages
        .values()
        .filter(|m| m.folder == s.view.folder && !m.pinned && crate::columns::person(&s.mailbox, m) == group)
        .map(|m| m.id)
        .collect();
    assert!(!to.is_empty(), "the heading {group:?} is who the mail went to");

    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    assert_eq!(head.members.iter().copied().collect::<BTreeSet<_>>(), to);
    run(&mut s, "view.sort", json!({"by": "date"}));
    run(&mut s, "view.sort", json!({"by": "from"}));
    assert!(s.rows().iter().any(|r| r.folded.is_some() && r.group.as_deref() == Some(group.as_str())), "still folded");
}

/// Save Picture As with no message named saves from the one being read, and a collapsed group's
/// row is none (#2429): a picture of the group's heading message, which the pane doesn't show, is
/// neither saved nor offered a name for.
#[test]
fn save_picture_without_an_id_takes_nothing_from_a_collapsed_groups_row() {
    let (mut s, group) = inbox();
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    let m = std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&head.id).unwrap());
    let mut a = mailcraft_model::Attachment::new("logo.png", "image/png", b"\x89PNG\r\n\x1a\nbytes".to_vec());
    a.content_id = "logo@example.org".into();
    a.inline = true;
    m.attachments.push(a);
    m.body.html = Some("<img src=\"cid:logo@example.org\">".into());
    run(&mut s, "mail.select", json!({"id": head.id}));
    assert!(s.on_collapsed_group());
    let params = json!({"src": "cid:logo@example.org"});
    assert!(s.run("mail.savePicture", &params).is_err(), "the group's row is no message being read");
    assert_eq!(crate::cmd::mail::save_picture::suggested_name(&s, &params), None);
    // Named, it is saved.
    assert!(s.run("mail.savePicture", &json!({"id": head.id, "src": "cid:logo@example.org"})).is_ok());
}
