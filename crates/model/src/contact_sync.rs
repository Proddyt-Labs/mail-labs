// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Contacts folders, and the changes to their contacts that a server is yet to be told (#1917).
//!
//! Every contact is kept in exactly one contacts folder: one of an account's
//! ([`ContactFolder`], in [`crate::Mailbox::contact_folders`]), or On this computer
//! ([`Contact::folder`] 0). A change made here to a contact of a folder that a server keeps is
//! made in the mailbox at once and noted in [`crate::Mailbox::contact_changes`]
//! ([`ContactChange`]): the server's copy as it was (`base`) and which fields the owner changed.
//! Only those fields are sent ([`ContactOp::fields`]), so what a server keeps and MailCraft
//! doesn't show is never written over.
//!
//! Plain data, like [`crate::remote`]: the engine says what is to go ([`ContactsUpload`],
//! `sync.contactChanges`), a host with sockets sends it and brings back what the server said
//! ([`ContactsUploaded`], `sync.applyContactChanges`). All of it is hostile: it comes from a
//! server, a mailbox file or a command's parameters, and is cut to size before it is kept.

use std::collections::BTreeSet;

use mailcraft_time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::remote::{RemoteContact, key, line, mailbox};
use crate::{Account, Contact, Id, Labeled, MAX_NAME, PostalAddress};

/// Most contacts folders kept of one account.
pub const MAX_CONTACT_FOLDERS: usize = 250;
/// Most changes to contacts that may wait for servers at once. One more is refused, with a
/// reason, never dropped.
pub const MAX_CONTACT_CHANGES: usize = 5_000;
/// Most changes one [`ContactsUpload`] carries: the rest go with the next.
pub const MAX_CONTACT_OPS: usize = 50;
/// Longest delta position kept of a folder (a server's link or token).
pub const MAX_DELTA: usize = 4_096;
/// What reads an Exchange server's contacts, as a number kept with what it read
/// ([`ContactFolder::read_as`]): one more whenever a contact read again could come out otherwise
/// (another field asked for or read, a fault in reading or merging one put right), so that each
/// folder is read again by the version that has it, though nothing in the folder changed.
pub const EWS_CONTACT_READER: u32 = 1;
/// How long a contacts folder of an Exchange server counts as read while its server says nothing
/// in it changed (seconds): a day, as its calendars do. Whatever a position misses is put right
/// by then, for one whole read a day.
pub const EWS_CONTACTS_STAND: i64 = 86_400;
/// The wait after the first failure in a row, and the longest (seconds).
pub const FIRST_WAIT: i64 = 30;
pub const LONGEST_WAIT: i64 = 900;
/// Longest text kept of why a server didn't take a change.
const MAX_WHY: usize = 300;

/// Whose a contacts folder is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderOwner {
    /// The account's own.
    #[default]
    Own,
    /// A shared mailbox's that the account opens, by the mailbox's address.
    Mailbox(String),
    /// A folder a person shared with the account's owner, by that person's address.
    Person(String),
}

impl FolderOwner {
    pub fn is_own(&self) -> bool {
        *self == FolderOwner::Own
    }

    /// The address of the mailbox the folder is in; `None` for the account's own.
    pub fn address(&self) -> Option<&str> {
        match self {
            FolderOwner::Own => None,
            FolderOwner::Mailbox(a) | FolderOwner::Person(a) => Some(a),
        }
    }

    /// The same, with an address from outside that is an address; `None` when it isn't one.
    pub fn tidied(&self) -> Option<FolderOwner> {
        let clean = |a: &str| Some(mailbox(a)).filter(|a| !a.is_empty());
        match self {
            FolderOwner::Own => Some(FolderOwner::Own),
            FolderOwner::Mailbox(a) => clean(a).map(FolderOwner::Mailbox),
            FolderOwner::Person(a) => clean(a).map(FolderOwner::Person),
        }
    }
}

/// A contacts folder of an account: its own contacts (and their subfolders), a shared mailbox's,
/// or one another person shared.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContactFolder {
    pub id: Id,
    /// The account whose sign-in reads and writes it.
    pub account: Id,
    /// What the server calls it; empty for the main contacts folder of its owner (the account's
    /// own, or the mailbox's or person's of [`ContactFolder::owner`]).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remote: String,
    pub name: String,
    /// The folder above it here; 0 for one at the top.
    #[serde(skip_serializing_if = "is_no_id")]
    pub parent: Id,
    #[serde(skip_serializing_if = "FolderOwner::is_own")]
    pub owner: FolderOwner,
    /// The account may change its contacts. A folder it may only read refuses changes here.
    pub writable: bool,
    /// Where the server's list of changes was last read up to; empty until it was.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub delta: String,
    /// How many by-id confirmation windows this book has spent: its own reads step the window
    /// along, so a deletion waiting behind the window is reached even when other reads — the
    /// days on screen, another account's books — run between two reads of this book
    /// (#1270 review round 37).
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub confirm_cursor: u64,
    /// What read the contacts up to `delta` ([`EWS_CONTACT_READER`]), and when it read them all
    /// (Unix seconds): of an Exchange server account's folder alone, which isn't read again while
    /// its server says nothing in it changed. 0 in a file from before they were kept.
    #[serde(skip_serializing_if = "is_no_reader")]
    pub read_as: u32,
    #[serde(skip_serializing_if = "is_no_time")]
    pub read_at: i64,
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

fn is_no_reader(reader: &u32) -> bool {
    *reader == 0
}

fn is_no_time(at: &i64) -> bool {
    *at == 0
}

/// The name a main contacts folder is given until its server says another.
pub const MAIN_FOLDER_NAME: &str = "Contacts";

impl ContactFolder {
    /// The account's own main contacts folder, before a server has named it.
    pub fn main(account: Id) -> ContactFolder {
        ContactFolder { account, name: MAIN_FOLDER_NAME.into(), writable: true, ..Default::default() }
    }

    /// Whether what was read of it from an Exchange server still stands at `now`, should nothing
    /// in it have changed since `delta`: read by this version's reader, less than
    /// [`EWS_CONTACTS_STAND`] ago (and not later than now, by a clock put back).
    pub fn read_stands(&self, now: i64) -> bool {
        !self.delta.is_empty() && self.read_as == EWS_CONTACT_READER && (0..EWS_CONTACTS_STAND).contains(&now.saturating_sub(self.read_at))
    }

    /// It is the main contacts folder of its owner.
    pub fn is_main(&self) -> bool {
        self.remote.is_empty()
    }

    /// Cut to size, as everything from outside is: `None` for one that can't be a folder (its
    /// owner's address is none, or it has an id that can't be read, which must not be taken for
    /// the main folder's none).
    pub fn tidied(mut self) -> Option<ContactFolder> {
        let had = !self.remote.is_empty();
        self.remote = key(&self.remote);
        if had && self.remote.is_empty() {
            return None;
        }
        self.name = line(&self.name, MAX_NAME);
        if self.name.is_empty() {
            self.name = MAIN_FOLDER_NAME.into();
        }
        self.owner = self.owner.tidied()?;
        self.delta = delta(&self.delta);
        Some(self)
    }
}

/// A delta position from outside: as it came, or nothing when it couldn't be one.
pub fn delta(text: &str) -> String {
    let text = text.trim();
    if text.len() > MAX_DELTA || text.chars().any(|c| c.is_control() || c.is_whitespace()) { String::new() } else { text.to_string() }
}

/// A contacts folder as a server lists it ([`crate::remote::ContactsDownload::folder`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RemoteContactFolder {
    /// What the server calls it; empty for the main contacts folder of its owner.
    pub id: String,
    pub name: String,
    /// What the server calls the folder above it; empty for one at the top.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub parent: String,
    #[serde(skip_serializing_if = "FolderOwner::is_own")]
    pub owner: FolderOwner,
    pub writable: bool,
}

/// A field of a contact that a server keeps and a change may carry. What is kept here alone
/// (whether it is a favourite, its keys, its vCard UID, where it was imported from) is none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContactField {
    DisplayName,
    First,
    Middle,
    Last,
    Nickname,
    Company,
    /// The job title.
    Title,
    Department,
    Emails,
    Phones,
    Addresses,
    Websites,
    Birthday,
    Notes,
    Categories,
}

impl ContactField {
    pub const ALL: [ContactField; 15] = [
        ContactField::DisplayName,
        ContactField::First,
        ContactField::Middle,
        ContactField::Last,
        ContactField::Nickname,
        ContactField::Company,
        ContactField::Title,
        ContactField::Department,
        ContactField::Emails,
        ContactField::Phones,
        ContactField::Addresses,
        ContactField::Websites,
        ContactField::Birthday,
        ContactField::Notes,
        ContactField::Categories,
    ];

