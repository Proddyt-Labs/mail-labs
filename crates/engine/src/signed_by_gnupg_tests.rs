// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Messages signed by GnuPG 2.4.9 for the tests of what a Digital signature covers, with keys made
//! for them and thrown away (`gpg --clearsign`, `--emit-version`, `--armor --detach-sign`):
//! invented people and text. No private key is in the repository.

/// Gina's Ed25519 key and Rhea's RSA one, and their fingerprints.
pub(crate) const GINA_ASC: &str = r#"-----BEGIN PGP PUBLIC KEY BLOCK-----

mDMEavOwABYJKwYBBAHaRw8BAQdAJYVvbRqVPT4PgQ83nGdiB7RGl4fLQZekBJ4d
OWh73EO0F0dpbmEgPGdpbmFAZXhhbXBsZS5vcmc+iJAEExYKADgWIQSzCcyVGt67
IVyRO+psJD3YjA5tKwUCavOwAAIbAwULCQgHAgYVCgkICwIEFgIDAQIeAQIXgAAK
CRBsJD3YjA5tK4xJAPoCczPC/FBUp+eiMoo5s6lmR6oGM4G9Uw76XoZu1C9iEgD/
VvshNt4iemZ82XzQZUjf13tyGymh69ok5WmfaO5iNgU=
=q7Et
-----END PGP PUBLIC KEY BLOCK-----
"#;
pub(crate) const GINA_FPR: &str = "B309CC951ADEBB215C913BEA6C243DD88C0E6D2B";
pub(crate) const RHEA_ASC: &str = r#"-----BEGIN PGP PUBLIC KEY BLOCK-----

mQENBGrzsAABCAC/MFRPqs0nuhI9VPl1ux4rREbzz55NclMjNBnp2krkD5BcF73I
WVYDekD8qdDPyhjOLE8oB7wRmQnFGzIo00S7rWojVfUXS/lXvRL1yYDJVPYFGLCU
ocmH34+453yLtJznYyaIpJvArEcKX1moBY/mMdWHKODhZGOVh8JSc83FwPo9ppQc
OZtHzaduzWqJuPIN/szHe4Qp9d9c5rbIps45IDGhlkQLpq4V6BIWiYwXu3Dz86AA
sWvhELwzMu8dPHDyIGSmUwuoeGi5jZW5nNGJJk4S34x4H5dh/Oml45QVmPS+bDsq
Evw09iOQITbiKLhEuVM9Vk5nDYG+AYh7ml3ZABEBAAG0F1JoZWEgPHJoZWFAZXhh
bXBsZS5vcmc+iQFOBBMBCgA4FiEEWJBWBFHDgJQE5ZiOQpGf/yO+ZicFAmrzsAAC
GwMFCwkIBwIGFQoJCAsCBBYCAwECHgECF4AACgkQQpGf/yO+ZifHfAf/TkvS0Dhw
yLecIhxjT0eiaLXfQhHzn0MlbzNpn9J7clxZ2VpgDl8sQFkFMm6wO7m/V3irnlWG
85759XkZRhYHS4o01nDA7yTwoK29nTj5Wtv6Ebk+IqvI+/UT3CiR09leyuL2X1CL
PN/Sx5fr75myEGC/KeB0WGYJ+wMANRJ+YNyWPgOTnAsmp12mvDARPcOxmjKARH4i
Nv02I/CZ9koO4Xvsl0y20RgehkqD7V6N1ZbrF8N+S6M2nJe4yQypT9XGOb0MScaU
fcYKcbs2Tb64SqLnW6jpLLqSkE+FvU+YhNLjm91GH/4J0S3LVkR4aXUkNOa0RXhM
dyt+RBLJMVML5A==
=ahGa
-----END PGP PUBLIC KEY BLOCK-----
"#;
pub(crate) const RHEA_FPR: &str = "5890560451C3809404E5988E42919FFF23BE6627";
/// A text with lines GnuPG escapes and characters that aren't ASCII, signed inline by Gina, and by
/// Rhea with a `Version:` line. (Each ends its last line in white space, which isn't signed.)
pub(crate) const GINA_CLEAR: &str = r#"-----BEGIN PGP SIGNED MESSAGE-----
Hash: SHA512

Hello Bob,

- - the café costs 10 €
- -- 
- From Gina, with love   

-----BEGIN PGP SIGNATURE-----

