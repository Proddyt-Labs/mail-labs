// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Undo of what was done with a message that is in an Outbox by now, when something came of its send
//! since: what the step changed of it goes back, and what the sending made of it stays (#3632).

use std::collections::HashSet;

use mailcraft_model::{ContentRef, Message};

/// `m`, as it is now, gets what `changed` of it from `before`; of the categories, which its server
/// changes too, only what the step did with them (it left `given`).
pub(crate) fn put_back(m: &mut Message, before: &Message, given: Option<&[String]>, changed: u128) {
    let now = m.categories.clone();
    put_fields(m, before, changed);
    if let Some(given) = given {
        m.categories = now;
        categories_back(&mut m.categories, &before.categories, given);
    }
}

/// A category's name as a server compares it: without regard to case. (Two that differ by a tab against
/// a space are two there, #454, also where the list of categories takes them for one.)
pub(crate) fn server_key(name: &str) -> String {
    name.chars().flat_map(char::to_lowercase).collect()
}

/// Categories as a list that others add to too (R3 spec S17): what the change added (from `before` to
/// `after`) is taken off and what it took off is put back; one added in Outlook meanwhile stays.
pub(crate) fn categories_back(categories: &mut Vec<String>, before: &[String], after: &[String]) {
    if before == after {
        return;
    }
    // (A sender can write hundreds into a message: each is looked up, not compared with each.)
    let keys = |list: &[String]| list.iter().map(|c| server_key(c)).collect::<HashSet<_>>();
    let (had, given) = (keys(before), keys(after));
    categories.retain(|c| had.contains(&server_key(c)) || !given.contains(&server_key(c)));
    let mut here = keys(categories);
    for name in before.iter().filter(|c| !given.contains(&server_key(c))) {
        if here.insert(server_key(name)) {
            categories.push(name.clone());
        }
    }
    // One the change only wrote another way (`Work`, `WORK`) is written as it was.
    let written: HashSet<&String> = after.iter().collect();
    for name in before.iter().filter(|name| given.contains(&server_key(name)) && !written.contains(name)) {
        if let Some(c) = categories.iter_mut().find(|c| written.contains(&&**c) && server_key(c) == server_key(name)) {
            c.clone_from(name);
        }
    }
}

/// Every field of [`Message`] is in one of these lists. One that isn't doesn't compile, so that a
/// new field is decided on too:
/// - `sending`: what became of it, where its server has it, and what was decided at Send. Never a
///   step's to put back.
/// - `marks`: what the owner notes on it, which nobody it goes to sees.
/// - `decided`: as `sending`, of what goes out: how it goes, and as what.
/// - `content`: what stands here for what goes out, and isn't sent.
/// - `sent`: what goes out. That is what the builders read: `mailcraft_mime_model::from_model` with
///   `write_to_send`, `mailcraft_model::sync::DraftState::of`, `cmd::signing::decided`,
///   `cmd::encrypting::decided` and the envelope (`mailcraft_net::send`).
/// - `parts`: what goes out and may be kept outside memory ([`same_parts`]).
/// - `body`: content that goes back as one: the text, where it is kept and what the sender hid (#688).
macro_rules! fields {
    (sending: $($s:ident)*; decided: $($d:ident)*; marks: $($m:ident)*; content: $($c:ident)*;
     sent: $($o:ident)*; parts: $($p:ident)*; body: $($b:ident)*;) => {
        // (A bit for each field that is noted, and one for the body.)
        const _: () = assert!([$(stringify!($m),)* $(stringify!($c),)* $(stringify!($o),)* $(stringify!($p),)*].len() < 128);

        /// What differs, a bit for each field, but for those of the sending.
        pub(crate) fn changed(before: &Message, after: &Message) -> u128 {
            let Message { $($s: _,)* $($d: _,)* $($m: _,)* $($c: _,)* $($o: _,)* $($p: _,)* $($b: _,)* } = before;
            let (mut changed, mut bit) = (0u128, 1u128);
            $(if before.$m != after.$m { changed |= bit; } bit = bit.wrapping_shl(1);)*
            $(if before.$c != after.$c { changed |= bit; } bit = bit.wrapping_shl(1);)*
            $(if before.$o != after.$o { changed |= bit; } bit = bit.wrapping_shl(1);)*
            $(if before.$p != after.$p { changed |= bit; } bit = bit.wrapping_shl(1);)*
            if $(before.$b != after.$b)||* { changed |= bit; }
            changed
        }

        /// `m`, as it is now, gets what `changed` of it from `before`. (While it is being sent, only
        /// the marks: what goes out is with the run already, and it is kept here as what was sent.)
        fn put_fields(m: &mut Message, before: &Message, changed: u128) {
            let mut bit = 1u128;
            $(if changed & bit != 0 { m.$m.clone_from(&before.$m); } bit = bit.wrapping_shl(1);)*
            if m.sending {
                return;
            }
            $(if changed & bit != 0 { m.$c.clone_from(&before.$c); } bit = bit.wrapping_shl(1);)*
            $(if changed & bit != 0 { m.$o.clone_from(&before.$o); } bit = bit.wrapping_shl(1);)*
            $(if changed & bit != 0 { m.$p.clone_from(&before.$p); } bit = bit.wrapping_shl(1);)*
            if changed & bit != 0 { $(m.$b.clone_from(&before.$b);)* }
        }

        /// Whether `now` would be sent as something else than `was`, or in another way. (Not for a mark
        /// of the owner's, nor for when it goes.)
        pub(crate) fn sent_otherwise(was: &Message, now: &Message) -> bool {
            $(was.$d != now.$d)||* || $(was.$o != now.$o)||* || !same_parts(was, now)
        }
    };
}

