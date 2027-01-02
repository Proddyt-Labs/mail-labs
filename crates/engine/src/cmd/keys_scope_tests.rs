// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Public key file the owner imports is the owner's word for the address they gave, or the one
//! address it names when that isn't the owner's own, and for no other. A file naming several
//! addresses, a correspondent's and the owner's own among them, never becomes the key mail to them is
//! encrypted to over their own, nor the owner's own copy, and the composer says it wasn't checked.
//! Every key and address is synthetic, made for these tests alone.

use mailcraft_charset::base64::STANDARD;
use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::public_keys::{KeySource, PublicKey};
use serde_json::{Value, json};

use crate::Session;
use crate::cmd::encrypting::{NotSealed, OwnKey, Will, will_encrypt};

const NOW: i64 = 1_900_000_000;
const OWNER: &str = "ada@mail.example";
const MAYA: &str = "maya@lumen.example";
const CY: &str = "cy@example.net";
const MAYA_CERT: &[u8] = include_bytes!("../../../smime/testdata/maya.enc.der");
const OWNER_CERT: &[u8] = include_bytes!("../../../smime/testdata/owner.enc.der");
const MAYA_ASC: &[u8] = include_bytes!("../../../openpgp/testdata/maya.enc.asc");
const OWNER_ASC: &[u8] = include_bytes!("../../../openpgp/testdata/owner.enc.asc");
/// A self-signed certificate (CN=Cy; RSA-2048, for mail) whose alternative names are
/// cy@example.net, maya@lumen.example and ada@mail.example. Its private key was never kept.
const CY_CERT_B64: &str = "MIIDLDCCAhSgAwIBAgIBITANBgkqhkiG9w0BAQsFADANMQswCQYDVQQDDAJDeTAeFw0yNjEyMTkwMjA4MThaFw0zNjEyMTYwMjA4MThaMA0xCzAJBgNVBAMMAkN5MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAs2BNgyoJNArZANTnmFTpZZfMQswIBKgjsyH0LggqPHGKQTR7FJitUIGM/JaAiHSWH/pkTruMLrknw4SIWkm5ufCoQwmkdoT4AgpNUwiZSwZPg8zkx6sSSTnrHT5mMM4ctDMhHERLd73zn++TkUZLIC5eZRERtwAMVtckR9/YrDutVlj2WjswrnpJqtTd+3HYd5NSCq78N6iFkywSOwjAgNmfCiYzoGoTHz1QlujMxIqdH/xWrnLO1/sgVquNhEfynUSN5zlDw1h/TQslcmhOXoAS4jSaNmjpnicQgbql4JYB7IItSkslITYF6hhtu1K9raR0EX25b9YnkHGvuknrrwIDAQABo4GWMIGTMB0GA1UdDgQWBBRBnYgMpHdz21vc9E0MQxnLbAwVazAMBgNVHRMBAf8EAjAAMA4GA1UdDwEB/wQEAwIFoDATBgNVHSUEDDAKBggrBgEFBQcDBDA/BgNVHREEODA2gQ5jeUBleGFtcGxlLm5ldIESbWF5YUBsdW1lbi5leGFtcGxlgRBhZGFAbWFpbC5leGFtcGxlMA0GCSqGSIb3DQEBCwUAA4IBAQAXIJ5eCq5s7sVL6IiG/TD9kPyLmvWh3IltO/UFKDgA6KAMLBkaD+hhSZZG4nI/NM1LfgQ98nKv2WUkeRkfsq7KTlS3swS31gWiUu1oqIOsXpB/4wgo+HznU2caHsLtHbDAytk2phrCe8wiIkkDneB0saPFSRCbtUsoZp4EpjtLSkXRCvq7eGvHzED7dWtPLbuqf05isH/rc51bbzkvVIw4S9M+ZsCE01BUA8eBwnrykWtcuUWHH8SiPJjAakVf9dkgv02jNd2swTCsREMEFR8B7YML4Ks59Etg9eugdJyMojeFWf7/xDFLhkiwNkeP90lwVTPEpeRCtAXmqjx4bTFN";
/// An OpenPGP key (Ed25519 with an X25519 subkey for encrypting) with three User IDs of its
/// own: Maya <maya@lumen.example>, Cy <cy@example.net> and Ada <ada@mail.example>. Made with
/// GnuPG for these tests; its secret key was never kept.
const CY_ASC: &str = "-----BEGIN PGP PUBLIC KEY BLOCK-----

mDMEayZRVBYJKwYBBAHaRw8BAQdAonoq8yI8Vh6zOqZQy4cpVTQrOr6ixqdLSXpt
BzpGtKu0GU1heWEgPG1heWFAbHVtZW4uZXhhbXBsZT6ImQQTFgoAQRYhBJP3pj9o
V+q21ZK7kBR+9hFUSMgsBQJrJlFVAhsDBQkSuFzsBQsJCAcCAiICBhUKCQgLAgQW
AgMBAh4HAheAAAoJEBR+9hFUSMgsRRABAP/V76Q1Q3EKa+w43zOxkiX78jaEdLvC
qb5XjmXUzbHwAP9Q+fVTZ1U/adVDkQ7sJ56KZ6XYhtYrAcYybPICdzeADrQTQ3kg
PGN5QGV4YW1wbGUubmV0PoiZBBMWCgBBFiEEk/emP2hX6rbVkruQFH72EVRIyCwF
AmsmUVQCGwMFCRK4XOwFCwkIBwICIgIGFQoJCAsCBBYCAwECHgcCF4AACgkQFH72
EVRIyCy09AEAoLTPllB+Iy14BDQvPxw5SNgzcxWWJ5o6c/ugJ+/ro50A/2HWxjN8
nlEkFly389qkDpNtHNX/5Mh6HIektW8kMJACtBZBZGEgPGFkYUBtYWlsLmV4YW1w
bGU+iJkEExYKAEEWIQST96Y/aFfqttWSu5AUfvYRVEjILAUCayZRVQIbAwUJErhc
7AULCQgHAgIiAgYVCgkICwIEFgIDAQIeBwIXgAAKCRAUfvYRVEjILJenAP48flaB
U9wfjMu3pRL2GaDbukN1C90yoflL+u+zccqVRwEAhQvSI2dh47698QU1lN7F0+N/
+SCwctJsZUEe1hhWEgO4OARrJlFVEgorBgEEAZdVAQUBAQdAiOykS0b5mF3MZX1h
rVeR7teed5VX5sjYUDtSkA/mrFMDAQgHiH4EGBYKACYWIQST96Y/aFfqttWSu5AU
fvYRVEjILAUCayZRVQIbDAUJErhc6wAKCRAUfvYRVEjILIHwAP9xovr6Hj+fGrKw
9XnDQxDteN42hi2/lARR5zadpmyDSwEAx9xGIWt1a0UMVeLrlhhDSizeLUXSFUYj
dJlsX2IrnwE=
=cwRS
-----END PGP PUBLIC KEY BLOCK-----
";

/// Three self-signed certificates of one maker (CN=Cy; P-256, for mail), each naming one address:
/// cy@example.net, maya@lumen.example and ada@mail.example. Their private keys were never kept.
const THREE_PEM: &str = "-----BEGIN CERTIFICATE-----
MIIBiDCCAS6gAwIBAgIUPcwtkWv/KoXDOwb0IIPLwmSm6kkwCgYIKoZIzj0EAwIw
DTELMAkGA1UEAwwCQ3kwHhcNMjYxMjIzMjAyMzM0WhcNMzYxMjIwMjAyMzM0WjAN
MQswCQYDVQQDDAJDeTBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABNPxFsMpoHlH
HtcdzML0gZ87PQ9Tn4yV1mo8hglMJvXJo2zp7gBGwgyEuBT/fXd18x+mATtofVea
+6FHgxhaFDCjbDBqMB0GA1UdDgQWBBTbhX0nTMhSGIClBCo8rOi/pefBSzAMBgNV
HRMBAf8EAjAAMAsGA1UdDwQEAwIDiDATBgNVHSUEDDAKBggrBgEFBQcDBDAZBgNV
HREEEjAQgQ5jeUBleGFtcGxlLm5ldDAKBggqhkjOPQQDAgNIADBFAiEAsXlAtn5U
ILiBF+QktmDqkb9i6yXBwMgMSEmmU+Sn0l8CIChqvpyTI4mf/is5VDVDsEw0XGHU
gK7pFH1zFdS4ka7q
-----END CERTIFICATE-----
-----BEGIN CERTIFICATE-----
MIIBizCCATKgAwIBAgIUAwcmk3RiIr5bc1BKGSyvSgcLXj0wCgYIKoZIzj0EAwIw
DTELMAkGA1UEAwwCQ3kwHhcNMjYxMjIzMjAyMzM0WhcNMzYxMjIwMjAyMzM0WjAN
MQswCQYDVQQDDAJDeTBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABPJTjRILIDWF
8kGaERbDkLj0yngI6jb5pZaiQ6PzsL4OrE9taHQZJl6U28w1aY0QHq/Ra4quLtQt
r8KfvRDiIyujcDBuMB0GA1UdDgQWBBTM0Il/zWwvT0ZPgMzQSInII77OHDAMBgNV
HRMBAf8EAjAAMAsGA1UdDwQEAwIDiDATBgNVHSUEDDAKBggrBgEFBQcDBDAdBgNV
HREEFjAUgRJtYXlhQGx1bWVuLmV4YW1wbGUwCgYIKoZIzj0EAwIDRwAwRAIgAsFF
7c4Ft88ae4f3SP3A745pKhV1dyoMvhETGGpHLZMCIFHQ0xHWUj4UnVLzeJiWRglp
BLLt8H9JtGDTdVCgFk9C
-----END CERTIFICATE-----
-----BEGIN CERTIFICATE-----
MIIBijCCATCgAwIBAgIUD11SUnurLYFv/uKJp7F3ySegZMQwCgYIKoZIzj0EAwIw
DTELMAkGA1UEAwwCQ3kwHhcNMjYxMjIzMjAyMzM0WhcNMzYxMjIwMjAyMzM0WjAN
MQswCQYDVQQDDAJDeTBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABOgz9+8TYA+c
upBPVwd/9dezvfcGv6LEY1IAp9JWQ4R8AbCdnSspmZeClHNNU0pWZqOZOnF/Y9if
1XLiaDHlhOKjbjBsMB0GA1UdDgQWBBRO90GsxZJ6Mm2uKLx82YTR4/zcfzAMBgNV
HRMBAf8EAjAAMAsGA1UdDwQEAwIDiDATBgNVHSUEDDAKBggrBgEFBQcDBDAbBgNV
HREEFDASgRBhZGFAbWFpbC5leGFtcGxlMAoGCCqGSM49BAMCA0gAMEUCIFcOdebN
NrIUUS7Hkx5rh1QbSMl7DSnzoYfJauQjFy4JAiEAwIeZ3tE4wrwYLFCpchCtKsBY
aHLIJyBAtot6MLvt/Zc=
-----END CERTIFICATE-----
";
/// Three OpenPGP keys of one maker (Ed25519 with an X25519 subkey for encrypting), each with one
/// User ID: Cy <cy@example.net>, Maya <maya@lumen.example> and Ada <ada@mail.example>. Made with
/// GnuPG for these tests; their secret keys were never kept.
const THREE_ASC: &str = "-----BEGIN PGP PUBLIC KEY BLOCK-----