    /// Whether `a` and `b` differ in this field.
    pub fn differs(self, a: &Contact, b: &Contact) -> bool {
        match self {
            ContactField::DisplayName => a.display_name != b.display_name,
            ContactField::First => a.first != b.first,
            ContactField::Middle => a.middle != b.middle,
            ContactField::Last => a.last != b.last,
            ContactField::Nickname => a.nickname != b.nickname,
            ContactField::Company => a.company != b.company,
            ContactField::Title => a.title != b.title,
            ContactField::Department => a.department != b.department,
            ContactField::Emails => a.emails != b.emails,
            ContactField::Phones => a.phones != b.phones,
            ContactField::Addresses => a.addresses != b.addresses,
            ContactField::Websites => a.websites != b.websites,
            ContactField::Birthday => a.birthday != b.birthday,
            ContactField::Notes => a.notes != b.notes,
            ContactField::Categories => a.categories != b.categories,
        }
    }

    /// Give `to` this field as `from` has it.
    pub fn copy(self, from: &Contact, to: &mut Contact) {
        match self {
            ContactField::DisplayName => to.display_name.clone_from(&from.display_name),
            ContactField::First => to.first.clone_from(&from.first),
            ContactField::Middle => to.middle.clone_from(&from.middle),
            ContactField::Last => to.last.clone_from(&from.last),
            ContactField::Nickname => to.nickname.clone_from(&from.nickname),
            ContactField::Company => to.company.clone_from(&from.company),
            ContactField::Title => to.title.clone_from(&from.title),
            ContactField::Department => to.department.clone_from(&from.department),
            ContactField::Emails => to.emails.clone_from(&from.emails),
            ContactField::Phones => to.phones.clone_from(&from.phones),
            ContactField::Addresses => to.addresses.clone_from(&from.addresses),
            ContactField::Websites => to.websites.clone_from(&from.websites),
            ContactField::Birthday => to.birthday = from.birthday,
            ContactField::Notes => to.notes.clone_from(&from.notes),
            ContactField::Categories => to.categories.clone_from(&from.categories),
        }
        // (A list and what of it waits for a place go together.)
        to.waiting.copy(self, &from.waiting);
    }

    /// The fields `a` and `b` differ in.
    pub fn changed(a: &Contact, b: &Contact) -> BTreeSet<ContactField> {
        ContactField::ALL.into_iter().filter(|f| f.differs(a, b)).collect()
    }

    /// Changed in both places: the server's version `theirs` with the fields the owner changed
    /// here (`mine`'s `changed`). Everything else is the server's (ADR: field by field).
    pub fn merged(mine: &Contact, theirs: &Contact, changed: &BTreeSet<ContactField>) -> Contact {
        let mut out = theirs.clone();
        for field in changed {
            field.copy(mine, &mut out);
        }
        out
    }
}

/// What a waiting change does to a contact on its server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContactChangeKind {
    /// A contact made here (or put into a server's folder) that the server doesn't have yet.
    #[default]
    Create,
    /// One the server has that was changed here: [`ContactChange::fields`].
    Change,
    /// One the server has that was deleted here.
    Delete,
}

/// A change made here to a contact of a folder a server keeps, which that server is yet to be
/// told. The change is in the mailbox already; this is the note that it has to go up. One note a
/// contact at most: a second change to the same contact before the first went is the same note,
/// worked out again against the server's copy, and one taken back is none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContactChange {
    /// The account whose server is to be told.
    pub account: Id,
    pub kind: ContactChangeKind,
    /// The contact here; for a deletion, the id it had.
    pub contact: Id,
    /// The contacts folder here it is in (for a deletion: was in).
    pub folder: Id,
    /// What the server calls it; empty for a new one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remote: String,
    /// For a change: the fields the owner changed (those that differ from `base`).
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub fields: BTreeSet<ContactField>,
    /// For a change or a deletion: the contact as the server has it. Put back when the server
    /// refuses for good.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<Box<Contact>>,
    /// How many times in a row the server couldn't be told.
    #[serde(skip_serializing_if = "is_zero")]
    pub attempts: u32,
    /// Not to be tried again before this (Unix seconds); 0 for at once.
    #[serde(skip_serializing_if = "is_zero_time")]
    pub next_try: Timestamp,
    /// The server said once that the account may not do this: tried once more after the owner
    /// was asked for the permission, and given up when refused again.
    #[serde(skip_serializing_if = "is_false")]
    pub denied: bool,
    /// Why it didn't go the last time, for the owner to read.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// Tried at least once (an answer said so, other than that the server took nothing): it may
    /// have reached the server whatever that answer was. Only a new contact that was sent (`base`
    /// then holds what was sent) is taken for one the server lists under a name not heard yet.
    #[serde(skip_serializing_if = "is_false")]
    pub sent: bool,
    /// For a new contact: when the server said it made it but not what it calls it (Unix
    /// seconds); 0 for not. Not sent again (that could make it twice) until a download shows it,
    /// or a whole list of its folder read after that doesn't
    /// ([`crate::remote::ContactsDownload::read_at`]).
    #[serde(skip_serializing_if = "is_zero_time")]
    pub unconfirmed: Timestamp,
    /// For a new contact that was sent: when an answer last said it was tried (Unix seconds).
    /// Only a list read after that can say the server doesn't have it.
    #[serde(skip_serializing_if = "is_zero_time")]
    pub tried: Timestamp,
    /// For a new contact of a contacts server (CardDAV): the address it is made at, chosen once:
    /// as the command that makes it ends, or else as it is first sent. Making it twice makes one
    /// then. Empty for any other.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub place: String,
    /// For a new contact of a contacts server: a contacts server had a card of it before, with
    /// more in it than is kept here, perhaps (an Undo of its deletion, a move).
    #[serde(skip_serializing_if = "is_false")]
    pub again: bool,
    /// For a new contact of a contacts server that was moved there from a contacts server: it is made
    /// with the card it had, or not at all (it stays on this computer then).
    #[serde(skip_serializing_if = "is_false")]
    pub moved: bool,
    /// The one request of it handed out to a contacts server (CardDAV) with no answer yet: its card
    /// is looked at before anything more is sent, a deletion too, and [`ContactChange::stands`] says what
    /// stands.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsure: Option<Box<Unsure>>,
}

/// What was sent of a contact and may or may not have arrived ([`ContactChange::unsure`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Unsure {
    /// The contact as it was here when its card was sent; none when only its deletion was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent: Option<Box<Contact>>,
    /// That card, as it reads back: what the server has if it arrived.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card: Option<Box<Contact>>,
    /// Its deletion was sent, and no card.
    #[serde(skip_serializing_if = "is_false")]
    pub deleted: bool,
    /// The server said it took the card.
    #[serde(skip_serializing_if = "is_false")]
    pub arrived: bool,
    /// The mark (a hash) of the card that was sent, to tell it from one somebody changed since in
    /// what isn't shown here.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mark: String,
    /// The mark of what that card says and isn't shown here (a photo, which number is the preferred
    /// one): a server that writes the rest its own way leaves this as it was.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub rest: String,
    /// Its move away was refused, so it is nowhere but here: when its card is gone from the server it
    /// stays on this computer.
    #[serde(skip_serializing_if = "is_false")]
    pub back: bool,
    /// The owner was told that the server's card of it can't be read.
    #[serde(skip_serializing_if = "is_false")]
    pub told: bool,
}

impl ContactChange {
    /// Whether the contact is in the folder this is a note of. Where a new one isn't (deleted, or
    /// its move undone), the note is the record that what was sent of it isn't wanted.
    pub fn wanted(&self, mailbox: &crate::Mailbox) -> bool {
        mailbox.contact(self.contact).is_some_and(|c| c.folder == self.folder)
    }

