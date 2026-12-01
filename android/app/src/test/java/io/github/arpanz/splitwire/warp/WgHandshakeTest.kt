package io.github.arpanz.splitwire.warp

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Expected values come from Python's hashlib.blake2s and a reference initiation built with the
 * `cryptography` package (X25519, ChaCha20-Poly1305), independent of the Kotlin code.
 */
class WgHandshakeTest {
    private fun hex(s: String) = ByteArray(s.length / 2) { s.substring(it * 2, it * 2 + 2).toInt(16).toByte() }
    private fun ByteArray.hex() = joinToString("") { "%02x".format(it) }

    @Test fun blake2sVectors() {
        assertEquals("508c5e8c327c14e2e1a72ba34eeb452f37458b209ed63a294d999b4c86675982", Blake2s.hash("abc".toByteArray()).hex())
        assertEquals("69217a3079908094e11121d042354a7c1f55b6482ca1a51e1b250dfd1ed0eef9", Blake2s.hash(ByteArray(0)).hex())
        val key = ByteArray(32) { it.toByte() }
        assertEquals("48a8997da407876b3d79c0d92325ad3b89cbb754d86ab71aee047ad345fd2c49", Blake2s.hash(ByteArray(0), key).hex())
        assertEquals("9536f9b267655743dee97b8a670f9f53", Blake2s.hash(ByteArray(0), key, outLen = 16).hex())
    }

    @Test fun blake2sMultiBlock() {
        // 64, 65 and 200 bytes: exact block, block + 1, several blocks (python3 hashlib.blake2s).
        val data = ByteArray(200) { it.toByte() }
        assertEquals("56f34e8b96557e90c1f24b52d0c89d51086acf1b00f634cf1dde9233b8eaaa3e", Blake2s.hash(data.copyOf(64)).hex())
        assertEquals("1b53ee94aaf34e4b159d48de352c7f0661d0a40edff95a0b1639b4090e974472", Blake2s.hash(data.copyOf(65)).hex())
        assertEquals("6d244e1a06ce4ef578dd0f63aff0936706735119ca9c8d22d86c801414ab9741", Blake2s.hash(data).hex())
    }

    @Test fun initiationMatchesReference() {
        val msg = WgHandshake.initiation(
            privateKey = hex("0002030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f60"),
            peerPublicKey = hex("5869aff450549732cbaaed5e5df9b30a6da31cb0e5742bad5ad4a1a768f1a67b"),
            sender = 0x01020304,
            reserved = null,
            ephemeralPrivate = hex("4042434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f60"),
            timestamp = WgHandshake.tai64n(1_700_000_000_123L),
        )
        assertEquals(
            "010000000403020164b101b1d0be5a8704bd078f9895001fc03e8e9f9522f188dd128d9846d48466158a0e4ca242d151ca97ab90159a98b67e616625e68b4065d357376b6598e644ad7d678c0295d22de4cb43d5135581ed36346bfa7cf42a12266d2c5398e50959e550119bf66ca99c7d2e50ac2efcaab6cedca09a2b1a05be909c1e4f00000000000000000000000000000000",
            msg.hex(),
        )
    }

    @Test fun reservedBytesAfterMac() {
        val args = { r: ByteArray? ->
            WgHandshake.initiation(
                privateKey = ByteArray(32) { 1 }, peerPublicKey = WgHandshake.publicKey(ByteArray(32) { 2 }),
                sender = 7, reserved = r, ephemeralPrivate = ByteArray(32) { 3 }, timestamp = ByteArray(12),
            )
        }
        val plain = args(null)
        val withId = args(byteArrayOf(9, 8, 7))
        assertArrayEquals(byteArrayOf(1, 9, 8, 7), withId.copyOf(4))
        // Everything else, MAC1 included, is what it would be with zero reserved bytes.
        assertArrayEquals(plain.copyOfRange(4, 148), withId.copyOfRange(4, 148))
    }

    @Test fun replies() {
        val response = ByteArray(92).also { it[0] = 2; it[1] = 5; it[8] = 0x04; it[9] = 0x03; it[10] = 0x02; it[11] = 0x01 }
        assertEquals(0x01020304, WgHandshake.replyReceiver(response))
        val cookie = ByteArray(64).also { it[0] = 3; it[4] = 0x2a }
        assertEquals(42, WgHandshake.replyReceiver(cookie))
        assertNull(WgHandshake.replyReceiver(ByteArray(92).also { it[0] = 4 }))
        assertNull(WgHandshake.replyReceiver(response, 60))
    }

    @Test fun responseMac() {
        // Built with hashlib: MAC1 over zero reserved bytes, then the client id written in.
        val own = hex("5869aff450549732cbaaed5e5df9b30a6da31cb0e5742bad5ad4a1a768f1a67b")
        val packet = hex("020908070102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f30313233343536373881162b574243a2b8148bd898c85f5ec700000000000000000000000000000000")
        assertTrue(WgHandshake.responseMacValid(packet, 92, own))
        assertFalse(WgHandshake.responseMacValid(packet.copyOf().also { it[20] = 0 }, 92, own))
        assertFalse(WgHandshake.responseMacValid(packet, 92, ByteArray(32)))
    }

    @Test fun parseEndpoints() {
        assertEquals(854, EndpointProbe.parse("188.114.97.1:854")?.port)
        assertEquals("2606:4700:d0:0:0:0:a29f:c001", EndpointProbe.parse("[2606:4700:d0::a29f:c001]:2408")?.address?.hostAddress)
        assertNull(EndpointProbe.parse("engage.cloudflareclient.com:2408")) // names would need DNS
        assertNull(EndpointProbe.parse("188.114.97.1:0"))
        assertNull(EndpointProbe.parse("188.114.97.1"))
    }

    @Test fun tai64n() {
        assertEquals("400000000000000a" + "00000000", WgHandshake.tai64n(0).hex())
        assertEquals("400000006553f2f4" + "0754d4c0", WgHandshake.tai64n(1_700_000_490_123L).hex())
    }
}