mDMEaywtxhYJKwYBBAHaRw8BAQdACaDdlpypf62mPdxJNQSokgQWz0fihAF8NPHX
/XZJhmm0E0N5IDxjeUBleGFtcGxlLm5ldD6ImQQTFgoAQRYhBIRibyYTQEJl7pU3
VRbMC691n4yzBQJrLC3GAhsDBQkSzAMABQsJCAcCAiICBhUKCQgLAgQWAgMBAh4H
AheAAAoJEBbMC691n4yzQmsA/ios/rvc0mQ8HZnBkfEe/ksnk6LP84LwGtUigC13
j4dgAQDB6B8K9qjxV3/+4Xg2UzexMd8fSnU+9GkxGa9ahFioCbg4BGssLcYSCisG
AQQBl1UBBQEBB0B2Re2gpAEM6FctemEIF4nvMHaC/KP8CfpZM9TzHTIkUQMBCAeI
fgQYFgoAJhYhBIRibyYTQEJl7pU3VRbMC691n4yzBQJrLC3GAhsMBQkSzAMAAAoJ
EBbMC691n4yzNUgA/iXpWOMlhBsC7I3a7UyX6mq1ngBiv/atz5uBSz/0miF3AQDj
ah454XE6TaFgYYfwJmuvll+1hsQhD+ehCwOWzcRIDpgzBGssLcYWCSsGAQQB2kcP
AQEHQDdLuQUCWl4Lx05yAzwaynL2D8DoXow6f5YEKDZToP0gtBlNYXlhIDxtYXlh
QGx1bWVuLmV4YW1wbGU+iJkEExYKAEEWIQR3tKUjFXiZrFG1+qwj+ChG54M+cwUC
aywtxgIbAwUJEswDAAULCQgHAgIiAgYVCgkICwIEFgIDAQIeBwIXgAAKCRAj+ChG
54M+czGeAPwKArDT4hzDnXyCIAhn+H9FmTkgPK1a57skZqHwN83uAwEA5q8TmFDO
x9AlwZM8DBDxhdz2A3Dmva6nKf86mQU1/wO4OARrLC3GEgorBgEEAZdVAQUBAQdA
paclk7v7G6mqxxKGOCGREYXpTxYMRNwZ/rZHgS+dlRcDAQgHiH4EGBYKACYWIQR3
tKUjFXiZrFG1+qwj+ChG54M+cwUCaywtxgIbDAUJEswDAAAKCRAj+ChG54M+c7/n
AQChmmyYm4Zy2pAzTSx5rX3nj5KK0DWxD1IIrBHYSdAl+AD/aKPf/IyG8cYlDM4T
yf3BKbRA2KiQfaOotF0riVGd/AiYMwRrLC3GFgkrBgEEAdpHDwEBB0CwYPUayDYt
eALsvc5vipNSCb0sa8EgqzmJBOO+ag0ZzrQWQWRhIDxhZGFAbWFpbC5leGFtcGxl
PoiZBBMWCgBBFiEEnm1rc2lwy4o61xWLBXKNuPTrHEsFAmssLcYCGwMFCRLMAwAF
CwkIBwICIgIGFQoJCAsCBBYCAwECHgcCF4AACgkQBXKNuPTrHEvO9gEAuJNrn6u9
tFWeQj16ZjVM5ywsHjbOzLs7BNL8YAd5FNEBAMtkb9sNWzXrKzGTKdHGeQvazmbj
LsFZXRxHWT8GlH0CuDgEaywtxhIKKwYBBAGXVQEFAQEHQHJWm4129pyrm+Tk/rAu
skXdcWI7TbEwejDq9wEbDeIEAwEIB4h+BBgWCgAmFiEEnm1rc2lwy4o61xWLBXKN
uPTrHEsFAmssLcYCGwwFCRLMAwAACgkQBXKNuPTrHEu9KgEA+QAaJW6HGat0iFTn
D6GCtYGc7l+g3NuYtf74ZUHLHa8A/jtiU/nfEOEz/RO5hKLqssFwoBnPecOlLz0o
8juKR/QD
=Oovy
-----END PGP PUBLIC KEY BLOCK-----
";

/// The desktop program, which finds the owner's own key (true) or none.
struct Host(bool);

/// The owner's word in the window for a key kept; whether it is used now.
fn confirm(s: &mut Session, address: &str, format: SignatureFormat, fingerprint: &str) -> bool {
    let v = json!({"address": address, "format": format.as_str(), "fingerprint": fingerprint});
    s.run("keys.confirm", &v).unwrap()["used"].as_bool().unwrap()
}

impl crate::cmd::encrypting::Sealer for Host {
    fn seal(&self, _: SignatureFormat, _: &str, _: &[u8], _: i64) -> Result<Vec<u8>, NotSealed> {
        Err("no key of yours".into())
    }
    fn finds_own_key(&self, _: SignatureFormat, address: &str, _: i64) -> OwnKey {
        if self.0 && address == OWNER { OwnKey::Found } else { OwnKey::NotFound }
    }
}

fn cy_cert() -> Vec<u8> {
    STANDARD.decode(CY_CERT_B64).unwrap()
}

