// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A big move goes up in several commands, and what each of them moved is handed over before the
//! next: a run cut short in the middle (the program closed, the connection lost) leaves nothing
//! moved whose new place isn't known here, so none of it is downloaded again.

use super::*;

/// More than two commands' worth.
const MANY: u32 = 1_200;

fn full_inbox(can_move: bool) -> FakeImap {
    let mut world = imap_world();
    let inbox = (1..=MANY).map(|uid| message(uid, "\\Seen", &format!("Mail {uid}"))).collect();
    world.mailboxes = vec![mailbox("INBOX", "\\HasNoChildren", 11, inbox), mailbox("Trash", "\\HasNoChildren \\Trash", 61, Vec::new())];
    (world.can_move, world.uidplus) = (can_move, true);
    Fake::imap(world)
}

/// The whole Inbox moved to Trash here, as the engine asks for it.
fn all_of_it(imap: &FakeImap) -> SyncRequest {
    let folders = synced_folders_of(imap);
    let uids: Vec<u32> = (1..=MANY).collect();
    let ops = uids.iter().map(|uid| moving(9_000 + u64::from(*uid), "INBOX", *uid, "Trash", DELETED)).collect();
    pushing(imap, &without(folders, "INBOX", &uids), ops)
}

#[test]
fn what_one_command_moved_is_handed_over_before_the_next() {
    for (can_move, command) in [(true, "UID MOVE"), (false, "UID COPY")] {
        let imap = full_inbox(can_move);
        let request = all_of_it(&imap);
        let cancel = AtomicBool::new(false);
        let mut told: Vec<(u32, u32)> = Vec::new();
        sync_as(&request, Limits::in_pieces(), Host::default(), &cancel, &mut |piece| {
            assert_eq!(piece.errors, Vec::<String>::new());
            if told.is_empty() && !piece.moved.is_empty() {
                // (The first of them, and the server was asked for no other yet, nor to delete
                // the originals of what it copied.)
                assert_eq!((piece.moved.len(), sent(&imap, command), sent(&imap, "UID STORE")), (500, 1, 0));
                cancel.store(true, Ordering::Relaxed);
            }
            told.extend(piece.moved.iter().map(|m| (m.uid, m.new_uid)));
        });
        // Called off, it stopped between two of them, and all that was moved is told of.
        assert_eq!((sent(&imap, command), told.len()), (1, 500));
        assert_eq!(server_uids(&imap, "INBOX").len(), 700);
        assert_eq!(told.iter().map(|(_, new)| *new).collect::<BTreeSet<_>>(), server_uids(&imap, "Trash").into_iter().collect());
        assert!(told.iter().all(|(uid, _)| !server_uids(&imap, "INBOX").contains(uid)));
    }
}

#[test]
fn a_big_move_that_is_let_go_on_is_done_once_and_nothing_comes_down_again() {
    let imap = full_inbox(true);
    let request = all_of_it(&imap);
    let downloaded = downloads(&imap);
    let all = pieces(&request, Limits::in_pieces());
    assert_eq!(all.iter().map(|piece| piece.moved.len()).filter(|n| *n > 0).collect::<Vec<_>>(), [500, 500, 200]);
    assert_eq!(all.iter().map(SyncResult::new_count).sum::<usize>(), 0);
    assert_eq!((sent(&imap, "UID MOVE"), server_uids(&imap, "INBOX").len(), server_uids(&imap, "Trash").len()), (3, 0, 1_200));
    assert_eq!(downloads(&imap), downloaded);
}

/// What comes after a move (asking whether the server really took the originals away, deleting
/// other messages of the mailbox) can take a server long: what was moved is known here by then.
#[test]
fn what_was_moved_is_handed_over_before_anything_else_is_asked() {
    let imap = full_inbox(true);
    let folders = without(synced_folders_of(&imap), "INBOX", &[1, 2, 3]);
    let ops = vec![moving(9_001, "INBOX", 1, "Trash", DELETED), moving(9_002, "INBOX", 2, "Trash", DELETED), deleting("INBOX", 3)];
    let request = pushing(&imap, &folders, ops);
    let looked = sent(&imap, "UID FETCH");
    let cancel = AtomicBool::new(false);
    let (mut told, mut gone, mut stopped) = (Vec::new(), 0, false);
    sync_as(&request, Limits::in_pieces(), Host::default(), &cancel, &mut |piece| {
        assert_eq!(piece.errors, Vec::<String>::new());
        if told.is_empty() && !piece.moved.is_empty() {
            // (Which of the three are there was asked before the move; nothing was after it.)
            assert_eq!((sent(&imap, "UID MOVE"), sent(&imap, "UID FETCH") - looked, sent(&imap, "UID STORE")), (1, 1, 0));
            cancel.store(true, Ordering::Relaxed);
        }
        told.extend(piece.moved.iter().map(|m| (m.uid, m.new_uid)));
        gone += piece.deleted.len();
        stopped = piece.stopped;
    });
    told.sort_unstable();
    assert_eq!(told, [(1, 1), (2, 2)]);
    // Called off there, it deletes nothing any more: that waits for the next run.
    assert_eq!((gone, stopped, sent(&imap, "UID STORE")), (0, true, 0));
    assert!(server_uids(&imap, "INBOX").contains(&3));
}