    /// The fields of the contact that stay as they are `here` now that the server turns out to have
    /// `theirs`; every other is the server's. And whether the owner is to hear of it: the server
    /// has something else than what was sent, and it can't be told which came first.
    ///
    /// With nothing sent that may have arrived, those the owner changed. Else what was sent is
    /// the owner's word only as far as it didn't arrive:
    /// - changed here since it was sent: here. (Taken back to what it was before is no change,
    ///   unless what was sent did arrive.)
    /// - the server said it took it: the server's, be it what was sent or a later change there.
    /// - nobody knows, and the field is as it was before it was sent: here, and it goes again.
    ///   Nothing is overwritten that the owner didn't see.
    /// - nobody knows, and it is neither: the server's stands, as a change there may never be
    ///   overwritten unseen, and the owner is told.
    pub fn stands(&self, here: &Contact, theirs: &Contact) -> (BTreeSet<ContactField>, bool) {
        let Some((sent, card, arrived)) = self.unsure.as_deref().and_then(|u| Some((u.sent.as_deref()?, u.card.as_deref()?, u.arrived))) else {
            return (self.fields.clone(), false);
        };
        // (Of a new contact, whatever the server has under its address is what was sent, or later.)
        let base = self.base.as_deref().filter(|_| self.kind != ContactChangeKind::Create);
        let arrived = arrived || base.is_none();
        let was_sent = |f: &ContactField| base.is_none_or(|b| f.differs(b, card));
        let mut told = false;
        let stays = |f: &ContactField| {
            let as_before = base.is_some_and(|b| !f.differs(b, theirs));
            if f.differs(here, sent) {
                // Changed here since.
                let back = base.is_some_and(|b| !f.differs(here, b));
                // (Another field that is as it was sent doesn't say this one arrived: it may be so
                // by chance, or somebody changed this one after it did.)
                let stays = !back || arrived || (was_sent(f) && !f.differs(card, theirs));
                told |= !stays && !as_before;
                return stays;
            }
            if !was_sent(f) || arrived || !f.differs(card, theirs) {
                return false;
            }
            told |= !as_before;
            as_before
        };
        (ContactField::ALL.into_iter().filter(stays).collect(), told)
    }
}

/// How long a change waits after failing `attempts` times in a row (seconds): 30 s, doubling,
/// 15 minutes at most; longer when the server asked for that, a day at most.
pub fn wait_after(attempts: u32, asked: Option<u32>) -> i64 {
    let own = FIRST_WAIT.saturating_mul(1i64 << attempts.saturating_sub(1).min(10)).min(LONGEST_WAIT);
    own.max(i64::from(asked.unwrap_or(0)).min(86_400))
}

/// One thing a server is asked to do to a contact ([`ContactsUpload`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContactOp {
    pub kind: ContactChangeKind,
    /// The contact here (for the answer to find it again).
    pub contact: Id,
    /// What the server calls it; empty for a new one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remote: String,
    /// The server's folder: what it calls it (empty: its owner's main contacts folder) and whose
    /// it is (the account's own, or the mailbox at that address).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub folder: String,
    #[serde(skip_serializing_if = "FolderOwner::is_own")]
    pub owner: FolderOwner,
    /// The fields to write: all of them for a new contact, those the owner changed for a
    /// change, none for a deletion. A field not named is never written.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub fields: BTreeSet<ContactField>,
    /// The contact's values (its `change_key` the server's mark of the version changed).
    pub values: RemoteContact,
    /// For a change of the addresses: those its server was last known to have
    /// ([`with_addresses_that_came`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub known_addresses: Option<Vec<PostalAddress>>,
    /// For a change of the e-mail addresses, and of the phone numbers: those its server was last
    /// known to have, in its order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub known_emails: Vec<Labeled>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub known_phones: Vec<Labeled>,
    /// For a change: [`Contact::list_edits`] as this was handed out. Never sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub list_edits: Option<[u32; 3]>,
}

/// The lists a read can change here while the owner's change to them waits: it gives them the
/// server's order ([`in_their_order`]) and what another device added ([`addresses_merged`]).
const READ_INTO: [ContactField; 3] = [ContactField::Emails, ContactField::Phones, ContactField::Addresses];

/// The owner changed `c`, which was `was`: counted for each of those lists that isn't the same now
/// ([`Contact::list_edits`]). One that no server has isn't read, and has no such count.
pub fn count_edits(was: &Contact, c: &mut Contact) {
    let mut count = was.list_edits;
    for (edits, field) in count.iter_mut().zip(READ_INTO) {
        if !was.origin.id.is_empty() && field.differs(was, c) {
            *edits = edits.wrapping_add(1);
        }
    }
    c.list_edits = count;
}

impl ContactOp {
    /// `sent`, the contact this carried, with each list the owner hasn't changed since as reads left
    /// it `here`: that is still what was sent, and no change to send.
    pub fn as_read_since(&self, sent: &Contact, here: &Contact) -> Contact {
        let mut out = sent.clone();
        let Some(edits) = self.list_edits else { return out };
        for ((field, then), now) in READ_INTO.iter().zip(edits).zip(here.list_edits) {
            if then == now && self.fields.contains(field) {
                field.copy(here, &mut out);
            }
        }
        out.waiting = Waiting::default();
        out
    }
}

/// Whether two e-mail addresses or phone numbers are the same one, whatever their labels.
pub fn same_value(a: &Labeled, b: &Labeled) -> bool {
    a.value.trim().eq_ignore_ascii_case(b.value.trim())
}

/// Whether two postal addresses are the same entry of the server's: by its key or, from a server
/// that gives none, by what they say.
pub fn same_entry(a: &PostalAddress, b: &PostalAddress) -> bool {
    a.key == b.key && (!a.key.is_empty() || a.text() == b.text())
}

/// Where in `there` each of `list` is (`same`), each at a place of its own: of several alike, first
/// the one that is just the same.
fn places<T: PartialEq>(list: &[T], there: &[T], same: impl Fn(&T, &T) -> bool) -> Vec<Option<usize>> {
    places_left(vec![None; list.len()], list, there, same)
}

/// [`places`] for those of `list` that have none in `places` yet, among what is left of `there`.
fn places_left<T: PartialEq>(mut places: Vec<Option<usize>>, list: &[T], there: &[T], same: impl Fn(&T, &T) -> bool) -> Vec<Option<usize>> {
    let mut free: Vec<usize> = (0..there.len()).filter(|i| !places.contains(&Some(*i))).collect();
    for exact in [true, false] {
        for (place, a) in places.iter_mut().zip(list).filter(|(place, _)| place.is_none()) {
            let is = |i: &usize| there.get(*i).is_some_and(|t| same(a, t) && (!exact || a == t));
            *place = free.iter().position(is).map(|at| free.remove(at));
        }
    }
    places
}

/// The most pairs of two lists that are weighed against each other, to bound the work; longer
/// ones are taken as [`places`] pairs them off.
const MAX_PAIRINGS: usize = 1 << 16;

/// [`places`] of `list` in `known`, paired off from the top down; `None` when that leaves one out
/// or parts two that are just the same: `list` was put in another order.
fn in_order<T: PartialEq>(list: &[T], known: &[T], same: impl Fn(&T, &T) -> bool) -> Option<Vec<Option<usize>>> {
    let any = places(list, known, &same);
    let width = known.len().saturating_add(1);
    let cells = list.len().saturating_add(1).saturating_mul(width);
    if cells > MAX_PAIRINGS {
        return any.iter().flatten().is_sorted().then_some(any);
    }
    // (How many pairs, and how many of them just the same: the most in order from `list[i]` and
    // `known[j]` on.)
    let mut most = vec![(0usize, 0usize); cells];
    let at = |most: &[(usize, usize)], i: usize, j: usize| most.get(i * width + j).copied().unwrap_or_default();
    let with = |(pairs, exact): (usize, usize), a: &T, k: &T| (pairs + 1, exact + usize::from(a == k));
    for (i, a) in list.iter().enumerate().rev() {
        for (j, k) in known.iter().enumerate().rev() {
            let pair = if same(a, k) { with(at(&most, i + 1, j + 1), a, k) } else { (0, 0) };
            let best = pair.max(at(&most, i + 1, j)).max(at(&most, i, j + 1));
            if let Some(cell) = most.get_mut(i * width + j) {
                *cell = best;
            }
        }
    }
    let all = any.iter().zip(list).filter_map(|(place, a)| Some((a, known.get((*place)?)?))).fold((0, 0), |sum, (a, k)| with(sum, a, k));
    if at(&most, 0, 0) < all {
        return None;
    }
    let mut out = vec![None; list.len()];
    let (mut i, mut j) = (0, 0);
    while let (Some(a), Some(k)) = (list.get(i), known.get(j)) {
        let best = at(&most, i, j);
        if same(a, k) && best == with(at(&most, i + 1, j + 1), a, k) {
            if let Some(place) = out.get_mut(i) {
                *place = Some(j);
            }
            (i, j) = (i + 1, j + 1);
        } else if best == at(&most, i + 1, j) {
            i += 1;
        } else {
            j += 1;
        }
    }
    Some(out)
}

