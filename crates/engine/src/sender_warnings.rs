// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! **Sender warnings** in a session: the **known correspondents** gathered from the mailbox and
//! kept up to date, and each message's warnings worked out when it is read and kept until what
//! they were measured against changes ([`Session::sender_warnings`]). The rules themselves are
//! `mailcraft_model::sender_warnings`; nothing here is stored in the mailbox file.
//!
//! The known correspondents are the contacts' addresses and whoever mail in Sent Items or the
//! Outbox went to. The same set says whose pictures sender images may ask for
//! ([`Session::knows`]). What an agent put there doesn't count: an address an agent gave a
//! contact ([`Contact::owner_addresses`]), and mail an agent's command put into Sent Items or the
//! Outbox ([`Message::by_agent`], [`mark_agent_mail`]), so an agent can't quiet a warning. Nor
//! does what an agent took away: the name and addresses the owner's contact had, and whom the
//! owner's sent mail went to ([`Message::sent_by_owner`]), still count.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Weak};

use mailcraft_html::{Block, BlockKind};
use mailcraft_model::chunk_follower::{ChangedChunk, ChunkFollower};
use mailcraft_model::sender_warnings::{self, Facts, FactsBuilder, Warning};
use mailcraft_model::{Account, Contact, FolderKind, Id, Mailbox, Message, auth_results};

use crate::Session;

/// Most messages whose warnings are kept; past that all of them are forgotten at once, and worked
/// out again as they are next asked for.
// ponytail: dropping all is cheaper than ordering them; keep an order if refilling ever shows.
const MAX_KEPT: usize = 4_000;

/// The addresses the owner knows: the contacts', and whoever mail in Sent Items or the Outbox
/// (on its way there) went to. Gathered once for a mailbox; after that a change of it (an undo
/// too) reads only the chunks of its messages that changed.
#[derive(Default)]
struct Known {
    /// The mailbox ([`Session::openings`]), the version of it an undo or redo put in place
    /// ([`Session::restored`]) and its revision, that they were last brought up to date at.
    at: Option<(u64, u64, u64)>,
    /// The contacts read, and their addresses with their names. Holding them makes any change to
    /// one a new one (`Arc::make_mut`), so comparing them with the mailbox's finds what changed.
    contacts: BTreeMap<Id, Arc<Contact>>,
    of_contacts: HashSet<String>,
    contact_names: Vec<(String, String)>,
    /// What may be the owner's of a contact an agent touched ([`Contact::doubted_addresses`]).
    doubted: Vec<(String, String)>,
    /// Whoever mail in Sent Items or the Outbox went to (by address alone: the name the owner
    /// wrote is not the correspondent's own), with how many of those messages went to each.
    written_to: HashMap<String, u32>,
    /// Per chunk of the map of messages ([`mailcraft_model::Messages::chunks`]): the addresses
    /// each of its messages in `outgoing` went to, with the message as it was read, held weakly. A
    /// change reads only the chunks it changed, and in those only the messages it changed (#2594:
    /// the background bringing one message of a chunk whole read every address in it again).
    chunks: ChunkFollower<Vec<Sent>>,
    /// The folders whose mail went out (Sent Items, the Outbox) when the chunks were read.
    outgoing: HashSet<Id>,
    /// Counts the changes to what is known (or to the owner's accounts): what was worked out
    /// against it is worked out again.
    generation: u64,
    /// The owner's accounts as they were last read (address, name, shared), each followed by
    /// its aliases under the owner's name on it (not its send-as addresses, #1313), then what its
    /// server says its mailbox takes mail at ([`FactsBuilder::accounts`]).
    accounts: Vec<(String, String, bool)>,
    /// The domains the owner added to their organisation, as they were last read.
    organisation_domains: Vec<String>,
}

impl Known {
    fn contains(&self, address: &str) -> bool {
        self.of_contacts.contains(address) || self.written_to.contains_key(address)
    }

