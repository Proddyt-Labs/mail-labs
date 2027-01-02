// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Encrypting to S/MIME recipients (#30 part 7): with keys and example.org certificates made here,
//! each message read back by a decrypt written in this file (the crate has none: a private key is
//! used only by tests), and never a panic on any certificate. Every name is invented.

use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockModeDecrypt, KeyIvInit};
use cms::content_info::ContentInfo;
use cms::enveloped_data::{EnvelopedData, RecipientIdentifier, RecipientInfo};
use der::{Decode, Encode};
use proptest::prelude::*;

use crate::sign_tests::{Authority, root, rsa_key, rsa_public};
use crate::{EncryptError, EncryptRequest, MAX_RECIPIENTS, can_encrypt_to, encrypt};

/// 2026-11-09.
const NOW: i64 = 1_794_182_400;
const CONTENT: &[u8] = b"Content-Type: text/plain; charset=utf-8\r\n\r\nThe minutes are attached.\r\n";

/// The system's randomness, as the host hands it in.
fn os(buf: &mut [u8]) -> bool {
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), buf).is_ok()
}

/// A certificate for `address` and `key` to encrypt mail to, issued by `by`; `usage` its key usage.
fn cert_with(address: &str, key: &impl rcgen::PublicKeyData, by: &Authority, usage: rcgen::KeyUsagePurpose, not_after: (i32, u8, u8)) -> Vec<u8> {
    let mut p = crate::sign_tests::params("Ada");
    p.not_after = rcgen::date_time_ymd(not_after.0, not_after.1, not_after.2);
    // A serial of its own (rcgen's comes from the key, which these tests share).
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1000);
    p.serial_number = Some(rcgen::SerialNumber::from(SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    p.subject_alt_names = vec![rcgen::SanType::Rfc822Name(address.try_into().unwrap())];
    p.key_usages = vec![usage];
    p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::EmailProtection];
    p.signed_by(key, &rcgen::Issuer::new(by.params.clone(), &by.key)).unwrap().der().to_vec()
}

fn encryption_cert(address: &str, key: &rsa::PrivateKey, by: &Authority) -> Vec<u8> {
    cert_with(address, &rsa_public(key), by, rcgen::KeyUsagePurpose::KeyEncipherment, (2060, 1, 1))
}

fn request<'a>(recipients: &'a [Vec<u8>]) -> EncryptRequest<'a> {
    EncryptRequest { content: CONTENT, recipients, now: NOW }
}

/// What `key` (the private key of `cert`) reads out of `cms`: the test's own decrypt.
fn decrypt(cms: &[u8], cert: &[u8], key: &rsa::PrivateKey) -> Option<Vec<u8>> {
    let info = ContentInfo::from_der(cms).ok()?;
    assert_eq!(info.content_type.to_string(), "1.2.840.113549.1.7.3");
    let data = info.content.decode_as::<EnvelopedData>().ok()?;
    let mine = x509_cert::Certificate::from_der(cert).ok()?;
    let ours = data.recip_infos.0.iter().find_map(|r| match r {
        RecipientInfo::Ktri(k) => match &k.rid {
            RecipientIdentifier::IssuerAndSerialNumber(i)
                if i.issuer == mine.tbs_certificate().issuer().clone() && i.serial_number == mine.tbs_certificate().serial_number().clone() =>
            {
                Some(k)
            }
            _ => None,
        },
        _ => None,
    })?;
    let cek = key.decrypt(rsa::Pkcs1v15Encrypt, ours.enc_key.as_bytes()).ok()?;
    let alg = &data.encrypted_content.content_enc_alg;
    assert_eq!(alg.oid.to_string(), "2.16.840.1.101.3.4.1.42", "AES-256-CBC");
    let iv = alg.parameters.as_ref()?.decode_as::<der::asn1::OctetString>().ok()?;
    let decryptor = cbc::Decryptor::<aes::Aes256>::new_from_slices(&cek, iv.as_bytes()).ok()?;
    let mut buffer = data.encrypted_content.encrypted_content.as_ref()?.as_bytes().to_vec();
    let len = decryptor.decrypt_padded::<Pkcs7>(&mut buffer).ok()?.len();
    buffer.truncate(len);
    Some(buffer)
}

