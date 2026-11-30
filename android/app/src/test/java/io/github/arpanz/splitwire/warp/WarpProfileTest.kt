package io.github.arpanz.splitwire.warp

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * [WarpProfile.parseRegistration] uses org.json, which is a throwing stub in plain JVM unit
 * tests (no org.json test dependency), so only the pure parts are tested here.
 */
class WarpProfileTest {
    private val profile = WarpProfile(
        deviceId = "dev-id",
        token = "secret-token",
        privateKey = "cHJpdmF0ZWtleXByaXZhdGVrZXlwcml2YXRla2V5MTI=",
        peerPublicKey = "bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=",
        v4 = "172.16.0.2",
        v6 = "2606:4700:110:8a1b::2",
        apiEndpoint = "engage.cloudflareclient.com:2408",
        clientId = "AbCd",
        warpEnabled = true,
    )

    @Test fun wgQuickText() {
        assertEquals(
            """
            [Interface]
            PrivateKey = cHJpdmF0ZWtleXByaXZhdGVrZXlwcml2YXRla2V5MTI=
            Address = 172.16.0.2/32, 2606:4700:110:8a1b::2/128
            DNS = 1.1.1.1, 1.0.0.1
            MTU = 1280
            ExcludedApplications = com.a.bank, com.b.bank

            [Peer]
            PublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=
            AllowedIPs = 0.0.0.0/0, ::/0
            Endpoint = 188.114.97.1:854
            PersistentKeepalive = 25

            """.trimIndent(),
            profile.wgQuick("188.114.97.1:854", setOf("com.b.bank", "com.a.bank")),
        )
    }

    @Test fun noExcludedAppsLine() {
        assertFalse("ExcludedApplications" in profile.wgQuick("188.114.98.1:500"))
    }

    @Test fun addressesKeepExistingMaskAndSkipMissingV6() {
        assertEquals(listOf("172.16.0.2/32"), profile.copy(v6 = null).addresses())
        assertEquals(listOf("172.16.0.2/24", "fd00::2/64"), profile.copy(v4 = "172.16.0.2/24", v6 = "fd00::2/64").addresses())
    }

    @Test fun toStringHidesSecrets() {
        val text = profile.toString()
        assertFalse(profile.token in text)
        assertFalse(profile.privateKey in text)
        assertTrue("dev-id" in text)
    }
}
