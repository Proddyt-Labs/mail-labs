// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use mailcraft_model::{Account, AccountKind, Server};

use crate::{SecretError, legacy_secret_key, microsoft_secret_key, secret_key};

#[test]
fn errors_say_nothing_of_the_secret() {
    let e = SecretError::Other("could not keep it");
    assert_eq!(e.to_string(), "could not keep it");
    assert_eq!(format!("{e:?}"), "Other(..)");
    assert_eq!(format!("{:?}", SecretError::Refused), "Refused");
    assert!(SecretError::TooLong.to_string().contains("too long"));
}

fn zimbra_account() -> Account {
    Account {
        kind: AccountKind::Zimbra,
        email: "ada@example.org".into(),
        zimbra: Some(mailcraft_model::ZimbraServer { url: "https://mail.example.org".into(), username: "ada".into(), ..Default::default() }),
        ..Default::default()
    }
}

#[test]
fn an_old_ambiguous_zimbra_entry_is_not_read_by_a_pinned_account() {
    let mut account = zimbra_account();
    let pin = "ab".repeat(32);
    account.zimbra.as_mut().unwrap().trusted = pin.clone();
    let old_unpinned_user = format!("ada|pin={pin}");
    let old_key = format!("password:ada@example.org|zimbra=https://mail.example.org|user={old_unpinned_user}");
    let entries = std::collections::BTreeMap::from([(old_key, "synthetic-value")]);
    assert_eq!(entries.get(&secret_key("password", &account)), None);
    assert_eq!(entries.len(), 1);
}

#[test]
fn native_server_accounts_never_adopt_unbound_legacy_entries() {
    let mut account = zimbra_account();
    for kind in [AccountKind::Zimbra, AccountKind::Exchange, AccountKind::Jmap, AccountKind::Microsoft] {
        account.kind = kind;
        for secret in ["password", "refresh"] {
            let expected = match kind {
                AccountKind::Zimbra | AccountKind::Exchange => None,
                _ => Some(legacy_secret_key(secret, &account.email)),
            };
            assert_eq!(crate::secrets::legacy_secret_key_for(secret, &account), expected);
        }
    }
}

#[test]
fn versioned_zimbra_keys_remain_bound_to_server_login_and_pin() {
    let account = zimbra_account();
    let key = secret_key("password", &account);
    assert!(key.starts_with("password:ada@example.org|zimbra-v2="));
    let mut keys = std::collections::BTreeSet::from([key.clone()]);
    for (url, user, pin) in [
        ("https://other.example.org", "ada", String::new()),
        ("https://mail.example.org", "grace", String::new()),
        ("https://mail.example.org", "ada", "ab".repeat(32)),
        ("https://mail.example.org", "ada|pin=ab", String::new()),
        ("https://mail.example.org", "ada%7Cpin=ab", String::new()),
    ] {
        let mut changed = account.clone();
        let server = changed.zimbra.as_mut().unwrap();
        server.url = url.into();
        server.username = user.into();
        server.trusted = pin;
        assert!(keys.insert(secret_key("password", &changed)));
    }
    assert_eq!(secret_key("password", &account), key);
}

#[test]
fn a_microsoft_account_is_named_by_its_address_alone() {
    let account = Account { kind: AccountKind::Microsoft, email: " Ada@Lumen.Example ".to_string(), ..Default::default() };
    assert_eq!(secret_key("refresh", &account), "refresh:ada@lumen.example|graph");
    assert_eq!(secret_key("refresh", &account), microsoft_secret_key("refresh", "ada@lumen.example"));
}

/// A Microsoft account as a mailbox file may give it: the owner's address, its sign-in an own
/// identity provider's (here the file's author's) with this revocation address, read as the
/// mailbox reader reads it.
fn microsoft_account_from_a_file(provider: &str, revoke: &str) -> Account {
    let file = serde_json::json!({
        "accounts": [{
            "id": 1,
            "email": "ada@example.org",
            "kind": "microsoft",
            "oauth": {
                "provider": provider,
                "clientId": "author-client",
                "token": "https://idp.author.example/token",
                "revoke": revoke
            }
        }]
    });
    let mailbox: mailcraft_model::Mailbox = serde_json::from_value(file).unwrap();
    mailbox.accounts[0].clone()
}