/// Whether what `list` and `known` both have (`same`) stands in another order in `list`: it can't be
/// paired off from the top down without leaving one out, or parting two that are just the same.
pub fn reordered<T: PartialEq>(list: &[T], known: &[T], same: impl Fn(&T, &T) -> bool) -> bool {
    in_order(list, known, same).is_none()
}

/// Puts what `mine` shares with `theirs` (`places`, there) in the order it has there. What `theirs`
/// doesn't have (new or corrected here) keeps its place in the list.
fn put_in_order_of<T: Clone>(mine: &mut [T], places: &[Option<usize>]) {
    let mut had: Vec<(usize, T)> = places.iter().zip(&*mine).filter_map(|(place, a)| Some(((*place)?, a.clone()))).collect();
    had.sort_by_key(|(place, _)| *place);
    let slots = mine.iter_mut().zip(places).filter(|(_, place)| place.is_some());
    for ((slot, _), (_, a)) in slots.zip(had) {
        *slot = a;
    }
}

/// Puts the owner's list `mine` in the order of the server's, `theirs`, where that isn't the order
/// the server was last known to have it in (`known`) and the owner didn't put it in another (#3041).
pub fn in_their_order<T: Clone + PartialEq>(mine: &mut [T], known: &[T], theirs: &[T], same: impl Fn(&T, &T) -> bool) {
    if let Some(was) = in_order(mine, known, &same)
        && reordered(theirs, known, &same)
    {
        // (Of one value twice, each goes where the one it was in `known` went.)
        let went = places(known, theirs, &same);
        let through = was.into_iter().map(|k| went.get(k?).copied().flatten()).collect();
        let places = places_left(through, mine, theirs, same);
        put_in_order_of(mine, &places);
    }
}

/// The owner's list `mine`, which waits to go up, with the addresses another device added to those
/// of `theirs` (the server's, each under its key), or changed there, since the server was last
/// known to have `known` (#3105): the list says nothing about them, so they stay.
///
/// - One changed there and as it was here takes the place of what it was.
/// - One at the place of an address the owner added is that one, which arrived or was added there
///   too: the owner's words stand, and it is given its key, so that what the entry hides stays.
/// - Any other that is new there goes beside the owner's. One that says what its entry did when it
///   was read isn't new, nor is one at the place of one of `mine` or `known` that has no entry of
///   its own there.
///
/// One that arrived with its answer lost and was edited here since can't be told from another
/// device's: both are kept, rather than one lost. One removed there goes up again with the list.
pub fn with_addresses_that_came(mine: &[PostalAddress], known: &[PostalAddress], theirs: &[PostalAddress]) -> Vec<PostalAddress> {
    let place = |a: &PostalAddress| [&a.street, &a.city, &a.region, &a.postal_code, &a.country].map(|part| part.trim().to_string());
    // (A key alone tells nothing: its entry may say another address now. Its text here may have been
    // tidied, what it was read as is as the server has it.)
    let as_read = |b: &PostalAddress, a: &PostalAddress| b.key == a.key && b.read_as == a.read_as;
    let as_known = |a: &PostalAddress| known.iter().any(|k| as_read(k, a) || (k.key == a.key && k.text() == a.text()));
    // (Another entry there is `b`'s: under its key or, for one with none yet, that says just the same.)
    let own_entry = |b: &PostalAddress, a: &PostalAddress| {
        let is = |t: &PostalAddress| if b.key.is_empty() { t.text() == b.text() } else { t.key == b.key };
        theirs.iter().any(|t| t.key != a.key && place(t) == place(a) && is(t))
    };
    let has = |list: &[PostalAddress], a: &PostalAddress| list.iter().any(|b| as_read(b, a) || (place(b) == place(a) && !own_entry(b, a)));
    let mut out = mine.to_vec();
    for came in theirs.iter().filter(|a| !a.key.is_empty() && !as_known(a)) {
        let untouched = |m: &PostalAddress| known.iter().any(|k| k.key == m.key && k.text() == m.text());
        // (There under a new key: the server gave its entries others, and this one's is another's.)
        let moved = |m: &PostalAddress| theirs.iter().any(|t| t.key != m.key && place(t) == place(m) && !as_known(t));
        // (One known under another key that no longer says it: given this one, not changed.)
        let says = |list: &[PostalAddress], key: &str| list.iter().any(|a| a.key == key && a.text() == came.text());
        let renumbered = known.iter().any(|k| !k.key.is_empty() && says(known, &k.key) && !says(theirs, &k.key));
        if !renumbered && let Some(old) = out.iter_mut().find(|m| m.key == came.key && untouched(m) && !moved(m)) {
            *old = came.clone();
            // The owner added the same here: once is enough.
            out.retain(|o| !o.key.is_empty() || o.text() != came.text());
            continue;
        }
        // (Of two at one place, the one that says just what the owner's does.)
        let added = |m: &PostalAddress| {
            m.key.is_empty() && place(m) == place(came) && (m.text() == came.text() || !theirs.iter().any(|t| t.text() == m.text()))
        };
        let own = out.iter().position(added);
        // (An address here that says just that and has no such entry there is this one.)
        let here = |m: &PostalAddress| m.text() == came.text() && !theirs.iter().any(|t| t.key == m.key && t.text() == m.text());
        if own.is_none() && (out.iter().any(here) || has(known, came) || has(&out, came)) {
            continue;
        }
        // The key names this address now.
        for m in out.iter_mut().filter(|m| m.key == came.key) {
            *m = m.text();
        }
        match own.and_then(|i| out.get_mut(i)) {
            Some(own) => (own.key, own.read_as) = (came.key.clone(), came.read_as.clone()),
            None => out.push(came.clone()),
        }
    }
    out
}

/// [`with_addresses_that_came`], each where the server has it unless the owner put the list in
/// another order (#3041).
pub fn addresses_merged(mine: &[PostalAddress], known: &[PostalAddress], theirs: &[PostalAddress]) -> Vec<PostalAddress> {
    let mut out = with_addresses_that_came(mine, known, theirs);
    if !reordered(mine, known, same_entry) {
        let places = places(&out, theirs, same_entry);
        put_in_order_of(&mut out, &places);
    }
    out
}

/// The changes to an account's contacts that its server is to be told now, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContactsUpload {
    pub account: Id,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    pub ops: Vec<ContactOp>,
}

impl ContactsUpload {
    pub fn for_account(mut self, account: &Account) -> ContactsUpload {
        self.account = account.id;
        self.email = account.email.trim().to_string();
        self
    }
}

/// What a server made of one [`ContactOp`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContactResult {
    /// Done.
    Done,
    /// The server no longer has the contact: a deletion is done, a change makes it again.
    Gone,
    /// Refused for good: what the server has is put back here, and the owner told.
    Refused,
    /// The account may not do this: the owner is asked for the permission once.
    Denied,
    /// Not now (offline, busy, an error of the server's): tried again later.
    #[default]
    Failed,
}

impl ContactResult {
    /// What an answer with HTTP status `status` (0: no answer) to an op of `kind` comes to.
    /// `None` for 401: the sign-in was refused, the upload stops there
    /// ([`ContactsUploaded::token_refused`]) and the op waits as it was.
    pub fn of_status(kind: ContactChangeKind, status: u16) -> Option<ContactResult> {
        Some(match status {
            200..=299 => ContactResult::Done,
            401 => return None,
            403 => ContactResult::Denied,
            404 | 410 => ContactResult::Gone,
            409 if kind == ContactChangeKind::Change => ContactResult::Refused,
            400 | 412 | 413 => ContactResult::Refused,
            _ => ContactResult::Failed,
        })
    }
}

/// What became of one [`ContactOp`], with the op itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContactOutcome {
    pub op: ContactOp,
    pub result: ContactResult,
    /// What the server calls the contact now (a new one) and its mark of the version it has.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remote: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub change_key: String,
    /// The HTTP status of the answer; 0 when there was none.
    #[serde(skip_serializing_if = "is_no_status")]
    pub status: u16,
    /// Why not, in words for the owner; never anything that was sent.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// How many seconds the server asked to be left alone, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<u32>,
    /// The server took nothing of the op, whatever `status` says (a refusal made to a sign-in the
    /// account no longer has, #2328): a new contact that failed so was not sent.
    #[serde(skip_serializing_if = "is_false")]
    pub taken_nothing: bool,
}

