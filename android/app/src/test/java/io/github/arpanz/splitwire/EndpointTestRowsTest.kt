package io.github.arpanz.splitwire

import org.junit.Assert.assertEquals
import org.junit.Test

class EndpointTestRowsTest {
    private fun rows(results: List<Pair<String, Int?>>, current: String?, max: Int = 6) =
        EndpointTest.rows(results, current, max).map { it.endpoint to it.rttMs }

    @Test fun fastestPortPerAddressFastestFirst() {
        val results = listOf(
            "188.114.97.1:854" to 200, "188.114.97.1:500" to 190, "162.159.195.1:854" to 40,
            "162.159.192.1:2408" to null, "162.159.193.1:500" to 45,
        )
        assertEquals(
            listOf("162.159.195.1:854" to 40, "162.159.193.1:500" to 45, "188.114.97.1:500" to 190),
            rows(results, current = "188.114.97.1:500"),
        )
    }

    @Test fun currentAlwaysListed() {
        val results = (1..8).map { "10.0.0.$it:854" to it * 10 } + ("188.114.97.1:854" to null)
        // Not answering: replaces the last row, shown as silent.
        val r = rows(results, current = "188.114.97.1:854")
        assertEquals(6, r.size)
        assertEquals("188.114.97.1:854" to null, r.last())
        // Another port of a listed address: still listed itself.
        val r2 = rows(listOf("1.1.1.1:854" to 10, "1.1.1.1:500" to 30), current = "1.1.1.1:500")
        assertEquals(listOf("1.1.1.1:854" to 10, "1.1.1.1:500" to 30), r2)
    }

    @Test fun nothingAnswered() {
        assertEquals(emptyList<Pair<String, Int?>>(), rows(listOf("1.1.1.1:854" to null), current = null))
        assertEquals(listOf("1.1.1.1:854" to null), rows(listOf("1.1.1.1:854" to null), current = "1.1.1.1:854"))
    }
}