#[test]
fn every_recipient_reads_it_and_nobody_else_does() {
    let ca = root("Example Root");
    // A key of each one's own, so that an entry wrapped with the wrong one's key is caught
    // (CodeRabbit on #1116).
    let ada = rsa_key(2048);
    let kit = &rsa::PrivateKey::new(&mut crate::sign_tests::random(), 2048).unwrap();
    let eve = &rsa::PrivateKey::new(&mut crate::sign_tests::random(), 2048).unwrap();
    let ada_cert = encryption_cert("ada@example.org", ada, &ca);
    let kit_cert = encryption_cert("kit@example.org", kit, &ca);
    let eve_cert = encryption_cert("eve@example.org", eve, &ca);
    let recipients = vec![ada_cert.clone(), kit_cert.clone()];
    let cms = encrypt(&request(&recipients), &mut os).unwrap();
    assert_eq!(decrypt(&cms, &ada_cert, ada).as_deref(), Some(CONTENT));
    assert_eq!(decrypt(&cms, &kit_cert, kit).as_deref(), Some(CONTENT));
    assert_eq!(decrypt(&cms, &eve_cert, eve), None);
    // Nor does Eve's key open Ada's or Kit's entry, named as theirs.
    assert_eq!(decrypt(&cms, &ada_cert, eve), None);
    assert_eq!(decrypt(&cms, &kit_cert, eve), None);
}

#[test]
fn the_structure_is_what_mail_programs_read() {
    let ca = root("Example Root");
    let key = rsa_key(2048);
    let cert = encryption_cert("ada@example.org", key, &ca);
    let cms = encrypt(&request(&[cert]), &mut os).unwrap();
    let data = ContentInfo::from_der(&cms).unwrap().content.decode_as::<EnvelopedData>().unwrap();
    assert_eq!(data.version, cms::content_info::CmsVersion::V0);
    assert!(data.originator_info.is_none() && data.unprotected_attrs.is_none());
    assert_eq!(data.encrypted_content.content_type.to_string(), "1.2.840.113549.1.7.1");
    let alg = &data.encrypted_content.content_enc_alg;
    assert_eq!(alg.parameters.as_ref().unwrap().decode_as::<der::asn1::OctetString>().unwrap().as_bytes().len(), 16, "a 16-byte IV");
    let RecipientInfo::Ktri(info) = data.recip_infos.0.iter().next().unwrap() else { panic!("key transport") };
    assert_eq!(info.version, cms::content_info::CmsVersion::V0);
    assert_eq!(info.key_enc_alg.oid.to_string(), "1.2.840.113549.1.1.1", "rsaEncryption");
    assert_eq!(info.enc_key.as_bytes().len(), 256, "as long as the modulus");
    // DER, whole.
    assert_eq!(ContentInfo::from_der(&cms).unwrap().to_der().unwrap(), cms);
}

/// `der` (a DER SEQUENCE tree) with the element whose whole encoding is `old` written as `new`
/// instead, the lengths of everything round it made right: how a certificate for an RSAES-OAEP key
/// is had from one for an `rsaEncryption` key (its signature is no longer good, which encrypting
/// doesn't look at).
fn patch(der: &[u8], old: &[u8], new: &[u8]) -> Option<Vec<u8>> {
    let (tag, head, len) = tlv(der)?;
    let content = der.get(head..head + len)?;
    if tag & 0x20 == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = 0;
    let mut changed = false;
    while at < content.len() {
        let (_, h, l) = tlv(&content[at..])?;
        let child = &content[at..at + h + l];
        if child == old {
            out.extend_from_slice(new);
            changed = true;
        } else if let Some(inner) = patch(child, old, new) {
            out.extend_from_slice(&inner);
            changed = true;
        } else {
            out.extend_from_slice(child);
        }
        at += h + l;
    }
    if !changed {
        return None;
    }
    let mut result = vec![tag];
    if out.len() < 128 {
        result.push(out.len() as u8);
    } else {
        let bytes: Vec<u8> = out.len().to_be_bytes().iter().copied().skip_while(|b| *b == 0).collect();
        result.push(0x80 | bytes.len() as u8);
        result.extend(bytes);
    }
    result.extend(out);
    Some(result)
}

/// The tag, the size of the header and the size of the content of the element at the start of `d`.
fn tlv(d: &[u8]) -> Option<(u8, usize, usize)> {
    let tag = *d.first()?;
    let first = *d.get(1)?;
    if first < 128 {
        return Some((tag, 2, first as usize));
    }
    let n = (first & 0x7f) as usize;
    let len = d.get(2..2 + n)?.iter().fold(0usize, |a, b| (a << 8) | *b as usize);
    Some((tag, 2 + n, len))
}

