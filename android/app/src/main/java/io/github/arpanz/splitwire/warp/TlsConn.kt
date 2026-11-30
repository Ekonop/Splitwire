package io.github.arpanz.splitwire.warp

import java.io.ByteArrayOutputStream
import java.io.Closeable
import java.io.EOFException
import java.net.Socket
import java.nio.ByteBuffer
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SNIHostName
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLEngine
import javax.net.ssl.SSLEngineResult.HandshakeStatus
import javax.net.ssl.SSLEngineResult.Status
import javax.net.ssl.SSLPeerUnverifiedException

/**
 * A small blocking TLS client over an already connected [sock], built on [SSLEngine] so it
 * controls the bytes on the wire.
 *
 * With [split], the ClientHello goes out as two TLS records, cut in the middle of the server
 * name, each written as its own TCP segment. A filter that reads the name from the first packet
 * then sees only part of it (ByeDPI's `--tlsrec` and `--split` do the same). The server joins
 * the records again, as TLS allows. The certificate and host name are checked as usual.
 */
internal class TlsConn(
    private val sock: Socket,
    private val host: String,
    context: SSLContext,
    private val split: Boolean,
) : Closeable {
    private val engine: SSLEngine = context.createSSLEngine(host, 443).apply {
        useClientMode = true
        // TLS 1.2 only, as wgcf/warp-plus do: the API has been reported to refuse other clients' TLS 1.3 hellos.
        enabledProtocols = enabledProtocols.filter { it == "TLSv1.2" }.toTypedArray().ifEmpty { enabledProtocols }
        sslParameters = sslParameters.apply { serverNames = listOf(SNIHostName(host)) }
    }
    private val output = sock.getOutputStream()
    private val input = sock.getInputStream()
    /** Received, not yet unwrapped TLS bytes; kept in read mode (position..limit). */
    private var netIn: ByteBuffer = ByteBuffer.allocate(engine.session.packetBufferSize).apply { limit(0) }
    /** Decrypted application bytes; kept in write mode. */
    private var appIn: ByteBuffer = ByteBuffer.allocate(engine.session.applicationBufferSize)
    private var helloSent = false

    /** Handshakes and checks that the certificate is for [host]. */
    fun handshake() {
        engine.beginHandshake()
        while (true) {
            when (engine.handshakeStatus) {
                HandshakeStatus.NEED_WRAP -> send(EMPTY)
                HandshakeStatus.NEED_UNWRAP ->
                    if (!unwrap()) throw EOFException("connection closed during the TLS handshake")
                HandshakeStatus.NEED_TASK -> runTasks()
                else -> break // FINISHED, NOT_HANDSHAKING
            }
        }
        if (!HttpsURLConnection.getDefaultHostnameVerifier().verify(host, engine.session)) {
            throw SSLPeerUnverifiedException("certificate is not for $host")
        }
    }

    fun write(data: ByteArray) = send(ByteBuffer.wrap(data))

    /** Reads application data until the server closes the connection. */
    fun readAll(): ByteArray {
        val acc = ByteArrayOutputStream()
        while (true) {
            val r = engine.unwrap(netIn, appIn)
            drain(acc)
            when (r.status) {
                Status.OK -> when {
                    r.handshakeStatus == HandshakeStatus.NEED_TASK -> runTasks()
                    r.bytesConsumed() == 0 && r.bytesProduced() == 0 -> if (!fill()) break
                }
                Status.BUFFER_UNDERFLOW -> if (!fill()) break
                Status.BUFFER_OVERFLOW -> appIn = grow(appIn, engine.session.applicationBufferSize)
                Status.CLOSED -> break
                else -> break
            }
        }
        return acc.toByteArray()
    }

    override fun close() {
        runCatching { engine.closeOutbound() }
        runCatching { sock.close() }
    }

    // ---- Internals ---------------------------------------------------------------------------

    private fun send(src: ByteBuffer) {
        do {
            val out = ByteBuffer.allocate(engine.session.packetBufferSize)
            val r = engine.wrap(src, out)
            if (r.status == Status.CLOSED) throw EOFException("TLS engine closed")
            if (r.bytesConsumed() == 0 && r.bytesProduced() == 0 && src.hasRemaining()) {
                throw javax.net.ssl.SSLException("TLS engine made no progress (${r.status})")
            }
            out.flip()
            val bytes = ByteArray(out.remaining()).also { out.get(it) }
            if (bytes.isNotEmpty()) {
                if (split && !helloSent) sendSplit(bytes) else output.write(bytes)
                output.flush()
                helloSent = true
            }
            if (r.handshakeStatus == HandshakeStatus.NEED_TASK) runTasks()
        } while (src.hasRemaining())
    }

    /** Writes the ClientHello record as two records, cut inside the server name. */
    private fun sendSplit(bytes: ByteArray) {
        val parts = splitHello(bytes, host.toByteArray())
        if (parts == null) {
            output.write(bytes)
            return
        }
        android.util.Log.i("Splitwire/WARP", "TLS hello split: ${parts.first.size} + ${parts.second.size} bytes")
        sock.tcpNoDelay = true
        output.write(parts.first)
        output.flush()
        try {
            Thread.sleep(SPLIT_GAP_MS) // lets the first piece leave as its own segment
        } catch (e: InterruptedException) {
            Thread.currentThread().interrupt()
            throw java.io.InterruptedIOException("interrupted")
        }
        output.write(parts.second)
    }

    /** One unwrap step during the handshake; false if the peer closed. */
    private fun unwrap(): Boolean {
        while (true) {
            val r = engine.unwrap(netIn, appIn)
            when (r.status) {
                Status.OK -> return true
                Status.BUFFER_UNDERFLOW -> if (!fill()) return false
                Status.BUFFER_OVERFLOW -> appIn = grow(appIn, engine.session.applicationBufferSize)
                else -> return false
            }
        }
    }

    /** Reads more bytes from the socket into [netIn]; false at end of stream. */
    private fun fill(): Boolean {
        netIn.compact() // now in write mode
        if (!netIn.hasRemaining()) netIn = grow(netIn, engine.session.packetBufferSize)
        val n = input.read(netIn.array(), netIn.arrayOffset() + netIn.position(), netIn.remaining())
        if (n > 0) netIn.position(netIn.position() + n)
        netIn.flip()
        return n > 0
    }

    private fun drain(acc: ByteArrayOutputStream) {
        appIn.flip()
        if (appIn.hasRemaining()) acc.write(appIn.array(), appIn.arrayOffset() + appIn.position(), appIn.remaining())
        appIn.clear()
    }

    private fun runTasks() {
        while (true) (engine.delegatedTask ?: return).run()
    }

    /** A bigger copy of [b], which is in write mode; the copy is in write mode too. */
    private fun grow(b: ByteBuffer, atLeast: Int): ByteBuffer {
        val bigger = ByteBuffer.allocate(maxOf(b.capacity() * 2, atLeast))
        b.flip()
        bigger.put(b)
        return bigger
    }

    companion object {
        private val EMPTY: ByteBuffer = ByteBuffer.allocate(0)
        private const val SPLIT_GAP_MS = 20L

        /**
         * Splits the first TLS record of [bytes] (a handshake record holding the ClientHello)
         * into two records, cut in the middle of [name] if it appears, else in the middle of
         * the record. Bytes after the first record go with the second piece. Null if [bytes]
         * doesn't start with a whole handshake record.
         */
        fun splitHello(bytes: ByteArray, name: ByteArray): Pair<ByteArray, ByteArray>? {
            if (bytes.size < 6 || bytes[0] != 0x16.toByte()) return null
            val len = ((bytes[3].toInt() and 0xff) shl 8) or (bytes[4].toInt() and 0xff)
            if (len < 2 || 5 + len > bytes.size) return null
            val body = bytes.copyOfRange(5, 5 + len)
            val at = indexOf(body, name)
            val cut = if (at >= 0 && name.size >= 2) at + name.size / 2 else len / 2
            fun record(part: ByteArray) = byteArrayOf(0x16, bytes[1], bytes[2], (part.size shr 8).toByte(), part.size.toByte()) + part
            val first = record(body.copyOfRange(0, cut))
            val second = record(body.copyOfRange(cut, len)) + bytes.copyOfRange(5 + len, bytes.size)
            return first to second
        }

        private fun indexOf(hay: ByteArray, needle: ByteArray): Int {
            if (needle.isEmpty()) return -1
            outer@ for (i in 0..hay.size - needle.size) {
                for (j in needle.indices) if (hay[i + j] != needle[j]) continue@outer
                return i
            }
            return -1
        }
    }
}
