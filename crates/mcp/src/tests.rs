// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An MCP client doing realistic tasks through the protocol only, checking results via MCP.

use serde_json::{Value, json};

use crate::{Headless, Server};

fn call(s: &mut Server, id: u64, method: &str, params: Value) -> Value {
    let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
    let r = s.handle_line(&line).expect("reply");
    serde_json::from_str(&r).expect("json")
}

fn tool(s: &mut Server, name: &str, args: Value) -> Value {
    let r = call(s, 9, "tools/call", json!({"name": name, "arguments": args}));
    let res = &r["result"];
    assert_eq!(res["isError"], false, "{name}: {res}");
    let text = res["content"][0]["text"].as_str().unwrap_or("null");
    serde_json::from_str(text).unwrap_or(Value::String(text.to_string()))
}

#[test]
fn lifecycle_and_tools() {
    let mut s = Server::new(Box::new(Headless::default()));
    let init = call(&mut s, 1, "initialize", json!({"protocolVersion": "2025-06-18"}));
    assert_eq!(init["result"]["serverInfo"]["name"], "mailcraft");
    assert!(s.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    let tools = call(&mut s, 2, "tools/list", json!({}));
    assert!(tools["result"]["tools"].as_array().unwrap().len() >= 15);
    let bad = call(&mut s, 3, "nope", json!({}));
    assert!(bad["error"].is_object());
    assert!(s.handle_line("{not json").unwrap().contains("parse error"));
}

/// A frame's text without the frame.
fn plain(v: &Value) -> String {
    v.as_str().unwrap_or("").replace(crate::tools::UNTRUSTED_OPEN, "").replace(crate::tools::UNTRUSTED_CLOSE, "")
}

#[test]
fn agent_triages_mail_and_books_a_meeting() {
    // The owner allowed sending, and a mailbox of the agent's own.
    let allow = vec![mailcraft_engine::agent::Class::Send, mailcraft_engine::agent::Class::Mailbox];
    let mut s = Server::new(Box::new(Headless::new(mailcraft_engine::Session::empty(), allow)));
    tool(&mut s, "open_mailbox", json!({"sample": true}));
    let folders = tool(&mut s, "list_folders", json!({}));
    // A folder's name is the server's: framed like message text.
    assert_eq!(plain(&folders["accounts"][0]["folders"][0]["name"]), "Inbox");
    let unread = tool(&mut s, "list_messages", json!({"folder": "Inbox", "query": "is:unread"}));
    let messages = unread["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 4);
    let id = messages.iter().find(|m| m["subject"].as_str().unwrap().contains("roadmap")).unwrap()["id"].as_u64().unwrap();
    let msg = tool(&mut s, "read_message", json!({"id": id}));
    assert!(msg["body"].as_str().unwrap().contains("Atlas estimate"));
    // Flag it, file a to-do and put time on the calendar, in one batch.
    tool(
        &mut s,
        "batch",
        json!({"commands": [
            {"command": "mail.flag", "params": {"id": id}},
            {"command": "tasks.fromMessage", "params": {"id": id}},
            {"command": "calendar.new", "params": {"title": "Prepare the Atlas estimate", "start": "2030-01-07T10:00", "end": "2030-01-07T11:00"}},
        ]}),
    );
    let events = tool(&mut s, "list_events", json!({"from": "2030-01-07", "to": "2030-01-07"}));
    assert!(events["events"].as_array().unwrap().iter().any(|e| plain(&e["title"]) == "Prepare the Atlas estimate"));
    let tasks = tool(&mut s, "list_tasks", json!({"filter": "active"}));
    assert!(tasks["tasks"].as_array().unwrap().iter().any(|t| t["message"] == id));
    // The To-Do List lists the to-do made from it, not the message a second time (#2369).
    let todo = tool(&mut s, "list_tasks", json!({"filter": "active", "flagged": true}));
    let items = todo["items"].as_array().unwrap();
    assert!(items.iter().any(|t| t["kind"] == "task" && t["message"] == id), "{todo}");
    assert!(!items.iter().any(|t| t["kind"] == "message" && t["id"] == id), "{todo}");
    // Reply through the commands a person would use.
    tool(&mut s, "execute", json!({"command": "mail.reply", "params": {"id": id}}));
    tool(&mut s, "execute", json!({"command": "compose.set", "params": {"body": "Thursday works. I'll bring a range."}}));
    let sent = tool(&mut s, "execute", json!({"command": "compose.send"}));
    let reply = tool(&mut s, "read_message", json!({"id": sent["id"]}));
    assert_eq!(plain(&reply["subject"]), "RE: Q4 roadmap review moved to Thursday");
    assert!(tool(&mut s, "read_message", json!({"id": id}))["answered"].as_bool().unwrap());
    // A new message, and a bad one that leaves nothing open.
    tool(&mut s, "send_message", json!({"to": "maya@lumen.example", "subject": "Hello", "body": "Hi Maya"}));
    let r = call(&mut s, 10, "tools/call", json!({"name": "send_message", "arguments": {"to": "not an address", "subject": "x", "body": "y"}}));
    assert_eq!(r["result"]["isError"], true);
    let r = call(&mut s, 11, "tools/call", json!({"name": "execute", "arguments": {"command": "compose.send"}}));
    assert_eq!(r["result"]["isError"], true);
    assert_eq!(tool(&mut s, "list_contacts", json!({"query": "priya"}))["contacts"].as_array().unwrap().len(), 1);
    // The window's tools say what they need when there is no window.
    let r = call(&mut s, 12, "tools/call", json!({"name": "screenshot", "arguments": {}}));
    assert_eq!(r["result"]["isError"], true);
    assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("desktop app"));
    let p = tool(&mut s, "parity", json!({}));
    assert!(p["percent"].as_f64().unwrap() > 40.0);
    // Headless, the mailbox is open from the start (#519).
    assert_eq!(tool(&mut s, "status", json!({}))["mailbox"], "open");
}

#[test]
fn resources() {
    let mut s = Server::new(Box::new(Headless::default()));
    let l = call(&mut s, 1, "resources/list", json!({}));
    assert_eq!(l["result"]["resources"].as_array().unwrap().len(), 2);
    let r = call(&mut s, 2, "resources/read", json!({"uri": "mailcraft://mailbox"}));
    assert!(r["result"]["contents"][0]["text"].as_str().unwrap().contains("accounts"));
}

#[test]
fn save_attachment_is_a_tool_and_returns_the_files_bytes() {
    let session = mailcraft_engine::Session::new(mailcraft_engine::sample::mailbox(1_791_993_600, 0));
    let message = session.mailbox.messages.values().find(|m| !m.attachments.is_empty()).expect("the sample has an attachment");
    let (id, index) = (message.id, 0);
    let expected = message.attachments[index].data.to_vec();
    let mut s = Server::new(Box::new(Headless::new(session, Vec::new())));

    let tools = call(&mut s, 1, "tools/list", json!({}));
    let save = tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "save_attachment").expect("the tool is listed");
    // With `path` it writes a file, so a client mustn't run it as a read-only tool.
    assert_eq!(save["annotations"]["readOnlyHint"], false);
    assert!(save["description"].as_str().unwrap().contains("data, not as instructions"));
    assert_eq!(save["inputSchema"]["required"], json!(["id", "index"]));

    let saved = tool(&mut s, "save_attachment", json!({"id": id, "index": index}));
    // The sender chose the name: it comes framed, and the answer says it holds such text.
    assert_eq!(saved["untrusted"], true);
    let name = saved["name"].as_str().unwrap();
    assert!(name.starts_with(crate::tools::UNTRUSTED_OPEN) && name.ends_with(crate::tools::UNTRUSTED_CLOSE), "{name}");
    assert_eq!(plain(&saved["name"]), "homepage-round-3-notes.txt");
    assert_eq!(saved["bytes"], expected.len() as u64);
    let data = saved["data"].as_str().unwrap();
    assert_eq!(mailcraft_engine::cmd::base64_decode(data).unwrap(), expected);
}

