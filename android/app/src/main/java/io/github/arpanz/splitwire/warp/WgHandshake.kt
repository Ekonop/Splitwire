package io.github.arpanz.splitwire.warp

import com.wireguard.crypto.Curve25519
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.spec.IvParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * The first message of a WireGuard handshake (Noise_IKpsk2, as in the WireGuard paper, section
 * 5.4.2), built by hand so Splitwire can ask an endpoint "do you answer?" without bringing the
 * tunnel up there: Cloudflare answers a valid initiation with a handshake response (type 2), or
 * with a cookie reply (type 3) when it is busy. Either one proves the WARP port is open on this
 * network and gives its round trip time.
 *
 * No Android APIs: tested on the JVM against a reference built with Python's hashlib and the
 * `cryptography` package.
 */
object WgHandshake {
    const val INITIATION_SIZE = 148
    const val TYPE_INITIATION: Byte = 1
    const val TYPE_RESPONSE: Byte = 2
    const val TYPE_COOKIE: Byte = 3

    private val CONSTRUCTION = "Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s".toByteArray()
    private val IDENTIFIER = "WireGuard v1 zx2c4 Jason@zx2c4.com".toByteArray()
    private val LABEL_MAC1 = "mac1----".toByteArray()
    /** TAI64 label for 1970-01-01 (2^62 + 10 leap seconds), as wireguard-go uses. */
    private const val TAI64_BASE = 0x400000000000000aL

    private val random = SecureRandom()

    /**
     * A handshake initiation from [privateKey] to the peer [peerPublicKey] (32 raw bytes each),
     * with sender index [sender]. MAC1 is computed over zero reserved bytes, then [reserved] (the
     * WARP client id) is written into bytes 1..3, as [WarpRelay] does for WireGuard's own packets.
     * [ephemeralPrivate] and [timestamp] are for tests; by default a fresh key and the clock.
     */
    fun initiation(
        privateKey: ByteArray,
        peerPublicKey: ByteArray,
        sender: Int,
        reserved: ByteArray?,
        ephemeralPrivate: ByteArray = newPrivateKey(),
        timestamp: ByteArray = tai64n(System.currentTimeMillis()),
    ): ByteArray {
        require(privateKey.size == 32 && peerPublicKey.size == 32 && ephemeralPrivate.size == 32) { "keys must be 32 bytes" }
        require(timestamp.size == 12) { "timestamp must be 12 bytes" }
        var c = Blake2s.hash(CONSTRUCTION)
        var h = Blake2s.hash(c + IDENTIFIER)
        h = Blake2s.hash(h + peerPublicKey)

        val ephemeralPublic = publicKey(ephemeralPrivate)
        c = kdf(c, ephemeralPublic, 1)[0]
        h = Blake2s.hash(h + ephemeralPublic)

        var ck = kdf(c, dh(ephemeralPrivate, peerPublicKey), 2)
        c = ck[0]
        val encryptedStatic = aead(ck[1], publicKey(privateKey), h)
        h = Blake2s.hash(h + encryptedStatic)

        ck = kdf(c, dh(privateKey, peerPublicKey), 2)
        val encryptedTimestamp = aead(ck[1], timestamp, h)

        val msg = ByteBuffer.allocate(INITIATION_SIZE).order(ByteOrder.LITTLE_ENDIAN)
        msg.put(TYPE_INITIATION).put(0).put(0).put(0).putInt(sender)
        msg.put(ephemeralPublic).put(encryptedStatic).put(encryptedTimestamp)
        val mac1Offset = msg.position()
        val bytes = msg.array()
        val mac1 = Blake2s.hash(bytes.copyOfRange(0, mac1Offset), key = Blake2s.hash(LABEL_MAC1 + peerPublicKey), outLen = 16)
        System.arraycopy(mac1, 0, bytes, mac1Offset, 16)
        // MAC2 stays zero: only needed after a cookie reply.
        if (reserved != null && reserved.size == 3) System.arraycopy(reserved, 0, bytes, 1, 3)
        return bytes
    }

