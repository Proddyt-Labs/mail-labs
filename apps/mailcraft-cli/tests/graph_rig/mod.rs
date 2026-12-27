// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the tests of a Microsoft account through Graph share: one account, the strict Graph
//! stand-in as its server, and a run between them as the command line does one. A test file adds
//! what it alone needs in an `impl Rig` of its own.
#![allow(dead_code)] // Each test file is a program of its own, and none of them uses all of it.

use std::sync::atomic::AtomicBool;

use mailcraft_engine::Session;
use mailcraft_engine::cmd::graph_mail::{apply_graph_fetch, apply_graph_mail, graph_fetch_request, graph_mail_request};
use mailcraft_model::{FolderKind, Id, Mailbox};
use mailcraft_net::graph::standin::{Message, StandIn, TOKEN};
use serde_json::{Value, json};

/// Friday 2027-01-15 08:00 UTC.
pub const NOW: i64 = 1_800_000_000;

/// A session with one Microsoft account kept in step through Graph, and a stand-in for its server.
/// Each test has an address of its own: the gate that counts a mailbox's requests is the process's.
pub struct Rig {
    pub server: StandIn,
    pub s: Session,
    pub account: Id,
}

impl Rig {
    /// The account just added, nothing asked of its server yet.
    pub fn new(address: &str) -> Rig {
        let server = StandIn::start().unwrap();
        let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
        let account = s.run("account.add", &json!({"email": address, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
        Rig { server, s, account }
    }

    /// The account after its first run: its folders here are the server's.
    pub fn in_step(address: &str) -> Rig {
        let mut rig = Rig::new(address);
        rig.run();
        rig
    }

    /// One whole run (changes up, the folders, mail down), each piece taken in as it comes: what
    /// taking in each piece answered.
    pub fn run(&mut self) -> Vec<Value> {
        let request = graph_mail_request(&self.s, self.account).unwrap();
        let _routed = self.server.route();
        let s = &mut self.s;
        let mut answers = Vec::new();
        mailcraft_net::graph::sync_mail(TOKEN, &request, &AtomicBool::new(false), &mut |piece| answers.push(apply_graph_mail(s, piece).unwrap()));
        answers
    }

    /// Every message the account's server should fetch whole, fetched and taken in.
    pub fn fetch(&mut self) -> Value {
        let request = graph_fetch_request(&self.s, self.account, None, 100).unwrap();
        let _routed = self.server.route();
        let result = mailcraft_net::graph::fetch_messages(TOKEN, &request, &AtomicBool::new(false));
        apply_graph_fetch(&mut self.s, result).unwrap()
    }

    /// The message here with this subject.
    pub fn here(&self, subject: &str) -> Id {
        self.s.mailbox.messages.values().find(|m| m.subject == subject).map(|m| m.id).unwrap_or_else(|| panic!("no message {subject} here"))
    }

    pub fn has(&self, subject: &str) -> bool {
        self.s.mailbox.messages.values().any(|m| m.subject == subject)
    }

    /// The message here that is the server's `id`.
    pub fn by_id(&self, id: &str) -> &mailcraft_model::Message {
        self.s.mailbox.messages.values().find(|m| m.server.as_ref().is_some_and(|s| s.id == id)).unwrap()
    }

    /// Run `command` on the message with this subject, with `more` params.
    pub fn act(&mut self, command: &str, subject: &str, mut more: Value) -> Value {
        more["ids"] = json!([self.here(subject)]);
        self.s.run(command, &more).unwrap()
    }

    pub fn folder(&self, kind: FolderKind) -> Id {
        self.s.mailbox.folder_of_kind(self.account, kind).unwrap()
    }

    /// The stand-in's message with this subject (the first, when it has copies).
    pub fn there(&self, subject: &str) -> Option<Message> {
        self.server.state().mailbox.messages.values().find(|m| m.subject == subject).cloned()
    }

    /// How many requests the stand-in has had so far.
    pub fn asked(&self) -> usize {
        self.server.state().requests.len()
    }

    /// The errors a run's answers told of.
    pub fn errors(answers: &[Value]) -> Vec<Value> {
        answers.iter().flat_map(|a| a["errors"].as_array().cloned().unwrap_or_default()).collect()
    }
}