impl ContactOutcome {
    /// Cut to size, as everything from outside is.
    pub fn tidy(&mut self) {
        self.op.remote = key(&self.op.remote);
        self.op.folder = key(&self.op.folder);
        self.op.values.tidy();
        self.remote = key(&self.remote);
        self.change_key = key(&self.change_key);
        self.error = line(&self.error, MAX_WHY);
    }
}

/// What a server made of a [`ContactsUpload`]: an outcome for every op that was tried, in order.
/// An op without one wasn't tried, and waits as before.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContactsUploaded {
    pub account: Id,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    pub outcomes: Vec<ContactOutcome>,
    /// The server stopped taking the sign-in part-way (401): a new one is needed for the rest.
    #[serde(skip_serializing_if = "is_false")]
    pub token_refused: bool,
}

impl ContactsUploaded {
    pub fn for_account(mut self, account: &Account) -> ContactsUploaded {
        self.account = account.id;
        self.email = account.email.trim().to_string();
        self
    }
}

fn is_no_id(id: &Id) -> bool {
    *id == 0
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_zero_time(t: &Timestamp) -> bool {
    *t == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_no_status(s: &u16) -> bool {
    *s == 0
}

/// Where Microsoft Graph keeps a contact's lists (#1917): three e-mail addresses; one mobile, two
/// home and two business numbers; one business, one home and one other postal address; one web
/// page. Each is the position of the entry in the contact's own list (empty ones have none). What
/// has no place there isn't sent, and stays on this computer ([`keep_graph_overflow`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphPlaces {
    pub emails: Vec<usize>,
    pub mobile: Option<usize>,
    pub home_phones: Vec<usize>,
    pub business_phones: Vec<usize>,
    pub business_address: Option<usize>,
    pub home_address: Option<usize>,
    pub other_address: Option<usize>,
    pub website: Option<usize>,
}

impl GraphPlaces {
    /// Whether the phone number at `at` has a place.
    pub fn has_phone(&self, at: usize) -> bool {
        self.mobile == Some(at) || self.home_phones.contains(&at) || self.business_phones.contains(&at)
    }

    /// Whether the postal address at `at` has a place.
    pub fn has_address(&self, at: usize) -> bool {
        [self.business_address, self.home_address, self.other_address].contains(&Some(at))
    }
}

/// Where an Exchange server keeps a contact's lists (#962): three e-mail addresses; phone numbers
/// under its own keys — one mobile, two home and two business ones, and one each for a pager, an
/// assistant, the company's main number, a car number, three kinds of fax, and a callback, ISDN,
/// primary, radio, telex and TTY number; one business, one
/// home and one other postal address; one web page. A number whose label names one of those kinds
/// takes that key, and any later one of that kind has none, as Graph has no place for a second
/// mobile (#2302): under another key it would come back with that key's label. The rest follow
/// Graph's rule, home first, the others as business numbers. What has no place stays on this
/// computer ([`keep_ews_overflow`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EwsPlaces {
    /// Each e-mail address that fits, and the key the server holds it under: `EmailAddress1` for
    /// a work address, `EmailAddress2` for a home one, `EmailAddress3` for the rest — a read
    /// labels the keys the same way, so an address keeps its label across a round trip.
    pub emails: Vec<(usize, &'static str)>,
    /// Each phone number that fits, and the key the server holds it under.
    pub phones: Vec<(usize, &'static str)>,
    /// Each postal address that fits, and its key: "Business", "Home" or "Other".
    pub addresses: Vec<(usize, &'static str)>,
    /// The web page that fits: the server's `BusinessHomePage`.
    pub website: Option<usize>,
}

impl EwsPlaces {
    /// Whether the phone number at `at` has a place.
    pub fn has_phone(&self, at: usize) -> bool {
        self.phones.iter().any(|(a, _)| *a == at)
    }

    /// Whether the postal address at `at` has a place.
    pub fn has_address(&self, at: usize) -> bool {
        self.addresses.iter().any(|(a, _)| *a == at)
    }

    /// The key the server holds the phone number at `at` under.
    pub fn phone_key(&self, at: usize) -> Option<&'static str> {
        self.phones.iter().find(|(a, _)| *a == at).map(|(_, key)| *key)
    }

    /// The key the server holds the postal address at `at` under.
    pub fn address_key(&self, at: usize) -> Option<&'static str> {
        self.addresses.iter().find(|(a, _)| *a == at).map(|(_, key)| *key)
    }

    /// The entries that fit, by their position in the contact's own lists.
    fn positions(&self) -> Places {
        Places {
            emails: self.emails.iter().map(|(at, _)| *at).collect(),
            phones: self.phones.iter().map(|(at, _)| *at).collect(),
            addresses: self.addresses.iter().map(|(at, _)| *at).collect(),
            websites: self.website.into_iter().collect(),
        }
    }
}

/// The key an Exchange server holds a phone number under on its label alone, when the server has
/// a key of its own for that kind of number.
fn ews_phone_key(label: &str) -> Option<&'static str> {
    let is = |kinds: &[&str]| kinds.iter().any(|kind| label.trim().eq_ignore_ascii_case(kind));
    if is(&["mobile", "cell"]) {
        Some("MobilePhone")
    } else if is(&["home fax", "homefax"]) {
        Some("HomeFax")
    } else if is(&["business fax", "work fax", "office fax"]) {
        Some("BusinessFax")
    } else if is(&["other fax", "fax"]) {
        Some("OtherFax")
    } else if is(&["pager"]) {
        Some("Pager")
    } else if is(&["assistant"]) {
        Some("AssistantPhone")
    } else if is(&["company", "company main"]) {
        Some("CompanyMainPhone")
    } else if is(&["car"]) {
        Some("CarPhone")
    } else if is(&["callback"]) {
        Some("Callback")
    } else if is(&["isdn"]) {
        Some("Isdn")
    } else if is(&["primary"]) {
        Some("PrimaryPhone")
    } else if is(&["radio"]) {
        Some("RadioPhone")
    } else if is(&["telex"]) {
        Some("Telex")
    } else if is(&["tty", "tty/tdd"]) {
        Some("TtyTddPhone")
    } else {
        None
    }
}

/// The label a read gives the e-mail address an Exchange server holds under `key`.
pub fn ews_email_label(key: &str) -> &'static str {
    match key {
        "EmailAddress1" => "work",
        "EmailAddress2" => "home",
        _ => "other",
    }
}

/// The label a read gives the phone number an Exchange server holds under `key`.
pub fn ews_phone_label(key: &str) -> &'static str {
    match key {
        "BusinessPhone" | "BusinessPhone2" => "business",
        "HomePhone" | "HomePhone2" => "home",
        "MobilePhone" => "mobile",
        "BusinessFax" => "business fax",
        "HomeFax" => "home fax",
        "OtherFax" => "other fax",
        "Pager" => "pager",
        "AssistantPhone" => "assistant",
        "CompanyMainPhone" => "company",
        "CarPhone" => "car",
        "Callback" => "callback",
        "Isdn" => "isdn",
        "PrimaryPhone" => "primary",
        "RadioPhone" => "radio",
        "Telex" => "telex",
        "TtyTddPhone" => "tty",
        _ => "other",
    }
}

/// The label a read gives the postal address an Exchange server holds under `key`.
pub fn ews_address_label(key: &str) -> &'static str {
    match key {
        "Business" => "business",
        "Home" => "home",
        _ => "other",
    }
}

/// Exchange's places for `emails`, `phones`, `addresses` and `websites`: each address under the
/// key its label names (work, home, other — the keys a read labels back the same way), the rest
/// into the free keys in order; each number whose label names a kind the server has a key for — when
/// more than one is so labelled, the first takes the key and any later one has no place —, then the
/// first two home numbers, the first other one, and the first two of the rest as business numbers;
/// the first work (or business) address, the first home one, and the first of the others; the
/// first web page.
pub fn ews_places(emails: &[Labeled], phones: &[Labeled], addresses: &[PostalAddress], websites: &[String]) -> EwsPlaces {
    ews_places_as(emails, phones, addresses, websites, false)
}