    /// Brought up to date with the mailbox of `session`.
    fn update(&mut self, session: &Session) {
        let at = (session.openings(), session.restored(), session.rev());
        if self.at == Some(at) {
            return;
        }
        // Another mailbox, or another version of it, which may hold others below `next`.
        let fresh = self.at.is_none_or(|(openings, restored, _)| (openings, restored) != (at.0, at.1));
        self.at = Some(at);
        let mailbox = &session.mailbox;
        let accounts: Vec<(String, String, bool)> = mailbox
            .accounts
            .iter()
            .flat_map(|a| {
                let own = std::iter::once((a.email.trim().to_lowercase(), a.display_name.clone(), a.is_shared()));
                own.chain(a.aliases().map(|s| (s.email.trim().to_lowercase(), a.display_name.clone(), false)))
                    .chain(a.server_addresses().map(|address| (address.trim().to_lowercase(), a.display_name.clone(), a.is_shared())))
            })
            .collect();
        if accounts != self.accounts {
            self.accounts = accounts;
            self.changed();
        }
        if mailbox.organisation_domains != self.organisation_domains {
            self.organisation_domains = mailbox.organisation_domains.clone();
            self.changed();
        }
        let same = self.contacts.len() == mailbox.contacts.len()
            && self.contacts.iter().zip(&mailbox.contacts).all(|((was, kept), (id, now))| was == id && Arc::ptr_eq(kept, now));
        if fresh || !same {
            self.contacts = mailbox.contacts.clone();
            // Of a contact an agent made or gave an address, only what the owner had given it.
            self.contact_names = self.contacts.values().flat_map(|c| c.known_addresses()).collect();
            self.doubted = self.contacts.values().flat_map(|c| c.doubted_addresses()).collect();
            self.of_contacts = self.contact_names.iter().map(|(address, _)| address.clone()).collect();
            self.changed();
        }
        let outgoing: HashSet<Id> =
            mailbox.folders.iter().filter(|f| matches!(f.kind, FolderKind::Sent | FolderKind::Outbox)).map(|f| f.id).collect();
        // Other folders the mail went out from: every chunk read again.
        if outgoing != self.outgoing {
            self.outgoing = outgoing;
            self.chunks.clear();
            if !self.written_to.is_empty() {
                self.written_to.clear();
                self.changed();
            }
        }
        let mut moved = false;
        // What no longer counts is forgotten once all that does is counted: someone written to from
        // one chunk before and from another now is known throughout, and isn't a change.
        let step = self.chunks.step(&mailbox.messages);
        let mut before: Vec<Sent> = step.gone.into_iter().flatten().collect();
        for ChangedChunk { chunk, was } in step.changed {
            // What was read of the chunk before, by message: one that is the same allocation
            // now went to the same people, and isn't read again.
            let mut was: HashMap<Id, Sent> = was.into_iter().flatten().map(|s| (s.id, s)).collect();
            let mut sent: Vec<Sent> = Vec::new();
            // A draft moved into the Outbox has gone to nobody: its recipients aren't known
            // for it, or Send would let a lookalike in it go unasked (#1747). Nor are those of
            // mail an agent put there: the owner didn't write to them.
            // (And those of the owner's own that an agent took out of there still are.)
            for m in chunk.values().filter(|m| m.sent_by_owner || (self.outgoing.contains(&m.folder) && !m.draft && !m.by_agent)) {
                // (One that changed stays in `was`: what it went to before is forgotten at the end,
                // once what every message goes to now is counted.)
                if was.get(&m.id).is_some_and(|s| std::ptr::eq(s.message.as_ptr(), Arc::as_ptr(m)))
                    && let Some(same) = was.remove(&m.id)
                {
                    sent.push(same);
                    continue;
                }
                let addresses: Vec<String> = m.to.iter().chain(&m.cc).chain(&m.bcc).map(|a| a.email.trim().to_lowercase()).collect();
                for address in &addresses {
                    let n = self.written_to.entry(address.clone()).or_default();
                    moved |= *n == 0;
                    *n = n.saturating_add(1);
                }
                sent.push(Sent { id: m.id, message: Arc::downgrade(m), addresses });
            }
            // (Those of it that changed, went, or no longer count.)
            before.extend(was.into_values());
            self.chunks.keep(chunk, sent);
        }
        for s in before {
            moved |= forget(&mut self.written_to, s.addresses);
        }
        if moved {
            self.changed();
        }
    }

