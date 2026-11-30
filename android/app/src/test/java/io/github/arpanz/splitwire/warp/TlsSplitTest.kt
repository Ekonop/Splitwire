package io.github.arpanz.splitwire.warp

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TlsSplitTest {
    private val host = "api.cloudflareclient.com".toByteArray()

    private fun record(body: ByteArray) =
        byteArrayOf(0x16, 0x03, 0x01, (body.size shr 8).toByte(), body.size.toByte()) + body

    private fun body(r: ByteArray) = r.copyOfRange(5, r.size)
    private fun length(r: ByteArray) = ((r[3].toInt() and 0xff) shl 8) or (r[4].toInt() and 0xff)

    @Test
    fun cutsInsideTheNameAndKeepsTheBytes() {
        val body = byteArrayOf(1, 0, 0, 9) + ByteArray(300) { 7 } + host + ByteArray(40) { 3 }
        val (a, b) = TlsConn.splitHello(record(body), host)!!
        // Both pieces are handshake records with the original version and correct lengths.
        for (r in listOf(a, b)) {
            assertEquals(0x16.toByte(), r[0])
            assertEquals(0x03.toByte(), r[1])
            assertEquals(0x01.toByte(), r[2])
            assertEquals(r.size - 5, length(r))
        }
        assertArrayEquals(body, body(a) + body(b))
        // The cut falls inside the name: neither piece holds it whole.
        val nameAt = 4 + 300
        assertEquals(nameAt + host.size / 2, body(a).size)
        assertTrue(!String(body(a), Charsets.ISO_8859_1).contains(String(host)))
        assertTrue(!String(body(b), Charsets.ISO_8859_1).contains(String(host)))
    }

    @Test
    fun bytesAfterTheFirstRecordGoWithTheSecondPiece() {
        val body = ByteArray(100) { 5 } + host
        val extra = byteArrayOf(0x14, 0x03, 0x03, 0x00, 0x01, 0x01)
        val (a, b) = TlsConn.splitHello(record(body) + extra, host)!!
        assertArrayEquals(extra, b.copyOfRange(b.size - extra.size, b.size))
        assertArrayEquals(body, body(a) + b.copyOfRange(5, b.size - extra.size))
    }

    @Test
    fun withoutTheNameCutsInTheMiddle() {
        val body = ByteArray(200) { it.toByte() }
        val (a, _) = TlsConn.splitHello(record(body), host)!!
        assertEquals(100, body(a).size)
    }

    @Test
    fun refusesWhatIsNotAWholeHandshakeRecord() {
        assertNull(TlsConn.splitHello(byteArrayOf(0x17, 3, 3, 0, 2, 1, 2), host))
        assertNull(TlsConn.splitHello(byteArrayOf(0x16, 3, 1, 0, 50, 1, 2), host))
        assertNull(TlsConn.splitHello(byteArrayOf(0x16, 3), host))
    }
}
