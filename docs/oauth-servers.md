# Signing in with your own identity provider

> **Last reviewed:** 2026-11-22 · **Last updated:** 2026-12-27 · **Change:** minor

An IMAP account on a mail server of your own (Dovecot for IMAP, Postfix for sending, say) can
sign in on your own identity provider's page instead of with a password, the way Microsoft and
Google accounts do: Keycloak, Authentik, Zitadel, Kanidm, Authelia or any other OpenID Connect or
OAuth 2.0 server. MailCraft opens the provider's sign-in page in your browser, the provider hands
back a token, and the mail servers take the token.

Every name and address on this page is made up (`example.org`). Nothing here was tried against a
real mailbox.

## What MailCraft needs

- **The provider's addresses.** Its own address (the *issuer*, such as
  `https://id.example.org/realms/mail`), from which MailCraft finds its sign-in and token
  addresses (OpenID Connect Discovery, or RFC 8414) when you press **Discover**; or the two
  addresses typed by hand when it describes itself nowhere. Only the issuer's address is sent when
  you press Discover: not your mail address, not the client id.
- **A client registered for MailCraft** at the provider, which you (or your administrator) set up
  once:
  - a *public* client (no secret), with PKCE required, method `S256`;
  - the redirect address `http://127.0.0.1` with any port (RFC 8252 §7.3). A provider that can't
    take "any port" gets a fixed one, such as `http://127.0.0.1:53682/`, and the same port in
    MailCraft's **Redirect port** (an own provider's setting alone: Microsoft's and Google's
    sign-ins always take any free port);
  - the standard flow (authorization code) on; nothing else is needed.

  A provider that insists on a confidential client gives it a secret: enter it in **Client secret**.
  MailCraft keeps it in your system's credential store, never in the mailbox file, and sends it to
  the provider's token and revocation addresses alone. A desktop program can't really keep a secret
  from the person using it (RFC 8252 §8.5), so a public client is the better choice where the
  provider allows one.

  **Client secret sent** says how: *In the Authorization header* (`client_secret_basic`), the way
  every provider must take (RFC 6749 §2.3.1) and the one MailCraft uses unless told otherwise, or
  *In the form* (`client_secret_post`). **Discover** picks the form only when the provider's
  description lists it and not the header; one that lists nothing takes the header (RFC 8414).
- **Mail servers that take the token** with SASL OAUTHBEARER (RFC 7628) or XOAUTH2. MailCraft
  uses OAUTHBEARER when a server offers it and XOAUTH2 otherwise, or the one you choose in
  **Mechanism**. A server that offers neither is never shown the token, and MailCraft says so.

MailCraft asks the provider for `openid email offline_access`, and for any **Extra scopes** you
add (`mail`, say, if your mail servers look for one). A provider whose description lists the
scopes it has, without some of these three, isn't asked for those it doesn't list: a server may
refuse a scope it doesn't know (RFC 6749 §3.3); the hint under **Extra scopes** names those it is
asked for. `offline_access` brings a refresh token, so
that you aren't asked to sign in again each time a token runs out; a provider that won't give one
is said to when you press Discover. When a mail server turns a token down in the middle of a
Send/Receive (it ran out early, or the provider withdrew it), MailCraft renews it with the refresh
token and goes on with the same Send/Receive, once: a second refusal waits for the next one. A
server that says the token doesn't cover mail (`insufficient_scope`, RFC 7628) isn't asked again
with a renewed one, which wouldn't either: MailCraft says so, and you sign in again, allowing what
the page asks for (and check **Extra scopes**).

When the provider's page sends you back to MailCraft it may say which provider it is (`iss`,
RFC 9207; Keycloak does). MailCraft then checks it is the issuer in the settings, and uses nothing
of an answer that names another. When the provider's description says it always names itself,
Discover notes that, and an answer that doesn't is refused too; such settings need the
provider's address, to check the name against.

## Setting the account up

1. **File › Add Account**, type the address, **Connect**.
2. On the page with the servers, check the incoming and outgoing servers, then choose
   **Sign in with OAuth 2.0 instead**. (When your domain's autoconfig
   document says its mail signs in with OAuth 2.0 and names a provider, MailCraft offers that
   provider's address: **Use it**, also when the domain's SRV records name its servers.)