    fn changed(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }
}

/// A message of a chunk that went out, as [`Known`] read it: the addresses it went to.
struct Sent {
    id: Id,
    message: Weak<Message>,
    addresses: Vec<String>,
}

/// `addresses` no longer counted among those mail went to: whether one of them is now no one's.
fn forget(written_to: &mut HashMap<String, u32>, addresses: Vec<String>) -> bool {
    let mut gone = false;
    for address in addresses {
        if let Some(n) = written_to.get_mut(&address) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                written_to.remove(&address);
                gone = true;
            }
        }
    }
    gone
}

/// Marks the mail an agent's command put into Sent Items or an Outbox ([`Message::by_agent`]),
/// whatever path it took there (`mail.move`, `mail.copy`, `file.import`, a .pst, a mailbox file
/// opened), and mail there whose recipients it changed: its recipients don't become known
/// correspondents, so an agent can't quiet the sender or send warnings for an address by filing
/// mail to it among the owner's sent mail. And notes the owner's own mail its command took out of
/// there ([`Message::sent_by_owner`]): whom the owner wrote to stays known, or an agent could
/// quiet the warning about an address made to look like theirs by archiving that mail.
/// [`Session::run`] checks what agents do.
pub(crate) fn mark_agent_mail(before: &Mailbox, after: &mut Mailbox) {
    let outgoing = |mb: &Mailbox| -> HashSet<Id> {
        mb.folders.iter().filter(|f| matches!(f.kind, FolderKind::Sent | FolderKind::Outbox)).map(|f| f.id).collect()
    };
    let (was_out, now_out) = (outgoing(before), outgoing(after));
    let mut taken_out: Vec<(Id, bool)> = Vec::new();
    for (k, chunk) in after.messages.chunks() {
        if was_out == now_out && before.messages.chunks().get(k).is_some_and(|old| Arc::ptr_eq(old, chunk)) {
            continue;
        }
        for (id, m) in chunk.iter() {
            // (Worked out here, never taken from a file the command opened.)
            let owners = before
                .messages
                .get(id)
                .is_some_and(|old| (old.sent_by_owner || (placed(old, &was_out) && !old.by_agent && !old.draft)) && same_recipients(old, m));
            let note = owners && !now_out.contains(&m.folder);
            if m.sent_by_owner != note {
                taken_out.push((*id, note));
            }
        }
    }
    for id in newly_in(before, after, &now_out, &was_out) {
        // The owner's own, taken out by an agent and put back, is still the owner's.
        let back = before.messages.get(&id).zip(after.messages.get(&id)).is_some_and(|(old, m)| old.sent_by_owner && same_recipients(old, m));
        if back {
            continue;
        }
        if let Ok(m) = after.message_mut(id) {
            m.by_agent = true;
        }
    }
    for (id, note) in taken_out {
        if let Ok(m) = after.message_mut(id) {
            m.sent_by_owner = note;
        }
    }
}

/// Whether `m` is in one of `folders`, or comes back to one when its snooze ends. (Either: mail
/// moved out of the Snoozed folder keeps its snooze until the next look at them.)
fn placed(m: &Message, folders: &HashSet<Id>) -> bool {
    folders.contains(&m.folder) || m.snooze.is_some_and(|z| z.waiting() && folders.contains(&z.from))
}

fn same_recipients(a: &Message, b: &Message) -> bool {
    a.to == b.to && a.cc == b.cc && a.bcc == b.bcc
}