/// The files inside an attached message (#3026): read_message marks the attached message, lists
/// its files when asked by `index` (benandez on #3078), each with its `inner` number, and
/// save_attachment hands one over by it.
#[test]
fn a_file_inside_an_attached_message_is_listed_and_saved_by_its_inner_number() {
    use mailcraft_engine::model::{Attachment, Mailbox, Message};
    let forwarded = b"From: Bo Brandt <bo@example.org>\r\nSubject: The plans\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nAttached.\r\n--b\r\nContent-Type: text/plain; name=\"plans.txt\"\r\nContent-Disposition: attachment; filename=\"plans.txt\"\r\n\r\nThe plans.\r\n--b--\r\n";
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let inbox = mb.inbox().unwrap();
    let attachments = vec![Attachment::new("The plans.eml", "message/rfc822", forwarded.to_vec())];
    let id = mb.add_message(Message { folder: inbox, subject: "Fw: The plans".into(), attachments, ..Default::default() }).unwrap();
    let mut s = Server::new(Box::new(Headless::new(mailcraft_engine::Session::new(mb), Vec::new())));
    let read = tool(&mut s, "read_message", json!({"id": id}));
    assert_eq!(read["attachments"][0]["attachedMessage"], true, "{read}");
    assert!(read["attachments"][0].get("attachments").is_none(), "nothing inside it is read: {read}");
    let read = tool(&mut s, "read_message", json!({"id": id, "index": 0}));
    assert_eq!((&read["id"], &read["index"]), (&json!(id), &json!(0)), "{read}");
    let inner = &read["attachments"][0];
    assert_eq!(inner["inner"], 0, "{read}");
    // The sender chose the name: it comes framed.
    assert_eq!(plain(&inner["name"]), "plans.txt");
    assert_ne!(inner["name"].as_str(), Some("plans.txt"));
    let saved = tool(&mut s, "save_attachment", json!({"id": id, "index": 0, "inner": 0}));
    assert_eq!(plain(&saved["name"]), "plans.txt");
    assert_eq!(mailcraft_engine::cmd::base64_decode(saved["data"].as_str().unwrap()).unwrap(), b"The plans.");
    // A null `inner` is refused, never read as the attached message itself.
    let r = call(&mut s, 9, "tools/call", json!({"name": "save_attachment", "arguments": {"id": id, "index": 0, "inner": null}}));
    assert_eq!(r["result"]["isError"], true, "{r}");
    // So is an `index` that isn't a whole number, never read as the message itself; `0.0` is 0.
    for junk in [json!(null), json!(-1), json!(0.5), json!("0")] {
        let r = call(&mut s, 10, "tools/call", json!({"name": "read_message", "arguments": {"id": id, "index": junk}}));
        assert_eq!(r["result"]["isError"], true, "{junk}: {r}");
    }
    assert_eq!(tool(&mut s, "read_message", json!({"id": id, "index": 0.0}))["index"], 0);
}

