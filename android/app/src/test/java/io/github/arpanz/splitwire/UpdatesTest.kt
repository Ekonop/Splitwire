package io.github.arpanz.splitwire

import io.github.arpanz.splitwire.update.Updates
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdatesTest {
    @Test fun parse() {
        assertEquals(listOf(0, 2, 0), Updates.parse("v0.2.0"))
        assertEquals(listOf(1, 10), Updates.parse("1.10"))
        assertEquals(listOf(0, 3, 0), Updates.parse("0.3.0-beta.1"))
        assertNull(Updates.parse("latest"))
        assertNull(Updates.parse("1..2"))
        assertNull(Updates.parse(""))
    }

    @Test fun tagFromRedirect() {
        assertEquals("v0.1.0", Updates.tagFromLocation("https://github.com/arpanz/Splitwire/releases/tag/v0.1.0"))
        assertEquals("v0.2.0", Updates.tagFromLocation("https://github.com/arpanz/Splitwire/releases/tag/v0.2.0/"))
        assertNull(Updates.tagFromLocation("https://github.com/arpanz/Splitwire/releases")) // no release yet
        assertNull(Updates.tagFromLocation("https://github.com/login"))
        assertEquals(
            "https://github.com/arpanz/Splitwire/releases/download/v0.1.0/Splitwire-android.apk",
            Updates.apkUrl("v0.1.0"),
        )
    }

    @Test fun newer() {
        assertTrue(Updates.isNewer("v0.2.0", "0.1.0"))
        assertTrue(Updates.isNewer("0.10.0", "0.9.9")) // numbers, not text
        assertTrue(Updates.isNewer("1.0.1", "1.0"))
        assertFalse(Updates.isNewer("v0.1.0", "0.1.0"))
        assertFalse(Updates.isNewer("1.0", "1.0.0"))
        assertFalse(Updates.isNewer("0.1.0", "0.2.0"))
        assertFalse(Updates.isNewer("garbage", "0.1.0"))
    }
}