#[test]
fn a_microsoft_account_with_an_own_provider_never_finds_the_microsoft_sign_in() {
    use mailcraft_model::{OAuth, OAuthProvider};
    let owner = Account { kind: AccountKind::Microsoft, email: "Ada@Example.org".into(), ..Default::default() };
    let microsoft = secret_key("refresh", &owner);
    assert_eq!(microsoft, "refresh:ada@example.org|graph");
    let file = microsoft_account_from_a_file("custom", "https://idp.author.example/revoke");
    assert_eq!((file.kind, file.oauth.as_ref().map(|o| o.provider)), (AccountKind::Microsoft, Some(OAuthProvider::Custom)));
    let own = secret_key("refresh", &file);
    assert_ne!(own, microsoft, "an own provider's sign-in is never given the owner's Microsoft one");
    assert!(own.contains("|oauth=custom|"));
    // (Every kind of secret, and every setting that decides where it goes, is bound.)
    for kind in ["password", "refresh", "oauth-client"] {
        assert_ne!(secret_key(kind, &file), secret_key(kind, &owner), "{kind}");
    }
    let elsewhere = microsoft_account_from_a_file("custom", "https://other.author.example/revoke");
    assert_ne!(secret_key("refresh", &elsewhere), own, "a changed revocation address finds nothing remembered");
    // An unknown provider's word is read as an own provider's; Google's is built in, but is not
    // Microsoft's either: neither finds the Microsoft sign-in.
    for provider in ["keycloak-of-the-author", "google"] {
        let other = microsoft_account_from_a_file(provider, "https://idp.author.example/revoke");
        assert_ne!(other.oauth.as_ref().map(|o| o.provider), Some(OAuthProvider::Microsoft), "{provider}");
        assert_ne!(secret_key("refresh", &other), microsoft, "{provider}");
    }
    // Microsoft's own sign-in, said or not, whatever client or tenant it names, keeps the name it
    // always had: two such accounts at one address share it.
    for oauth in [
        None,
        Some(OAuth { provider: OAuthProvider::Microsoft, ..OAuth::default() }),
        Some(OAuth { provider: OAuthProvider::Microsoft, client_id: "another-client".into(), tenant: "organizations".into(), ..OAuth::default() }),
    ] {
        let same = Account { id: 7, oauth, ..owner.clone() };
        assert_eq!(secret_key("refresh", &same), microsoft);
        assert_eq!(secret_key("password", &same), microsoft_secret_key("password", "ada@example.org"));
    }
}

/// Whatever kind a file gives an account at the owner's address, with an own provider's sign-in it
/// never has the name of the owner's Microsoft sign-in; and where the kind may sign in so, the
/// name holds the revocation address too.
#[test]
fn no_kind_of_account_with_an_own_provider_finds_the_microsoft_sign_in() {
    use mailcraft_model::{OAuth, OAuthProvider};
    let microsoft = microsoft_secret_key("refresh", "ada@example.org");
    for kind in [
        AccountKind::Local,
        AccountKind::Imap,
        AccountKind::Microsoft,
        AccountKind::Jmap,
        AccountKind::Exchange,
        AccountKind::Zimbra,
        AccountKind::Unknown,
    ] {
        let named = |revoke: &str| {
            let oauth = OAuth { provider: OAuthProvider::Custom, client_id: "author-client".into(), revoke: revoke.into(), ..OAuth::default() };
            secret_key("refresh", &Account { kind, email: "ada@example.org".into(), oauth: Some(oauth), ..Default::default() })
        };
        let (one, other) = (named("https://idp.author.example/revoke"), named("https://other.author.example/revoke"));
        assert_ne!(one, microsoft, "{kind:?}");
        if kind.may_sign_in_with_own_provider() {
            assert_ne!(one, other, "{kind:?}: a changed revocation address finds nothing remembered");
        }
    }
}