iIcEARYKAC8WIQSzCcyVGt67IVyRO+psJD3YjA5tKwUCavOwABEcZ2luYUBleGFt
cGxlLm9yZwAKCRBsJD3YjA5tK1K2AP9OapXpXNcAMOrGvodC6Jq0RfSw0EOQpjus
MmNG36A5TAD9Ghc/nLM3GY1PiaYY4vu0Ul3I5Ws3NEjYny0qhgrnsgo=
=KDyc
-----END PGP SIGNATURE-----
"#;
pub(crate) const RHEA_CLEAR: &str = r#"-----BEGIN PGP SIGNED MESSAGE-----
Hash: SHA512

Hello Bob,

- - the café costs 10 €
- -- 
- From Gina, with love   

-----BEGIN PGP SIGNATURE-----
Version: GnuPG v2

iQFFBAEBCgAvFiEEWJBWBFHDgJQE5ZiOQpGf/yO+ZicFAmrzsAARHHJoZWFAZXhh
bXBsZS5vcmcACgkQQpGf/yO+ZiewdAf/XEhQRq1dsy1bkfx0aP7lROwoICjDnEsd
Fse7JLoBqALSoQmvKtNq3/R8lRDthL1GNAzJVsPAjMCUsanLigunPmKT+JQ8MzPc
/E39ACEVJIG0d+VLxuPpi5HICyqcnKKAWQrTUtfFrgZn/KcDXCyLiki7zj6RwIPb
FnAuYRkkqV+Y6rGFR0BHrkEecxCsXcZBRQQavHjGu554GAck+y/QnkMMof0Ktffp
n1bwFnWVK4V9phDdk6UX1+zdDQAlbEGzcHzWD1dmhsjFMs8YxQwaHpbBWIFeXFAQ
FA/0zaqrmVmlmOYqDw9oWU5Qjf2qvBPJrvCZEHqvjsKg3xBbBJIXdg==
=GFUO
-----END PGP SIGNATURE-----
"#;
/// A text and Gina's signature of it, binary, in base64: what an encryption held.
pub(crate) const INSIDE: &str = "Pay 10 € to the café.\n";
pub(crate) const INSIDE_SIGNATURE: &str = "iIcEABYKAC8WIQSzCcyVGt67IVyRO+psJD3YjA5tKwUCavOwABEcZ2luYUBleGFtcGxlLm9yZwAKCRBsJD3YjA5tKzLGAPwMLUQOB/QFq8gA3H4VcfM/8P93bPzdOP3QeJpEsItsoAD/aoFybiOIuH4iqo3l1MZp2gcmombndwbWkbaTlk4POQ8=";
/// A PGP/MIME message of Gina's: text and HTML, a picture the HTML shows, and a file.
pub(crate) const INVOICE: &str = r#"From: Gina <gina@example.org>
To: bob@example.org
Subject: Invoice
Message-ID: <invoice@example.org>
MIME-Version: 1.0
Content-Type: multipart/signed; micalg=pgp-sha512;
 protocol="application/pgp-signature"; boundary="=-s"

This is an OpenPGP/MIME signed message (RFC 4880 and 3156)
--=-s
Content-Type: multipart/mixed; boundary="=-m"

--=-m
Content-Type: multipart/related; boundary="=-r"

--=-r
Content-Type: multipart/alternative; boundary="=-a"

--=-a
Content-Type: text/plain; charset=utf-8

Pay 10 EUR to the shop.
--=-a
Content-Type: text/html; charset=utf-8

<p>Pay 10 EUR to the shop.</p><img src="cid:logo@example.org">
--=-a--
--=-r
Content-Type: image/png; name="logo.png"
Content-Transfer-Encoding: base64
Content-ID: <logo@example.org>
Content-Disposition: inline; filename="logo.png"

iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==
--=-r--
--=-m
Content-Type: application/pdf; name="invoice.pdf"
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename="invoice.pdf"

JVBERi0xLjQgcGF5IHRoZSBzaG9wIDEwIEVVUgo=
--=-m--

--=-s
Content-Type: application/pgp-signature; name="OpenPGP_signature.asc"
Content-Description: OpenPGP digital signature
Content-Disposition: attachment; filename="OpenPGP_signature"

-----BEGIN PGP SIGNATURE-----

iIcEABYKAC8WIQSzCcyVGt67IVyRO+psJD3YjA5tKwUCavOwABEcZ2luYUBleGFt
cGxlLm9yZwAKCRBsJD3YjA5tK2Y8AP96CbbNwgXe643IGTF0aZAa0VAKpE4zGG3p
xRH6csCpRgD+MJo19m0R6Xf20XXnX0YGr1Xh4n8xs3jN4LTdDkHPxAI=
=b6Y0
-----END PGP SIGNATURE-----

--=-s--
"#;

