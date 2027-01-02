// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Options › Security's Import Public key says which addresses a key
//! was kept for, and apart, those of a file naming several, or the owner's own, that the owner
//! didn't confirm; and Confirm address, beside such a key, is the owner's word for it. The
//! certificates are synthetic, made for these tests alone.

use crate::MailApp;
use crate::files::base64_lite::decode;
use crate::theme::Tokens;
use egui::PointerButton;
use egui_kittest::Harness;
use mailcraft_model::public_keys::KeySource;
use serde_json::json;

use crate::people_view::testing;
use crate::security::{self, PURPOSE_PUBLIC};

/// A self-signed certificate for mail whose alternative names are cy@example.net,
/// maya@lumen.example and ada@mail.example.
const CY_CERT_B64: &str = "MIIDLDCCAhSgAwIBAgIBITANBgkqhkiG9w0BAQsFADANMQswCQYDVQQDDAJDeTAeFw0yNjEyMTkwMjA4MThaFw0zNjEyMTYwMjA4MThaMA0xCzAJBgNVBAMMAkN5MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAs2BNgyoJNArZANTnmFTpZZfMQswIBKgjsyH0LggqPHGKQTR7FJitUIGM/JaAiHSWH/pkTruMLrknw4SIWkm5ufCoQwmkdoT4AgpNUwiZSwZPg8zkx6sSSTnrHT5mMM4ctDMhHERLd73zn++TkUZLIC5eZRERtwAMVtckR9/YrDutVlj2WjswrnpJqtTd+3HYd5NSCq78N6iFkywSOwjAgNmfCiYzoGoTHz1QlujMxIqdH/xWrnLO1/sgVquNhEfynUSN5zlDw1h/TQslcmhOXoAS4jSaNmjpnicQgbql4JYB7IItSkslITYF6hhtu1K9raR0EX25b9YnkHGvuknrrwIDAQABo4GWMIGTMB0GA1UdDgQWBBRBnYgMpHdz21vc9E0MQxnLbAwVazAMBgNVHRMBAf8EAjAAMA4GA1UdDwEB/wQEAwIFoDATBgNVHSUEDDAKBggrBgEFBQcDBDA/BgNVHREEODA2gQ5jeUBleGFtcGxlLm5ldIESbWF5YUBsdW1lbi5leGFtcGxlgRBhZGFAbWFpbC5leGFtcGxlMA0GCSqGSIb3DQEBCwUAA4IBAQAXIJ5eCq5s7sVL6IiG/TD9kPyLmvWh3IltO/UFKDgA6KAMLBkaD+hhSZZG4nI/NM1LfgQ98nKv2WUkeRkfsq7KTlS3swS31gWiUu1oqIOsXpB/4wgo+HznU2caHsLtHbDAytk2phrCe8wiIkkDneB0saPFSRCbtUsoZp4EpjtLSkXRCvq7eGvHzED7dWtPLbuqf05isH/rc51bbzkvVIw4S9M+ZsCE01BUA8eBwnrykWtcuUWHH8SiPJjAakVf9dkgv02jNd2swTCsREMEFR8B7YML4Ks59Etg9eugdJyMojeFWf7/xDFLhkiwNkeP90lwVTPEpeRCtAXmqjx4bTFN";
const MAYA_CERT: &[u8] = include_bytes!("../../smime/testdata/maya.enc.der");
/// A certificate for mail naming ada@mail.example alone.
const OWNER_CERT: &[u8] = include_bytes!("../../smime/testdata/owner.enc.der");
const OWNER: &str = "ada@mail.example";

#[test]
fn importing_a_key_file_names_the_addresses_it_was_kept_for() {
    let mut w = testing::window("view.mail");
    security::picked(w.state_mut(), PURPOSE_PUBLIC, "/home/someone/cy.cer", Ok(decode(CY_CERT_B64).unwrap()));
    let (ok, said) = w.state().security.said.clone().unwrap();
    assert!(ok, "{said}");
    for address in ["cy@example.net", "maya@lumen.example", "ada@mail.example"] {
        assert!(said.contains(address), "{said}");
        let kept = w.state().session.mailbox.public_keys.of(address);
        assert_eq!(kept.len(), 1, "{address}");
        assert_eq!(kept[0].source, KeySource::Unconfirmed, "{address}");
    }
    assert!(said.contains("Not confirmed by you"), "{said}");
    assert!(!said.contains("Public keys were imported"), "none of them is the owner's word: {said}");

    security::picked(w.state_mut(), PURPOSE_PUBLIC, "maya.cer", Ok(MAYA_CERT.to_vec()));
    let (ok, said) = w.state().security.said.clone().unwrap();
    assert!(ok);
    assert_eq!(said, "1 Public key was imported, for maya@lumen.example.");
}

#[test]
fn the_import_is_said_from_what_the_engine_answers() {
    let one = json!({"imported": [{"address": "maya@lumen.example", "confirmed": true}]});
    assert_eq!(security::imported_said(&one), "1 Public key was imported, for maya@lumen.example.");
    let mixed = json!({"imported": [
        {"address": "maya@lumen.example", "confirmed": true},
        {"address": "cy@example.net", "confirmed": false},
        {"address": "ada@mail.example"},
    ]});
    let said = security::imported_said(&mixed);
    assert!(
        said.starts_with("1 Public key was imported, for maya@lumen.example. Not confirmed by you yet: a key for cy@example.net, ada@mail.example."),
        "{said}"
    );
    let many: Vec<_> = (0..12).map(|i| json!({"address": format!("p{i}@example.org"), "confirmed": false})).collect();
    let said = security::imported_said(&json!({"imported": many}));
    assert!(said.contains("p7@example.org and 4 more"), "{said}");
    assert!(!said.contains("p8@example.org"), "{said}");
}

