// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pictures whose address is an `http://` one (G2): asked for over `https`, and by plain `http` only
//! once that failed and the owner said yes to it, for that message and that once.

use std::sync::{Arc, Mutex, mpsc};

use serde_json::json;

use super::{Host, app_with, png, says, select, shown, web_message, window};
use crate::MailApp;

const PLAIN: [&str; 2] = ["http://old.shop.example/p/0.png", "HTTP://old.shop.example/p/1.png"];
const SECURE: &str = "https://new.shop.example/p/2.png";

fn pictures() -> Vec<String> {
    [PLAIN[0], PLAIN[1], SECURE].map(String::from).to_vec()
}

/// The host that goes by plain `http`, and what it was asked for.
fn unencrypted(app: &mut MailApp) -> Arc<Mutex<Vec<String>>> {
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = asked.clone();
    app.services.pictures_unencrypted = Some(Box::new(move |url, _| {
        let (tx, rx) = mpsc::channel();
        tx.send(Ok(png(40, 30))).unwrap();
        seen.lock().unwrap().push(url);
        rx
    }));
    asked
}

#[test]
fn plain_http_is_offered_after_https_failed_and_goes_only_on_a_yes() {
    let (mut app, ids) = app_with(vec![web_message(0, "news@shop.example", "Old server", &pictures())]);
    let id = ids[0];
    let host = Host::answering(&mut app, |_| Err("its server couldn't be reached over an encrypted connection".into()));
    let plain = unencrypted(&mut app);
    let mut harness = window(app, (1280.0, 900.0));
    select(&mut harness, id);
    assert!(harness.state().hit.rect("downloadPicturesUnencrypted", id).is_none(), "not before pictures were asked for");
    assert!(harness.state_mut().execute("ui.downloadPicturesUnencrypted", json!({"message": id})).is_err());
    harness.state_mut().execute("ui.downloadPictures", json!({"message": id})).unwrap();
    harness.run_steps(12);
    assert_eq!((host.asked().len(), shown(&harness, id)), (3, (0, 3, 3)));
    assert!(plain.lock().unwrap().is_empty(), "nothing goes by plain http by itself");

    // Trying again is over https too.
    harness.state_mut().execute("ui.retryPictures", json!({"message": id})).unwrap();
    harness.run_steps(12);
    assert_eq!(host.asked().len(), 6);
    assert!(plain.lock().unwrap().is_empty());

    // By hand it asks first, and does nothing until the answer.
    assert!(harness.state().hit.rect("downloadPicturesUnencrypted", id).is_some());
    let _ = harness.state_mut().run("ui.downloadPicturesUnencrypted", json!({"message": id}));
    harness.run_steps(6);
    assert!(says(&harness, "Without one, anyone on the network"));
    assert!(plain.lock().unwrap().is_empty());
    harness.state_mut().set_dialog(None);

    // The yes: the two http ones, and the https one stays as it was.
    harness.state_mut().execute("ui.downloadPicturesUnencrypted", json!({"message": id})).unwrap();
    harness.run_steps(12);
    let mut went = plain.lock().unwrap().clone();
    went.sort();
    assert_eq!(went, [PLAIN[1], PLAIN[0]]);
    assert_eq!((host.asked().len(), shown(&harness, id).0), (6, 2));
    // Nothing is left to offer it for.
    assert!(harness.state().hit.rect("downloadPicturesUnencrypted", id).is_none());
}

/// A picture its server doesn't have, or that is too large, came over `https` to that answer: it isn't
/// offered without, and a yes for the ones that are doesn't take it along.
#[test]
fn it_is_offered_only_for_those_whose_server_has_no_https() {
    let (mut app, ids) = app_with(vec![web_message(0, "news@shop.example", "Old server", &pictures())]);
    let id = ids[0];
    let _host = Host::answering(&mut app, |url| {
        Err(if url == PLAIN[0] { crate::reading::remote::NO_HTTPS.into() } else { "it is no longer there (404)".into() })
    });
    let plain = unencrypted(&mut app);
    let mut harness = window(app, (1280.0, 900.0));
    select(&mut harness, id);
    harness.state_mut().execute("ui.downloadPictures", json!({"message": id})).unwrap();
    harness.run_steps(12);
    assert!(harness.state().hit.rect("downloadPicturesUnencrypted", id).is_some());
    harness.state_mut().execute("ui.downloadPicturesUnencrypted", json!({"message": id})).unwrap();
    harness.run_steps(12);
    assert_eq!(*plain.lock().unwrap(), [PLAIN[0]]);
    assert_eq!(shown(&harness, id), (1, 2, 2));
    assert!(says(&harness, "Try again"));
    assert!(harness.state().hit.rect("downloadPicturesUnencrypted", id).is_none(), "the others' servers have https");
}

#[test]
fn it_is_not_offered_where_only_https_ones_failed() {
    let (mut app, ids) = app_with(vec![web_message(0, "news@shop.example", "New server", &[SECURE.to_string()])]);
    let _host = Host::answering(&mut app, |_| Err("not found".into()));
    let _plain = unencrypted(&mut app);
    let mut harness = window(app, (1280.0, 900.0));
    select(&mut harness, ids[0]);
    harness.state_mut().execute("ui.downloadPictures", json!({})).unwrap();
    harness.run_steps(12);
    assert!(says(&harness, "Try again"));
    assert!(harness.state().hit.rect("downloadPicturesUnencrypted", ids[0]).is_none());
}

/// A command that names no message asks about the one being read, and the yes is for that one's pictures:
/// not for another's that is selected while the question is open.
#[test]
fn a_yes_to_plain_http_is_for_the_message_it_was_asked_about() {
    let mail = |n, subject| web_message(n, "news@shop.example", subject, &pictures());
    let (mut app, ids) = app_with(vec![mail(0, "Old server"), mail(1, "Another")]);
    let _host = Host::answering(&mut app, |_| Err("its server couldn't be reached over an encrypted connection".into()));
    let _plain = unencrypted(&mut app);
    let mut harness = window(app, (1280.0, 900.0));
    select(&mut harness, ids[0]);
    let _ = harness.state_mut().run("ui.downloadPicturesUnencrypted", json!({}));
    select(&mut harness, ids[1]);
    let Some(crate::dialogs::Dialog::Confirm { command, params, .. }) = &harness.state().dialog else { panic!("no question") };
    assert_eq!((command.as_str(), params["message"].as_u64()), ("ui.downloadPicturesUnencrypted", Some(ids[0])));
}
