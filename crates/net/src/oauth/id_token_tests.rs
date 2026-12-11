// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The identity token that comes with a sign-in is for MailCraft, from the provider and still
//! good, or the sign-in is refused (#2223). Every token here is made up.

use serde_json::{Value, json};

use super::*;
use crate::fake::{FakeHttp, json_answer};

/// The time the tests' tokens are checked at.
const NOW: i64 = 1_800_000_000;
const CLIENT: &str = "client-1";
/// A work or school directory, and the directory of personal Microsoft accounts.
const WORK: &str = "3a1c5e7b-9d2f-4a6c-8e0b-1d3f5a7c9e2b";
const PERSONAL: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";
/// What no error may repeat.
const MARK: &str = "zq-secret-mark";

fn microsoft() -> Expected<'static> {
    Expected { provider: OAuthProvider::Microsoft, client_id: CLIENT, issuer: "" }
}

fn google() -> Expected<'static> {
    Expected { provider: OAuthProvider::Google, client_id: CLIENT, issuer: "" }
}

fn token(claims: &Value) -> String {
    format!("{}.{}.{MARK}", URL_SAFE_NO_PAD.encode(r#"{"typ":"JWT","alg":"RS256"}"#), URL_SAFE_NO_PAD.encode(claims.to_string()))
}

/// Good claims from Microsoft's directory `tid`.
fn from_microsoft(tid: &str) -> Value {
    json!({
        "iss": format!("https://login.microsoftonline.com/{tid}/v2.0"),
        "aud": CLIENT,
        "tid": tid,
        "iat": NOW - 60,
        "exp": NOW + 3_540,
        "name": "Ada Lovelace",
        "email": "ada@example.org",
    })
}

fn from_google() -> Value {
    json!({
        "iss": "https://accounts.google.com",
        "aud": CLIENT,
        "azp": CLIENT,
        "iat": NOW - 60,
        "exp": NOW + 3_540,
        "email": "ada@example.org",
    })
}

/// `claims` with `name` set to `value`, or taken out when it is null.
fn with(mut claims: Value, name: &str, value: Value) -> Value {
    if let Some(claims) = claims.as_object_mut() {
        if value.is_null() {
            claims.remove(name);
        } else {
            claims.insert(name.into(), value);
        }
    }
    claims
}

fn answer_with(id_token: Value) -> Answer {
    let body = json!({"token_type": "Bearer", "access_token": "acc-ess", "refresh_token": "re-fresh", "id_token": id_token});
    Answer { status: 200, body: body.to_string().into_bytes() }
}

fn taken(claims: &Value, expected: Expected) -> Result<Tokens, String> {
    tokens_from(&answer_with(Value::String(token(claims))), "", expected, NOW, &[]).map_err(|refused| refused.error.to_string())
}

/// Refused, with a reason that repeats nothing of the token's.
fn refused(claims: &Value, expected: Expected) -> String {
    let why = taken(claims, expected).expect_err("refused");
    assert!(!why.contains(MARK) && !why.contains("eve") && !why.contains("evil"), "{why}");
    assert!(why.contains("identity token"), "{why}");
    why
}

#[test]
fn a_good_identity_token_is_taken_from_either_provider() {
    for tid in [WORK, PERSONAL] {
        let tokens = taken(&from_microsoft(tid), microsoft()).unwrap();
        assert_eq!((tokens.access.as_str(), tokens.email.as_str(), tokens.tenant.as_str()), ("acc-ess", "ada@example.org", tid));
    }
    // Google names itself with or without the scheme.
    for iss in ["https://accounts.google.com", "accounts.google.com"] {
        let tokens = taken(&with(from_google(), "iss", json!(iss)), google()).unwrap();
        assert_eq!(tokens.email, "ada@example.org");
    }
    // The audience may be a list, and `azp` names us when there are others in it.
    taken(&with(from_microsoft(WORK), "aud", json!([CLIENT])), microsoft()).unwrap();
    taken(&with(with(from_microsoft(WORK), "aud", json!(["other-api", CLIENT])), "azp", json!(CLIENT)), microsoft()).unwrap();
    // Times may have a fraction, and a clock a little ahead is allowed for.
    taken(&with(from_google(), "exp", json!(NOW as f64 + 0.5)), google()).unwrap();
    taken(&with(from_google(), "exp", json!(NOW - CLOCK_SKEW + 1)), google()).unwrap();
}

#[test]
fn an_identity_token_issued_in_the_future_or_not_said_to_be_issued_is_taken() {
    // A computer whose clock is slow still signs in: only `exp` is checked against the clock.
    taken(&with(from_google(), "iat", json!(NOW + 3_600)), google()).unwrap();
    taken(&with(from_microsoft(WORK), "iat", Value::Null), microsoft()).unwrap();
}

#[test]
fn an_identity_token_for_another_program_is_refused() {
    for aud in [json!("eve-client"), json!(""), json!(["eve-client"]), json!([]), json!(["eve-client", "other"]), json!(42), json!([42]), Value::Null]
    {
        refused(&with(from_microsoft(WORK), "aud", aud.clone()), microsoft());
        refused(&with(from_google(), "aud", aud), google());
    }
    // (Not a prefix, nor in another case.)
    refused(&with(from_google(), "aud", json!("client-10")), google());
    refused(&with(from_google(), "aud", json!("CLIENT-1")), google());
    // With others in the audience, `azp` has to be there and be us; when there, it is us.
    refused(&with(from_microsoft(WORK), "aud", json!(["other-api", CLIENT])), microsoft());
    refused(&with(with(from_microsoft(WORK), "aud", json!(["other-api", CLIENT])), "azp", json!("other-api")), microsoft());
    refused(&with(from_google(), "azp", json!("eve-client")), google());
    refused(&with(from_google(), "azp", json!([CLIENT])), google());
}

#[test]
fn a_microsoft_client_id_entered_in_another_case_is_still_ours() {
    // #2426: a Microsoft client id is a GUID, which is the same in either case; the directory
    // writes it in lower case whatever case the owner gave it in. Nothing else is taken so.
    const GUID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
    let ours = Expected { provider: OAuthProvider::Microsoft, client_id: "0F1E2D3C-4B5A-6978-8796-A5B4C3D2E1F0", issuer: "" };
    assert!(taken(&with(from_microsoft(WORK), "aud", json!(GUID)), ours).is_ok());
    assert!(taken(&with(with(from_microsoft(WORK), "aud", json!(["other-api", GUID])), "azp", json!(GUID)), ours).is_ok());
    refused(&with(from_microsoft(WORK), "aud", json!("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f1")), ours);
    // Not a GUID: as it is written.
    refused(&with(from_microsoft(WORK), "aud", json!("CLIENT-1")), microsoft());
    // Nor hex of a GUID's length without its dashes where they go.
    let shapeless = Expected { provider: OAuthProvider::Microsoft, client_id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", issuer: "" };
    assert!(taken(&with(from_microsoft(WORK), "aud", json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")), shapeless).is_ok());
    refused(&with(from_microsoft(WORK), "aud", json!("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")), shapeless);
}

#[test]
fn an_identity_token_from_another_server_is_refused() {
    let elsewhere = [
        json!("https://evil.example/"),
        json!("https://accounts.google.com.evil.example"),
        json!("http://accounts.google.com"),
        json!("https://accounts.google.com/"),
        json!(format!("https://login.microsoftonline.com/{WORK}/v2.0")),
        json!(42),
        Value::Null,
    ];
    for iss in elsewhere {
        refused(&with(from_google(), "iss", iss), google());
    }
    // Microsoft's issuer is the directory the token names, and nothing else.
    let microsoft_claims = [
        with(from_microsoft(WORK), "iss", json!("https://accounts.google.com")),
        with(from_microsoft(WORK), "iss", json!(format!("https://login.microsoftonline.com/{PERSONAL}/v2.0"))),
        with(from_microsoft(WORK), "iss", json!(format!("https://sts.windows.net/{WORK}/"))),
        with(from_microsoft(WORK), "iss", json!(format!("http://login.microsoftonline.com/{WORK}/v2.0"))),
        with(from_microsoft(WORK), "iss", json!("https://login.microsoftonline.com/common/v2.0")),
        with(from_microsoft(WORK), "tid", Value::Null),
        with(with(from_microsoft(WORK), "tid", json!("evil")), "iss", json!("https://login.microsoftonline.com/evil/v2.0")),
    ];
    for claims in microsoft_claims {
        refused(&claims, microsoft());
    }
    // Each provider's own token is another server's to the other.
    refused(&from_google(), microsoft());
    refused(&from_microsoft(WORK), google());
}

#[test]
fn an_identity_token_out_of_date_is_refused() {
    let why = refused(&with(from_google(), "exp", json!(NOW - CLOCK_SKEW - 1)), google());
    assert!(why.contains("clock"), "{why}");
    refused(&with(from_microsoft(PERSONAL), "exp", json!(NOW - 86_400)), microsoft());
    for exp in [Value::Null, json!("2100-01-01"), json!([NOW + 60])] {
        refused(&with(from_google(), "exp", exp), google());
    }
}

#[test]
fn an_identity_token_that_is_not_one_is_refused_and_none_is_taken_as_before() {
    for junk in [json!(""), json!("a.b.c"), json!("not a token"), json!(42), json!(null), json!({"iss": "x"}), json!(format!("e30.e30.{MARK}"))] {
        let why = tokens_from(&answer_with(junk.clone()), "", microsoft(), NOW, &[]).map(|_| ()).expect_err("refused");
        let why = why.error.to_string();
        assert!(!why.contains(MARK) && why.contains("identity token"), "{junk}: {why}");
    }
    // A JSON value that isn't an object of claims.
    let array = format!("e30.{}.c2ln", URL_SAFE_NO_PAD.encode("[1,2]"));
    assert!(tokens_from(&answer_with(json!(array)), "", microsoft(), NOW, &[]).is_err());
    // An answer without one: the tokens, and nobody named.
    let answer = Answer { status: 200, body: br#"{"access_token":"acc-ess"}"#.to_vec() };
    let tokens = tokens_from(&answer, "kept", microsoft(), NOW, &[]).unwrap();
    assert_eq!((tokens.access.as_str(), tokens.refresh.as_str(), tokens.email.as_str()), ("acc-ess", "kept", ""));
}

fn ok(body: &str) -> Vec<u8> {
    json_answer("200 OK", body)
}

/// A token endpoint's answer with an identity token of these claims, checked against the clock.
fn signed_in(claims: Value) -> String {
    let now = mailcraft_time::now();
    let claims = with(with(claims, "iat", json!(now - 60)), "exp", json!(now + 3_540));
    json!({"token_type": "Bearer", "access_token": "acc-ess", "refresh_token": "re-fresh", "id_token": token(&claims)}).to_string()
}

fn endpoints_of(server: &FakeHttp) -> Endpoints {
    Endpoints { authorize: server.url("/authorize"), token: server.url("/token"), scope: "mail".into(), ..Default::default() }
}

#[test]
fn a_renewal_checks_the_identity_token_as_a_sign_in_does() {
    let oauth = OAuth { provider: OAuthProvider::Microsoft, client_id: CLIENT.into(), ..Default::default() };
    let good = signed_in(from_microsoft(PERSONAL));
    let theirs = signed_in(with(from_microsoft(WORK), "aud", json!("eve-client")));
    let server = FakeHttp::start(move |n, _| ok(if n == 0 { &good } else { &theirs }));
    let tokens = refresh_at(&endpoints_of(&server), &oauth, "re-fresh").unwrap();
    assert_eq!((tokens.email.as_str(), tokens.tenant.as_str()), ("ada@example.org", PERSONAL));
    let why = refresh_at(&endpoints_of(&server), &oauth, "re-fresh").unwrap_err().to_string();
    assert!(why.contains("identity token") && !why.contains("re-fresh") && !why.contains("eve"), "{why}");
}

#[test]
fn a_google_renewal_checks_the_identity_token() {
    let oauth = OAuth { provider: OAuthProvider::Google, client_id: CLIENT.into(), ..Default::default() };
    let good = signed_in(from_google());
    let theirs = signed_in(with(from_google(), "iss", json!("https://evil.example")));
    let server = FakeHttp::start(move |n, _| ok(if n == 0 { &good } else { &theirs }));
    let tokens = refresh_google_at(&endpoints_of(&server), &oauth, "test-secret", "re-fresh").unwrap();
    assert_eq!(tokens.email, "ada@example.org");
    let why = refresh_google_at(&endpoints_of(&server), &oauth, "test-secret", "re-fresh").unwrap_err().to_string();
    assert!(why.contains("identity token") && !why.contains("test-secret") && !why.contains("evil"), "{why}");
}

/// The owner's own identity provider, as its settings name it.
const OWN_ISSUER: &str = "https://id.example.org/realms/mail";

fn own(issuer: &'static str) -> Expected<'static> {
    Expected { provider: OAuthProvider::Custom, client_id: CLIENT, issuer }
}

fn from_own() -> Value {
    json!({"iss": OWN_ISSUER, "aud": CLIENT, "iat": NOW - 60, "exp": NOW + 3_540, "email": "ada@example.org"})
}

#[test]
fn an_own_providers_identity_token_is_held_to_the_issuer_its_settings_name() {
    taken(&from_own(), own(OWN_ISSUER)).unwrap();
    // Byte for byte: another server, a trailing slash, another scheme or none at all is refused.
    for iss in [json!("https://evil.example/realms/mail"), json!(format!("{OWN_ISSUER}/")), json!("http://id.example.org/realms/mail"), Value::Null] {
        refused(&with(from_own(), "iss", iss), own(OWN_ISSUER));
    }
    // Settings that name no issuer leave nothing to hold `iss` to; it is still for us and good.
    taken(&with(from_own(), "iss", json!("https://anything.example")), own("")).unwrap();
    refused(&with(from_own(), "aud", json!("eve-client")), own(""));
    refused(&with(from_own(), "exp", json!(NOW - CLOCK_SKEW - 1)), own(OWN_ISSUER));
}
