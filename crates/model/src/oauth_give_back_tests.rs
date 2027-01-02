// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! [`OAuth::may_give_back`], for each mix of addresses.

use crate::{OAuth, OAuthProvider};

const OWN: &str = "https://id.example.org/x";
const GOOGLE: &str = "https://oauth2.googleapis.com/x";
const MICROSOFT: &str = "https://login.microsoftonline.com/x";

#[test]
fn what_is_given_back_for_each_mix_of_addresses() {
    for ([issuer, authorize, token, revoke], expected) in [
        ([OWN, OWN, OWN, OWN], true),
        (["", OWN, OWN, OWN], true),
        ([GOOGLE, GOOGLE, GOOGLE, GOOGLE], true),
        (["", "", GOOGLE, GOOGLE], true),
        ([GOOGLE, GOOGLE, GOOGLE, OWN], false),
        (["", "", GOOGLE, OWN], false),
        ([OWN, OWN, OWN, GOOGLE], false),
        ([GOOGLE, OWN, OWN, OWN], true),
        ([OWN, MICROSOFT, OWN, OWN], true),
        ([GOOGLE, "", MICROSOFT, MICROSOFT], true),
        (["", MICROSOFT, GOOGLE, GOOGLE], true),
        (["", "", MICROSOFT, GOOGLE], false),
    ] {
        let oauth = OAuth {
            provider: OAuthProvider::Custom,
            issuer: issuer.into(),
            authorize: authorize.into(),
            token: token.into(),
            revoke: revoke.into(),
            ..OAuth::default()
        };
        assert_eq!(oauth.may_give_back(), expected, "{issuer} {authorize} {token} {revoke}");
    }
}
