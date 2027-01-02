#!/usr/bin/env python3
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Serve the browser build on this computer with the headers its hosts are told to send
(packaging/web/_headers), for the scan in .github/workflows/security-baseline.yml.

    python3 packaging/ci/serve-web.py dist/web 8772

Listens on 127.0.0.1 alone, over TLS as a host would, with a certificate made for this one run
(nothing trusts it: the scan doesn't check). Needs `openssl`. For tests, never for hosting.
"""

import fnmatch
import http.server
import pathlib
import ssl
import subprocess
import sys
import tempfile


def rules(text):
    """[(pattern, name, value)] of a Netlify-style header file."""
    found, pattern = [], None
    for line in text.splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        if not line[0].isspace():
            pattern = line.strip()
        elif pattern is not None:
            name, _, value = line.strip().partition(":")
            found.append((pattern, name.strip(), value.strip()))
    return found


def certify(context):
    """Give a server's TLS settings a new self-signed certificate for 127.0.0.1."""
    with tempfile.TemporaryDirectory() as folder:
        cert, key = f"{folder}/cert.pem", f"{folder}/key.pem"
        subprocess.run(
            ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
             "-days", "1", "-subj", "/CN=127.0.0.1", "-addext", "subjectAltName=IP:127.0.0.1",
             "-keyout", key, "-out", cert],
            check=True, capture_output=True)
        context.load_cert_chain(cert, key)


def main():
    folder, port = sys.argv[1], int(sys.argv[2])
    headers = rules((pathlib.Path(__file__).parents[1] / "web" / "_headers").read_text("utf-8"))
    if not headers:
        sys.exit("no headers in packaging/web/_headers")

    class Handler(http.server.SimpleHTTPRequestHandler):
        server_version, sys_version = "test", ""

        def __init__(self, *args):
            super().__init__(*args, directory=folder)

        def list_directory(self, path):
            self.send_error(404)

        def guess_type(self, path):
            # The file's own Content-Type is one of the headers above.
            return "application/wasm" if str(path).endswith(".wasm") else super().guess_type(path)

        def end_headers(self):
            path = self.path.split("?")[0]
            for pattern, name, value in headers:
                if name.lower() != "content-type" and fnmatch.fnmatchcase(path, pattern):
                    self.send_header(name, value)
            super().end_headers()

    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    certify(context)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler)
    # The handshake is each connection's own thread's: one that never speaks holds up no other.
    server.socket = context.wrap_socket(server.socket, server_side=True, do_handshake_on_connect=False)
    server.serve_forever()


main()