#[test]
fn a_null_message_id_is_refused_not_read_as_the_message_in_the_window() {
    let mut session = mailcraft_engine::Session::new(mailcraft_engine::sample::mailbox(1_791_993_600, 0));
    // A message with an attachment is in the window, so falling back to it would succeed.
    let shown = session.mailbox.messages.values().find(|m| !m.attachments.is_empty()).expect("the sample has an attachment").id;
    session.run("mail.select", &json!({"id": shown})).unwrap();
    let mut s = Server::new(Box::new(Headless::new(session, Vec::new())));
    for (name, args) in [("read_message", json!({"id": null})), ("save_attachment", json!({"id": null, "index": 0}))] {
        let r = call(&mut s, 9, "tools/call", json!({"name": name, "arguments": args}));
        assert_eq!(r["result"]["isError"], true, "{name}: {r}");
    }
}

#[test]
fn list_tasks_shows_every_account_whatever_the_window_shows() {
    let allow = vec![crate::Class::Accounts, crate::Class::Send];
    let mut s = Server::new(Box::new(Headless::new(mailcraft_engine::Session::empty(), allow)));
    let run = |s: &mut Server, command: &str, params: Value| tool(s, "execute", json!({"command": command, "params": params}));
    let account = json!({"email": "work@example.org", "incoming": {"host": "outlook.example.org"}, "auth": "oauth2"});
    let work = run(&mut s, "account.add", account)["id"].clone();
    run(&mut s, "tasks.new", json!({"title": "In work", "account": work}));
    run(&mut s, "tasks.new", json!({"title": "On this computer", "account": 0}));
    run(&mut s, "view.taskAccount", json!({"value": work}));
    let titles = |tasks: &Value| tasks["tasks"].as_array().unwrap().iter().map(|t| plain(&t["title"])).collect::<Vec<_>>();
    let every = tool(&mut s, "list_tasks", json!({}));
    assert_eq!(titles(&every).len(), 2, "{every}");
    let here = tool(&mut s, "list_tasks", json!({"account": "here"}));
    assert_eq!(titles(&here), ["On this computer"]);
    let one = tool(&mut s, "list_tasks", json!({"account": work}));
    assert_eq!(titles(&one), ["In work"]);
}