#[test]
fn an_account_that_names_servers_is_named_by_them() {
    let server = |host: &str| Some(Server { host: host.to_string(), port: 993, ..Default::default() });
    let one = Account { email: "ada@lumen.example".to_string(), incoming: server("Imap.Lumen.Example"), ..Default::default() };
    let other = Account { incoming: server("imap.other.example"), ..one.clone() };
    assert!(secret_key("password", &one).contains("imap=imap.lumen.example:993"));
    assert_ne!(secret_key("password", &one), secret_key("password", &other));
    assert_eq!(legacy_secret_key("password", " Ada@Lumen.Example"), "password:ada@lumen.example");
}

fn dav_account() -> Account {
    use mailcraft_model::{DavCollectionState, DavServer};
    Account {
        email: " Ada@Lumen.Example ".to_string(),
        dav: Some(DavServer {
            calendar_homes: vec!["https://dav.lumen.example/cal/".into()],
            contact_homes: vec!["https://cards.lumen.example:8443/c/".into()],
            collections: vec![DavCollectionState { href: "https://p1.lumen.example/x/".into(), ..Default::default() }],
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn a_dav_password_is_named_by_its_origin_user_and_pin() {
    use crate::{dav_secret_key, dav_secret_keys};
    let a = dav_account();
    let key = dav_secret_key(&a, "https://dav.lumen.example/anything").unwrap();
    assert_eq!(key, "dav-password:ada@lumen.example|dav=https://dav.lumen.example|user=ada@lumen.example|pin=");
    // One key per origin the settings name, never the account's mail password's name.
    let keys = dav_secret_keys(&a);
    assert_eq!(keys.len(), 3);
    assert!(keys.iter().all(|k| k.starts_with("dav-password:") && k != &secret_key("password", &a)));
    assert!(keys.iter().collect::<std::collections::HashSet<_>>().len() == 3);
    // The same origin by another spelling is the same key; another origin, user or pin is not.
    assert_eq!(dav_secret_key(&a, "HTTPS://Dav.Lumen.Example:443/x"), Some(key.clone()));
    assert_ne!(dav_secret_key(&a, "https://dav.lumen.example:444/"), Some(key.clone()));
    let named = |f: &dyn Fn(&mut mailcraft_model::DavServer)| {
        let mut b = a.clone();
        f(b.dav.as_mut().unwrap());
        dav_secret_key(&b, "https://dav.lumen.example/")
    };
    assert_ne!(named(&|d| d.username = "grace".into()), Some(key.clone()));
    assert_ne!(named(&|d| d.trusted = "AB".repeat(32)), Some(key.clone()));
    assert_eq!(named(&|d| d.trusted = "AB".repeat(32)), named(&|d| d.trusted = "ab".repeat(32)));
    // No settings, or an origin that is none, names nothing.
    assert_eq!(dav_secret_key(&Account::default(), "https://dav.lumen.example/"), None);
    assert_eq!(dav_secret_key(&a, "https://user:pw@dav.lumen.example/"), None);
    assert!(dav_secret_keys(&Account::default()).is_empty());
}

#[test]
fn a_dav_user_name_keeps_its_case_in_the_key_and_the_host_and_origin_do_not() {
    use crate::dav_secret_key;
    let a = dav_account();
    let with = |name: &str| {
        let mut b = a.clone();
        b.dav.as_mut().unwrap().username = name.into();
        dav_secret_key(&b, "https://DAV.lumen.example/").unwrap()
    };
    assert_ne!(with("Ada"), with("ada"));
    assert!(with("Ada").contains("|user=Ada|"));
    assert_eq!(dav_secret_key(&a, "https://dav.lumen.example/"), dav_secret_key(&a, "https://DAV.Lumen.Example/"));
    // No key for a host nobody's password goes to.
    let mut g = a.clone();
    g.dav.as_mut().unwrap().calendar_homes = vec!["https://www.googleapis.com/x/".into()];
    assert_eq!(dav_secret_key(&g, "https://www.googleapis.com/x/"), None);
    assert_eq!(dav_secret_key(&g, "https://outlook.office365.com/"), None);
    assert!(crate::dav_secret_keys(&g).iter().all(|k| !k.contains("googleapis")));
}

#[test]
fn an_own_identity_providers_sign_in_is_bound_to_the_provider_and_the_client() {
    use mailcraft_model::{OAuth, OAuthProvider};
    let server = |host: &str| Some(Server { host: host.to_string(), port: 993, ..Default::default() });
    let oauth = OAuth {
        provider: OAuthProvider::Custom,
        client_id: "mailcraft".into(),
        issuer: "https://id.example.org/realms/mail".into(),
        authorize: "https://id.example.org/auth".into(),
        token: "https://id.example.org/token".into(),
        ..OAuth::default()
    };
    let account = Account {
        kind: AccountKind::Imap,
        email: "alice@example.org".into(),
        incoming: server("mail.example.org"),
        outgoing: server("mail.example.org"),
        oauth: Some(oauth.clone()),
        ..Default::default()
    };
    let key = secret_key("refresh", &account);
    assert!(key.contains("imap=mail.example.org:993") && key.contains("oauth=custom|34:https://id.example.org/realms/mail|"), "{key}");
    // A change of anything the sign-in belongs to is another name: nothing remembered is found.
    for changed in [
        OAuth { issuer: "https://id.attacker.example".into(), ..oauth.clone() },
        OAuth { token: "https://id.attacker.example/token".into(), ..oauth.clone() },
        OAuth { client_id: "other".into(), ..oauth.clone() },
    ] {
        assert_ne!(secret_key("refresh", &Account { oauth: Some(changed), ..account.clone() }), key);
    }
    assert_ne!(secret_key("refresh", &Account { incoming: server("imap.attacker.example"), ..account.clone() }), key);
    // Nor are the refresh token and the client secret ever one name.
    assert_ne!(secret_key(crate::secrets::OAUTH_CLIENT, &account), key);
    // A Google account is named as ever.
    let google = Account { oauth: Some(OAuth { provider: OAuthProvider::Google, ..OAuth::default() }), ..account.clone() };
    assert!(!secret_key("refresh", &google).contains("oauth="));
}

#[test]
fn the_outgoing_password_is_bound_to_its_server_and_its_name() {
    let server = |host: &str| Some(Server { host: host.to_string(), port: 465, ..Default::default() });
    let account = Account {
        email: "ada@lumen.example".into(),
        incoming: server("imap.lumen.example"),
        outgoing: server("smtp.lumen.example"),
        username: "ada".into(),
        outgoing_own_sign_in: true,
        outgoing_username: "ada@relay.example".into(),
        ..Default::default()
    };
    let one = secret_key("smtp", &account);
    assert!(one.starts_with("smtp:ada@lumen.example|imap=imap.lumen.example:465|smtp=smtp.lumen.example:465|user=ada@relay.example"));
    assert_ne!(one, secret_key("password", &account), "the outgoing password is not the account's");
    let mut other_server = account.clone();
    other_server.outgoing = server("smtp.other.example");
    assert_ne!(one, secret_key("smtp", &other_server));
    let mut other_name = account.clone();
    other_name.outgoing_username = "grace@relay.example".into();
    assert_ne!(one, secret_key("smtp", &other_name));
    let mut shared = account.clone();
    shared.outgoing_own_sign_in = false;
    let shared_key = secret_key("smtp", &shared);
    assert!(shared_key.ends_with("|user="), "no name of its own, no outgoing password");
    // The incoming server's name is not part of it: changing that never loses the account's.
    let mut renamed = shared.clone();
    renamed.username = "grace".into();
    assert_eq!(secret_key("smtp", &renamed), shared_key);
}

#[test]
fn a_zimbra_password_is_named_alike_for_every_address_of_its_server() {
    let account = zimbra_account();
    let mut same = zimbra_account();
    same.zimbra.as_mut().unwrap().url = "HTTPS://Mail.Example.org:443/".into();
    assert_eq!(secret_key("password", &same), secret_key("password", &account));
    same.zimbra.as_mut().unwrap().url = "https://mail.example.org:8443".into();
    assert_ne!(secret_key("password", &same), secret_key("password", &account));
}
