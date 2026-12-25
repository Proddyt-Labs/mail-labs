// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message's categories changed here go back to Outlook under the names Outlook knows them by
//! (#454): a category with a tab in its name, read from the message as it is now, is sent back
//! with its tab, not under another name. Nothing here leaves this machine.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use mailcraft_model::sync::{CategoriesUp, GraphMailRequest, GraphMailResult, MessageChange, MessageOutcome};

use crate::graph::mail::whole_run;
use crate::graph::pace::{Gate, Retry};
use crate::graph::standin::{StandIn, TOKEN};

const QUICK: Retry = Retry { tries: 4, first_wait: Duration::from_millis(5), longest_wait: Duration::from_secs(60) };
const NOW: i64 = 1_790_000_000;

#[test]
fn a_category_with_a_tab_goes_back_to_outlook_as_outlook_has_it() {
    let server = StandIn::start().unwrap();
    let inbox = server.state().well_known("inbox");
    let ids = server.state().mailbox.generate(&inbox, 1, NOW);
    let id = ids[0].clone();
    server.state().mailbox.messages.get_mut(&id).unwrap().categories = vec!["Team\tC".into()];
    let up = CategoriesUp { synced: vec!["Team\tC".into()], here: vec!["Team\tC".into(), "Blue".into()] };
    let change = MessageChange::Update { message: 1, id: id.clone(), read: None, flag: None, categories: Some(up), importance: None };
    let request = GraphMailRequest { account: 4, email: "owner@example.org".into(), messages: vec![change], ..Default::default() };
    let all = whole_run(&server.url(), TOKEN, &request, Arc::new(Gate::new()), QUICK, &AtomicBool::new(false)).into_iter().fold(
        GraphMailResult::default(),
        |mut all, piece| {
            all.absorb(piece);
            all
        },
    );
    let want = vec!["Team\tC".to_string(), "Blue".to_string()];
    assert_eq!(server.state().mailbox.messages.get(&id).map(|m| m.categories.clone()), Some(want.clone()));
    assert!(
        matches!(&all.messages[..], [done] if matches!(&done.outcome, MessageOutcome::Done { categories: Some(now), .. } if *now == want)),
        "{:?}",
        all.messages
    );
}