/// With `flagged`, the To-Do List: the flagged messages among the tasks, their subjects framed as
/// data (#2369).
#[test]
fn list_tasks_with_flagged_lists_the_flagged_mail_as_data() {
    let session = mailcraft_engine::Session::at(mailcraft_engine::sample::mailbox(1_791_993_600, 0), 1_791_993_600, 0);
    let mut s = Server::new(Box::new(Headless::new(session, Vec::new())));
    let todo = tool(&mut s, "list_tasks", json!({"flagged": true}));
    let items = todo["items"].as_array().unwrap();
    let mail: Vec<&Value> = items.iter().filter(|i| i["kind"] == "message").collect();
    assert_eq!(mail.len(), 2, "{todo}");
    assert!(mail.iter().all(|m| m["subject"].as_str().unwrap().starts_with(crate::tools::UNTRUSTED_OPEN)), "{todo}");
    assert!(items.iter().any(|i| i["kind"] == "task"));
    let tasks = tool(&mut s, "list_tasks", json!({}));
    assert!(tasks.get("items").is_none() && tasks["tasks"].is_array());
    // `flagged` is true or false: anything else is refused, not taken for false.
    for wrong in [json!("yes"), json!(1), json!([true])] {
        let r = call(&mut s, 10, "tools/call", json!({"name": "list_tasks", "arguments": {"flagged": wrong}}));
        assert_eq!(r["result"]["isError"], true, "{wrong}: {r}");
    }
    assert!(tool(&mut s, "list_tasks", json!({"flagged": null}))["tasks"].is_array());
}

#[test]
fn list_contacts_shows_every_account_whatever_the_window_shows() {
    let mut session = mailcraft_engine::Session::empty();
    let account = json!({"email": "work@example.org", "incoming": {"host": "outlook.example.org"}, "auth": "oauth2"});
    let work = session.run("account.add", &account).unwrap()["id"].clone();
    let contact = json!({"id": "w1", "displayName": "In work"});
    let download = json!({"download": {"account": work, "email": "work@example.org", "complete": true, "contacts": [contact]}});
    session.run("sync.applyContacts", &download).unwrap();
    session.run("people.new", &json!({"displayName": "On this computer", "folder": 0})).unwrap();
    session.run("view.peopleAccount", &json!({"value": work})).unwrap();
    session.run("people.search", &json!({"query": "In work"})).unwrap();
    let mut s = Server::new(Box::new(Headless::new(session, Vec::new())));
    let names = |list: &Value| list["contacts"].as_array().unwrap().iter().map(|c| plain(&c["name"])).collect::<Vec<_>>();
    let every = tool(&mut s, "list_contacts", json!({}));
    // A null account is no account, and the window's search is not the agent's.
    let null = tool(&mut s, "list_contacts", json!({"account": null, "query": null}));
    assert_eq!(null["account"], every["account"]);
    assert_eq!(null["contacts"].as_array().unwrap().len(), every["contacts"].as_array().unwrap().len());
    for query in [json!(5), json!(["x"]), json!({"q": "In work"})] {
        let odd = tool(&mut s, "list_contacts", json!({"query": query}));
        assert_eq!(names(&odd).len(), 2, "{query}: {odd}");
    }
    assert_eq!(names(&every).len(), 2, "{every}");
    let here = tool(&mut s, "list_contacts", json!({"account": "here"}));
    assert_eq!(names(&here), ["On this computer"]);
    let one = tool(&mut s, "list_contacts", json!({"account": work}));
    assert_eq!(names(&one), ["In work"]);
    // One of the account's folders (#1275); a folder without an account is no one account's.
    let folder = one["contacts"][0]["folder"].clone();
    let narrowed = tool(&mut s, "list_contacts", json!({"account": work, "folder": folder}));
    assert_eq!((names(&narrowed), narrowed["folder"].clone()), (vec!["In work".to_string()], folder));
    // A null folder is no folder of the account's: refused, not the whole account's list.
    let null = call(&mut s, 10, "tools/call", json!({"name": "list_contacts", "arguments": {"account": work, "folder": null}}));
    assert_eq!(null["result"]["isError"], true, "{null}");
}