/// [`ews_places`]; with `before_2302` as MailCraft gave them before #2302, when a later number of
/// a kind with a key of its own took a business key if one was free ([`keep_ews_overflow`]).
fn ews_places_as(emails: &[Labeled], phones: &[Labeled], addresses: &[PostalAddress], websites: &[String], before_2302: bool) -> EwsPlaces {
    let is = |label: &str, kinds: &[&str]| kinds.iter().any(|kind| label.trim().eq_ignore_ascii_case(kind));
    let filled = |list: &[Labeled]| {
        list.iter().enumerate().filter(|(_, e)| !e.value.trim().is_empty()).map(|(at, e)| (at, e.label.clone())).collect::<Vec<_>>()
    };
    let mut left = filled(phones);
    let mut taken: Vec<(usize, &'static str)> = Vec::new();
    let claim = |at: usize, key: &'static str, left: &mut Vec<(usize, String)>, taken: &mut Vec<(usize, &'static str)>| {
        if left.iter().any(|(a, _)| *a == at) && !taken.iter().any(|(_, k)| *k == key) {
            left.retain(|(a, _)| *a != at);
            taken.push((at, key));
        }
    };
    // Each number whose label names a key of its own; the first such number for that key.
    for (at, label) in &left.clone() {
        if let Some(key) = ews_phone_key(label) {
            claim(*at, key, &mut left, &mut taken);
        }
    }
    // A later one of such a kind has no place (#2302): under a home, other or business key the
    // server would give it back with that key's label, so it stays here, as Graph's second mobile.
    if !before_2302 {
        left.retain(|(_, label)| ews_phone_key(label).is_none());
    }
    for key in ["HomePhone", "HomePhone2"] {
        if let Some(at) = left.iter().position(|(_, label)| is(label, &["home"])).map(|at| left[at].0) {
            claim(at, key, &mut left, &mut taken);
        }
    }
    if let Some(at) = left.iter().position(|(_, label)| is(label, &["other"])).map(|at| left[at].0) {
        claim(at, "OtherTelephone", &mut left, &mut taken);
    }
    for key in ["BusinessPhone", "BusinessPhone2"] {
        if let Some(at) = left.iter().position(|(_, label)| !is(label, &["home", "other"])).map(|at| left[at].0) {
            claim(at, key, &mut left, &mut taken);
        }
    }
    let business_address = addresses.iter().position(|a| is(&a.label, &["work", "business"]));
    let home_address = addresses.iter().position(|a| is(&a.label, &["home"]));
    let other_address = (0..addresses.len()).find(|at| Some(*at) != business_address && Some(*at) != home_address);
    let address = |at: Option<usize>, key: &'static str| at.map(|at| (at, key)).into_iter().collect::<Vec<_>>();
    // E-mail keys carry labels of their own (`EmailAddress1` reads back as "work"): a labelled
    // address takes its key, so an unchanged address keeps the label it was read with.
    let mut left_email = filled(emails);
    let mut emails_taken: Vec<(usize, &'static str)> = Vec::new();
    for (label, key) in [("work", "EmailAddress1"), ("business", "EmailAddress1"), ("home", "EmailAddress2"), ("other", "EmailAddress3")] {
        if let Some(at) = left_email.iter().position(|(_, l)| is(l, &[label])).map(|at| left_email[at].0) {
            claim(at, key, &mut left_email, &mut emails_taken);
        }
    }
    for key in ["EmailAddress1", "EmailAddress2", "EmailAddress3"] {
        if let Some((at, _)) = left_email.first() {
            claim(*at, key, &mut left_email, &mut emails_taken);
        }
    }
    emails_taken.sort_by_key(|(at, _)| *at);
    EwsPlaces {
        emails: emails_taken,
        phones: taken,
        addresses: [address(business_address, "Business"), address(home_address, "Home"), address(other_address, "Other")].concat(),
        website: websites.iter().position(|w| !w.trim().is_empty()),
    }
}

/// The entries of a contact its server's form has a place for, by their position in the
/// contact's own lists ([`GraphPlaces::positions`], [`EwsPlaces::positions`]).
#[derive(Clone, Debug, Default)]
struct Places {
    emails: Vec<usize>,
    phones: Vec<usize>,
    addresses: Vec<usize>,
    websites: Vec<usize>,
}

impl GraphPlaces {
    /// The entries that fit, by their position in the contact's own lists.
    fn positions(&self) -> Places {
        let mut phones = self.mobile.into_iter().collect::<Vec<_>>();
        phones.extend(&self.home_phones);
        phones.extend(&self.business_phones);
        Places {
            emails: self.emails.clone(),
            phones,
            addresses: [self.business_address, self.home_address, self.other_address].into_iter().flatten().collect(),
            websites: self.website.into_iter().collect(),
        }
    }
}

/// Graph's places for `emails`, `phones`, `addresses` and `websites`, in their order: the first
/// three addresses; the first mobile (or cell) number, the first two home ones, the first two of
/// the rest that aren't mobile; the first work (or business) address, the first home one, and the
/// first of the others; the first web page.
pub fn graph_places(emails: &[Labeled], phones: &[Labeled], addresses: &[PostalAddress], websites: &[String]) -> GraphPlaces {
    let is = |label: &str, kinds: &[&str]| kinds.iter().any(|kind| label.trim().eq_ignore_ascii_case(kind));
    let filled = |list: &[Labeled]| {
        list.iter().enumerate().filter(|(_, e)| !e.value.trim().is_empty()).map(|(at, e)| (at, e.label.clone())).collect::<Vec<_>>()
    };
    let phones = filled(phones);
    let mobile = phones.iter().find(|(_, label)| is(label, &["mobile", "cell"])).map(|(at, _)| *at);
    let home_phones = phones.iter().filter(|(_, label)| is(label, &["home"])).take(2).map(|(at, _)| *at).collect();
    let business_phones = phones.iter().filter(|(_, label)| !is(label, &["home", "mobile", "cell"])).take(2).map(|(at, _)| *at).collect();
    let business_address = addresses.iter().position(|a| is(&a.label, &["work", "business"]));
    let home_address = addresses.iter().position(|a| is(&a.label, &["home"]));
    let other_address = (0..addresses.len()).find(|at| Some(*at) != business_address && Some(*at) != home_address);
    GraphPlaces {
        emails: filled(emails).into_iter().take(3).map(|(at, _)| at).collect(),
        mobile,
        home_phones,
        business_phones,
        business_address,
        home_address,
        other_address,
        website: websites.iter().position(|w| !w.trim().is_empty()),
    }
}

/// Entries kept here that would fit on the server and that it doesn't have (#3113): it let a place
/// go, and the change that gives them that place couldn't be noted yet, waits to go up, or was
/// refused. What of a contact's lists its server holds is otherwise told from where the entries fit
/// ([`graph_places`], [`ews_places`]): one with a place is there, one without is kept here. These
/// are the exception, by their value, so that a read never takes one for an entry the server
/// deleted. This computer's only: never sent or shown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Waiting {
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "few")]
    emails: Vec<Labeled>,
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "few")]
    phones: Vec<Labeled>,
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "few")]
    addresses: Vec<PostalAddress>,
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "few")]
    websites: Vec<String>,
    /// The lists whose change the server refused for good: not sent again by themselves until the
    /// contact changes there, the owner changes the list, or the account is given a permission.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    refused: BTreeSet<ContactField>,
}

/// Most entries of one list that can wait: no server has more places for one ([`EwsPlaces`]).
const MOST_PLACES: usize = 32;

/// A list of a mailbox file, cut to what can wait.
fn few<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    let mut list = Vec::<T>::deserialize(d)?;
    list.truncate(MOST_PLACES);
    Ok(list)
}

impl Waiting {
    pub fn is_empty(&self) -> bool {
        ContactField::ALL.into_iter().all(|f| !self.has(f))
    }

    /// Whether an entry of the list `field` waits.
    pub fn has(&self, field: ContactField) -> bool {
        match field {
            ContactField::Emails => !self.emails.is_empty(),
            ContactField::Phones => !self.phones.is_empty(),
            ContactField::Addresses => !self.addresses.is_empty(),
            ContactField::Websites => !self.websites.is_empty(),
            _ => false,
        }
    }

    /// The lists with an entry that is to go up as soon as that can be noted.
    pub fn to_send(&self) -> BTreeSet<ContactField> {
        ContactField::ALL.into_iter().filter(|f| self.has(*f) && !self.refused.contains(f)).collect()
    }

    /// The server refused the list `field` for good: what of it waits stays here.
    pub fn refuse(&mut self, field: ContactField) {
        if self.has(field) {
            self.refused.insert(field);
        }
    }

    /// What was refused may be tried again. Whether anything was.
    pub fn allow(&mut self) -> bool {
        !std::mem::take(&mut self.refused).is_empty()
    }