    /**
     * If [packet] (its first [length] bytes) is a handshake response or cookie reply, the
     * receiver index it carries (the sender index of the initiation it answers); else null.
     * Bytes 1..3 are ignored (Cloudflare fills them with the client id).
     */
    fun replyReceiver(packet: ByteArray, length: Int = packet.size): Int? {
        if (length < 8) return null
        val buf = ByteBuffer.wrap(packet, 0, length).order(ByteOrder.LITTLE_ENDIAN)
        return when (packet[0]) {
            TYPE_RESPONSE -> if (length == 92) buf.getInt(8) else null
            TYPE_COOKIE -> if (length == 64) buf.getInt(4) else null
            else -> null
        }
    }

    /**
     * Whether a handshake response's MAC1 is right for an initiator with [ownPublicKey]: proof
     * that it came from a WireGuard peer that read our initiation, not some stray packet.
     * Computed with zero reserved bytes, as Cloudflare fills them with the client id afterwards.
     */
    fun responseMacValid(packet: ByteArray, length: Int, ownPublicKey: ByteArray): Boolean {
        if (length != 92 || packet[0] != TYPE_RESPONSE) return false
        val body = packet.copyOf(60).also { it[1] = 0; it[2] = 0; it[3] = 0 }
        val mac = Blake2s.hash(body, key = Blake2s.hash(LABEL_MAC1 + ownPublicKey), outLen = 16)
        return mac.contentEquals(packet.copyOfRange(60, 76))
    }

    /** TAI64N: 8-byte big-endian TAI64 seconds, then 4-byte big-endian nanoseconds. */
    fun tai64n(epochMillis: Long): ByteArray = ByteBuffer.allocate(12)
        .putLong(TAI64_BASE + Math.floorDiv(epochMillis, 1000L))
        .putInt((Math.floorMod(epochMillis, 1000L) * 1_000_000L).toInt())
        .array()

    fun newPrivateKey(): ByteArray = ByteArray(32).also { random.nextBytes(it); clamp(it) }

    fun publicKey(privateKey: ByteArray): ByteArray = ByteArray(32).also { Curve25519.eval(it, 0, clamped(privateKey), null) }

    private fun dh(privateKey: ByteArray, publicKey: ByteArray): ByteArray =
        ByteArray(32).also { Curve25519.eval(it, 0, clamped(privateKey), publicKey) }

    private fun clamped(key: ByteArray) = key.copyOf().also { clamp(it) }

    private fun clamp(key: ByteArray) {
        key[0] = (key[0].toInt() and 248).toByte()
        key[31] = ((key[31].toInt() and 127) or 64).toByte()
    }

    /** HKDF with HMAC-BLAKE2s, as WireGuard's KDF_n: the first [n] outputs. */
    private fun kdf(key: ByteArray, input: ByteArray, n: Int): List<ByteArray> {
        val t0 = Blake2s.hmac(key, input)
        val out = ArrayList<ByteArray>(n)
        var prev = ByteArray(0)
        for (i in 1..n) {
            prev = Blake2s.hmac(t0, prev + byteArrayOf(i.toByte()))
            out += prev
        }
        return out
    }

    /** ChaCha20-Poly1305 with counter 0 (every key here is used once). */
    private fun aead(key: ByteArray, plain: ByteArray, ad: ByteArray): ByteArray {
        val cipher = chacha()
        cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(key, "ChaCha20"), IvParameterSpec(ByteArray(12)))
        cipher.updateAAD(ad)
        return cipher.doFinal(plain)
    }

    /** Android (Conscrypt, API 28+) and the JDK name the same cipher differently. */
    private fun chacha(): Cipher = try {
        Cipher.getInstance("ChaCha20/Poly1305/NoPadding")
    } catch (e: Exception) {
        Cipher.getInstance("ChaCha20-Poly1305")
    }
}

/** BLAKE2s (RFC 7693), with WireGuard's HMAC on top. */
object Blake2s {
    private const val BLOCK = 64
    private val IV = intArrayOf(
        0x6A09E667, -0x4498517b, 0x3C6EF372, -0x5ab00ac6,
        0x510E527F, -0x64fa9774, 0x1F83D9AB, 0x5BE0CD19,
    )
    private val SIGMA = arrayOf(
        intArrayOf(0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15),
        intArrayOf(14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3),
        intArrayOf(11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4),
        intArrayOf(7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8),
        intArrayOf(9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13),
        intArrayOf(2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9),
        intArrayOf(12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11),
        intArrayOf(13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10),
        intArrayOf(6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5),
        intArrayOf(10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0),
    )