/// A certificate like `cert` whose key is an RSAES-OAEP key with `params` (`None`: none given).
fn oaep_cert(cert: &[u8], params: Option<Vec<u8>>) -> Vec<u8> {
    let rsa_alg = [0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00];
    let mut body = vec![0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x07];
    body.extend(params.unwrap_or_default());
    let mut alg = vec![0x30, body.len() as u8];
    alg.extend(body);
    patch(cert, &rsa_alg, &alg).unwrap()
}

/// RSAES-OAEP-params for `hash`: its hash, MGF1 on it, an empty label.
fn oaep_params(hash: &str) -> Vec<u8> {
    use der::asn1::{ObjectIdentifier, OctetString};
    use rsa::pkcs1::RsaOaepParams;
    let hash_oid = ObjectIdentifier::new_unwrap(hash);
    let id = |oid: ObjectIdentifier, parameters| spki::AlgorithmIdentifierOwned { oid, parameters };
    let params = RsaOaepParams::<der::Any> {
        hash: id(hash_oid, Some(der::Any::null())),
        mask_gen: spki::AlgorithmIdentifier::<spki::AlgorithmIdentifierOwned> {
            oid: ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.8"),
            parameters: Some(id(hash_oid, Some(der::Any::null()))),
        },
        p_source: id(
            ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.9"),
            Some(der::Any::encode_from(&OctetString::new(Vec::<u8>::new()).unwrap()).unwrap()),
        ),
    };
    params.to_der().unwrap()
}

#[test]
fn a_certificate_with_an_oaep_key_is_encrypted_to_with_oaep() {
    let ca = root("Example Root");
    let key = rsa_key(2048);
    let plain = encryption_cert("ada@example.org", key, &ca);
    let sha256 = oaep_cert(&plain, Some(oaep_params("2.16.840.1.101.3.4.2.1")));
    assert_eq!(can_encrypt_to(&sha256, NOW), Ok(()));
    let cms = encrypt(&request(std::slice::from_ref(&sha256)), &mut os).unwrap();
    let data = ContentInfo::from_der(&cms).unwrap().content.decode_as::<EnvelopedData>().unwrap();
    let RecipientInfo::Ktri(info) = data.recip_infos.0.iter().next().unwrap() else { panic!("key transport") };
    assert_eq!(info.key_enc_alg.oid.to_string(), "1.2.840.113549.1.1.7", "RSAES-OAEP");
    assert!(info.key_enc_alg.parameters.is_some(), "the certificate's own parameters");
    // The recipient opens it with OAEP on SHA-256, and a key that is for another hash can't.
    assert!(key.decrypt(rsa::Oaep::<sha2::Sha512>::new(), info.enc_key.as_bytes()).is_err());
    let cek = key.decrypt(rsa::Oaep::<sha2::Sha256>::new(), info.enc_key.as_bytes()).unwrap();
    assert_eq!(cek.len(), 32);
}

/// #2421: every OAEP certificate that is encrypted to is one this crate's own decrypt opens, so
/// the owner's copy in Sent Items (and a MailCraft recipient) can always be read; the hashes it
/// can't read (SHA-224, SHA-384, SHA-512) are refused on encrypting, not written.
#[test]
fn every_oaep_hash_encrypted_to_is_one_decrypt_reads() {
    use crate::{KeyTransport, Unwrapped};
    let ca = root("Example Root");
    let key = rsa_key(2048);
    let plain = encryption_cert("ada@example.org", key, &ca);
    let read = [(None, KeyTransport::OaepSha1), (Some("2.16.840.1.101.3.4.2.1"), KeyTransport::OaepSha256)];
    for (hash, expected) in read {
        let cert = oaep_cert(&plain, hash.map(oaep_params));
        assert_eq!(can_encrypt_to(&cert, NOW), Ok(()), "{hash:?}");
        let cms = encrypt(&request(std::slice::from_ref(&cert)), &mut os).unwrap();
        let opened = crate::decrypt(&cms, &[&cert], |_, transport, wrapped| {
            assert_eq!(transport, expected, "{hash:?}");
            let cek = match transport {
                KeyTransport::OaepSha1 => key.decrypt(rsa::Oaep::<sha1::Sha1>::new(), wrapped),
                KeyTransport::OaepSha256 => key.decrypt(rsa::Oaep::<sha2::Sha256>::new(), wrapped),
                KeyTransport::Pkcs1v15 => return Unwrapped::<()>::Refused,
            };
            cek.map_or(Unwrapped::Refused, |k| Unwrapped::Key(zeroize::Zeroizing::new(k)))
        });
        assert_eq!(opened.map(|d| d.content.to_vec()).ok().as_deref(), Some(CONTENT), "{hash:?}");
    }
    for hash in ["1.3.14.3.2.26", "2.16.840.1.101.3.4.2.4", "2.16.840.1.101.3.4.2.2", "2.16.840.1.101.3.4.2.3"] {
        let cert = oaep_cert(&plain, Some(oaep_params(hash)));
        assert!(can_encrypt_to(&cert, NOW).is_err(), "{hash}");
        assert!(matches!(encrypt(&request(std::slice::from_ref(&cert)), &mut os), Err(EncryptError::Certificate(_))), "{hash}");
    }
}