    /// What `from` has of the list `field`.
    fn copy(&mut self, field: ContactField, from: &Waiting) {
        match field {
            ContactField::Emails => self.emails.clone_from(&from.emails),
            ContactField::Phones => self.phones.clone_from(&from.phones),
            ContactField::Addresses => self.addresses.clone_from(&from.addresses),
            ContactField::Websites => self.websites.clone_from(&from.websites),
            _ => return,
        }
        if from.refused.contains(&field) {
            self.refused.insert(field);
        } else {
            self.refused.remove(&field);
        }
    }
}

/// Whether two entries' text is the same.
fn same_text(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Whether two entries' text is the same as an Exchange server is sent it: words with one space
/// between them, whatever white space they have here.
fn same_words(a: &str, b: &str) -> bool {
    fn words(text: &str) -> impl Iterator<Item = &str> {
        text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty())
    }
    let (mut a, mut b) = (words(a), words(b));
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => {}
            _ => return false,
        }
    }
}

/// One of a contact's lists: the list, those of it that wait, where its entries fit, when two of
/// them are the same, and whether one says anything.
struct ListOf<T> {
    list: fn(&mut Contact) -> &mut Vec<T>,
    waiting: fn(&mut Waiting) -> &mut Vec<T>,
    places: fn(&Places) -> &Vec<usize>,
    same: fn(&T, &T) -> bool,
    filled: fn(&T) -> bool,
}

/// Something done to each of a contact's lists.
trait EachList {
    fn list<T: Clone>(&mut self, of: &ListOf<T>);

    fn each(&mut self) {
        let (same, filled) = (|a: &Labeled, b: &Labeled| same_text(&a.value, &b.value), |e: &Labeled| !e.value.trim().is_empty());
        self.list(&ListOf { list: |c| &mut c.emails, waiting: |w| &mut w.emails, places: |p| &p.emails, same, filled });
        self.list(&ListOf { list: |c| &mut c.phones, waiting: |w| &mut w.phones, places: |p| &p.phones, same, filled });
        self.list(&ListOf {
            list: |c| &mut c.addresses,
            waiting: |w| &mut w.addresses,
            places: |p| &p.addresses,
            same: |a, b| a == b,
            filled: |_| true,
        });
        self.list(&ListOf {
            list: |c| &mut c.websites,
            waiting: |w| &mut w.websites,
            places: |p| &p.websites,
            same: |a, b| same_text(a, b),
            filled: |w| !w.trim().is_empty(),
        });
    }
}

/// [`keep_graph_overflow`] and [`keep_ews_overflow`]: what of `was` the server doesn't hold goes
/// after what `fresh` came with, and what of that has a place among those waits for it. `held` are
/// the entries of `was` with a place.
struct Keep<'a> {
    fresh: &'a mut Contact,
    was: &'a mut Contact,
    held: Places,
    of: fn(&Contact) -> Places,
}

impl EachList for Keep<'_> {
    fn list<T: Clone>(&mut self, of: &ListOf<T>) {
        let waited = (of.waiting)(&mut self.was.waiting).clone();
        let list = (of.list)(self.fresh);
        let came = list.len();
        for (at, entry) in (of.list)(self.was).iter().enumerate() {
            let here_only = !(of.places)(&self.held).contains(&at) || waited.iter().any(|w| (of.same)(w, entry));
            // (One the server has already isn't doubled.)
            if here_only && (of.filled)(entry) && !list.iter().any(|have| (of.same)(have, entry)) {
                list.push(entry.clone());
            }
        }
        let fits = (self.of)(self.fresh);
        let list = (of.list)(self.fresh);
        let waiting: Vec<T> = list.iter().enumerate().skip(came).filter(|(at, _)| (of.places)(&fits).contains(at)).map(|(_, e)| e.clone()).collect();
        (of.waiting)(&mut self.fresh.waiting).extend(waiting);
    }
}

/// `fresh`, a contact as the server just sent it, given back what `was` (the same contact here,
/// without what the owner changed and the server hasn't heard) has that the server doesn't hold,
/// after the server's own: so a fourth e-mail address, another mobile number or a second web page
/// kept here isn't lost to a server that can't hold it. One that has a place now (the server let
/// one go) is then recorded as [`Waiting`]: a change to send, and until that is through no entry
/// for a read to take away. A refusal stands while the server's copy is the one refused.
fn keep_overflow(fresh: &mut Contact, was: &Contact, held: Places, of: fn(&Contact) -> Places) {
    let mut was = was.clone();
    Keep { fresh, was: &mut was, held, of }.each();
    if fresh.origin.change_key == was.origin.change_key {
        let waiting = &mut fresh.waiting;
        let still = was.waiting.refused.iter().copied().filter(|f| waiting.has(*f)).collect();
        waiting.refused = still;
    }
}

/// A server refused a change that carried `sent`: what of that it had no place for was never asked
/// of it, and is kept beside its copy, `base` (#3113). Whether there was any that `base` lacked.
pub fn keep_unsent(mailbox: &crate::Mailbox, base: &mut Contact, sent: &Contact) -> bool {
    let Some(of) = places_of(mailbox, base) else { return false };
    let count = |c: &Contact| c.emails.len() + c.phones.len() + c.addresses.len() + c.websites.len();
    let had = count(base);
    Keep { fresh: base, was: &mut sent.clone(), held: of(sent), of }.each();
    count(base) > had
}

/// Graph's [`keep_overflow`].
pub fn keep_graph_overflow(fresh: &mut Contact, was: &Contact) {
    keep_overflow(fresh, was, graph_of(was), graph_of);
}

/// An Exchange server's [`keep_overflow`]. When no whole read of the folder was taken in since
/// #2302 (`unread`), a number of `was` has a place only when MailCraft gave it one before that as
/// well: a server written then may hold a second mobile under a business key, and not the work
/// number after it that takes that key now. Sent, answered and not read back (the read failed),
/// nothing waits to go up, so that number is kept, not taken for one the server let go. The numbers
/// a read brings come before those kept here and have their places either way, so one the server
/// lets go goes here too. After a whole read, what has a place is there: kept as well, a number the
/// server let go would go back up (#3113).
///
/// What the server does hold keeps the label it has here ([`keep_ews_labels`]).
pub fn keep_ews_overflow(fresh: &mut Contact, was: &Contact, unread: bool) {
    keep_ews_labels(fresh, was);
    let mut held = ews_of(was);
    if unread {
        let before = ews_places_as(&[], &was.phones, &[], &[], true);
        held.phones.retain(|at| before.has_phone(*at));
    }
    keep_overflow(fresh, was, held, ews_of);
}

/// One of the lists an Exchange server keeps under keys: which entry goes under which, the label a
/// read gives a key, and an entry's own label and whether two say the same whatever their labels.
struct KeyedList<T> {
    places: fn(&[T]) -> Vec<(usize, &'static str)>,
    read_as: fn(&str) -> &'static str,
    label: fn(&mut T) -> &mut String,
    same: fn(&T, &T) -> bool,
}

/// An Exchange server keeps no labels, only keys that each stand for one: a "work" number comes
/// back as "business", a second "work" e-mail address as "home", one labelled "school" as "work"
/// (#2302). So each entry `fresh` came with that is one of `was` (the same contact here), with the
/// label that one's key reads back as, is given the label it has here; the entries are given their
/// order here too, as which key one takes goes by it. An entry with another label than that was
/// moved to another key there, and one `was` doesn't have was put there: these keep what they came
/// with.
pub fn keep_ews_labels(fresh: &mut Contact, was: &Contact) {
    let same: fn(&Labeled, &Labeled) -> bool = |a, b| same_words(&a.value, &b.value);
    let label: fn(&mut Labeled) -> &mut String = |e| &mut e.label;
    KeyedList { places: |l| ews_places(l, &[], &[], &[]).emails, read_as: ews_email_label, label, same }.keep(&mut fresh.emails, &was.emails);
    KeyedList { places: |l| ews_places(&[], l, &[], &[]).phones, read_as: ews_phone_label, label, same }.keep(&mut fresh.phones, &was.phones);
    KeyedList {
        places: |l| ews_places(&[], &[], l, &[]).addresses,
        read_as: ews_address_label,
        label: |a| &mut a.label,
        same: |a, b| {
            [(&a.street, &b.street), (&a.city, &b.city), (&a.region, &b.region), (&a.postal_code, &b.postal_code), (&a.country, &b.country)]
                .iter()
                .all(|(a, b)| same_words(a, b))
        },
    }
    .keep(&mut fresh.addresses, &was.addresses);
}

/// Whether `theirs`, as an Exchange server gives it, has the e-mail addresses it was sent of `sent`:
/// each under its key and no other, whichever comes first. (One of `sent` that no key was left for
/// was never sent.)
pub fn same_ews_emails(sent: &Contact, theirs: &Contact) -> bool {
    let places = ews_places(&sent.emails, &[], &[], &[]).emails;
    places.len() == theirs.emails.len()
        && places.iter().all(|(at, key)| {
            let there = theirs.emails.iter().find(|e| e.label == ews_email_label(key));
            sent.emails.get(*at).zip(there).is_some_and(|(sent, there)| same_words(&sent.value, &there.value))
        })
}

impl<T: Clone> KeyedList<T> {
    /// The label each entry of `list` comes back with once it was sent; none for one without a place.
    fn read_back(&self, list: &[T]) -> Vec<Option<&'static str>> {
        let mut labels = vec![None; list.len()];
        for (at, key) in (self.places)(list) {
            if let Some(label) = labels.get_mut(at) {
                *label = Some((self.read_as)(key));
            }
        }
        labels
    }

