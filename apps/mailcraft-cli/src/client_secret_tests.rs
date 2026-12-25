// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #1844 review: `sync` gives an own identity provider `MAILCRAFT_CLIENT_SECRET` only for an
//! account whose client has a secret.

use mailcraft_model::{OAuth, OAuthProvider};

use super::{CLIENT_SECRET_NEEDED, client_secret};

#[test]
fn the_client_secret_goes_only_to_an_account_that_has_one() {
    let public = OAuth { provider: OAuthProvider::Custom, client_id: "mailcraft".into(), ..OAuth::default() };
    // A variable set for another account never goes to this one's token address.
    assert_eq!(client_secret(&public, Some("for-another-account".into())), Ok(String::new()));
    assert_eq!(client_secret(&public, None), Ok(String::new()));
    let confidential = OAuth { has_secret: true, ..public };
    assert_eq!(client_secret(&confidential, Some("s3cr3t".into())), Ok("s3cr3t".to_string()));
    assert_eq!(client_secret(&confidential, None), Err(CLIENT_SECRET_NEEDED));
    assert_eq!(client_secret(&confidential, Some(String::new())), Err(CLIENT_SECRET_NEEDED));
}