/// An IMAP account of the owner's, at ten thousand seconds before [`NOW`]; its id.
fn session() -> (Session, u64) {
    let mut s = Session::empty();
    s.clock.now = Some(NOW - 10_000);
    let a = s
        .run("account.add", &json!({"email": OWNER, "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    (s, a)
}

fn import(s: &mut Session, bytes: &[u8]) -> Value {
    s.run("keys.import", &json!({"name": "key", "data": STANDARD.encode(bytes)})).unwrap()
}

/// The owner's own key, imported with their word for whose it is.
fn import_own(s: &mut Session, bytes: &[u8]) {
    let v = s.run("keys.import", &json!({"name": "key", "data": STANDARD.encode(bytes), "address": OWNER})).unwrap();
    assert_eq!(v["imported"].as_array().unwrap().len(), 1);
    assert_eq!((&v["imported"][0]["address"], &v["imported"][0]["confirmed"]), (&json!(OWNER), &json!(true)));
}

/// Maya's certificate, as one collected from her Digitally signed mail is kept.
fn collect_maya_cert(s: &mut Session) {
    let maya = PublicKey {
        format: SignatureFormat::Smime,
        data: std::sync::Arc::new(MAYA_CERT.to_vec()),
        fingerprint: "BB".repeat(32),
        not_after: 0,
        seen: NOW - 5_000,
        verified: false,
        source: KeySource::Collected,
    };
    assert!(s.mailbox.public_keys.add(MAYA, maya));
}

/// Maya's OpenPGP key, as one that came with her mail is kept.
fn collect_maya_pgp(s: &mut Session) {
    let key = mailcraft_openpgp::PublicKey::parse(MAYA_ASC).unwrap().into_iter().next().unwrap();
    let kept = crate::digital_signature::kept_pgp_key(&key, NOW - 5_000).unwrap();
    assert_eq!(kept.source, KeySource::Collected);
    assert!(s.mailbox.public_keys.add(MAYA, kept));
}

/// A message to `to` with Encrypt on, and what Send would do with it.
fn encrypted_to(s: &mut Session, account: u64, to: &str) -> Will {
    s.clock.now = Some(NOW);
    s.run("mail.new", &json!({"to": to, "subject": "Rota", "body": "for you alone", "account": account})).unwrap();
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    will_encrypt(s, s.compose.as_ref().unwrap())
}

fn key_of<'a>(will: &'a Will, address: &str) -> &'a [u8] {
    let Will::Encrypted { to, .. } = will else { panic!("not encrypted: {will:?}") };
    to.recipients.iter().find(|r| r.address == address).map(|r| r.key.as_slice()).unwrap_or_else(|| panic!("no key for {address}"))
}

fn own_key(will: &Will) -> &[u8] {
    let Will::Encrypted { to, .. } = will else { panic!("not encrypted: {will:?}") };
    let own: Vec<&[u8]> = to.recipients.iter().filter(|r| r.own).map(|r| r.key.as_slice()).collect();
    assert_eq!(own.len(), 1, "one own copy");
    own[0]
}

fn unverified(will: &Will) -> &[String] {
    let Will::Encrypted { unverified, .. } = will else { panic!("not encrypted: {will:?}") };
    unverified
}

/// A certificate naming a correspondent and the owner, imported with no address chosen (as the
/// window imports one): mail to Maya keeps her own key, the owner's own copy keeps the owner's
/// certificate, and the queued message holds neither as the file's.
#[test]
fn a_certificate_naming_several_addresses_takes_none_of_them_over() {
    let (mut s, a) = session();
    import_own(&mut s, OWNER_CERT);
    collect_maya_cert(&mut s);

    let answer = import(&mut s, &cy_cert());
    let kept: Vec<(&str, bool)> =
        answer["imported"].as_array().unwrap().iter().map(|e| (e["address"].as_str().unwrap(), e["confirmed"].as_bool().unwrap())).collect();
    assert_eq!(kept, vec![(CY, false), (MAYA, false), (OWNER, false)], "kept, none as the owner's word");
    let cy = cy_cert();
    for address in [CY, MAYA, OWNER] {
        let k = s.mailbox.public_keys.of(address).iter().find(|k| k.data.as_slice() == cy.as_slice()).unwrap();
        assert_eq!(k.source, KeySource::Unconfirmed, "{address}");
        assert!(!k.is_owners(), "{address}");
    }
    let listed = s.run("keys.list", &json!({"address": MAYA})).unwrap();
    assert!(listed["keys"].as_array().unwrap().iter().any(|k| k["source"] == "unconfirmed"));

    let will = encrypted_to(&mut s, a, MAYA);
    assert_eq!(key_of(&will, MAYA), MAYA_CERT, "Maya's mail goes to Maya's own certificate");
    assert_eq!(own_key(&will), OWNER_CERT, "the owner's own copy is the owner's certificate");
    assert_eq!(unverified(&will), [MAYA.to_string()], "Maya's key came with mail, and the composer says so");
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let plan = s.mailbox.message(id).unwrap().encrypt_with.clone().unwrap();
    assert!(plan.recipients.iter().all(|r| r.key.as_slice() != cy.as_slice()), "the file's key is in no queued plan");
}

/// The same file, when the owner had no certificate of their own kept: the owner's own copy is
/// left for the host to find (never the file's), and mail to the address only the file named is
/// encrypted to it with the unverified note.
#[test]
fn an_unconfirmed_key_is_never_the_owners_own_and_is_said_unchecked() {
    let (mut s, a) = session();
    s.sealer = Some(std::sync::Arc::new(Host(true)));
    import(&mut s, &cy_cert());
    let will = encrypted_to(&mut s, a, CY);
    let Will::Encrypted { to, unverified, unconfirmed, .. } = &will else { panic!("not encrypted: {will:?}") };
    assert!(!to.recipients.iter().any(|r| r.own), "no own copy from the file");
    assert!(to.own_wanted(), "the host finds the owner's own key");
    assert_eq!(key_of(&will, CY), cy_cert().as_slice());
    assert_eq!((unverified.len(), unconfirmed.as_slice()), (0, [CY.to_string()].as_slice()), "said to be from a file, not from Cy's mail");
}

/// The OpenPGP form of the same: a key whose User IDs name Maya and the owner besides its own.
#[test]
fn an_openpgp_key_with_several_user_ids_takes_none_of_them_over() {
    let (mut s, a) = session();
    import_own(&mut s, OWNER_ASC);
    collect_maya_pgp(&mut s);
    let own_fp = s.mailbox.public_keys.of(OWNER)[0].fingerprint.clone();
    let maya_fp = s.mailbox.public_keys.of(MAYA)[0].fingerprint.clone();

    let answer = import(&mut s, CY_ASC.as_bytes());
    let entries = answer["imported"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert!(entries.iter().all(|e| e["confirmed"] == false && e["format"] == "openpgp"), "{answer}");
    let cy_fp = entries[0]["fingerprint"].as_str().unwrap().to_string();
    for address in [CY, MAYA, OWNER] {
        let k = s.mailbox.public_keys.of(address).iter().find(|k| k.fingerprint == cy_fp).unwrap();
        assert_eq!(k.source, KeySource::Unconfirmed, "{address}");
    }

    let will = encrypted_to(&mut s, a, MAYA);
    let Will::Encrypted { to, unverified, .. } = &will else { panic!("not encrypted: {will:?}") };
    assert_eq!(to.format, SignatureFormat::OpenPgp);
    let maya = to.recipients.iter().find(|r| r.address == MAYA).unwrap();
    assert_eq!(maya.fingerprint, maya_fp, "Maya's mail goes to Maya's own key");
    let own: Vec<&str> = to.recipients.iter().filter(|r| r.own).map(|r| r.fingerprint.as_str()).collect();
    assert_eq!(own, vec![own_fp.as_str()], "the owner's own copy is the owner's key");
    assert!(to.recipients.iter().all(|r| r.fingerprint != cy_fp));
    assert_eq!(unverified, &[MAYA.to_string()]);
}

/// What still is the owner's word: a file naming one address, and the address the owner gave for
/// a file naming several. Both are used before a collected key, without the unverified note.
#[test]
fn a_key_for_one_address_or_the_address_given_is_the_owners() {
    // One address: Maya's own certificate.
    let (mut s, a) = session();
    let v = import(&mut s, MAYA_CERT);
    assert_eq!(v["imported"].as_array().unwrap().len(), 1);
    assert_eq!(v["imported"][0]["address"], MAYA);
    assert_eq!(v["imported"][0]["confirmed"], true);
    assert_eq!(s.mailbox.public_keys.of(MAYA)[0].source, KeySource::Imported);
    let will = encrypted_to(&mut s, a, MAYA);
    assert_eq!(key_of(&will, MAYA), MAYA_CERT);
    assert!(unverified(&will).is_empty(), "the owner's own import needs no note");

    // Several addresses, and the owner said whose: theirs alone, the others not kept.
    let (mut s, a) = session();
    collect_maya_cert(&mut s);
    let v = s.run("keys.import", &json!({"data": CY_CERT_B64, "address": CY})).unwrap();
    assert_eq!(v["imported"].as_array().unwrap().len(), 1);
    assert_eq!(v["imported"][0]["address"], CY);
    assert_eq!(v["imported"][0]["confirmed"], true);
    assert_eq!(s.mailbox.public_keys.of(CY)[0].source, KeySource::Imported);
    assert_eq!(s.mailbox.public_keys.of(MAYA).len(), 1, "nothing kept for Maya");
    assert!(s.mailbox.public_keys.of(OWNER).is_empty(), "nothing kept for the owner");
    let will = encrypted_to(&mut s, a, CY);
    assert_eq!(key_of(&will, CY), cy_cert().as_slice());
    assert!(unverified(&will).is_empty());
}

/// A key kept unconfirmed becomes the owner's when they import it again for that address, and a
/// key that was the owner's for an address stays so when a file naming several brings it again.
#[test]
fn the_owners_word_for_an_address_stands_either_way_round() {
    let (mut s, _) = session();
    import(&mut s, &cy_cert());
    s.run("keys.import", &json!({"data": CY_CERT_B64, "address": MAYA})).unwrap();
    assert_eq!(s.mailbox.public_keys.of(MAYA)[0].source, KeySource::Imported);
    assert_eq!(s.mailbox.public_keys.of(CY)[0].source, KeySource::Unconfirmed);

    let (mut s, _) = session();
    s.run("keys.import", &json!({"data": CY_CERT_B64, "address": CY})).unwrap();
    let v = import(&mut s, &cy_cert());
    let cy = v["imported"].as_array().unwrap().iter().find(|e| e["address"] == CY).unwrap();
    assert_eq!(cy["confirmed"], true);
    assert_eq!(s.mailbox.public_keys.of(CY)[0].source, KeySource::Imported);
    assert_eq!(s.mailbox.public_keys.of(MAYA)[0].source, KeySource::Unconfirmed);
}

/// An unconfirmed key is no more than one that came with mail when two keys differ for one
/// address with nothing of the owner's: Send stops for the owner to choose, and the choice is
/// theirs.
#[test]
fn two_unconfirmed_keys_for_one_address_are_the_owners_to_choose_between() {
    let (mut s, a) = session();
    import(&mut s, &cy_cert());
    let other = PublicKey {
        format: SignatureFormat::Smime,
        data: std::sync::Arc::new(MAYA_CERT.to_vec()),
        fingerprint: "CC".repeat(32),
        not_after: 0,
        seen: NOW - 1,
        verified: false,
        source: KeySource::Unconfirmed,
    };
    assert!(s.mailbox.public_keys.add(MAYA, other));
    let will = encrypted_to(&mut s, a, MAYA);
    assert!(matches!(will, Will::Conflict { .. }), "{will:?}");
}

/// A file of several keys, each naming one address, is no more the owner's word than one key naming
/// them all: what is decided is decided for the file. In both formats.
#[test]
fn a_file_of_keys_for_one_address_each_takes_none_of_them_over() {
    for (format, file, own) in [(SignatureFormat::Smime, THREE_PEM, OWNER_CERT), (SignatureFormat::OpenPgp, THREE_ASC, OWNER_ASC)] {
        let (mut s, a) = session();
        import_own(&mut s, own);
        match format {
            SignatureFormat::Smime => collect_maya_cert(&mut s),
            SignatureFormat::OpenPgp => collect_maya_pgp(&mut s),
        }
        let (own_fp, maya_fp) = (s.mailbox.public_keys.of(OWNER)[0].fingerprint.clone(), s.mailbox.public_keys.of(MAYA)[0].fingerprint.clone());

        let answer = import(&mut s, file.as_bytes());
        let entries = answer["imported"].as_array().unwrap();
        assert_eq!(entries.len(), 3, "{answer}");
        assert!(entries.iter().all(|e| e["confirmed"] == false), "{answer}");
        for e in entries {
            let (address, fingerprint) = (e["address"].as_str().unwrap(), e["fingerprint"].as_str().unwrap());
            let k = s.mailbox.public_keys.of(address).iter().find(|k| k.fingerprint == fingerprint).unwrap();
            assert_eq!(k.source, KeySource::Unconfirmed, "{format:?} {address}");
        }

        let will = encrypted_to(&mut s, a, MAYA);
        let Will::Encrypted { to, .. } = &will else { panic!("not encrypted: {will:?}") };
        assert_eq!(to.format, format);
        let used: Vec<(&str, &str, bool)> = to.recipients.iter().map(|r| (r.address.as_str(), r.fingerprint.as_str(), r.own)).collect();
        assert_eq!(used, vec![(MAYA, maya_fp.as_str(), false), (OWNER, own_fp.as_str(), true)], "{format:?}: the keys kept before the file");
        assert_eq!(unverified(&will), [MAYA.to_string()], "{format:?}");
        let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
        let plan = s.mailbox.message(id).unwrap().encrypt_with.clone().unwrap();
        assert!(
            plan.recipients.iter().all(|r| entries.iter().all(|e| e["fingerprint"] != r.fingerprint.as_str())),
            "{format:?}: no key of the file is in a queued plan"
        );
    }
}

/// A key that names the owner's own address alone waits for their word: nothing but the owner makes
/// a key the one their own copies go to. The word given (`address`), it is, and over the one before.
#[test]
fn a_key_for_the_owners_own_address_alone_waits_for_their_word() {
    for (theirs, strangers) in [(OWNER_CERT, last_of(THREE_PEM, "CERTIFICATE")), (OWNER_ASC, Vec::new())] {
        let (mut s, a) = session();
        s.sealer = Some(std::sync::Arc::new(Host(true)));
        let answer = import(&mut s, theirs);
        assert_eq!(answer["imported"][0]["address"], OWNER);
        assert_eq!(answer["imported"][0]["confirmed"], false, "{answer}");
        assert_eq!(s.mailbox.public_keys.of(OWNER)[0].source, KeySource::Unconfirmed);
        import(&mut s, if theirs == OWNER_CERT { MAYA_CERT } else { MAYA_ASC });
        let will = encrypted_to(&mut s, a, MAYA);
        let Will::Encrypted { to, .. } = &will else { panic!("not encrypted: {will:?}") };
        assert!(to.own_wanted() && !to.recipients.iter().any(|r| r.own), "the host finds the owner's own key");

        import_own(&mut s, theirs);
        let own_fp = s.mailbox.public_keys.of(OWNER)[0].fingerprint.clone();
        let own_copy = |s: &Session| {
            let will = will_encrypt(s, s.compose.as_ref().unwrap());
            let Will::Encrypted { to, .. } = will else { panic!("not encrypted: {will:?}") };
            to.recipients.into_iter().filter(|r| r.own).map(|r| r.fingerprint).collect::<Vec<_>>()
        };
        assert_eq!(own_copy(&s), vec![own_fp.clone()]);
        // A stranger's certificate for the owner's address, imported later: theirs stays.
        if !strangers.is_empty() {
            s.clock.now = Some(NOW + 60);
            assert_eq!(import(&mut s, &strangers)["imported"][0]["confirmed"], false);
            assert_eq!(s.mailbox.public_keys.of(OWNER).len(), 2);
            assert_eq!(own_copy(&s), vec![own_fp]);
        }
    }
}

/// What the owner is asked about an agent's import says of every key and address what the import
/// then does: trusted is only one the owner vouched for already. Every kind of file, with each address
/// given and with none, on an empty store and on one where the owner has vouched for some of the keys.
#[test]
fn the_question_says_of_every_key_what_the_import_does() {
    let files: [&[u8]; 8] = [MAYA_CERT, OWNER_CERT, &cy_cert(), THREE_PEM.as_bytes(), MAYA_ASC, OWNER_ASC, CY_ASC.as_bytes(), THREE_ASC.as_bytes()];
    let (mut trusted, mut not) = (0, 0);
    for (n, file) in files.iter().enumerate() {
        for only in [None, Some(CY), Some(MAYA), Some(OWNER)] {
            for vouched in [None, Some(MAYA), Some(OWNER)] {
                let (mut s, _) = session();
                let mut params = json!({"data": STANDARD.encode(file)});
                if let Some(a) = vouched {
                    let mut earlier = params.clone();
                    earlier["address"] = json!(a);
                    if s.run("keys.import", &earlier).is_err() {
                        continue;
                    }
                }
                if let Some(a) = only {
                    params["address"] = json!(a);
                }
                let vouched_before: Vec<(String, String)> = (s.mailbox.public_keys.iter())
                    .flat_map(|(a, keys)| keys.iter().filter(|k| k.is_owners()).map(move |k| (a.to_string(), k.fingerprint.clone())))
                    .collect();
                s.agent = Some(crate::agent::Class::ALL.to_vec());
                let asked = crate::agent::describe(&s, "keys.import", &params);
                let Ok(answer) = s.run("keys.import", &params) else {
                    assert!(asked.contains("none of its keys is for an address"), "file {n}: {asked}");
                    continue;
                };
                let entries = answer["imported"].as_array().unwrap();
                for e in entries {
                    let address = e["address"].as_str().unwrap();
                    let digits = crate::digital_signature::fingerprint_digits(e["fingerprint"].as_str().unwrap());
                    let before = vouched_before.iter().any(|(a, f)| a == address && f == e["fingerprint"].as_str().unwrap());
                    assert_eq!(e["confirmed"], before, "file {n}, {only:?}, {vouched:?}: {address}");
                    let trust = if before { "trusted already" } else { "not trusted until you confirm it" };
                    let said =
                        format!("\u{201c}{address}\u{201d} ({} key …{}, {trust})", e["format"].as_str().unwrap(), &digits[digits.len() - 16..]);
                    assert!(asked.contains(&said), "file {n}, {only:?}, {vouched:?}: {said:?} isn't in {asked:?}");
                    *(if before { &mut trusted } else { &mut not }) += 1;
                }
                assert_eq!(asked.matches(" key …").count(), entries.len(), "every key and address, each once: {asked}");
            }
        }
    }
    assert!(trusted > 0 && not > 0, "{trusted} {not}");
}

/// The certificates of one address in a file (a renewed one with the one before), not the owner's,
/// are still the owner's word: the file names nobody else.
#[test]
fn a_file_of_keys_for_one_address_alone_is_the_owners_word() {
    let (mut s, _) = session();
    let start = THREE_PEM.match_indices("-----BEGIN").nth(1).unwrap().0;
    let end = THREE_PEM.match_indices("-----BEGIN").nth(2).unwrap().0;
    let v = import(&mut s, format!("{}{}", pem(MAYA_CERT), &THREE_PEM[start..end]).as_bytes());
    let entries = v["imported"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{v}");
    assert!(entries.iter().all(|e| e["address"] == MAYA && e["confirmed"] == true), "{v}");
}

/// The last PEM block of `file`, whose label is `label`.
fn last_of(file: &str, label: &str) -> Vec<u8> {
    let begin = format!("-----BEGIN {label}-----");
    file.as_bytes()[file.rfind(&begin).unwrap()..].to_vec()
}

/// A key a file named without the owner's word, which then comes with that person's own mail, is as
/// good as any other that did: a stranger's key under their name stops Send for the owner to
/// choose, and doesn't take its place.
#[test]
fn an_unconfirmed_key_that_comes_with_mail_is_a_collected_one() {
    let (mut s, a) = session();
    import(&mut s, &[THREE_PEM.as_bytes(), b"\n", pem(MAYA_CERT).as_bytes()].concat());
    let kept = |s: &Session| s.mailbox.public_keys.of(MAYA).iter().find(|k| k.data.as_slice() == MAYA_CERT).cloned().unwrap();
    assert_eq!(kept(&s).source, KeySource::Unconfirmed);
    // (A copy of it found on the way says nothing by itself: the Digital signature has to count.)
    let came = PublicKey { source: KeySource::Collected, seen: NOW - 3, ..kept(&s) };
    s.mailbox.public_keys.add(MAYA, came.clone());
    assert_eq!(kept(&s).source, KeySource::Unconfirmed);
    assert!(s.mailbox.public_keys.came_with_mail(MAYA, came.format, &came.fingerprint));
    assert_eq!(kept(&s).source, KeySource::Collected);
    // The file's word for it again takes nothing back.
    import(&mut s, &[THREE_PEM.as_bytes(), b"\n", pem(MAYA_CERT).as_bytes()].concat());
    assert_eq!(kept(&s).source, KeySource::Collected);
    let will = encrypted_to(&mut s, a, MAYA);
    assert_eq!(key_of(&will, MAYA), MAYA_CERT, "not the file's other key for her");
}

/// An alias is an address of the owner's as the account's own is: a key nobody vouched for, from a
/// file or from mail, is never used for it.
#[test]
fn a_key_for_an_alias_of_the_owners_waits_for_their_word() {
    for source in [KeySource::Unconfirmed, KeySource::Collected] {
        let (mut s, a) = session();
        s.run("account.setSenderAddresses", &json!({"id": a, "addresses": [{"email": MAYA}]})).unwrap();
        assert!(s.mailbox.is_owners(MAYA) && !s.mailbox.is_own_address(MAYA));
        import(&mut s, MAYA_CERT);
        let imported = s.mailbox.public_keys.of(MAYA)[0].clone();
        assert_eq!(imported.source, KeySource::Unconfirmed, "one address, and the owner's");
        s.mailbox.public_keys.remove(MAYA, &imported.fingerprint);
        s.mailbox.public_keys.add(MAYA, PublicKey { source, ..imported });
        assert!(matches!(encrypted_to(&mut s, a, MAYA), Will::Conflict { .. }), "{source:?}");
    }
}

/// An import by an agent, whatever it was allowed, or by a script on the control channel is never the owner's
/// word: with the address given too the key waits for Confirm address, beside or in place of none; the owner's
/// own import is their word as it was.
#[test]
fn only_the_owners_import_says_whose_a_key_is() {
    use crate::agent::{Access, Class, classify};
    for address in [OWNER, MAYA] {
        let data = if address == OWNER { OWNER_CERT } else { MAYA_CERT };
        let params = json!({"data": STANDARD.encode(data), "address": format!(" {} ", address.to_uppercase())});
        let alone = json!({"data": STANDARD.encode(data)});
        for (agent, by_owner) in [(Some(Class::ALL.to_vec()), None), (Some(Class::ALL.to_vec()), Some(true)), (None, Some(false))] {
            for params in [&params, &alone] {
                let (mut s, _) = session();
                assert_eq!(classify(&s, "keys.import", params), Access::Owner(Class::Settings));
                (s.agent, s.by_owner) = (agent.clone(), by_owner);
                let v = s.run("keys.import", params).unwrap();
                assert_eq!(v["imported"][0]["confirmed"], false, "{address}");
                assert!(v["note"].as_str().unwrap().contains("Confirm address"), "{v}");
                let kept = s.mailbox.public_keys.of(address)[0].clone();
                assert_eq!(kept.source, KeySource::Unconfirmed, "{address}");
                (s.agent, s.by_owner) = (None, None);
                confirm(&mut s, address, kept.format, &kept.fingerprint);
                assert!(s.mailbox.public_keys.of(address)[0].vouched(address == OWNER), "{address}: by the owner's word");
            }
        }
        let (mut s, _) = session();
        let v = s.run("keys.import", &params).unwrap();
        assert!(v["imported"][0]["confirmed"] == true && v.get("note").is_none(), "{v}");
    }
}

/// Nor does an agent's or a script's import of a key kept already change which of two the owner vouched for
/// is used.
#[test]
fn a_scripts_import_again_doesnt_choose_between_the_owners_keys() {
    let (mut s, a) = session();
    let given = |key: &[u8]| json!({"data": STANDARD.encode(key), "address": MAYA});
    s.clock.now = Some(NOW - 200);
    s.run("keys.import", &given(MAYA_ASC)).unwrap();
    s.clock.now = Some(NOW - 100);
    s.run("keys.import", &given(&other_maya())).unwrap();
    let used = |s: &mut Session| {
        let will = encrypted_to(s, a, MAYA);
        let Will::Encrypted { to, .. } = &will else { panic!("{will:?}") };
        to.recipients[0].fingerprint.clone()
    };
    let newer = used(&mut s);
    (s.by_owner, s.clock.now) = (Some(false), Some(NOW));
    let v = s.run("keys.import", &given(MAYA_ASC)).unwrap();
    assert_eq!(v["imported"][0]["confirmed"], true, "still theirs");
    s.by_owner = None;
    assert_eq!(used(&mut s), newer);
    s.run("keys.import", &given(MAYA_ASC)).unwrap();
    assert_ne!(used(&mut s), newer, "the owner's own does");
}

/// `der` as a PEM certificate.
fn pem(der: &[u8]) -> String {
    format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", STANDARD.encode(der))
}

/// Every key the store can hold for a correspondent, in either form: how it came, and whether the
/// owner vouched for it.
const KINDS: [(SignatureFormat, KeySource, bool); 11] = {
    use KeySource::{Chosen, Collected, Earlier, Imported, Unconfirmed};
    use SignatureFormat::{OpenPgp, Smime};
    [
        (Smime, Imported, false),
        (Smime, Chosen, false),
        (Smime, Collected, false),
        (Smime, Unconfirmed, false),
        (Smime, Earlier, false),
        (OpenPgp, Unconfirmed, true),
        (OpenPgp, Imported, false),
        (OpenPgp, Chosen, false),
        (OpenPgp, Collected, false),
        (OpenPgp, Unconfirmed, false),
        (OpenPgp, Earlier, false),
    ]
};

/// A key of Maya's that came with mail, in `format`.
fn a_key(format: SignatureFormat, pgp: &[u8]) -> PublicKey {
    let data = if format == SignatureFormat::Smime { MAYA_CERT.to_vec() } else { pgp.to_vec() };
    PublicKey { format, data: data.into(), fingerprint: String::new(), not_after: 0, seen: 0, verified: false, source: KeySource::Collected }
}

/// One choice over both forms: whatever one to three keys are kept for a correspondent, usable or not, and
/// whichever form the message is signed in, mail goes to a key from a stranger's file only when nothing
/// else is kept, never to one an earlier version imported, to a vouched one whenever there is one in a
/// form it may go in, to no other where there is one in the other form, and the window says truly where an
/// unvouched one came from. It goes in the clear only when no key kept can be used.
#[test]
fn a_key_is_chosen_by_what_is_kept_in_both_forms() {
    use SignatureFormat::{OpenPgp, Smime};
    let (mut s, a) = session();
    s.clock.now = Some(NOW);
    let pgp = mailcraft_openpgp::PublicKey::parse(MAYA_ASC).unwrap().into_iter().next().unwrap().to_bytes();
    let vouched = |(_, source, verified): (SignatureFormat, KeySource, bool)| verified || matches!(source, KeySource::Imported | KeySource::Chosen);
    let (mut seen, mut encrypted, mut asked) = (0, 0, 0);
    let n = KINDS.len();
    // (A set by its bits; `dead` the one of them, if any, that can't be encrypted to.)
    for set in (1u32..1 << n).filter(|b| b.count_ones() <= 3) {
        let kinds: Vec<_> = KINDS.iter().enumerate().filter(|(i, _)| set & (1 << i) != 0).map(|(_, k)| *k).collect();
        for dead in (0..kinds.len()).map(Some).chain([None]) {
            let mut keys = mailcraft_model::public_keys::PublicKeys::default();
            for (i, (format, source, verified)) in kinds.iter().enumerate() {
                let data = if dead == Some(i) {
                    vec![1, 2, 3]
                } else if *format == Smime {
                    MAYA_CERT.to_vec()
                } else {
                    pgp.clone()
                };
                let fingerprint = format!("F{i}");
                let key = PublicKey {
                    format: *format,
                    data: data.into(),
                    fingerprint: fingerprint.clone(),
                    not_after: 0,
                    seen: 10 + i as i64,
                    verified: false,
                    source: *source,
                };
                keys.add(MAYA, key);
                if *verified {
                    keys.set_verified(MAYA, &fingerprint, true);
                }
            }
            s.mailbox.public_keys = keys;
            // (What the store made of them: one chosen beside one imported isn't any more.)
            let kinds: Vec<_> = s.mailbox.public_keys.of(MAYA).iter().map(|k| (k.format, k.source, k.verified)).collect();
            let account = s.mailbox.account(a).unwrap();
            for signed in [None, Some(Smime), Some(OpenPgp)] {
                for choice in [Some(true), None] {
                    let mut account = account.clone();
                    account.encryption.when_possible = true;
                    let sign = signed.map(|format| mailcraft_model::signing::SigningKey { format, ..crate::cmd::signing::no_usable_key() });
                    let will = crate::cmd::encrypting::plan(&s.mailbox, &account, &[MAYA.to_string()], sign.as_ref(), choice, NOW);
                    let what = format!("{kinds:?}, dead {dead:?}, signed {signed:?}, {choice:?}: {will:?}");
                    seen += 1;
                    let earlier = kinds.iter().any(|k| k.1 == KeySource::Earlier);
                    let any_vouched = kinds.iter().any(|k| vouched(*k));
                    match &will {
                        Will::Encrypted { to, unverified, unconfirmed, .. } => {
                            encrypted += 1;
                            let used = s.mailbox.public_keys.of(MAYA).iter().find(|k| k.fingerprint == to.recipients[0].fingerprint).unwrap();
                            let kind = (used.format, used.source, used.verified);
                            assert!(vouched(kind) || !earlier, "another key, unasked: {what}");
                            assert!(used.source != KeySource::Earlier, "{what}");
                            if !vouched(kind) {
                                assert!(!any_vouched, "another key's place taken, unasked: {what}");
                            }
                            if kind.1 == KeySource::Unconfirmed && !used.verified {
                                assert!(kinds.iter().all(|k| k.1 == KeySource::Unconfirmed && !k.2), "a file's word over another key: {what}");
                            }
                            let said = (unverified.len(), unconfirmed.len());
                            let wanted = match (vouched(kind), used.source) {
                                (true, _) => (0, 0),
                                (false, KeySource::Collected) => (1, 0),
                                (false, _) => (0, 1),
                            };
                            assert_eq!(said, wanted, "{what}");
                        }
                        Will::Conflict { format, conflicts } => {
                            asked += 1;
                            assert!(!conflicts[0].candidates.is_empty(), "{what}");
                            // (Whichever the owner says it is, it is used from then on, and another that
                            // comes after changes nothing.)
                            for c in &conflicts[0].candidates {
                                let mut mb = s.mailbox.clone();
                                assert!(mb.public_keys.confirm(MAYA, *format, &c.fingerprint, false, 100), "{what}");
                                for later in [false, true] {
                                    if later {
                                        let new = PublicKey { fingerprint: "LATER".into(), seen: 200, ..a_key(*format, &pgp) };
                                        assert!(mb.public_keys.add(MAYA, new));
                                    }
                                    let will = crate::cmd::encrypting::plan(&mb, &account, &[MAYA.to_string()], sign.as_ref(), choice, NOW);
                                    let Will::Encrypted { to, .. } = &will else { panic!("{what}, then {will:?}") };
                                    assert_eq!(to.recipients[0].fingerprint, c.fingerprint, "{what}, then {will:?}");
                                }
                            }
                        }
                        _ => {
                            // (Nothing goes in the clear, by the account's setting, while a key that could
                            // be used is there, in a form the message may go in.)
                            let there = s.mailbox.public_keys.of(MAYA).iter().any(|k| k.data.len() > 3 && signed.is_none_or(|f| f == k.format));
                            assert!(!there, "{what}");
                            if any_vouched && dead.is_none() && signed.is_none() {
                                panic!("{what}");
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(seen > 5_000 && encrypted > 500 && asked > 500, "{seen} {encrypted} {asked}");
}

/// A mailbox of an earlier version: a key it says was imported is used for nothing until the owner says
/// it is that address's, once. Until then a message neither goes in the clear nor to another key kept for the
/// address, whatever governs it, a waiting one too; and no key goes.
#[test]
fn a_key_an_earlier_version_imported_is_asked_about_once() {
    let (mut s, a) = session();
    s.sealer = Some(std::sync::Arc::new(Host(true)));
    import(&mut s, MAYA_CERT);
    import_own(&mut s, OWNER_CERT);
    collect_maya_pgp(&mut s);
    // (As the earlier version wrote them.)
    let mut file = serde_json::to_value(&s.mailbox.public_keys).unwrap();
    for keys in file.as_object_mut().unwrap().values_mut() {
        for key in keys.as_array_mut().unwrap().iter_mut().filter(|k| k["format"] == "smime") {
            key["source"] = json!("imported");
        }
    }
    s.mailbox.public_keys = serde_json::from_value(file).unwrap();
    assert_eq!(s.mailbox.public_keys.iter().map(|(_, k)| k.len()).sum::<usize>(), 3, "none goes");

    let will = encrypted_to(&mut s, a, MAYA);
    let Will::Conflict { format, conflicts } = &will else { panic!("not asked: {will:?}") };
    assert_eq!((*format, conflicts[0].candidates.len(), conflicts[0].candidates[0].from_file), (SignatureFormat::Smime, 1, true));
    assert!(s.run("compose.send", &json!({})).is_err(), "no command answers for the owner");
    // By the account's setting alone, it isn't sent in the clear either.
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    s.compose.as_mut().unwrap().encrypt = None;
    assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Conflict { .. }));
    // Nor one that waited already.
    let m = mailcraft_model::Message { account: a, to: vec![mailcraft_model::Address::new("", MAYA)], ..Default::default() };
    let waiting = crate::cmd::encrypting::decided(&s.mailbox, m, NOW);
    assert!(waiting.encrypt_with.is_none() && mailcraft_mime_model::encryption_missing(&waiting));

    // Their word, in the window: used from then on, and not asked again after the mailbox is opened anew.
    let fingerprint = conflicts[0].candidates[0].fingerprint.clone();
    confirm(&mut s, MAYA, SignatureFormat::Smime, &fingerprint);
    s.mailbox.public_keys = serde_json::from_value(serde_json::to_value(&s.mailbox.public_keys).unwrap()).unwrap();
    let will = will_encrypt(&s, s.compose.as_ref().unwrap());
    assert_eq!(key_of(&will, MAYA), MAYA_CERT);
    // The owner's own, which nobody confirmed, isn't used: the host finds the owner's own key.
    let Will::Encrypted { to, unverified, unconfirmed, .. } = &will else { panic!("{will:?}") };
    assert!(to.own_wanted() && unverified.is_empty() && unconfirmed.is_empty());
}

/// A key the owner vouched for as somebody else's isn't the owner's own because its address becomes
/// theirs: an alias added since, or an address their server says the mailbox takes mail at.
#[test]
fn a_key_vouched_for_as_somebody_elses_is_not_the_owners_once_the_address_is() {
    for by_server in [false, true] {
        let (mut s, a) = session();
        import(&mut s, MAYA_CERT);
        assert_eq!(s.mailbox.public_keys.of(MAYA)[0].source, KeySource::Imported);
        if by_server {
            s.mailbox.account_mut(a).unwrap().server_addresses = Some(vec![MAYA.into()]);
        } else {
            s.run("account.setSenderAddresses", &json!({"id": a, "addresses": [{"email": MAYA}]})).unwrap();
        }
        assert!(s.mailbox.takes_mail_at(MAYA));
        assert!(matches!(encrypted_to(&mut s, a, MAYA), Will::Conflict { .. }), "{by_server}");
        // A file naming it alone isn't their word for it now; the address given is.
        assert_eq!(import(&mut s, MAYA_CERT)["imported"][0]["confirmed"], false, "{by_server}");
        s.run("keys.import", &json!({"data": STANDARD.encode(MAYA_CERT), "address": MAYA})).unwrap();
        assert_eq!(s.mailbox.public_keys.of(MAYA)[0].source, KeySource::Own);
        let will = will_encrypt(&s, s.compose.as_ref().unwrap());
        assert_eq!(key_of(&will, MAYA), MAYA_CERT);
    }
}

/// `s`'s keys for `address`, written again with `source` as the mailbox file says it.
fn kept_as(s: &mut Session, address: &str, source: &str) {
    let mut file = serde_json::to_value(&s.mailbox.public_keys).unwrap();
    for key in file[address].as_array_mut().unwrap() {
        key["source"] = json!(source);
    }
    s.mailbox.public_keys = serde_json::from_value(file).unwrap();
}

/// Encrypt when every recipient has a key, and a key there for an address of the owner's that waits for
/// their word, whatever brought it: nothing goes, is uploaded or waits in the clear. They are asked; but the
/// key whose private half this computer has is used without a word.
#[test]
fn a_key_of_the_owners_that_waits_for_their_word_never_lets_mail_go_in_the_clear() {
    // (As 0.19 wrote one, imported, chosen, and come with mail.)
    for source in ["imported", "unconfirmed", "chosen", "collected"] {
        for alias in [false, true] {
            for others in [false, true] {
                for host in [None, Some(false), Some(true)] {
                    let (mut s, a) = session();
                    s.clock.now = Some(NOW);
                    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
                    let (own, cert) = if alias { (MAYA, MAYA_CERT) } else { (OWNER, OWNER_CERT) };
                    if alias {
                        s.run("account.setSenderAddresses", &json!({"id": a, "addresses": [{"email": MAYA}]})).unwrap();
                    }
                    s.run("keys.import", &json!({"data": STANDARD.encode(cert), "address": own})).unwrap();
                    kept_as(&mut s, own, source);
                    s.run("keys.import", &json!({"data": CY_CERT_B64, "address": CY})).unwrap();
                    s.sealer = host.map(|finds| std::sync::Arc::new(Host(finds)) as _);
                    let to = if others { format!("{own}, {CY}") } else { own.to_string() };
                    let what = format!("{source}, alias {alias}, others {others}, host {host:?}");
                    s.run("mail.new", &json!({"to": to, "subject": "Rota", "body": "for me alone", "account": a})).unwrap();
                    let will = will_encrypt(&s, s.compose.as_ref().unwrap());
                    if !alias && host == Some(true) {
                        let Will::Encrypted { to, .. } = &will else { panic!("{what}: {will:?}") };
                        assert!(to.own_wanted() && to.checked().is_some() && to.recipients.iter().all(|r| r.address == CY), "{what}: {to:?}");
                        let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
                        let going = crate::cmd::encrypting::decided(&s.mailbox, s.mailbox.message(id).unwrap().clone(), NOW);
                        assert!(going.encrypt_with.is_some_and(|to| to.own_wanted()), "{what}");
                    } else {
                        let Will::Conflict { conflicts, .. } = &will else { panic!("{what}: {will:?}") };
                        assert_eq!((conflicts[0].address.as_str(), conflicts[0].candidates.len()), (own, 1), "{what}");
                        let refused = s.run("compose.send", &json!({})).unwrap_err().to_string();
                        assert!(refused.contains(own), "{what}: {refused}");
                        // (One that waited already: never without an Encrypted form, and held when none is made.)
                        let m = mailcraft_model::Message { account: a, to: mailcraft_model::Address::parse_list(&to), ..Default::default() };
                        let waiting = crate::cmd::encrypting::decided(&s.mailbox, m, NOW);
                        assert!(mailcraft_mime_model::encryption_missing(&waiting), "{what}");
                    }
                }
            }
        }
    }
}

/// A draft of such a message goes up to no server in the clear: a Microsoft account's and an Exchange
/// server's stay on this computer.
#[test]
fn a_draft_waiting_for_the_owners_word_on_a_key_stays_here() {
    for account in [
        json!({"email": OWNER, "kind": "microsoft"}),
        json!({"email": OWNER, "kind": "exchange", "ews": {"url": "https://mail.example/EWS/Exchange.asmx", "username": "ada"}}),
    ] {
        let mut s = Session::empty();
        s.clock.now = Some(NOW);
        let a = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
        s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
        import_own(&mut s, OWNER_CERT);
        kept_as(&mut s, OWNER, "imported");
        s.run("mail.new", &json!({"to": OWNER, "subject": "Rota", "body": "for me alone", "account": a})).unwrap();
        let id = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
        assert!(s.mailbox.message(id).unwrap().local_only, "{account}");
    }
}

/// A key the owner vouched for, and a newer one for the same address from a file naming it alone, in either
/// form: the newer one waits beside it, and becomes the one used by the owner's word alone. A Verified key
/// comes before any other.
#[test]
fn a_newer_key_never_takes_the_place_of_one_the_owner_vouched_for() {
    for (first, second) in [(MAYA_ASC.to_vec(), other_maya()), (MAYA_ASC.to_vec(), MAYA_CERT.to_vec()), (MAYA_CERT.to_vec(), MAYA_ASC.to_vec())] {
        let (mut s, a) = session();
        assert_eq!(import(&mut s, &first)["imported"][0]["confirmed"], true);
        let theirs = s.mailbox.public_keys.of(MAYA)[0].fingerprint.clone();
        s.clock.now = Some(NOW - 100);
        assert_eq!(import(&mut s, &second)["imported"][0]["confirmed"], false);
        assert_eq!(s.mailbox.public_keys.of(MAYA).len(), 2);
        let will = encrypted_to(&mut s, a, MAYA);
        let Will::Encrypted { to, .. } = &will else { panic!("{will:?}") };
        assert_eq!(to.recipients[0].fingerprint, theirs);
        // The same one again is as it was.
        assert_eq!(import(&mut s, &first)["imported"][0]["confirmed"], true);
        // By their word for the address, it is theirs as well.
        let v = s.run("keys.import", &json!({"data": STANDARD.encode(&second), "address": MAYA})).unwrap();
        assert_eq!(v["imported"][0]["confirmed"], true);
    }
    // Verified, and another confirmed since.
    let (mut s, a) = session();
    import(&mut s, MAYA_ASC);
    let verified = s.mailbox.public_keys.of(MAYA)[0].clone();
    assert!(s.mailbox.public_keys.set_verified(MAYA, &verified.fingerprint, true));
    let other = PublicKey { fingerprint: "DD".repeat(20), seen: NOW - 1, verified: false, source: KeySource::Imported, ..verified.clone() };
    assert!(s.mailbox.public_keys.add(MAYA, other));
    assert_eq!(s.mailbox.public_keys.of(MAYA)[0].fingerprint, "DD".repeat(20), "the newest is first");
    let will = encrypted_to(&mut s, a, MAYA);
    let Will::Encrypted { to, .. } = &will else { panic!("{will:?}") };
    assert_eq!(to.recipients[0].fingerprint, verified.fingerprint);
}

/// The key for Maya alone of [`THREE_ASC`].
fn other_maya() -> Vec<u8> {
    mailcraft_openpgp::PublicKey::parse(THREE_ASC.as_bytes()).unwrap().remove(1).to_bytes()
}

/// An agent, whatever it was allowed in advance, neither puts a key in the place of one the owner vouched
/// for, nor takes that one away without their yes in the window.
#[test]
fn an_agent_never_replaces_a_key_the_owner_vouched_for_without_their_yes() {
    use crate::agent::{Access, Class, classify};
    let (mut s, a) = session();
    import(&mut s, MAYA_CERT);
    let fingerprint = s.mailbox.public_keys.of(MAYA)[0].fingerprint.clone();
    // One it brings only waits beside it.
    s.agent = Some(Class::ALL.to_vec());
    s.run("keys.import", &json!({"data": STANDARD.encode(other_maya()), "address": MAYA})).unwrap();
    s.agent = None;
    assert_eq!(s.mailbox.public_keys.of(MAYA).len(), 2);
    let will = encrypted_to(&mut s, a, MAYA);
    let Will::Encrypted { to, .. } = &will else { panic!("{will:?}") };
    assert_eq!(to.recipients[0].fingerprint, fingerprint);
    let remove = json!({"address": MAYA.to_uppercase(), "fingerprint": fingerprint.to_lowercase()});
    assert_eq!(classify(&s, "keys.remove", &remove), Access::Asked(Class::Settings));
    kept_as(&mut s, MAYA, "unconfirmed");
    assert_eq!(classify(&s, "keys.remove", &remove), Access::Owner(Class::Settings));
}

/// What the owner reads of an agent's Encrypted send says whose key nobody vouched for, and how it came.
#[test]
fn the_question_on_an_agents_send_says_whose_key_isnt_confirmed() {
    let (mut s, a) = session();
    import_own(&mut s, OWNER_CERT);
    s.run("keys.import", &json!({"data": STANDARD.encode(MAYA_CERT), "address": MAYA})).unwrap();
    s.run("keys.import", &json!({"data": CY_CERT_B64, "address": CY})).unwrap();
    for (maya, cy, said) in [
        ("imported-for", "imported-for", " (Encrypted)"),
        ("collected", "imported-for", "; the key of maya@lumen.example came with mail and you haven't checked it)"),
        ("collected", "unconfirmed", "; the key of cy@example.net is NOT CONFIRMED"),
    ] {
        for (address, source) in [(MAYA, maya), (CY, cy)] {
            if source != "imported-for" {
                kept_as(&mut s, address, source);
            }
        }
        encrypted_to(&mut s, a, &format!("{MAYA}, {CY}"));
        let asked = crate::agent::describe(&s, "compose.send", &json!({}));
        assert!(asked.contains(said), "{maya} {cy}: {asked}");
    }
}

/// A key for Maya whose owner revoked it. Made with GnuPG for these tests; its secret key was never kept.
const REVOKED_ASC: &str = "-----BEGIN PGP PUBLIC KEY BLOCK-----

mDMEazeY2RYJKwYBBAHaRw8BAQdAJEBAQKWYfEGdYAegiV7rVpxAZ6N5wIGHAWMR
J9JY9EqIeAQgFgoAIBYhBEO4uGyHBStQVZpVHkEjxOeo+N5rBQJrN5jZAh0AAAoJ
EEEjxOeo+N5r4LcBAIRKEM+wjSdQJnd5wLnZ1oHVXj80TaJw9LOCxbPZQBj1AP42
l0rv67IG1oMa9tvY+ILMr3+zuUUmNTLAt06g/LX8BbQZTWF5YSA8bWF5YUBsdW1l
bi5leGFtcGxlPoiQBBMWCgA4FiEEQ7i4bIcFK1BVmlUeQSPE56j43msFAms3mNkC
GwMFCwkIBwIGFQoJCAsCBBYCAwECHgECF4AACgkQQSPE56j43mvdcwEAkzllluia
xwPimPal17i3/nwFpJiq61HQywHxi+phzgIA/RggQC33PrYTpQZ3M1EmuhhlrHdA
28Yc6b0rxB8/4GcDuDgEazeY2RIKKwYBBAGXVQEFAQEHQMQ4Qr099qWWNDMKXu85
SR35vQIvfjqil9/OFS/TJLZPAwEIB4h4BBgWCgAgFiEEQ7i4bIcFK1BVmlUeQSPE
56j43msFAms3mNkCGwwACgkQQSPE56j43mudswEArZijJFCoSFve50+f4124pBG0
J0fcyrXbZmPwU7jAVwsA/iIcBr44mAGAA9KqCQTLaDNkMV39nC4NDctl8pRS40sG
=B2Gt
-----END PGP PUBLIC KEY BLOCK-----
";

/// The key the owner vouched for has run out, or was revoked, and a renewed one came: Send asks, their click
/// in the window settles it, and so does nothing else; an undo has it asked again.
#[test]
fn the_owners_word_for_a_renewed_key_settles_it() {
    let revoked = mailcraft_openpgp::PublicKey::parse(REVOKED_ASC.as_bytes()).unwrap().remove(0);
    assert!(revoked.revoked());
    let revoked = crate::digital_signature::kept_pgp_key(&revoked, NOW - 5_000).unwrap();
    let renewed = mailcraft_openpgp::PublicKey::parse(&other_maya()).unwrap().remove(0);
    let renewed = crate::digital_signature::kept_pgp_key(&renewed, NOW - 100).unwrap();
    // (Cy's certificate runs out in 2036.)
    let expired = PublicKey { fingerprint: "EE".repeat(32), ..a_key(SignatureFormat::Smime, &[]) };
    let expired = PublicKey { data: cy_cert().into(), ..expired };
    let new = PublicKey { fingerprint: "FF".repeat(32), seen: NOW - 100, ..a_key(SignatureFormat::Smime, &[]) };
    for (old, new, verified, now) in
        [(expired, new, false, 2_120_000_000), (revoked.clone(), renewed.clone(), false, NOW), (revoked, renewed, true, NOW)]
    {
        let (mut s, a) = session();
        s.mailbox.public_keys.add(MAYA, PublicKey { source: KeySource::Imported, ..old.clone() });
        assert_eq!(s.mailbox.public_keys.set_verified(MAYA, &old.fingerprint, true), old.format == SignatureFormat::OpenPgp);
        if !verified && old.format == SignatureFormat::OpenPgp {
            s.mailbox.public_keys.set_verified(MAYA, &old.fingerprint, false);
        }
        s.mailbox.public_keys.add(MAYA, new.clone());
        s.clock.now = Some(now);
        s.run("mail.new", &json!({"to": MAYA, "subject": "Rota", "body": "for you", "account": a})).unwrap();
        s.run("compose.encrypt", &json!({"value": true})).unwrap();
        let plan = |s: &Session| will_encrypt(s, s.compose.as_ref().unwrap());
        let Will::Conflict { format, conflicts } = plan(&s) else { panic!("{:?}", plan(&s)) };
        assert_eq!((conflicts[0].candidates.len(), &conflicts[0].candidates[0].fingerprint), (1, &new.fingerprint));
        assert!(confirm(&mut s, MAYA, format, &new.fingerprint), "used from now on");
        let Will::Encrypted { to, unverified, .. } = plan(&s) else { panic!("{:?}", plan(&s)) };
        assert_eq!(to.recipients[0].fingerprint, new.fingerprint);
        assert!(unverified.is_empty());
        s.run("edit.undo", &json!({})).unwrap();
        assert!(matches!(plan(&s), Will::Conflict { .. }), "asked again");
    }
}

/// The owner's word beside a Verified key that works: taken, and said that it isn't the one used.
#[test]
fn a_verified_key_that_works_goes_before_one_confirmed() {
    let (mut s, _) = session();
    import(&mut s, MAYA_ASC);
    let verified = s.mailbox.public_keys.of(MAYA)[0].fingerprint.clone();
    s.mailbox.public_keys.set_verified(MAYA, &verified, true);
    import(&mut s, &other_maya());
    let other = s.mailbox.public_keys.of(MAYA).iter().find(|k| k.fingerprint != verified).unwrap().fingerprint.clone();
    s.clock.now = Some(NOW);
    assert!(!confirm(&mut s, MAYA, SignatureFormat::OpenPgp, &other));
    assert!(s.mailbox.public_keys.of(MAYA).iter().all(|k| k.vouched(false)));
    for bad in [
        json!({}),
        json!({"address": MAYA}),
        json!({"address": MAYA, "format": "x", "fingerprint": other}),
        json!({"address": CY, "format": "openpgp", "fingerprint": other}),
    ] {
        assert!(s.run("keys.confirm", &bad).is_err(), "{bad}");
    }
}

/// Encrypt when every recipient has a key, and a recipient with none at all: the message goes in the clear
/// whatever the owner's own key is, so it isn't stopped for that one's sake.
#[test]
fn a_message_that_goes_in_the_clear_anyway_is_not_stopped_for_the_owners_own_key() {
    for both in [false, true] {
        let (mut s, a) = session();
        import_own(&mut s, OWNER_CERT);
        // (Waiting in one form, or in both.)
        if both {
            import_own(&mut s, OWNER_ASC);
        }
        kept_as(&mut s, OWNER, "unconfirmed");
        s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
        s.clock.now = Some(NOW);
        s.run("mail.new", &json!({"to": "bob@example.org", "subject": "Rota", "body": "hello", "account": a})).unwrap();
        assert_eq!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::ClearBecause { addresses: vec!["bob@example.org".into()] });
        let draft = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
        assert!(!s.mailbox.message(draft).unwrap().local_only);
        let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
        let going = crate::cmd::encrypting::decided(&s.mailbox, s.mailbox.message(id).unwrap().clone(), NOW);
        assert!(!mailcraft_mime_model::encryption_missing(&going));
        // With a key for every recipient it is asked; and a recipient whose key waits is asked about first.
        s.run("keys.import", &json!({"data": STANDARD.encode(MAYA_CERT), "address": MAYA})).unwrap();
        s.run("mail.new", &json!({"to": MAYA, "subject": "Rota", "body": "hello", "account": a})).unwrap();
        let Will::Conflict { conflicts, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("not asked") };
        assert_eq!(conflicts.iter().map(|c| c.address.as_str()).collect::<Vec<_>>(), [OWNER]);
    }
}

/// A host that says `1` of the owner's own key in the form `0`, and has none in the other.
struct OneForm(SignatureFormat, OwnKey);

impl crate::cmd::encrypting::Sealer for OneForm {
    fn seal(&self, format: SignatureFormat, _: &str, _: &[u8], _: i64) -> Result<Vec<u8>, NotSealed> {
        match self.1 {
            OwnKey::LookingUp if format == self.0 => Err(NotSealed::LookingUp),
            OwnKey::Found if format == self.0 => Ok(b"Content-Type: application/pkcs7-mime; smime-type=enveloped-data\r\n\r\nMIIB\r\n".to_vec()),
            _ => Err("no key of yours".into()),
        }
    }
    fn finds_own_key(&self, format: SignatureFormat, _: &str, _: i64) -> OwnKey {
        if format == self.0 { self.1 } else { OwnKey::NotFound }
    }
}

/// The form the owner was shown is the one the run uses; when it can't be any more, the message is held for
/// that once, and sent again it goes in the form there is.
#[test]
fn a_message_goes_in_the_form_the_owner_was_shown() {
    for alone in [false, true] {
        let (mut s, a) = session();
        // (Both of the owner's wait for their word; this computer has the private half of the OpenPGP one.)
        import_own(&mut s, OWNER_CERT);
        import_own(&mut s, OWNER_ASC);
        kept_as(&mut s, OWNER, "unconfirmed");
        for key in [MAYA_CERT, MAYA_ASC] {
            s.run("keys.import", &json!({"data": STANDARD.encode(key), "address": MAYA})).unwrap();
        }
        s.sealer = Some(std::sync::Arc::new(OneForm(SignatureFormat::OpenPgp, OwnKey::Found)));
        let will = encrypted_to(&mut s, a, if alone { OWNER } else { MAYA });
        let Will::Encrypted { to, .. } = &will else { panic!("{will:?}") };
        assert_eq!(to.format, SignatureFormat::OpenPgp);
        let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
        let going = |s: &Session| crate::cmd::encrypting::decided(&s.mailbox, s.mailbox.message(id).unwrap().clone(), NOW);
        let to = going(&s).encrypt_with.expect("Encrypted");
        assert_eq!((to.format, to.own_wanted()), (SignatureFormat::OpenPgp, true), "alone: {alone}");
        if alone {
            continue;
        }
        let gone = s.mailbox.public_keys.of(MAYA).iter().find(|k| k.format == SignatureFormat::OpenPgp).unwrap().fingerprint.clone();
        s.mailbox.public_keys.remove(MAYA, &gone);
        let held = going(&s);
        assert!(held.encrypt_with.is_none() && mailcraft_mime_model::encryption_missing(&held), "not in a form never shown");
        let unsigned = [mailcraft_model::signing::Unsigned { message: id, why: "why".into(), encrypting: true }];
        let mut said = Vec::new();
        assert!(crate::cmd::signing::hold_unsigned(&mut s.mailbox, a, &unsigned, NOW, Default::default(), &mut said));
        assert!(!s.mailbox.message(id).unwrap().held.is_empty() && said.len() == 1);
        assert_eq!(going(&s).encrypt_with.map(|to| to.format), Some(SignatureFormat::Smime), "the way on");
    }
}

/// While the host looks for the owner's own key, the message says so and nothing of it goes, by the account's
/// setting too; a draft is saved once it is known, Encrypted, and never as written before.
#[test]
fn nothing_goes_while_the_owners_own_key_is_looked_up() {
    for waits in [false, true] {
        let (mut s, a) = session();
        s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
        if waits {
            import_own(&mut s, OWNER_CERT);
            kept_as(&mut s, OWNER, "unconfirmed");
        }
        s.clock.now = Some(NOW);
        s.sealer = Some(std::sync::Arc::new(OneForm(SignatureFormat::Smime, OwnKey::LookingUp)));
        s.run("mail.new", &json!({"to": OWNER, "subject": "Rota", "body": "for me alone", "account": a})).unwrap();
        assert_eq!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::LookingUp, "{waits}");
        let refused = s.run("compose.send", &json!({})).unwrap_err().to_string();
        assert!(refused.contains("being looked up"), "{refused}");
        assert!(crate::agent::describe(&s, "compose.send", &json!({})).contains("being looked up"));
        // (Nor is it written down as it is: no save, and it stays open, whatever asks for it.)
        s.compose.as_mut().unwrap().dirty = true;
        let compose = s.compose.as_ref().unwrap().id;
        for saves in [s.run("compose.saveDraft", &json!({})), s.run("compose.close", &json!({})), s.save_in_background(compose)] {
            let refused = saves.unwrap_err().to_string();
            assert!(refused.contains("being looked up"), "{refused}");
        }
        assert!(s.compose.as_ref().unwrap().dirty && !s.mailbox.messages.values().any(|m| m.subject == "Rota"));
        // Found: to the owner alone, with no key of theirs kept here too, and by the run as well.
        s.sealer = Some(std::sync::Arc::new(OneForm(SignatureFormat::Smime, OwnKey::Found)));
        let draft = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
        assert!(s.mailbox.message(draft).unwrap().sealed_draft);
        assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Encrypted { .. }), "{waits}");
        let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
        let going = crate::cmd::encrypting::decided(&s.mailbox, s.mailbox.message(id).unwrap().clone(), NOW);
        assert!(going.encrypt_with.is_some_and(|to| to.own_wanted()), "{waits}");
    }
}

/// Whose a Public key is, is the owner's word alone: neither an agent, whatever it was allowed, nor the control
/// channel has an undo or a redo say it again, whatever the step was; the owner's own do.
#[test]
fn only_the_owners_undo_and_redo_bring_back_their_word_for_a_key() {
    use crate::agent::{Access, Class, classify};
    let vouched = |s: &Session| {
        let own = s.mailbox.takes_mail_at(MAYA);
        s.mailbox.public_keys.of(MAYA).iter().any(|k| k.vouched(own))
    };
    // Redo after Use this key and Undo; undo after a removal; undo of an alias that made it the owner's own address.
    for (case, step) in [("confirmed", "edit.redo"), ("removed", "edit.undo"), ("alias", "edit.undo")] {
        let (mut s, a) = session();
        collect_maya_cert(&mut s);
        confirm(&mut s, MAYA, SignatureFormat::Smime, &"BB".repeat(32));
        match case {
            "confirmed" => s.run("edit.undo", &json!({})),
            "removed" => s.run("keys.remove", &json!({"address": MAYA, "fingerprint": "BB".repeat(32)})),
            _ => s.run("account.setSenderAddresses", &json!({"id": a, "addresses": [{"email": MAYA}]})),
        }
        .unwrap();
        assert!(!vouched(&s), "{case}");
        assert_eq!(classify(&s, step, &json!({})), Access::Never, "{case}");
        // (An agent's step is refused also where the owner said yes to what it asked.)
        for (agent, by_owner) in [(Some(Class::ALL.to_vec()), None), (Some(Class::ALL.to_vec()), Some(true)), (None, Some(false))] {
            (s.agent, s.by_owner) = (agent, by_owner);
            let refused = s.run(step, &json!({})).unwrap_err().to_string();
            assert!(refused.contains("whose a Public key is"), "{case}: {refused}");
            assert!(!vouched(&s), "{case}");
        }
        (s.agent, s.by_owner) = (None, None);
        s.run(step, &json!({})).unwrap();
        assert!(vouched(&s), "{case}: the owner's own");
        // The way back takes a word away, and says so in the question.
        let back = if step == "edit.redo" { "edit.undo" } else { "edit.redo" };
        if case != "alias" {
            assert_eq!(classify(&s, back, &json!({})), Access::Owner(Class::Settings), "{case}");
            assert!(crate::agent::describe(&s, back, &json!({})).contains("Public keys"), "{case}");
        }
    }
}

/// Nor does a step say it again where it doesn't count today: for an address that is the owner's own by now, or
/// beside a Verified mark, either of which may be taken away later.
#[test]
fn a_word_for_a_key_that_doesnt_count_today_is_the_owners_to_bring_back_too() {
    use crate::agent::{Access, classify};
    for (case, step) in [("alias", "edit.undo"), ("verified", "edit.redo")] {
        let (mut s, a) = session();
        if case == "alias" {
            collect_maya_cert(&mut s);
            confirm(&mut s, MAYA, SignatureFormat::Smime, &"BB".repeat(32));
            s.run("account.setSenderAddresses", &json!({"id": a, "addresses": [{"email": MAYA}]})).unwrap();
            s.run("keys.remove", &json!({"address": MAYA, "fingerprint": "BB".repeat(32)})).unwrap();
        } else {
            collect_maya_pgp(&mut s);
            let pgp = s.mailbox.public_keys.of(MAYA)[0].fingerprint.clone();
            confirm(&mut s, MAYA, SignatureFormat::OpenPgp, &pgp);
            s.run("edit.undo", &json!({})).unwrap();
            assert!(s.mailbox.public_keys.set_verified(MAYA, &pgp, true));
        }
        let word = |s: &Session| s.mailbox.public_keys.of(MAYA).iter().any(|k| k.source == KeySource::Imported);
        assert_eq!(classify(&s, step, &json!({})), Access::Never, "{case}");
        s.by_owner = Some(false);
        let refused = s.run(step, &json!({})).unwrap_err().to_string();
        assert!(refused.contains("whose a Public key is") && !word(&s), "{case}: {refused}");
        s.by_owner = None;
        s.run(step, &json!({})).unwrap();
        assert!(word(&s), "{case}: the owner's own");
    }
}

/// Held because its form can't be used any more, a message goes in the other one by Send Again only with keys
/// the owner vouched for; else it stays held until they open it, which shows the key.
#[test]
fn a_message_held_takes_no_key_the_owner_never_vouched_for_by_itself() {
    let (mut s, a) = session();
    import_own(&mut s, OWNER_CERT);
    import_own(&mut s, OWNER_ASC);
    collect_maya_cert(&mut s);
    collect_maya_pgp(&mut s);
    encrypted_to(&mut s, a, MAYA);
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.mailbox.public_keys.remove(MAYA, &"BB".repeat(32));
    let unsigned = [mailcraft_model::signing::Unsigned { message: id, why: "why".into(), encrypting: true }];
    for _ in 0..2 {
        assert!(crate::cmd::signing::hold_unsigned(&mut s.mailbox, a, &unsigned, NOW, Default::default(), &mut Vec::new()));
        let going = crate::cmd::encrypting::decided(&s.mailbox, s.mailbox.message(id).unwrap().clone(), NOW);
        assert!(going.encrypt_with.is_none() && mailcraft_mime_model::encryption_missing(&going), "still held");
    }
    let pgp = s.mailbox.public_keys.of(MAYA)[0].fingerprint.clone();
    confirm(&mut s, MAYA, SignatureFormat::OpenPgp, &pgp);
    assert!(crate::cmd::signing::hold_unsigned(&mut s.mailbox, a, &unsigned, NOW, Default::default(), &mut Vec::new()));
    let going = crate::cmd::encrypting::decided(&s.mailbox, s.mailbox.message(id).unwrap().clone(), NOW);
    assert_eq!(going.encrypt_with.map(|to| to.format), Some(SignatureFormat::OpenPgp));
}
