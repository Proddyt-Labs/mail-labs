// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's organisation (`mailcraft_model::organisation`): what the External tag and the send
//! warnings measure "outside" against. `account.setServerAddresses` is the host's: it keeps what
//! an account's server said its mailbox takes mail at; `mail.setOrganisationDomains` keeps the
//! domains the owner adds by hand.

use mailcraft_model::organisation::{
    DomainProblem, MAX_ORGANISATION_DOMAINS, MAX_SERVER_ADDRESSES, clean_organisation_domains, clean_server_addresses,
};
use serde_json::{Value, json};

use super::bad;
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

/// Longest an entry of a list in the params may be before it is cut.
const MAX_FIELD: usize = 1_000;
/// Most entries of a list in the params read: many times what is kept, so that a server's list
/// with entries that aren't addresses still keeps what it can.
const MAX_GIVEN: usize = 4 * MAX_SERVER_ADDRESSES;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("mail.organisation", "Your Organisation", "File › Options", organisation).reads().params(
            r#"{} -- what counts as the owner's organisation for the External tag and the send warnings: {"domains": [the domains the owner added], "accounts": [{"id", "email", "serverAddresses": [what the account's server says its mailbox takes mail at] | null (not read yet)}], "organisation": [every domain that counts, sorted]}"#,
        ),
        CommandSpec::new("mail.setOrganisationDomains", "Set Organisation Domains", "File › Options", set_domains).params(
            r#"{"domains": [string]} -- the domains the owner adds to their organisation, in place of those they had: mail from them (and from domains under them) is not tagged External, and people there are not outsiders to the send warnings. At most 100; each a domain of two labels or more, in any letter case, an @ before it allowed; never a public mail provider's or a suffix anybody may have a name under (co.uk). Answers as mail.organisation"#,
        ),
        CommandSpec::new("account.setServerAddresses", "Addresses From the Server", "File › Options", set_server_addresses).pure().params(
            r#"{"id": number, "addresses": [string], "lookedUp"?: bool} -- the host's, and no step of Undo: what the account's server says its mailbox takes mail at besides its own address (an Exchange server's proxy addresses), in place of what it said before. `lookedUp`: they come from a look-up of the account's own address, not the address list's entry of it, and are kept only while the address list has said nothing. Each an address, kept in lower case once, never the account's own, at most 100. They count as the owner's own addresses, and their domains as the organisation's. Answers as mail.organisation"#,
        ),
    ]
}

/// The organisation as `mail.organisation` answers it.
fn shown(s: &Session) -> Value {
    let accounts: Vec<Value> = s
        .mailbox
        .account_rows()
        .iter()
        .map(|a| json!({"id": a.id, "email": a.email, "serverAddresses": a.server_addresses.as_ref().map(|_| a.server_addresses().collect::<Vec<_>>())}))
        .collect();
    let organisation = s.mailbox.organisation();
    json!({"domains": s.mailbox.organisation_domains, "accounts": accounts, "organisation": organisation})
}

fn organisation(s: &mut Session, _: &Value) -> CmdResult {
    Ok(shown(s))
}

/// The strings of the list `key` of `v`, each cut to [`MAX_FIELD`]; refused when it isn't a list
/// of strings or has more than `most` entries.
fn strings(v: &Value, key: &str, most: usize) -> Result<Vec<String>, CmdError> {
    let Some(Value::Array(given)) = v.get(key) else { return Err(bad(format!("`{key}` (a list of strings) is required"))) };
    if given.len() > most {
        return Err(bad(format!("`{key}` has {most} entries at most")));
    }
    given.iter().map(|e| e.as_str().map(|t| t.chars().take(MAX_FIELD).collect()).ok_or_else(|| bad(format!("each of `{key}` is a string")))).collect()
}

fn set_domains(s: &mut Session, v: &Value) -> CmdResult {
    let typed = strings(v, "domains", MAX_ORGANISATION_DOMAINS.saturating_mul(4))?;
    let kept = clean_organisation_domains(&typed).map_err(|problem| match problem {
        DomainProblem::NotADomain(typed) => failed!("\"{typed}\" isn't a domain", typed),
        DomainProblem::MailProvider(domain) => {
            failed!("{domain} is a public mail provider's or a suffix anybody may have a name under: everybody there would be inside", domain)
        }
        DomainProblem::TooMany => failed!("an organisation has {max} domains added at most", max = MAX_ORGANISATION_DOMAINS),
    })?;
    s.mailbox.organisation_domains = kept;
    Ok(shown(s))
}

fn set_server_addresses(s: &mut Session, v: &Value) -> CmdResult {
    let id = p::req_id(v, "id")?;
    let said = strings(v, "addresses", MAX_GIVEN)?;
    let looked_up = p::opt_bool(v, "lookedUp")?.unwrap_or(false);
    let account = s.mailbox.account_mut(id).map_err(|_| failed!("no account with id {id}", id))?;
    // A look-up of its own address, which gives a few at most, never replaces what the address
    // list's own entry of it said, whatever made the address list fail (#3005 review).
    if looked_up && account.server_addresses_from_list() {
        return Ok(shown(s));
    }
    let kept = Some(clean_server_addresses(&account.email, said.iter().map(String::as_str)));
    // No step of Undo, but a change to the mailbox all the same: it is to be saved.
    if account.server_addresses != kept || account.server_addresses_looked_up != looked_up {
        account.server_addresses = kept;
        account.server_addresses_looked_up = looked_up;
        s.dirty = true;
    }
    Ok(shown(s))
}

#[cfg(test)]
#[path = "organisation_tests.rs"]
mod organisation_tests;
