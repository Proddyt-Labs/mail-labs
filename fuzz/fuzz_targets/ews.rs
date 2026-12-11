// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fuzzes every reader of an Exchange Web Services answer: the hostile XML reader, the SOAP
//! envelope and fault, the response messages, `GetFolder`'s answer, and the mail operations'
//! (`SyncFolderHierarchy`, `SyncFolderItems`, `GetItem` and its base64), `ResolveNames`', the
//! automatic replies' (`GetUserOofSettings`, `SetUserOofSettings`, and a change made to what was
//! read), and the notifications' (`Subscribe`, `GetEvents`, and a streaming answer read piece by
//! piece).
//!
//! Invariant: nothing panics, and an accepted answer can be inspected.

#![no_main]

use mailcraft_ews::events::{GetEvents, StreamScan, Subscribe, Subscription};
use mailcraft_ews::{
    DistinguishedFolder, GetFolder, GetItemMime, GetUserOofSettings, HttpResponse, Reply, ResolveNames, SetUserOofSettings, Shape,
    SyncFolderHierarchy, SyncFolderItems,
};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = mailcraft_ews::xml::parse(data);
    let (head, tail) = data.split_at(data.len() / 2);
    let mut scan = StreamScan::new();
    let _ = (scan.push(head), scan.push(tail));
    for status in [200, 500] {
        let response = HttpResponse::new(status, data.to_vec());
        if let Ok(reply) = Reply::judge(&response, 1 << 20) {
            if let Ok(messages) = reply.messages("GetFolder") {
                for message in &messages {
                    let _ = (message.class(), message.code().to_string(), message.ok().is_ok());
                }
            }
            let _ = GetFolder::new(&[DistinguishedFolder::Inbox]).answer(&reply);
            let _ = SyncFolderHierarchy::new("").answer(&reply);
            let _ = SyncFolderItems::new("AAMk", "", 200, Shape::Full).answer(&reply);
            let _ = GetItemMime::new("AAMk").answer(&reply);
            if let Some(lookup) = ResolveNames::new("ada") {
                let _ = lookup.answer(&reply);
            }
            if let Some(get) = GetUserOofSettings::new("owner@example.org")
                && let Ok(read) = get.answer(&reply)
            {
                let graph = read.to_graph();
                if let Ok(changed) = read.with_change(&graph)
                    && let Some(set) = SetUserOofSettings::new("owner@example.org", &changed)
                {
                    let _ = set.element().write();
                    let _ = set.answer(&reply);
                }
            }
            let _ = (Subscribe::streaming().answer(&reply), Subscribe::pull().answer(&reply));
            let _ = GetEvents::new(&Subscription::default()).answer(&reply);
            let _ = reply.busy();
        }
    }
});