/// The Security page of a window whose account is [`OWNER`], after the owner picked `file` there.
fn security_page(file: &[u8]) -> Harness<'static, MailApp> {
    let mut app = MailApp::new(mailcraft_engine::Session::empty(), crate::Services::default());
    app.autosave = false;
    app.execute("account.add", json!({"email": OWNER, "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}}))
        .unwrap();
    security::picked(&mut app, PURPOSE_PUBLIC, "key.cer", Ok(file.to_vec()));
    let mut page = Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(egui::vec2(1000.0, 1200.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut MailApp| {
                app.hit.clear();
                let t = Tokens::get(ui.ctx());
                security::options(app, ui, &t);
            },
            app,
        );
    page.run_steps(5);
    page
}

/// The owner's own certificate, imported in the window: said not to be confirmed and not their own
/// key yet; Confirm address beside it makes it so, by the owner's click alone.
#[test]
fn the_owners_own_certificate_is_theirs_once_they_confirm_its_address() {
    let mut page = security_page(OWNER_CERT);
    let kept = |page: &Harness<'static, MailApp>| {
        let keys = page.state().session.mailbox.public_keys.of(OWNER);
        assert_eq!(keys.len(), 1);
        (keys[0].source, keys[0].is_owners())
    };
    assert_eq!(kept(&page), (KeySource::Unconfirmed, false));
    let (ok, said) = page.state().security.said.clone().unwrap();
    assert!(ok && said.contains(OWNER) && said.contains("Not confirmed by you") && said.contains("Confirm address"), "{said}");

    // Input the control channel injected is never the owner's word.
    let at = page.state().hit.rect("confirmAddress", 0).unwrap().center();
    page.state_mut().driven = true;
    testing::click(&mut page, at, PointerButton::Primary, 1);
    assert_eq!(kept(&page), (KeySource::Unconfirmed, false));

    page.state_mut().driven = false;
    let at = page.state().hit.rect("confirmAddress", 0).unwrap().center();
    testing::click(&mut page, at, PointerButton::Primary, 1);
    assert_eq!(kept(&page), (KeySource::Own, true));
    // (With the key's last digits.)
    let (fine, said) = page.state().security.said.clone().unwrap();
    let key = page.state().session.mailbox.public_keys.of(OWNER)[0].fingerprint.replace(':', "");
    assert!(fine && said.starts_with(&format!("Confirmed: the key is used for {OWNER}. (")), "{said}");
    assert!(said.replace(' ', "").ends_with(&format!("{})", &key[key.len() - 4..])), "{said}");

    // Imported, so there is nothing left to confirm; and it is a step of the history.
    assert!(page.state().hit.rect("confirmAddress", 0).is_none());
    page.state_mut().execute("edit.undo", json!({})).unwrap();
    assert_eq!(kept(&page), (KeySource::Unconfirmed, false));
}

/// Confirming one address of a certificate that names several confirms that one alone.
#[test]
fn confirming_one_address_of_several_confirms_that_one_alone() {
    let mut page = security_page(&decode(CY_CERT_B64).unwrap());
    // (The rows go by address: ada, cy, maya.)
    let at = page.state().hit.rect("confirmAddress", 1).unwrap().center();
    testing::click(&mut page, at, PointerButton::Primary, 1);
    let source = |a: &str| page.state().session.mailbox.public_keys.of(a)[0].source;
    assert_eq!(source("cy@example.net"), KeySource::Imported);
    assert_eq!(source("maya@lumen.example"), KeySource::Unconfirmed);
    assert_eq!(source(OWNER), KeySource::Unconfirmed);
}

/// Every key that isn't the owner's word for its address has the button that makes it so, in both
/// forms and wherever it came from, and none that is has it: what an import says to press is there.
#[test]
fn every_key_to_be_confirmed_has_the_button_that_confirms_it() {
    use mailcraft_model::public_keys::KeySource::{Chosen, Collected, Earlier, Imported, Own, Unconfirmed};
    for source in [Collected, Unconfirmed, Earlier, Imported, Own, Chosen] {
        let mut page = security_page(&decode(CY_CERT_B64).unwrap());
        let keys = &mut page.state_mut().session.mailbox.public_keys;
        for address in ["cy@example.net", "maya@lumen.example", OWNER] {
            let key = keys.of(address)[0].clone();
            keys.remove(address, &key.fingerprint);
            keys.add(address, mailcraft_model::public_keys::PublicKey { source, ..key });
        }
        // (A file brings it again, and says to press the button: a collected one stays collected.)
        page.state_mut().execute("keys.import", json!({"data": CY_CERT_B64})).unwrap();
        page.run_steps(3);
        // (The rows go by address: ada, cy, maya.)
        for (row, address) in [OWNER, "cy@example.net", "maya@lumen.example"].into_iter().enumerate() {
            let vouched = source == Own || (row > 0 && matches!(source, Imported | Chosen));
            let button = page.state().hit.rect("confirmAddress", row as u64);
            assert_eq!(button.is_none(), vouched, "{source:?} {address}");
            if let Some(button) = button {
                testing::click(&mut page, button.center(), PointerButton::Primary, 1);
                let key = page.state().session.mailbox.public_keys.of(address)[0].clone();
                assert!(key.vouched(row == 0), "{source:?} {address}: {:?}", key.source);
                page.run_steps(2);
            }
        }
    }
}