/// CodeRabbit on #1116: an OAEP key with no parameters (RFC 5756) takes RFC 4055's defaults,
/// SHA-1 and MGF1 on SHA-1, and is encrypted to so; one that names SHA-1 is refused.
#[test]
fn an_oaep_key_without_parameters_takes_the_defaults_and_one_naming_sha1_is_refused() {
    let ca = root("Example Root");
    let key = rsa_key(2048);
    let plain = encryption_cert("ada@example.org", key, &ca);
    let defaults = oaep_cert(&plain, None);
    assert_eq!(can_encrypt_to(&defaults, NOW), Ok(()));
    let cms = encrypt(&request(&[defaults]), &mut os).unwrap();
    let data = ContentInfo::from_der(&cms).unwrap().content.decode_as::<EnvelopedData>().unwrap();
    let RecipientInfo::Ktri(info) = data.recip_infos.0.iter().next().unwrap() else { panic!("key transport") };
    assert_eq!(info.key_enc_alg.parameters.as_ref().unwrap().to_der().unwrap(), [0x30, 0x00]);
    assert!(key.decrypt(rsa::Oaep::<sha1::Sha1>::new(), info.enc_key.as_bytes()).is_ok());
    // SHA-1 named.
    let sha1 = oaep_cert(&plain, Some(oaep_params("1.3.14.3.2.26")));
    assert!(can_encrypt_to(&sha1, NOW).is_err());
}

#[test]
fn nothing_is_the_same_twice() {
    let ca = root("Example Root");
    let cert = encryption_cert("ada@example.org", rsa_key(2048), &ca);
    let recipients = [cert];
    let (one, two) = (encrypt(&request(&recipients), &mut os).unwrap(), encrypt(&request(&recipients), &mut os).unwrap());
    assert_ne!(one, two, "a new key, IV and padding each time");
}

#[test]
fn the_same_recipient_twice_is_one() {
    let ca = root("Example Root");
    let cert = encryption_cert("ada@example.org", rsa_key(2048), &ca);
    let cms = encrypt(&request(&[cert.clone(), cert]), &mut os).unwrap();
    let data = ContentInfo::from_der(&cms).unwrap().content.decode_as::<EnvelopedData>().unwrap();
    assert_eq!(data.recip_infos.0.len(), 1);
}

#[test]
fn a_certificate_that_cant_be_encrypted_to_stops_it() {
    let ca = root("Example Root");
    let key = rsa_key(2048);
    let good = encryption_cert("ada@example.org", key, &ca);
    let signing_only = cert_with("ada@example.org", &rsa_public(key), &ca, rcgen::KeyUsagePurpose::DigitalSignature, (2060, 1, 1));
    let expired = cert_with("ada@example.org", &rsa_public(key), &ca, rcgen::KeyUsagePurpose::KeyEncipherment, (2021, 1, 1));
    let short = cert_with("ada@example.org", &rsa_public(rsa_key(1024)), &ca, rcgen::KeyUsagePurpose::KeyEncipherment, (2060, 1, 1));
    let ec = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let elliptic = cert_with("ada@example.org", &ec, &ca, rcgen::KeyUsagePurpose::KeyEncipherment, (2060, 1, 1));
    for bad in [signing_only, expired, short, elliptic, ca.der.clone(), vec![1, 2, 3], Vec::new()] {
        assert!(can_encrypt_to(&bad, NOW).is_err());
        // One bad recipient among good ones: nothing is made for the rest.
        assert!(matches!(encrypt(&request(&[good.clone(), bad]), &mut os), Err(EncryptError::Certificate(_))));
    }
    assert_eq!(can_encrypt_to(&good, NOW), Ok(()));
    // Not yet valid, and no longer.
    assert!(can_encrypt_to(&good, 1_000).is_err());
}

#[test]
fn nobody_and_too_many_and_nothing_are_refused() {
    let ca = root("Example Root");
    let cert = encryption_cert("ada@example.org", rsa_key(2048), &ca);
    assert_eq!(encrypt(&request(&[]), &mut os), Err(EncryptError::NoRecipients));
    let many = vec![cert.clone(); MAX_RECIPIENTS + 1];
    assert_eq!(encrypt(&request(&many), &mut os), Err(EncryptError::TooLarge));
    let empty = EncryptRequest { content: b"", recipients: &[cert], now: NOW };
    assert_eq!(encrypt(&empty, &mut os), Err(EncryptError::Encoding));
}