/// Lena's Ed25519 key, made and thrown away as the others were, and the certificate of an authority
/// made with OpenSSL 4.1 for one of hers (P-256): what she signs has a file of each transfer encoding.
pub(crate) const LENA_ASC: &str = r#"-----BEGIN PGP PUBLIC KEY BLOCK-----

mDMEaub/kBYJKwYBBAHaRw8BAQdAVoeCgWV43ZArEig6m29sP1TQ554ZusHqOsVY
MCf5k8K0F0xlbmEgPGxlbmFAZXhhbXBsZS5vcmc+iJAEExYKADgWIQR2px9ebuEK
fjPV6xIfRDfn1QEuFAUCaub/kAIbAwULCQgHAgYVCgkICwIEFgIDAQIeAQIXgAAK
CRAfRDfn1QEuFEVzAP9Nt7Gss4cJZXKIJEL93zD6+pplAvxM0rkBvnkvBQdsHgEA
6QOs2NRi5hL5Ijc8QQuoKk69o2WiE0A10TmlziDJcAM=
=7U2N
-----END PGP PUBLIC KEY BLOCK-----
"#;
pub(crate) const LENA_FPR: &str = "76A71F5E6EE10A7E33D5EB121F4437E7D5012E14";
pub(crate) const LENA_CA: &str = "MIIBiTCCATCgAwIBAgIUSAfLoM45WdjYOkDycEAt60+gdLMwCgYIKoZIzj0EAwIwIzEhMB8GA1UEAwwYTWFpbENyYWZ0IHRlc3QgYXV0aG9yaXR5MB4XDTI2MTAwMTAwMDAwMFoXDTQ2MTAwMTAwMDAwMFowIzEhMB8GA1UEAwwYTWFpbENyYWZ0IHRlc3QgYXV0aG9yaXR5MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE1YR5atiPsZZ139H9UF7S74Fzmh5B5+nTXbqwbJ4JT3KGiM6D1j2w7BPCUppnuL+a3PnWTIQTfznBmD9abJMakKNCMEAwHQYDVR0OBBYEFPrixYYKv1m8K0dHDYdBUT7hNtDtMA8GA1UdEwEB/wQFMAMBAf8wDgYDVR0PAQH/BAQDAgIEMAoGCCqGSM49BAMCA0cAMEQCIHwEbwYSRsgLy6ykZvcYEp0Xa/IOoaeavEE9bHXEfoHHAiA+PyPk7Ziox+MCqnPUrxHv1o8ZMe7o3Gpw8ICADUBF6g==";
/// The body Lena signed: a calendar and a message as they are, a table in quoted-printable, and a
/// text of CRLF lines in base64.
pub(crate) const VISIT: &str = r#"Content-Type: multipart/mixed; boundary="=-m"

--=-m
Content-Type: text/plain; charset=utf-8

The café is booked.

See the files.
--=-m
Content-Type: text/calendar; charset=utf-8; name="visit.ics"
Content-Disposition: attachment; filename="visit.ics"

BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Example//EN
BEGIN:VEVENT
UID:visit@example.org
DTSTAMP:20261101T090000Z
DTSTART:20261120T090000Z
SUMMARY:Visit
END:VEVENT
END:VCALENDAR
--=-m
Content-Type: message/rfc822; name="note.eml"
Content-Disposition: attachment; filename="note.eml"

From: Omar <omar@example.org>
Subject: Note
Content-Type: text/plain

The door code is on the desk.
--=-m
Content-Type: text/csv; name="costs.csv"
Content-Transfer-Encoding: quoted-printable
Content-Disposition: attachment; filename="costs.csv"

caf=C3=A9,10
bread,=
4
--=-m
Content-Type: text/x-log; name="lines.log"
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename="lines.log"

b25lDQp0d28NCg==
--=-m--
"#;
/// Her signatures of it in CRLF lines: GnuPG's, and OpenSSL's in base64.
pub(crate) const VISIT_PGP: &str = r#"-----BEGIN PGP SIGNATURE-----

