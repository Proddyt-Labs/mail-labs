// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Digest sign-in (#3373): the examples of the RFCs, what is answered and what isn't.
use proptest::prelude::*;

use super::*;

const BAIKAL: &str = "Digest realm=\"BaikalDAV\",qop=\"auth\",nonce=\"5f1e\",opaque=\"df58\"";

fn origin() -> Origin {
    Origin::parse("https://dav.example.org").unwrap()
}

fn asks(values: &[&str]) -> HttpResponse {
    values.iter().fold(HttpResponse::new(401, Vec::new()), |r, v| r.with_field("WWW-Authenticate", v))
}

fn login(user: &str, password: &str, cnonce: &str) -> Login {
    Login { cnonce: cnonce.into(), ..Login::new(user, password, [0; 16]).unwrap() }
}

fn sent(auth: &Auth, method: Method, target: &str) -> String {
    auth.value(method, target).expose().to_owned()
}

#[test]
fn the_examples_of_the_rfcs_come_out() {
    // RFC 2617 §3.5, then RFC 7616 §3.9.1, whose server offers SHA-256 first.
    let old = "Digest realm=\"testrealm@host.com\", qop=\"auth,auth-int\", nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\", opaque=\"5ccc069c403ebaf9f0171e9517f40e41\"";
    let auth = login("Mufasa", "Circle Of Life", "0a4f113b").answer(&asks(&[old]), &origin()).unwrap();
    assert_eq!(
        sent(&auth, Method::Get, "/dir/index.html"),
        "Digest username=\"Mufasa\", realm=\"testrealm@host.com\", nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\", uri=\"/dir/index.html\", \
         response=\"6629fae49393a05397450978507c4ef1\", qop=auth, nc=00000001, cnonce=\"0a4f113b\", opaque=\"5ccc069c403ebaf9f0171e9517f40e41\""
    );
    let rest = "nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\"";
    let new = |algorithm: &str| format!("Digest realm=\"http-auth@example.org\", qop=\"auth, auth-int\", algorithm={algorithm}, {rest}");
    let auth = login("Mufasa", "Circle of Life", "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ");
    let auth = auth.answer(&asks(&[&new("SHA-256"), &new("MD5")]), &origin()).unwrap();
    let value = sent(&auth, Method::Get, "/dir/index.html");
    assert!(value.contains("response=\"8ca523f5e9506fed4657c9700eebdbec\"") && value.ends_with("algorithm=MD5"), "{value}");
}

#[test]
fn each_request_has_an_answer_of_its_own() {
    let auth = login("ada", "pw", "c").answer(&asks(&[BAIKAL]), &origin()).unwrap();
    let all = [
        sent(&auth, Method::Propfind, "/dav.php/a/"),
        sent(&auth, Method::Propfind, "/dav.php/a/"),
        sent(&auth, Method::Report, "/dav.php/a/"),
        sent(&auth, Method::Report, "/dav.php/b/"),
    ];
    let response = |v: &String| v.split("response=\"").nth(1).unwrap()[..32].to_owned();
    for (n, value) in all.iter().enumerate() {
        assert!(value.contains(&format!("nc={:08x}", n + 1)), "{value}");
        assert!(all.iter().filter(|other| response(other) == response(value)).count() == 1);
        assert!(!value.contains("pw"));
    }
}

#[test]
fn basic_is_taken_when_it_is_offered_and_an_unknown_digest_is_not_answered() {
    let login = login("ada", "pw", "c");
    let scheme = |values: &[&str]| login.answer(&asks(values), &origin()).map(|a| sent(&a, Method::Get, "/").split(' ').next().unwrap().to_owned());
    for both in [&[BAIKAL, "Basic realm=\"x\""][..], &["Basic realm=\"x\", Digest realm=\"x\", nonce=\"n\", qop=\"auth\""]] {
        assert_eq!(scheme(both).as_deref(), Some("Basic"));
    }
    for one in [
        BAIKAL,
        "Negotiate, digest REALM=x , Nonce = n, QOP=auth, algorithm=\"md5\"",
        "NTLM TlRM==, Digest realm=\"a, b\", nonce=\"n\", qop=\"auth-int, auth\"",
    ] {
        assert_eq!(scheme(&[one]).as_deref(), Some("Digest"), "{one}");
    }
    let long = format!("Digest realm=\"x\", nonce=\"{}\", qop=\"auth\"", "n".repeat(MAX_VALUE + 1));
    for none in [
        "Digest realm=\"x\", nonce=\"n\"",
        "Digest realm=\"x\", nonce=\"n\", qop=\"auth-int\"",
        "Digest realm=\"x\", nonce=\"n\", qop=\"auth\", algorithm=SHA-256",
        "Digest realm=\"x\", nonce=\"n\", qop=\"auth\", algorithm=MD5-sess",
        "Digest realm=\"x\", nonce=\"\", qop=\"auth\"",
        "Digest realm=\"x\", qop=\"auth\"",
        "Digest nonce=\"n\", qop=\"auth\"",
        "Digest realm=\"x\", nonce=\"n\", opaque=\"a\tb\", qop=\"auth\"",
        "Digest realm=\"B\u{fffd}ro\", nonce=\"n\", qop=\"auth\"",
        "Negotiate realm=\"x\", nonce=\"n\", qop=\"auth\"",
        "Digest",
        "",
        &long,
    ] {
        assert_eq!(scheme(&[none]), None, "{none}");
    }
    assert!(Login::new("a:b", "pw", [0; 16]).is_err());
}

