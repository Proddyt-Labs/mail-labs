// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a secret in memory does and doesn't say. (That the freed memory is overwritten is
//! `zeroize`'s to show: reading freed memory takes `unsafe`, which is forbidden here.)

use super::Secret;

#[test]
fn it_reads_as_its_text_and_never_says_it() {
    let secret = Secret::from("not-a-real-password");
    assert_eq!(secret.as_str(), "not-a-real-password");
    assert_eq!(secret, "not-a-real-password");
    assert_eq!(format!("{secret:?}"), "\"…\"");
    assert_eq!(format!("{:?}", Some(&secret)), "Some(\"…\")");
    assert_eq!(format!("{:?}", Secret::default()), "\"\"");
}

#[test]
fn a_cleared_one_is_empty_and_a_copy_is_its_own() {
    let mut secret = Secret::new("not-a-real-token");
    let copy = secret.clone();
    secret.clear();
    assert!(secret.is_empty());
    assert_eq!(copy, "not-a-real-token");
}