    /** BLAKE2s of [data], [outLen] bytes (1..32), keyed with [key] (≤ 32 bytes) if given. */
    fun hash(data: ByteArray, key: ByteArray? = null, outLen: Int = 32): ByteArray {
        require(outLen in 1..32) { "outLen must be 1..32" }
        val keyLen = key?.size ?: 0
        require(keyLen <= 32) { "key must be at most 32 bytes" }
        val h = IV.copyOf()
        h[0] = h[0] xor (0x01010000 or (keyLen shl 8) or outLen)

        // A key is processed as a first, zero-padded block.
        val input = if (keyLen > 0) key!!.copyOf(BLOCK) + data else data
        var counter = 0L
        var offset = 0
        val m = IntArray(16)
        val block = ByteArray(BLOCK)
        if (input.isEmpty()) {
            compress(h, m, block, 0L, last = true)
        } else {
            while (offset < input.size) {
                val n = minOf(BLOCK, input.size - offset)
                block.fill(0)
                System.arraycopy(input, offset, block, 0, n)
                offset += n
                counter += n
                compress(h, m, block, counter, last = offset == input.size)
            }
        }
        val out = ByteBuffer.allocate(32).order(ByteOrder.LITTLE_ENDIAN)
        for (word in h) out.putInt(word)
        return out.array().copyOf(outLen)
    }

    /** HMAC (RFC 2104) with BLAKE2s-256: WireGuard's HMAC. */
    fun hmac(key: ByteArray, data: ByteArray): ByteArray {
        val k = (if (key.size > BLOCK) hash(key) else key).copyOf(BLOCK)
        val inner = ByteArray(BLOCK) { (k[it].toInt() xor 0x36).toByte() }
        val outer = ByteArray(BLOCK) { (k[it].toInt() xor 0x5c).toByte() }
        return hash(outer + hash(inner + data))
    }

    private fun compress(h: IntArray, m: IntArray, block: ByteArray, counter: Long, last: Boolean) {
        val b = ByteBuffer.wrap(block).order(ByteOrder.LITTLE_ENDIAN)
        for (i in 0 until 16) m[i] = b.getInt(i * 4)
        val v = IntArray(16)
        System.arraycopy(h, 0, v, 0, 8)
        System.arraycopy(IV, 0, v, 8, 8)
        v[12] = v[12] xor counter.toInt()
        v[13] = v[13] xor (counter ushr 32).toInt()
        if (last) v[14] = v[14].inv()
        for (r in 0 until 10) {
            val s = SIGMA[r]
            g(v, 0, 4, 8, 12, m[s[0]], m[s[1]])
            g(v, 1, 5, 9, 13, m[s[2]], m[s[3]])
            g(v, 2, 6, 10, 14, m[s[4]], m[s[5]])
            g(v, 3, 7, 11, 15, m[s[6]], m[s[7]])
            g(v, 0, 5, 10, 15, m[s[8]], m[s[9]])
            g(v, 1, 6, 11, 12, m[s[10]], m[s[11]])
            g(v, 2, 7, 8, 13, m[s[12]], m[s[13]])
            g(v, 3, 4, 9, 14, m[s[14]], m[s[15]])
        }
        for (i in 0 until 8) h[i] = h[i] xor v[i] xor v[i + 8]
    }

    private fun g(v: IntArray, a: Int, b: Int, c: Int, d: Int, x: Int, y: Int) {
        v[a] += v[b] + x; v[d] = (v[d] xor v[a]).rotateRight(16)
        v[c] += v[d]; v[b] = (v[b] xor v[c]).rotateRight(12)
        v[a] += v[b] + y; v[d] = (v[d] xor v[a]).rotateRight(8)
        v[c] += v[d]; v[b] = (v[b] xor v[c]).rotateRight(7)
    }
}