iHUEABYKAB0WIQR2px9ebuEKfjPV6xIfRDfn1QEuFAUCaucNoAAKCRAfRDfn1QEu
FIlLAP9tRRmEar5GJmqRbXlWKGR5+UVIbennT7S8mS0RIv2S0wEAp5cbigltND+f
MKh5VGr5cIEFok/42VPPXa5zgLptCAQ=
=mcD4
-----END PGP SIGNATURE-----
"#;
pub(crate) const VISIT_SMIME: &str = "MIICZwYJKoZIhvcNAQcCoIICWDCCAlQCAQExDTALBglghkgBZQMEAgEwCwYJKoZI\nhvcNAQcBoIIBiTCCAYUwggEsoAMCAQICFBzDecE6askwjtUpMzE9YZO5++FgMAoG\nCCqGSM49BAMCMCMxITAfBgNVBAMMGE1haWxDcmFmdCB0ZXN0IGF1dGhvcml0eTAe\nFw0yNjEwMDEwMDAwMDBaFw00NjEwMDEwMDAwMDBaMA8xDTALBgNVBAMMBExlbmEw\nWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAAQuewGin0dqfld7kfjWhdibs90ppstB\n50wd144Bw6Ri5NyvLJoKba+2dyEZS80D2+qrNtVeOa409u9LxujGqxOlo1IwUDAM\nBgNVHRMBAf8EAjAAMA4GA1UdDwEB/wQEAwIHgDATBgNVHSUEDDAKBggrBgEFBQcD\nBDAbBgNVHREEFDASgRBsZW5hQGV4YW1wbGUub3JnMAoGCCqGSM49BAMCA0cAMEQC\nIFf7CoBvvqydgAb4dyY0PdtJSOYQWT+f4PmR8txNqZQQAiBZ2N5i3GD79JJ2XA2F\ncINQF85TYOWmf25WzcoBkt9jXDGBpTCBogIBATA7MCMxITAfBgNVBAMMGE1haWxD\ncmFmdCB0ZXN0IGF1dGhvcml0eQIUHMN5wTpqyTCO1SkzMT1hk7n74WAwCwYJYIZI\nAWUDBAIBMAoGCCqGSM49BAMCBEcwRQIhAOYw5nFvyXotpmyyGkeF0JjgfbebBXSF\nY7nPvj7H8iVaAiA2HtNQnh8rJM+EgH5rcfbrxzIJk0WsmRydaA6swB3rPg==";
/// GnuPG's of a text of hers alone, and a CMS that holds the same text.
pub(crate) const BOOKED: &str = "Content-Type: text/plain; charset=utf-8\n\nThe café is booked.\n";
pub(crate) const BOOKED_PGP: &str = r#"-----BEGIN PGP SIGNATURE-----

iHUEABYKAB0WIQR2px9ebuEKfjPV6xIfRDfn1QEuFAUCaucNoAAKCRAfRDfn1QEu
FOOzAP9j6AmFFLUWi9OVP9LiHk//T2L/yoP7dpsupQRUhfI7LgEAzzIzRw60R4y1
lHdGV1IRNE9OCfWeyRFuv9OTKKthlw0=
=1ywk
-----END PGP SIGNATURE-----
"#;
pub(crate) const BOOKED_CMS: &str = "MIICrQYJKoZIhvcNAQcCoIICnjCCApoCAQExDTALBglghkgBZQMEAgEwUAYJKoZI\nhvcNAQcBoEMEQUNvbnRlbnQtVHlwZTogdGV4dC9wbGFpbjsgY2hhcnNldD11dGYt\nOA0KDQpUaGUgY2Fmw6kgaXMgYm9va2VkLg0KoIIBiTCCAYUwggEsoAMCAQICFBzD\necE6askwjtUpMzE9YZO5++FgMAoGCCqGSM49BAMCMCMxITAfBgNVBAMMGE1haWxD\ncmFmdCB0ZXN0IGF1dGhvcml0eTAeFw0yNjEwMDEwMDAwMDBaFw00NjEwMDEwMDAw\nMDBaMA8xDTALBgNVBAMMBExlbmEwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAAQu\newGin0dqfld7kfjWhdibs90ppstB50wd144Bw6Ri5NyvLJoKba+2dyEZS80D2+qr\nNtVeOa409u9LxujGqxOlo1IwUDAMBgNVHRMBAf8EAjAAMA4GA1UdDwEB/wQEAwIH\ngDATBgNVHSUEDDAKBggrBgEFBQcDBDAbBgNVHREEFDASgRBsZW5hQGV4YW1wbGUu\nb3JnMAoGCCqGSM49BAMCA0cAMEQCIFf7CoBvvqydgAb4dyY0PdtJSOYQWT+f4PmR\n8txNqZQQAiBZ2N5i3GD79JJ2XA2FcINQF85TYOWmf25WzcoBkt9jXDGBpjCBowIB\nATA7MCMxITAfBgNVBAMMGE1haWxDcmFmdCB0ZXN0IGF1dGhvcml0eQIUHMN5wTpq\nyTCO1SkzMT1hk7n74WAwCwYJYIZIAWUDBAIBMAoGCCqGSM49BAMCBEgwRgIhAISz\nkE7AtXzcwnAoySyeCal+cGRD8puI+stB8jYsS+4YAiEAvOXaYJ5/efBCAoK3GimP\ncEoQrCBelfUhzcllU2onOvU=";
