// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The published names of the service's response codes: kept in order, as the search needs, and
//! matched exactly.

use super::{PUBLISHED, published};
use crate::ResponseCode;

#[test]
fn the_names_are_in_order_and_each_is_found() {
    assert_eq!(PUBLISHED.len(), 505, "as many as the schema lists");
    for pair in PUBLISHED.windows(2) {
        assert!(pair[0] < pair[1], "{pair:?}");
    }
    for name in PUBLISHED {
        assert!(published(name), "{name}");
        // Every one is kept as a code, and named in the log as it was written.
        assert_eq!(ResponseCode::from_name(name).logged(), *name);
    }
}

#[test]
fn only_an_exact_name_is_a_published_one() {
    for name in
        ["", "Error", "ErrorPurplemonkey", "erroraccessdenied", "ERRORACCESSDENIED", " ErrorAccessDenied", "ErrorAccessDenied2", "ErrorAccessDenie"]
    {
        assert!(!published(name), "{name:?}");
    }
}