#[test]
fn a_source_of_random_numbers_that_fails_makes_nothing() {
    let ca = root("Example Root");
    let cert = encryption_cert("ada@example.org", rsa_key(2048), &ca);
    // Fails at once, and after the key and the IV (at the padding).
    for allowed in [0, 2] {
        let mut calls = 0;
        let mut flaky = |buf: &mut [u8]| {
            calls += 1;
            calls <= allowed && os(buf)
        };
        assert_eq!(encrypt(&request(std::slice::from_ref(&cert)), &mut flaky), Err(EncryptError::Random), "after {allowed}");
    }
}

#[test]
fn a_large_message_is_encrypted_whole() {
    let ca = root("Example Root");
    let key = rsa_key(2048);
    let cert = encryption_cert("ada@example.org", key, &ca);
    let content = vec![b'x'; 3 * 1024 * 1024 + 7];
    let recipients = [cert.clone()];
    let cms = encrypt(&EncryptRequest { content: &content, recipients: &recipients, now: NOW }, &mut os).unwrap();
    assert_eq!(decrypt(&cms, &cert, key), Some(content));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Whatever bytes are given as a certificate, nothing panics and nothing is made.
    #[test]
    fn hostile_certificates_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
        let recipients = [bytes.clone()];
        prop_assert!(encrypt(&request(&recipients), &mut os).is_err());
        prop_assert!(can_encrypt_to(&bytes, NOW).is_err());
    }

    /// A real certificate with bytes changed or cut off is refused or still a certificate, never a panic.
    #[test]
    fn damaged_certificates_never_panic(at in 0usize..2000, byte in any::<u8>(), cut in 0usize..2000) {
        let ca = root("Example Root");
        let mut cert = encryption_cert("ada@example.org", rsa_key(2048), &ca);
        if let Some(b) = cert.get_mut(at) { *b = byte; }
        cert.truncate(cert.len().saturating_sub(cut % 8));
        let _ = encrypt(&request(&[cert.clone()]), &mut os);
        let _ = can_encrypt_to(&cert, NOW);
    }
}

/// Writes the certificates other crates' tests encrypt to (`testdata/*.enc.der`: RSA, key
/// encipherment, valid until 2060, for example.org-style addresses). Run on purpose:
/// `cargo test -p mailcraft-smime -- --ignored make_the_testdata`.
#[test]
#[ignore = "writes files: run on purpose"]
fn make_the_testdata() {
    let ca = root("Example Root");
    let key = rsa_key(2048);
    for (name, address) in [("maya", "maya@lumen.example"), ("owner", "ada@mail.example"), ("kit", "kit@lumen.example")] {
        let der = encryption_cert(address, key, &ca);
        std::fs::write(format!("{}/testdata/{name}.enc.der", env!("CARGO_MANIFEST_DIR")), der).unwrap();
    }
}

/// #2222: a certificate with a critical extension that isn't known is never encrypted to, nor
/// imported (RFC 5280 §4.2).
#[test]
fn a_certificate_with_an_unknown_critical_extension_is_not_encrypted_to() {
    let ca = root("Example Root");
    let key = rsa_key(2048);
    let mut p = crate::sign_tests::params("Ada");
    p.not_after = rcgen::date_time_ymd(2060, 1, 1);
    p.serial_number = Some(rcgen::SerialNumber::from(77_777u64));
    p.subject_alt_names = vec![rcgen::SanType::Rfc822Name("ada@example.org".try_into().unwrap())];
    p.key_usages = vec![rcgen::KeyUsagePurpose::KeyEncipherment];
    p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::EmailProtection];
    let mut ext = rcgen::CustomExtension::from_oid_content(&[1, 3, 6, 1, 4, 1, 99999, 3], vec![0x05, 0x00]);
    ext.set_criticality(true);
    p.custom_extensions = vec![ext];
    let odd = p.signed_by(&rsa_public(key), &rcgen::Issuer::new(ca.params.clone(), &ca.key)).unwrap().der().to_vec();
    assert_eq!(can_encrypt_to(&odd, NOW), Err("it has a critical extension that isn't known here"));
    assert!(crate::import::certificate_info(&odd).unwrap().unknown_critical);
    assert!(!crate::import::certificate_info(&encryption_cert("ada@example.org", key, &ca)).unwrap().unknown_critical);
}