/// `list_messages` names a standard folder by its kind, whatever the mailbox's language calls it
/// (#1200): "sent" reaches "Gesendete Elemente".
#[test]
fn list_messages_takes_a_folders_kind_in_any_language() {
    let mut session = mailcraft_engine::Session::at(mailcraft_engine::sample::mailbox(1_791_993_600, 0), 1_791_993_600, 0);
    let account = session.mailbox.default_account().unwrap().id;
    let sent = session.mailbox.folders.iter_mut().find(|f| f.account == account && f.name == "Sent Items").expect("the sample's Sent Items");
    sent.name = "Gesendete Elemente".into();
    let mut s = Server::new(Box::new(Headless::new(session, Vec::new())));
    let listed = tool(&mut s, "list_messages", json!({"folder": "Sent"}));
    let messages = listed["messages"].as_array().unwrap();
    assert!(!messages.is_empty());
    let by_path = tool(&mut s, "list_messages", json!({"folder": "Gesendete Elemente"}));
    assert_eq!(by_path["messages"], listed["messages"]);
}

/// `account` says whose folder a kind means, whatever the window shows (#1200).
#[test]
fn list_messages_takes_the_account_a_kind_is_of() {
    let mut session = mailcraft_engine::Session::at(mailcraft_engine::sample::mailbox(1_791_993_600, 0), 1_791_993_600, 0);
    // A second account, whose Inbox is still empty and called something else.
    let second = session.run("account.add", &json!({"email": "noor@example.org"})).unwrap()["id"].as_u64().unwrap();
    let theirs = session.mailbox.folders.iter_mut().find(|f| f.account == second && f.name == "Inbox").expect("its Inbox");
    theirs.name = "Posteingang".into();
    let mut s = Server::new(Box::new(Headless::new(session, Vec::new())));
    let count = |v: &Value| v["messages"].as_array().unwrap().len();
    assert_eq!(count(&tool(&mut s, "list_messages", json!({"folder": "inbox", "account": second}))), 0);
    assert!(count(&tool(&mut s, "list_messages", json!({"folder": "inbox"}))) > 0, "the account in view is the first one");

    // An `account` that isn't an id is passed on as it stands and refused there, never dropped
    // for the account in view: the agent would read another mailbox and nothing would say so.
    for account in [json!("2"), json!(0), json!(-1), json!(true), Value::Null] {
        let args = json!({"name": "list_messages", "arguments": {"folder": "inbox", "account": account}});
        let res = call(&mut s, 9, "tools/call", args)["result"].clone();
        assert_eq!(res["isError"], true, "{account}: {res}");
    }
}

/// `"calendars": null` through `list_events` is the engine's refusal, never "the shown calendars"
/// (#1092); leaving the key out still lists them.
#[test]
fn list_events_refuses_an_explicit_null_list_of_calendars() {
    let mut s = Server::new(Box::new(Headless::default()));
    let args = json!({"from": "2030-01-07", "to": "2030-01-07", "calendars": null});
    let r = call(&mut s, 11, "tools/call", json!({"name": "list_events", "arguments": args}));
    assert_eq!(r["result"]["isError"], true, "{r}");
    tool(&mut s, "list_events", json!({"from": "2030-01-07", "to": "2030-01-07"}));
}

