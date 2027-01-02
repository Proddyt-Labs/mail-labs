// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A password or a token in memory, overwritten when it is let go of (D3): the string a `String`
//! frees stays in the program's memory until something else happens to use that place.
//!
//! It reads as the text it holds and says nothing in `Debug`. What it can't do: a copy made of
//! it as a `String` (a login line, what a library is handed) is that one's to overwrite, and memory
//! the system wrote to disk is out of reach.

use std::ops::Deref;

use zeroize::Zeroize as _;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Secret {
        Secret(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The text to type into. (A longer text may be moved by the edit, which leaves a piece of the
    /// typing behind: the field has nothing better to offer.)
    pub fn text_mut(&mut self) -> &mut String {
        &mut self.0
    }

    /// Forget it now: overwritten, and empty from here on.
    pub fn clear(&mut self) {
        self.0.zeroize();
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl Deref for Secret {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl From<String> for Secret {
    fn from(text: String) -> Secret {
        Secret(text)
    }
}

impl From<&str> for Secret {
    fn from(text: &str) -> Secret {
        Secret(text.to_string())
    }
}

impl PartialEq<str> for Secret {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for Secret {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<String> for Secret {
    fn eq(&self, other: &String) -> bool {
        self.0 == *other
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_empty() { "\"\"" } else { "\"…\"" })
    }
}

#[cfg(test)]
#[path = "secret_tests.rs"]
mod tests;