#[test]
fn quotes_go_back_as_they_came_and_end_nothing() {
    let auth = login("a\"b\\", "pw", "c").answer(&asks(&["Digest realm=\"x\\\"y\", nonce=\"n\", qop=\"auth\""]), &origin()).unwrap();
    let value = sent(&auth, Method::Get, "/");
    assert!(value.starts_with("Digest username=\"a\\\"b\\\\\", realm=\"x\\\"y\", nonce=\"n\""), "{value}");
    // The realm is hashed as it reads, without the backslash.
    let hash = md5(&format!("{}:n:00000001:c:auth:{}", md5("a\"b\\:x\"y:pw"), md5("GET:/")));
    assert!(value.contains(&hash));
}

#[test]
fn a_nonce_that_is_too_old_is_replaced_and_a_refused_password_is_not_sent_again() {
    let auth = login("ada", "pw", "c").answer(&asks(&[BAIKAL]), &origin()).unwrap();
    sent(&auth, Method::Get, "/");
    let again = |more: &str| auth.renewed(&asks(&[&format!("Digest qop=\"auth\", {more}")]));
    let new = again("realm=\"BaikalDAV\", nonce=\"new\", stale=TRUE").unwrap();
    let value = sent(&new, Method::Get, "/");
    assert!(value.contains("nonce=\"new\"") && value.contains("nc=00000001"), "{value}");
    for refused in [
        "realm=\"BaikalDAV\", nonce=\"new\"",
        "realm=\"BaikalDAV\", nonce=\"new\", stale=false",
        "realm=\"BaikalDAV\", nonce=\"5f1e\", stale=true",
        "realm=\"Another\", nonce=\"new\", stale=true",
        "realm=\"BaikalDAV\", nonce=\"n\u{fffd}w\", stale=true",
    ] {
        assert!(again(refused).is_none(), "{refused}");
        let response = asks(&[&format!("Digest qop=\"auth\", {refused}")]);
        assert_eq!(auth.too_old(&response), refused.ends_with("stale=true"), "{refused}");
    }
    // Another challenge before the one that replaces it hides nothing.
    let two = "Digest realm=\"Another\", nonce=\"a\", qop=\"auth\", Digest realm=\"BaikalDAV\", nonce=\"new\", qop=\"auth\", stale=true";
    assert!(sent(&auth.renewed(&asks(&[two])).unwrap(), Method::Get, "/").contains("nonce=\"new\""));
    let basic: Auth = Secret::basic("ada", "pw").unwrap().into();
    assert!(basic.renewed(&asks(&["Digest realm=\"x\", nonce=\"n\", qop=\"auth\", stale=true"])).is_none());
}

#[test]
fn nothing_of_it_is_shown() {
    let login = login("ada", "pw", "c");
    let auth = login.answer(&asks(&[BAIKAL]), &origin());
    assert_eq!(format!("{login:?} {auth:?}"), "Login(<redacted>) Some(Auth(<redacted>))");
}

proptest! {
    #[test]
    fn any_challenge_is_read_without_a_panic(value in "(Digest |Basic |realm=|nonce=|qop=auth|[ ,=\"\\\\a-zé\t]){0,40}", target in ".{0,40}") {
        if let Some(auth) = login("é", "ü", "c").answer(&asks(&[&value]), &origin()) {
            prop_assert!(!sent(&auth, Method::Get, &target).chars().any(char::is_control));
            let _ = auth.renewed(&asks(&[&value]));
        }
    }
}