/// The messages of `after` in one of the folders `into` ([`placed`]) that an agent put there since
/// `before`: not there then (`was`: those folders as they were), or addressed to others now. Mail
/// that was there, to the same people, stays whose it was. Reads only the chunks of the messages
/// that changed.
pub(crate) fn newly_in(before: &Mailbox, after: &Mailbox, into: &HashSet<Id>, was: &HashSet<Id>) -> Vec<Id> {
    if into.is_empty() {
        return Vec::new();
    }
    // A folder that became one the mail went out from: its mail is looked at too, changed or not.
    let every = !into.is_subset(was);
    let mut found = Vec::new();
    for (k, chunk) in after.messages.chunks() {
        if !every && before.messages.chunks().get(k).is_some_and(|old| Arc::ptr_eq(old, chunk)) {
            continue;
        }
        for (id, m) in chunk.iter().filter(|(_, m)| placed(m, into)) {
            let stayed = before.messages.get(id).is_some_and(|old| {
                // (An agent's, and unmarked now: put in its place by a file, say.)
                placed(old, was) && (m.by_agent || !old.by_agent) && same_recipients(old, m)
            });
            if !stayed {
                found.push(*id);
            }
        }
    }
    found
}

/// How much of an `Authentication-Results` header a fingerprint reads: the rules read
/// no more than this of it (`auth_results`, 4,000 characters), and it is hashed for every row.
const MAX_RESULTS_HASHED: usize = 4_096;

/// What a message's warnings were worked out from: who sent it, where it is and the server of
/// its account, what that server said, and whether its body is here. The body's links are
/// fingerprinted on their own ([`html_print`]), only when they are looked at. `vouched`: of mail from
/// an address of the owner's, whether the server vouches for it ([`auth_results::vouched`], worked
/// out each time, as it reads more of the header than is hashed here); `rev` the mailbox's revision
/// for one it doesn't, whose copy in Sent Items may come or go.
fn fingerprint(m: &Message, account: Option<&Account>, vouched: Option<bool>, rev: u64) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (m.id, m.account, m.folder, &m.from.name, &m.from.email, m.uid == 0 && m.server.is_none()).hash(&mut hasher);
    account.map(|a| (a.kind, a.incoming.as_ref().map(|server| &server.host))).hash(&mut hasher);
    // (Every one of them: a provider's verdict may be in a lower one than the topmost.)
    for v in m.header_values("Authentication-Results") {
        v.as_bytes().get(..MAX_RESULTS_HASHED).unwrap_or(v.as_bytes()).hash(&mut hasher);
    }
    (vouched, if vouched == Some(false) { rev } else { 0 }).hash(&mut hasher);
    (m.body.html.as_ref().map(String::len), m.body_is_kept()).hash(&mut hasher);
    hasher.finish()
}

/// A fingerprint of the HTML of `m`, whose links the warnings read.
fn html_print(m: &Message) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    m.body.html.hash(&mut hasher);
    hasher.finish()
}

/// What tells one body from another without reading it: the message, the mailbox's revision,
/// the body's length and where it is in memory. A body that is put in place comes with a new
/// revision; one that is handed in from outside the mailbox, at another place.
fn html_at(m: &Message, rev: u64) -> (Id, u64, usize, usize) {
    let html = m.body.html.as_deref().unwrap_or("");
    (m.id, rev, html.len(), html.as_ptr().addr())
}

/// A message's warnings as they were worked out.
struct Kept {
    fingerprint: u64,
    generation: u64,
    /// The body's links were looked at, in the body of this [`html_print`].
    links: Option<u64>,
    warnings: Arc<Vec<Warning>>,
}

/// The sender warnings of a session ([`Session::sender_warnings`]). In memory only.
#[derive(Default)]
pub struct SenderChecks {
    known: Known,
    /// What the warnings are measured against, and the generation of `known` it was made at.
    facts: Option<(u64, Arc<Facts>)>,
    kept: HashMap<Id, Kept>,
    /// The last body fingerprinted ([`html_at`]) and its [`html_print`]: the pane asks for the
    /// same message's warnings more than once a frame, and its body is read once.
    last_html: Option<((Id, u64, usize, usize), u64)>,
}