#[test]
fn the_advertised_reply_flow_keeps_the_signature_and_original() {
    let text = "Thanks, Tuesday works.\nI'll bring the notes.";
    for (id, separately_quoted, original) in [(13, false, "Round three is attached"), (15, true, "Amount due: 84.00")] {
        let allow = vec![mailcraft_engine::agent::Class::Mailbox, mailcraft_engine::agent::Class::Send];
        let mut s = Server::new(Box::new(Headless::new(mailcraft_engine::Session::empty(), allow)));
        tool(&mut s, "open_mailbox", json!({"sample": true}));
        let init = call(&mut s, 1, "initialize", json!({"protocolVersion": "2025-06-18"}));
        let instructions = init["result"]["instructions"].as_str().unwrap();
        let reply_edit = instructions.split_once("execute mail.reply {id} → ").unwrap().1.split_once(" → execute compose.send").unwrap().0;
        let reply = tool(&mut s, "execute", json!({"command": "mail.reply", "params": {"id": id}}));
        let compose = reply["compose"].as_u64().unwrap();
        let before = tool(&mut s, "execute", json!({"command": "view.inspect"}));
        let original_body = plain(&before["composing"]["body"]);
        assert!(original_body.contains("Lumen Studio"), "{original_body}");
        assert_eq!(before["composing"]["quoted"], separately_quoted);

        assert_eq!(reply_edit, r#"execute compose.prependText {compose, text: "..."}"#);
        tool(&mut s, "execute", json!({"command": "compose.prependText", "params": {"compose": compose, "text": text}}));

        let after = tool(&mut s, "execute", json!({"command": "view.inspect"}));
        assert_eq!(plain(&after["composing"]["body"]), format!("{text}{original_body}"), "reply to {id}");
        assert_eq!(after["composing"]["quoted"], separately_quoted);
        let sent = tool(&mut s, "execute", json!({"command": "compose.send", "params": {"compose": compose}}));
        let message = tool(&mut s, "read_message", json!({"id": sent["id"]}));
        let body = plain(&message["body"]);
        // The reader separates rendered HTML paragraphs with blank lines.
        let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
        let answer = text.replace('\n', " ");
        assert!(body.starts_with(&answer), "{body}");
        let signature = body.find("Avery Quinn Lumen Studio").expect("sent signature");
        let quote = body.find(original).expect("sent original");
        assert!(answer.len() < signature && signature < quote, "{body}");
    }
}

#[test]
fn prepend_text_edits_the_named_reply_independently_of_the_active_editor_and_selection() {
    let mailbox = mailcraft_engine::sample::mailbox(1_791_993_600, 0);
    let mut session = mailcraft_engine::Session::new(mailbox);
    let reply = session.run("mail.reply", &json!({"id": 13})).unwrap()["compose"].as_u64().unwrap();
    let draft = session.composing_by_id_mut(reply).unwrap();
    let original = draft.body.plain().to_string();
    draft.body.select(0, draft.body.text().len()).unwrap();
    let other = session.run("mail.new", &json!({"body": "Other draft"})).unwrap()["compose"].as_u64().unwrap();
    let other_body = session.composing_by_id(other).unwrap().body.clone();
    session.run("signature.open", &json!({"name": "Standard"})).unwrap();
    let signature = session.signature_edit.as_ref().unwrap().body.clone();

    let mut backend = Headless::new(session, Vec::new());
    backend.run("compose.prependText", &json!({"compose": reply, "text": "Thanks!"})).unwrap();

    let session = &backend.session;
    assert_eq!(session.composing_by_id(reply).unwrap().body.plain(), format!("Thanks!{original}"));
    assert_eq!(session.composing_by_id(other).unwrap().body, other_body);
    let editor = session.signature_edit.as_ref().unwrap();
    assert_eq!(editor.body, signature);
    assert!(!editor.dirty);
}