fields! {
    sending:
        id folder sent_id uid synced keywords server server_draft server_attachments
        gmail_category gmail_synced gmail_refusals gmail_id gmail_labels
        moving_out returned placed vanished rules_waiting rule_alert
        held held_unsent held_from goes sending sealed
        sent_signed sent_here sent_clear sent_kept sent_kept_by sent_moved_from
        by_agent sent_by_owner went_from_here links_inert brought_in;
    decided:
        account draft message_id blind_copies blind_sent sign_with encrypt_with unsigned_at_send;
    marks:
        read flag flag_due follow_up categories answered forwarded pinned snooze warnings_dismissed;
    content:
        received send_at attachments_on_server attachments_changed_here draft_plain agent_started always_cc
        read_header read_header_cut fresh_stamps hops_kept results_ends_kept results_asides_kept
        headers_cut parts_cut categories_cut parts_sealed sealed_listing
        not_downloaded unfetched refetch refetched incomplete stale
        signature local_only answers
        parts_removed original_wanted original_asked original_tries original_refused original_retry
        original_no_room original_placed;
    sent:
        in_reply_to references from reply_to to cc bcc subject date
        importance read_receipt delivery_receipt reaction headers sign encrypt sealed_draft;
    parts:
        attachments header_block original;
    body:
        body kept hidden_text;
}

/// Bytes of a message: in memory, or else where they are kept.
type Part<'a> = (&'a [u8], Option<ContentRef>);

/// Whether two are the same: what is kept outside memory is known by its hash and length, and what can't
/// be told to be the same isn't.
fn same_bytes(a: Part, b: Part) -> bool {
    let here = |(data, kept): Part| kept.is_none() || !data.is_empty();
    let known = |(data, kept): Part| {
        let of_data = || Some(ContentRef { sha256: crate::cmd::gone_folders::sha256(data)?, len: data.len() as u64 });
        kept.filter(|_| data.is_empty()).or_else(of_data)
    };
    if here(a) && here(b) { a.0 == b.0 } else { known(a).is_some_and(|a| known(b) == Some(a)) }
}

/// Whether the text, the files, the header lines and the bytes each came as are the same.
fn same_parts(a: &Message, b: &Message) -> bool {
    // (A text that couldn't be read says so in its place: it is still the one kept.)
    fn text(m: &Message) -> Part<'_> {
        let kept = m.kept.as_deref().filter(|k| k.text.is_some());
        if kept.is_some_and(|k| k.failed) { (&[], kept.and_then(|k| k.text)) } else { (m.body.text.as_bytes(), kept.and_then(|k| k.text)) }
    }
    fn html(m: &Message) -> Option<Part<'_>> {
        let kept = m.kept.as_deref().and_then(|k| k.html);
        m.body.html.as_ref().map(|h| (h.as_bytes(), kept)).or(kept.map(|k| (&[][..], Some(k))))
    }
    let same = |a: Option<Part>, b: Option<Part>| match (a, b) {
        (Some(a), Some(b)) => same_bytes(a, b),
        (a, b) => a.is_none() && b.is_none(),
    };
    same_bytes(text(a), text(b))
        && same(html(a), html(b))
        && a.attachments.len() == b.attachments.len()
        && a.attachments.iter().zip(&b.attachments).all(|(a, b)| {
            (&a.name, &a.mime, &a.content_id, a.inline) == (&b.name, &b.mime, &b.content_id, b.inline)
                && same_bytes((&a.data, a.kept), (&b.data, b.kept))
        })
        && same_bytes((&a.header_block.data, a.header_block.kept), (&b.header_block.data, b.header_block.kept))
        && same(a.original.as_ref().map(|o| (&o.data[..], o.kept)), b.original.as_ref().map(|o| (&o.data[..], o.kept)))
}