impl SenderChecks {
    /// The facts for the generation `known` is at, made again when it moved on.
    fn facts(&mut self) -> Arc<Facts> {
        let generation = self.known.generation;
        if let Some((at, facts)) = &self.facts
            && *at == generation
        {
            return facts.clone();
        }
        let known = &self.known;
        let mut b = FactsBuilder::default()
            .accounts_by(known.accounts.iter().map(|(address, name, shared)| (address.as_str(), name.as_str(), *shared)))
            .organisation_domains(known.organisation_domains.iter().map(String::as_str));
        for (address, name) in &known.contact_names {
            b.known(address, name);
        }
        for address in known.written_to.keys() {
            b.known(address, "");
        }
        for (address, name) in &known.doubted {
            b.doubted(address, name);
        }
        let facts = Arc::new(b.build());
        self.facts = Some((generation, facts.clone()));
        facts
    }
}

/// Each link of `blocks` as its text and where it goes, adjacent pieces of one link's text put
/// together, inside tables too; at most [`sender_warnings::MAX_LINKS`] of them.
pub fn links(blocks: &[Block]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    gather(blocks, &mut out, 0);
    out
}

/// The links of `html` in every look its style sheets give it (AU3-14): a pane of each width and
/// theme its `@media` rules tell apart ([`mailcraft_html::media_envs`]), each link once, at most
/// [`sender_warnings::MAX_LINKS`]. A deceptive link that only a narrow pane or a dark window shows
/// is judged as one the default look shows. With them comes whether every look was looked at:
/// not when the message has more than are tried.
pub fn links_in_every_look(html: &str) -> (Vec<(String, String)>, bool) {
    let lists = mailcraft_html::media_lists(html);
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let (envs, every) = mailcraft_html::media_envs(&lists);
    for env in envs {
        for link in links(&mailcraft_html::parse_in(html, &env).blocks) {
            if out.len() >= sender_warnings::MAX_LINKS {
                return (out, every);
            }
            if seen.insert(link.clone()) {
                out.push(link);
            }
        }
    }
    (out, every)
}

fn gather(blocks: &[Block], out: &mut Vec<(String, String)>, depth: usize) {
    if depth > 16 {
        return;
    }
    for block in blocks {
        if out.len() >= sender_warnings::MAX_LINKS {
            return;
        }
        if let BlockKind::Table(table) = &block.kind {
            for cell in table.rows.iter().flat_map(|r| &r.cells) {
                gather(&cell.blocks, out, depth + 1);
            }
            continue;
        }
        let mut current: Option<(String, String)> = None;
        for span in &block.spans {
            match (&span.link, &mut current) {
                (Some(url), Some((text, href))) if href.as_str() == &**url => {
                    if text.len() < 4_096 {
                        text.push_str(&span.text);
                    }
                }
                (Some(url), _) => {
                    out.extend(current.take());
                    current = Some((span.text.clone(), url.to_string()));
                }
                (None, _) => out.extend(current.take()),
            }
        }
        out.extend(current);
    }
}

impl Session {
    /// Whether the owner knows `address` (in lower case): it is one of the contacts', or mail in
    /// Sent Items went to it.
    pub fn knows(&mut self, address: &str) -> bool {
        let mut checks = std::mem::take(&mut self.sender_checks);
        checks.known.update(self);
        let known = checks.known.contains(address);
        self.sender_checks = checks;
        known
    }

    /// What the warnings are measured against, brought up to date with the mailbox: the send
    /// warnings (#509) use the same known correspondents as the sender warnings.
    pub(crate) fn known_facts(&mut self) -> Arc<Facts> {
        let mut checks = std::mem::take(&mut self.sender_checks);
        checks.known.update(self);
        let facts = checks.facts();
        self.sender_checks = checks;
        facts
    }