3. Enter the provider's address and press **Discover**, or enter the sign-in and token
   addresses. The issuer is often longer than the provider's host: a realm's address at
   Keycloak, an application's at Authentik; enter it as the provider shows it. An address
   outside the provider's own domain is named, and is used only once you
   tick **I trust these addresses**. A provider on the network whose description points to this
   computer or a private network (an address such as `10.0.0.5`) is refused; one that is there
   itself may.
4. Enter the **Client ID** (and the client secret, if the provider gave one), then **Connect**:
   your browser opens the provider's page, you sign in there, and the account is added.

**File › Info › Account Settings** shows every value the sign-in uses and lets you change them.
For a Microsoft or Google account it shows their built-in values; only the application ID (and
Microsoft's tenant) can change there, and **Use your own identity provider instead…** turns the
account into one with its own provider, after a question, keeping its application ID but none of
its addresses or scopes: enter your provider's. It is offered once the incoming and outgoing
servers are your own: a sign-in from your own provider is never sent to Microsoft's or Google's
mail servers, so an account that names them is refused.

Your own provider is never Microsoft's, Google's, Yahoo's or AOL's: an issuer, sign-in, token or
revocation address they are known to sign people in at is refused, in the window and from a command,
so that their sign-in doesn't go to other mail servers. A mailbox file's account with one is kept,
but doesn't sign in. An identity provider of your own that such a company hosts (Entra External ID
or Azure AD B2C, a server on Google's cloud) can still be used. A mail server of your own that takes
tokens straight from your company's Microsoft Entra ID or from Google can't be set up this way: it
needs a password or another identity provider. Another provider's addresses can be entered in
Account Settings. To use a password instead, remove the account and add it again, after sending or
copying anything kept only on this computer: removing an account also removes the drafts written in
MailCraft that are only here. MailCraft's access can also be removed on that company's own account
page.

The sign-in is remembered (when File › Options says to remember sign-ins) under a name that holds
the provider, its token and revocation addresses, the client id and both mail servers: changing any of them, from
here, a command or a hand-edited file, asks you to sign in again rather than sending what was
remembered anywhere new. The token goes only to the account's own incoming and outgoing servers,
over TLS, and never to Microsoft's or Google's. Removing the account gives the provider its refresh
token back (RFC 7009) when it names a revocation address, and forgets the sign-in and the client
secret here.

On the command line, `mailcraft-cli sync` prints the provider's page to open; a client secret is
read from `MAILCRAFT_CLIENT_SECRET` (the desktop program's credential store isn't used there), and
without it a client that has one doesn't start the sign-in. That secret is sent to the token
address (`tokenUrl`) the mailbox file names, and to its revocation address, only for an account
whose client has a secret (`hasSecret`): set it only for a mailbox file you trust.

A mailbox file opened in the window is held back until you confirm its servers, and **Confirm
Servers** names, for an account with its own identity provider, its sign-in page, token and
revocation addresses, client, provider and scopes too: a file that changes any of them is asked
about again.

## Keycloak

In the realm your mail users live in:

1. **Clients › Create client**: client type *OpenID Connect*, client ID `mailcraft`.
2. **Capability config**: *Client authentication* off (a public client); *Standard flow* on; the
   other flows off.
3. **Login settings**: *Valid redirect URIs* `http://127.0.0.1/*`.
4. **Advanced › Proof Key for Code Exchange Code Challenge Method**: `S256`.

The issuer is `https://id.example.org/realms/<realm>`. The tokens carry the user's `email`; your
mail servers decide which claim names the mailbox (see Dovecot below).

## Authentik

1. **Applications › Providers › Create**: *OAuth2/OpenID Provider*, client type *Public*.
2. *Redirect URIs*: `http://127.0.0.1` matched as a regular expression,
   `^http://127\.0\.0\.1:[0-9]+/$`, or a fixed port.
3. Create an application that uses the provider, with the slug you like (`mail`).

The issuer is `https://auth.example.org/application/o/<slug>/` (with the slash at the end: enter
it exactly as the provider names it; MailCraft refuses a description that names another).

## Dovecot

Dovecot checks the token itself (its `oauth2` password database), either by validating the token's
signature with the provider's keys or by asking the provider (introspection). The mechanisms to
offer are named in `auth_mechanisms`, beside the ones you keep for passwords:

```
auth_mechanisms = plain oauthbearer xoauth2
```

and the `oauth2` database names your provider and the claim that holds the user name (such as
`email` or `preferred_username`). Dovecot's own documentation (OAuth2 authentication) has the
settings for your version; the user name MailCraft sends is the account's **User name** in Server
settings (its address when that's empty), which needn't be what the provider calls you.

## Postfix

Postfix hands SMTP sign-ins to Dovecot (`smtpd_sasl_type = dovecot`, with `smtpd_sasl_path` the
socket Dovecot listens on for it). With Dovecot offering OAUTHBEARER and XOAUTH2, Postfix offers
them on the submission port too: nothing else to set.

## When it doesn't work

- **"the identity provider's description names another issuer"**: the address entered isn't the
  issuer, character for character (a slash at the end, `http` for `https`, another realm). The
  message names the issuer the description gives, when it is an address that can be shown.
- **"the identity provider doesn't describe itself at the usual addresses"**: the address may be
  the provider's host alone; its issuer is usually longer (a realm's or an application's).
- **"your identity provider refused the sign-in"**: check that the client may use the
  authorization code and refresh token grants. A provider with none (in Authentik, one made
  outside its admin screen can be) answers every sign-in with `invalid_request`.
- **"says it doesn't take the protected sign-in (PKCE with S256)"**: turn S256 on for the client.
- **"your identity provider doesn't know this client id, or its client secret"**: check the client
  ID, and the secret for a confidential client. A provider that won't take the secret in the
  header wants **Client secret sent** set to *In the form* (Discover sets it when the provider
  says so).
- **"the sign-in came back from another identity provider than the one asked"**: the page that
  sent you back named an issuer other than the one in the settings. Check the issuer address, and
  what opened the page.
- **"the … address is Microsoft's"** (or Google's, Yahoo's, AOL's): that company's sign-in can't
  be your own identity provider. A mailbox on Microsoft's worldwide service uses the built-in
  Microsoft sign-in (not the government or China clouds); a Google mailbox the built-in Google
  sign-in or an app password; a Yahoo or AOL mailbox an app password. A mail server of your own
  needs a password or another identity provider.
- **The browser says the redirect address isn't allowed**: register `http://127.0.0.1` with any
  port, or set the same fixed port in both places.
- **"the server offers no way to sign in with an access token"**: the mail server offers neither
  OAUTHBEARER nor XOAUTH2 (Dovecot's `auth_mechanisms`).
- **"the mail server says the sign-in doesn't allow MailCraft to use the mail"**: the token
  doesn't carry the scope your mail servers look for. Add it to **Extra scopes** if it isn't
  there, then sign in again and allow everything the provider's page asks for.
- **"your identity provider no longer takes this sign-in: sign in again"**: the refresh token
  expired or was revoked at the provider. Send/Receive asks you to sign in again; your mail stays.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-27 | patch | #3231: the button on the page with the servers is Sign in with OAuth 2.0 instead |
| 2026-12-23 | minor | #3074: the addresses Microsoft, Google, Yahoo and AOL are known to sign people in at are refused for your own identity provider; in the window, turning a Microsoft or Google account into an own provider's one starts with none of their addresses or scopes |
| 2026-12-06 | patch | Use it is offered for the provider a domain's autoconfig document names when its SRV records name the servers too; the issuer may be longer than the host; the issuer-mismatch message names the issuer the description gives; what a refused sign-in may mean |
| 2026-12-04 | patch | Confirm Servers names an own provider's sign-in; Discover refuses addresses on this computer or a private network from a provider that isn't there; a provider that names itself needs its address; `MAILCRAFT_CLIENT_SECRET` only for an account whose client has a secret; the Extra scopes hint names the scopes asked for |
| 2026-12-02 | patch | The redirect port is an own provider's setting alone; a mail server that says the token doesn't cover mail (`insufficient_scope`) isn't asked again with a renewed one, and what MailCraft says then |
| 2026-11-24 | patch | Use your own identity provider instead… is offered once the servers are your own: an own provider's account that names Microsoft's or Google's mail servers is refused |
| 2026-11-22 | major | First version: what an own identity provider needs, how a client secret is sent and the issuer an answer names, setting the account up, Keycloak, Authentik, Dovecot and Postfix, and what the errors mean; the command line takes a client secret from `MAILCRAFT_CLIENT_SECRET`, which goes to the token address the mailbox file names |
