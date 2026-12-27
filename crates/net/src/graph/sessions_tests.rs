// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Ending a Microsoft account's sign-ins at a fake Graph: what is asked, and what counts as done.

use super::sessions::end_sessions_at;
use crate::NetError;
use crate::fake::{FakeHttp, json_answer};

const TOKEN: &str = "graph.acc-ess_tok.en-0123456789";

#[test]
fn it_is_asked_once_with_the_token_and_a_yes_is_a_yes() {
    for (status, body) in [("200 OK", r#"{"@odata.context": "x", "value": true}"#), ("204 No Content", "")] {
        let server = FakeHttp::answering(json_answer(status, body));
        end_sessions_at(&server.url(""), TOKEN).unwrap();
        let request = server.request(0);
        assert!(request.starts_with("POST /v1.0/me/revokeSignInSessions HTTP/1.1\r\n"), "{request}");
        assert!(request.contains(&format!("Authorization: Bearer {TOKEN}\r\n")) && server.asked() == 1);
    }
}

#[test]
fn a_no_is_never_taken_for_done_and_never_repeats_the_token() {
    let no = json_answer("403 Forbidden", r#"{"error": {"code": "Authorization_RequestDenied", "message": "no"}}"#);
    let server = FakeHttp::answering(no);
    let refused = end_sessions_at(&server.url(""), TOKEN).unwrap_err();
    assert!(matches!(refused, NetError::Forbidden(_)) && !refused.to_string().contains(TOKEN), "{refused}");
    for (status, body) in [("200 OK", r#"{"value": false}"#), ("401 Unauthorized", "{}"), ("500 Oops", TOKEN), ("302 Found", "")] {
        let server = FakeHttp::answering(json_answer(status, body));
        let refused = end_sessions_at(&server.url(""), TOKEN);
        assert!(refused.as_ref().is_err_and(|e| !e.to_string().contains(TOKEN)), "{status}: {refused:?}");
    }
}