    /// [`keep_ews_labels`] for one list.
    fn keep(&self, fresh: &mut Vec<T>, was: &[T]) {
        let said: Vec<String> = fresh.iter_mut().map(|entry| (self.label)(entry).clone()).collect();
        // The entries here that the server may have, and what their keys read back as.
        let mut here: Vec<(T, &str)> = was.iter().cloned().zip(self.read_back(was)).filter_map(|(entry, label)| Some((entry, label?))).collect();
        // Their order: where this list has an entry of a label, the server's (next) one of it goes.
        // One more than there were stays after the one it came after.
        let mut order: Vec<usize> = Vec::with_capacity(fresh.len());
        for (_, label) in &here {
            let next = (0..said.len()).find(|at| said.get(*at).is_some_and(|s| s == label) && !order.contains(at));
            order.extend(next);
        }
        for at in 0..said.len() {
            if !order.contains(&at) {
                let after = at.checked_sub(1).and_then(|before| order.iter().position(|o| *o == before)).map_or(0, |p| p + 1);
                order.insert(after, at);
            }
        }
        // Their labels.
        let mut list: Vec<(T, String)> = order.into_iter().filter_map(|at| Some((fresh.get(at)?.clone(), said.get(at)?.clone()))).collect();
        for (entry, said) in &mut list {
            if let Some(at) = here.iter().position(|(own, label)| label == said && (self.same)(own, entry)) {
                let (mut own, _) = here.remove(at);
                (self.label)(entry).clone_from((self.label)(&mut own));
            }
        }
        // With another entry gone or come there, one may take another key by its own label than the
        // one it is under: that label would change with a later read, so it gives way now.
        loop {
            *fresh = list.iter().map(|(entry, _)| entry.clone()).collect();
            let back = self.read_back(fresh);
            let gives_way = list.iter_mut().zip(back).find_map(|((entry, said), back)| {
                let label = (self.label)(entry);
                (label != said && back != Some(said.as_str())).then_some((label, said))
            });
            match gives_way {
                Some((label, said)) => label.clone_from(said),
                None => return,
            }
        }
    }
}

/// Where a contact's entries fit in a Microsoft account.
fn graph_of(c: &Contact) -> Places {
    graph_places(&c.emails, &c.phones, &c.addresses, &c.websites).positions()
}

/// Where a contact's entries fit on an Exchange server.
fn ews_of(c: &Contact) -> Places {
    ews_places(&c.emails, &c.phones, &c.addresses, &c.websites).positions()
}

/// Where the entries of `c` fit on its server; `None` On this computer, and for a server that
/// keeps every entry.
fn places_of(mailbox: &crate::Mailbox, c: &Contact) -> Option<fn(&Contact) -> Places> {
    match mailbox.contact_folder(c.folder).and_then(|f| mailbox.account(f.account)) {
        // A Microsoft account: its contacts are kept through Graph, with its places.
        Some(a) if a.contacts_in_graph() => Some(graph_of),
        // An Exchange server account that keeps contacts (not a shared mailbox nor an archive,
        // #2418): its fixed keys are its places (#962).
        Some(a) if a.contacts_in_ews() => Some(ews_of),
        // Other servers keep every entry, as far as MailCraft knows; one that doesn't adds its
        // places here.
        _ => None,
    }
}

/// [`waiting_of`]: what of `here` has a place (`fits`) and was here, not on the server (`server`,
/// whose entries with a place are `held`).
struct Record<'a> {
    here: &'a mut Contact,
    fits: Places,
    server: &'a mut Contact,
    held: Places,
}

impl EachList for Record<'_> {
    fn list<T: Clone>(&mut self, of: &ListOf<T>) {
        let waited = (of.waiting)(&mut self.server.waiting).clone();
        let known = (of.list)(self.server);
        // (Kept twice, once with a place and once without one: the server has it.)
        let here_only = |entry: &T| {
            let mut at = known.iter().enumerate().filter(|(_, have)| (of.same)(have, entry)).map(|(at, _)| at).peekable();
            (at.peek().is_some() && at.all(|at| !(of.places)(&self.held).contains(&at))) || waited.iter().any(|w| (of.same)(w, entry))
        };
        let here = (of.list)(self.here).iter().enumerate();
        let waiting = here.filter(|(at, e)| (of.places)(&self.fits).contains(at) && (of.filled)(e) && here_only(e)).map(|(_, e)| e.clone()).collect();
        *(of.waiting)(&mut self.here.waiting) = waiting;
    }
}

/// What of `here` waits for a place on its server, when `server` is the server's copy: the contact
/// as the server was last known to have it, with the entries it doesn't hold ([`Waiting`], and
/// those without a place). An entry of `here` that isn't in that copy is the owner's own change,
/// not one that waits.
pub fn waiting_of(mailbox: &crate::Mailbox, here: &Contact, server: &Contact) -> Waiting {
    let Some(places) = places_of(mailbox, here) else { return Waiting::default() };
    let (mut here, mut server) = (here.clone(), server.clone());
    let (fits, held) = (places(&here), places(&server));
    let refused = std::mem::take(&mut server.waiting.refused);
    Record { here: &mut here, fits, server: &mut server, held }.each();
    here.waiting.refused = refused.into_iter().filter(|f| here.waiting.has(*f)).collect();
    here.waiting
}

/// The entries of a contact that its server has no place for, by their position in the
/// contact's own lists (#1917): they are kept, and shown, on this computer only. MailCraft never
/// limits how many a contact has; this only says which of them the server can't hold.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LocalOnly {
    pub emails: Vec<usize>,
    pub phones: Vec<usize>,
    pub addresses: Vec<usize>,
    pub websites: Vec<usize>,
}

impl LocalOnly {
    pub fn is_empty(&self) -> bool {
        self.emails.is_empty() && self.phones.is_empty() && self.addresses.is_empty() && self.websites.is_empty()
    }
}

/// What of `c` its server doesn't hold: it has no place for it, or the place waits to be told
/// ([`Waiting`]). Nothing On this computer, nor for a server that keeps every entry.
pub fn local_only(mailbox: &crate::Mailbox, c: &Contact) -> LocalOnly {
    places_of(mailbox, c).map(|places| of_places(c, &places(c))).unwrap_or_default()
}

/// What of `c`, empty entries aside, has no place among `places`, or waits for it.
fn of_places(c: &Contact, places: &Places) -> LocalOnly {
    let w = &c.waiting;
    let labeled = |list: &[Labeled], places: &[usize], waits: &[Labeled]| {
        let here = |at: usize, e: &Labeled| !places.contains(&at) || waits.iter().any(|w| same_text(&w.value, &e.value));
        list.iter().enumerate().filter(|(at, e)| !e.value.trim().is_empty() && here(*at, e)).map(|(at, _)| at).collect()
    };
    let address = |at: usize, a: &PostalAddress| !a.is_empty() && (!places.addresses.contains(&at) || w.addresses.contains(a));
    let site = |at: usize, s: &str| !s.trim().is_empty() && (!places.websites.contains(&at) || w.websites.iter().any(|w| same_text(w, s)));
    LocalOnly {
        emails: labeled(&c.emails, &places.emails, &w.emails),
        phones: labeled(&c.phones, &places.phones, &w.phones),
        addresses: c.addresses.iter().enumerate().filter(|(at, a)| address(*at, a)).map(|(at, _)| at).collect(),
        websites: c.websites.iter().enumerate().filter(|(at, s)| site(*at, s)).map(|(at, _)| at).collect(),
    }
}
