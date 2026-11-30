package io.github.arpanz.splitwire.warp

import android.net.VpnService
import android.util.Log
import java.io.Closeable
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.InetSocketAddress
import java.nio.ByteBuffer
import java.nio.channels.ClosedChannelException
import java.nio.channels.DatagramChannel

/**
 * Cloudflare's WARP servers only answer WireGuard packets whose 3 "reserved" header bytes
 * (bytes 1..3, after the type byte) hold the device's client_id, and they set those bytes in
 * their replies too. Stock WireGuard sends zeros and drops replies whose header isn't plain.
 *
 * So WireGuard talks to this relay on 127.0.0.1:[port] instead of the endpoint. Outgoing
 * packets get the client id written into bytes 1..3 (WireGuard computed MAC1 over zeros, which
 * is what the server checks, as with the official client); incoming packets get those bytes
 * zeroed. Only WireGuard's own port (given to [start]) is served. The outbound socket is protected from
 * the VPN and unconnected, so it follows the default network across Wi-Fi/mobile handovers.
 */
class WarpRelay(
    private val reserved: ByteArray,
    private val target: InetSocketAddress,
) : Closeable {
    private val local = DatagramChannel.open().bind(InetSocketAddress(LOOPBACK, 0))
    private val remote = DatagramChannel.open().bind(null)
    @Volatile private var wgPort = 0
    private lateinit var wg: InetSocketAddress

    /** The relay's port on 127.0.0.1: WireGuard's endpoint. */
    val port: Int = (local.localAddress as InetSocketAddress).port

    init {
        require(reserved.size == 3) { "client id must be 3 bytes" }
    }

    /**
     * Protects the outbound socket from the VPN (this app owns it, so any VpnService instance
     * may) and starts relaying. False if Android refused to protect the socket: then the
     * packets would loop into the tunnel itself.
     */
    fun start(wgPort: Int): Boolean {
        this.wgPort = wgPort
        wg = InetSocketAddress(LOOPBACK, wgPort)
        if (!Protector().protect(remote.socket())) {
            Log.e(TAG, "relay: could not protect the outbound socket")
            return false
        }
        thread("warp-relay-up") { up() }
        thread("warp-relay-down") { down() }
        Log.i(TAG, "relay: 127.0.0.1:$port <-> $target (WireGuard on $wgPort)")
        return true
    }

    override fun close() {
        try { local.close() } catch (_: Exception) { }
        try { remote.close() } catch (_: Exception) { }
    }

    private fun up() {
        val buf = ByteBuffer.allocateDirect(BUF)
        var first = true
        loop {
            buf.clear()
            val src = local.receive(buf) as? InetSocketAddress ?: return@loop
            if (src.port != wgPort || !src.address.isLoopbackAddress) return@loop
            buf.flip()
            if (buf.remaining() >= 4) { buf.put(1, reserved[0]); buf.put(2, reserved[1]); buf.put(3, reserved[2]) }
            if (first) { first = false; Log.i(TAG, "relay: first packet out (${buf.remaining()} B, type ${buf.get(0)})") }
            remote.send(buf, target)
        }
    }

    private fun down() {
        val buf = ByteBuffer.allocateDirect(BUF)
        var first = true
        loop {
            buf.clear()
            val src = remote.receive(buf) as? InetSocketAddress ?: return@loop
            if (src != target) return@loop
            buf.flip()
            if (buf.remaining() >= 4) { buf.put(1, 0); buf.put(2, 0); buf.put(3, 0) }
            if (first) { first = false; Log.i(TAG, "relay: first packet in (${buf.remaining()} B, type ${buf.get(0)})") }
            local.send(buf, wg)
        }
    }

    /** Runs [body] until the channels close; other errors (a send while offline) are skipped. */
    private inline fun loop(body: () -> Unit) {
        while (true) {
            try {
                body()
            } catch (_: ClosedChannelException) {
                return // includes AsynchronousCloseException: close() was called
            } catch (e: Exception) {
                if (!local.isOpen || !remote.isOpen) return
                Log.d(TAG, "relay: $e")
                Thread.sleep(50)
            }
        }
    }

    private fun thread(name: String, body: () -> Unit) =
        Thread(body, name).apply { isDaemon = true }.start()

    /** Never started: only for [VpnService.protect], which checks the calling app, not the instance. */
    private class Protector : VpnService()

    companion object {
        private const val TAG = "Splitwire/WARP"
        private const val BUF = 65_536
        /** 127.0.0.1. Not InetAddress.getLoopbackAddress(): on Android that is ::1. */
        private val LOOPBACK: InetAddress = InetAddress.getByAddress(byteArrayOf(127, 0, 0, 1))

        /** The 3 reserved bytes from the registration's base64 client_id, or null if it isn't one. */
        fun reservedBytes(clientId: String?): ByteArray? = try {
            clientId?.let { java.util.Base64.getDecoder().decode(it) }?.takeIf { it.size == 3 }
        } catch (_: IllegalArgumentException) {
            null
        }

        /** A UDP port that is free right now, for WireGuard to listen on. */
        fun freeUdpPort(): Int = DatagramSocket(0).use { it.localPort }
    }
}
