package io.github.arpanz.splitwire

import io.github.arpanz.splitwire.check.normalizeHost
import io.github.arpanz.splitwire.check.parseHosts
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Same cases as the Windows port (windows/core/src/probe.rs). */
class ParsingTest {
    @Test fun normalizesHosts() {
        assertEquals("store.steampowered.com", normalizeHost("https://store.steampowered.com/app/1"))
        assertEquals("discord.com", normalizeHost("  Discord.COM  "))
        assertEquals("example.com", normalizeHost("http://user:pw@example.com:8080/x?y#z"))
        assertEquals("example.com", normalizeHost("example.com."))
        assertEquals("example.com", normalizeHost(".example.com"))
        assertEquals("www.reddit.com", normalizeHost("/www.reddit.com/r"))
        assertEquals("example.com", normalizeHost("example.com?q=1"))
        assertEquals("1.2.3.4", normalizeHost("1.2.3.4"))
        assertNull(normalizeHost("localhost"))
        assertNull(normalizeHost(""))
        assertNull(normalizeHost("bad\"host.com"))
        assertNull(normalizeHost("ex ample.com"))
        assertNull(normalizeHost("пример.рф"))
        assertNull(normalizeHost("under_score.com"))
    }

    @Test fun parsesLists() {
        val text = "discord.com, https://www.reddit.com/r/x\r\nDISCORD.com\tgog.com\n\n  ,bogus, epicgames.com "
        assertEquals(listOf("discord.com", "www.reddit.com", "gog.com", "epicgames.com"), parseHosts(text))
        assertTrue(parseHosts("").isEmpty())
        assertTrue(parseHosts(" , \r\n").isEmpty())
    }
}