    /// The sender warnings of `m` (`mailcraft_model::sender_warnings`): with its links looked at
    /// when `links` is set and its body is here. Worked out once and kept, until the message, or
    /// what they are measured against (the contacts, Sent Items, the owner's accounts), changes.
    pub fn sender_warnings(&mut self, m: &Message, links: bool) -> Arc<Vec<Warning>> {
        let mut checks = std::mem::take(&mut self.sender_checks);
        checks.known.update(self);
        let generation = checks.known.generation;
        let account = self.mailbox.account(m.account);
        let facts = checks.facts();
        let vouched = facts.is_own(&m.from.email).then(|| auth_results::vouched(self.mailbox.receiver(m.account), m));
        let print = fingerprint(m, account, vouched, self.rev());
        let html = links.then(|| {
            let at = html_at(m, self.rev());
            match checks.last_html {
                Some((seen, print)) if seen == at => print,
                _ => {
                    let print = html_print(m);
                    checks.last_html = Some((at, print));
                    print
                }
            }
        });
        if let Some(kept) = checks.kept.get(&m.id)
            && kept.fingerprint == print
            && kept.generation == generation
            && (html.is_none() || kept.links == html)
        {
            let warnings = kept.warnings.clone();
            self.sender_checks = checks;
            return warnings;
        }
        let kind = self.mailbox.folder(m.folder).map(|f| f.kind);
        let body = links.then(|| m.body.html.as_deref().map(links_in_every_look)).flatten();
        // (What the owner sent from here is theirs, whatever the server it came back through says or
        // doesn't: its links aren't checked.)
        let body = body.filter(|(pairs, _)| vouched != Some(false) || pairs.is_empty() || !self.sent_by_the_owner(m));
        let pairs = body.as_ref().map(|(pairs, _)| pairs.iter().map(|(text, href)| (text.as_str(), href.as_str())));
        let mut warnings = sender_warnings::check(m, self.mailbox.receiver(m.account), kind, &facts, pairs);
        // A look not checked may hold a link that goes somewhere else (AU3-14): said, before the
        // External tag, where the links are judged at all.
        if body.as_ref().is_some_and(|(_, every)| !every)
            && !matches!(kind, Some(FolderKind::Sent | FolderKind::Drafts | FolderKind::Outbox))
            && vouched != Some(true)
        {
            let at = warnings.iter().position(|w| matches!(w, Warning::External { .. })).unwrap_or(warnings.len());
            warnings.insert(at, Warning::LinksUnchecked);
        }
        let warnings = Arc::new(warnings);
        if checks.kept.len() >= MAX_KEPT {
            checks.kept.clear();
        }
        checks.kept.insert(m.id, Kept { fingerprint: print, generation, links: html, warnings: warnings.clone() });
        self.sender_checks = checks;
        warnings
    }

    /// Whether `m`, from an address of the owner's, is known to be a message they sent: this program had a
    /// message of its Message-ID, from that address and with the very body, taken by a server to be sent
    /// ([`Message::went_from_here`]; its server may file it under another id, #2864). The Message-ID alone says nothing, as whoever got the message knows
    /// it; nor does a message's lying in Sent Items, where an import or an agent may have put it.
    fn sent_by_the_owner(&self, m: &Message) -> bool {
        let bare = |id: &str| id.trim().trim_matches(['<', '>']).to_string();
        let id = bare(&m.message_id);
        if id.is_empty() {
            return false;
        }
        let words = |html: &str| html.split_whitespace().collect::<String>();
        let html = words(m.body.html.as_deref().unwrap_or_default());
        self.mailbox
            .messages
            .values()
            .filter(|o| o.went_from_here && !o.draft && (bare(&o.message_id) == id || bare(&o.sent_id) == id))
            .filter(|o| o.from.email.trim().eq_ignore_ascii_case(m.from.email.trim()))
            .take(4)
            .filter_map(|o| self.loaded_message(o.id).ok())
            .any(|o| words(o.body.html.as_deref().unwrap_or_default()) == html)
    }
}

#[cfg(test)]
#[path = "sender_warnings_follow_tests.rs"]
mod follow_tests;

#[cfg(test)]
#[path = "sender_warnings_known_tests.rs"]
mod known_tests;
