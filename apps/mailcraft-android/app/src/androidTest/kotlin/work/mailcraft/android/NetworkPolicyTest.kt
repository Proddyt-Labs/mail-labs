// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import android.security.NetworkSecurityPolicy
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/** What `res/xml/network_security_config.xml` lets the phone's own web stack fetch over plain `http`. */
@RunWith(AndroidJUnit4::class)
class NetworkPolicyTest {
    private val policy = NetworkSecurityPolicy.getInstance()

    /** Without these lists a certificate that names no OCSP responder is told as revoked. */
    @Test
    fun revocationListsWithNoOtherCheckCanBeFetched() {
        for (host in listOf("c.pki.goog", "yr1.c.lencr.org", "ye2.c.lencr.org")) {
            assertTrue(host, policy.isCleartextTrafficPermitted(host))
        }
    }

    @Test
    fun nothingElseGoesUnencrypted() {
        for (host in listOf("example.org", "pki.goog", "lencr.org", "imap.gmail.com", "crl3.digicert.com")) {
            assertFalse(host, policy.isCleartextTrafficPermitted(host))
        }
        assertFalse(policy.isCleartextTrafficPermitted)
    }
}
