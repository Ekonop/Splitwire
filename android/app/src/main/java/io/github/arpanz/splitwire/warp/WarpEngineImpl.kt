package io.github.arpanz.splitwire.warp

import android.content.Context
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.VpnService
import android.os.Build
import android.os.SystemClock
import android.util.Log
import androidx.core.content.edit
import com.wireguard.android.backend.BackendException
import com.wireguard.android.backend.GoBackend
import com.wireguard.android.backend.Tunnel
import com.wireguard.config.Config
import com.wireguard.config.InetEndpoint
import com.wireguard.config.InetNetwork
import com.wireguard.config.Interface
import com.wireguard.config.Peer
import com.wireguard.crypto.Key
import com.wireguard.crypto.KeyPair
import io.github.arpanz.splitwire.Defaults
import java.io.IOException
import java.net.Inet6Address
import java.util.concurrent.atomic.AtomicReference
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException
import java.net.URL
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SNIHostName
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLPeerUnverifiedException
import javax.net.ssl.SSLSocket
import java.net.UnknownHostException
import java.time.OffsetDateTime
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import org.json.JSONObject

/**
 * Runs Cloudflare WARP itself: registers a device with Cloudflare's client API, then runs
 * WireGuard through wireguard-android's [GoBackend] (one per process, so this is a singleton).
 *
 * Locking: [register], [up] and [findEndpoint] run one at a time ([opLock]); [down] doesn't
 * wait for them: it raises [stopRequested], which makes a running [up]/[findEndpoint] give up
 * at its next check, and brings the tunnel down at once. The readers ([isUp],
 * [handshakeAgeSec], ...) never block.
 */
class WarpEngineImpl private constructor(context: Context) : WarpEngine {
    private val app = context.applicationContext
    private val prefs: SharedPreferences = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private val opLock = Any()
    /** Serialises GoBackend.setState between an operation and [down]. */
    private val stateLock = Any()
    @Volatile private var stopRequested = false
    /** True while a tunnel we reported as up is meant to be up (for [onTunnelDown]). */
    @Volatile private var reporting = false
    @Volatile private var onTunnelDown: (() -> Unit)? = null
    /** Peer key of the running tunnel, for its statistics. */
    @Volatile private var peerKey: Key? = null
    /** The reserved-bytes relay of the current tunnel, if any. */
    private val relay = AtomicReference<WarpRelay?>(null)
    /** Why the last [findEndpoint] stopped early (not "no handshake"); null if it didn't. */
    @Volatile private var searchError: String? = null
    /** elapsedRealtime of the last DOWN; the next UP waits for that VPN to be gone. */
    @Volatile private var lastDownAt = 0L

    @Volatile private var backend: GoBackend? = null
    private var backendError: String? = null

    private val tunnel = object : Tunnel {
        override fun getName() = TUNNEL_NAME
        override fun onStateChange(newState: Tunnel.State) {
            Log.i(TAG, "Tunnel state: $newState")
            if (newState == Tunnel.State.DOWN) lastDownAt = SystemClock.elapsedRealtime()
            // Only a tunnel we reported up going down on its own (VPN revoked, another VPN started).
            if (newState == Tunnel.State.DOWN && reporting) {
                reporting = false
                closeRelay()
                onTunnelDown?.let { runCatching(it).onFailure { e -> Log.w(TAG, "onTunnelDown failed", e) } }
            }
        }
    }

    // ---- Saved state ---------------------------------------------------------------------

    override fun isRegistered() = loadProfile() != null

    override fun savedEndpoint(): String? = prefs.getString(K_ENDPOINT, null)

    override fun setOnTunnelDown(listener: (() -> Unit)?) { onTunnelDown = listener }

    override fun lastSearchError(): String? = searchError

    private fun loadProfile(): WarpProfile? {
        val p = prefs
        return WarpProfile(
            deviceId = p.getString(K_ID, null) ?: return null,
            token = p.getString(K_TOKEN, null) ?: return null,
            privateKey = p.getString(K_PRIVATE_KEY, null) ?: return null,
            peerPublicKey = p.getString(K_PEER_KEY, null) ?: return null,
            v4 = p.getString(K_V4, null) ?: return null,
            v6 = p.getString(K_V6, null),
            apiEndpoint = p.getString(K_API_ENDPOINT, null),
            clientId = p.getString(K_CLIENT_ID, null),
            warpEnabled = if (p.contains(K_WARP_ENABLED)) p.getBoolean(K_WARP_ENABLED, true) else null,
        )
    }

    private fun saveProfile(profile: WarpProfile) = prefs.edit {
        putString(K_ID, profile.deviceId)
        putString(K_TOKEN, profile.token)
        putString(K_PRIVATE_KEY, profile.privateKey)
        putString(K_PEER_KEY, profile.peerPublicKey)
        putString(K_V4, profile.v4)
        putString(K_V6, profile.v6)
        putString(K_API_ENDPOINT, profile.apiEndpoint)
        putString(K_CLIENT_ID, profile.clientId)
        if (profile.warpEnabled != null) putBoolean(K_WARP_ENABLED, profile.warpEnabled) else remove(K_WARP_ENABLED)
    }

    private fun saveEndpoint(endpoint: String) = prefs.edit { putString(K_ENDPOINT, endpoint) }

    // ---- Registration ----------------------------------------------------------------------

    override fun register(): String? = synchronized(opLock) {
        try {
            val keys = KeyPair()
            val body = JSONObject()
                .put("key", keys.publicKey.toBase64())
                .put("install_id", "")
                .put("fcm_token", "")
                .put("tos", OffsetDateTime.now().truncatedTo(ChronoUnit.MILLIS).format(DateTimeFormatter.ISO_OFFSET_DATE_TIME))
                .put("model", "PC")
                .put("serial_number", "")
                .put("type", "Android")
                .put("locale", "en_US")
                .put("warp_enabled", true)
            val (code, text) = post("$API_BASE/reg", body.toString())
            if (code !in 200..299) {
                Log.w(TAG, "Registration HTTP $code: ${excerpt(text, 500)}")
                return "Cloudflare refused the registration (HTTP $code): ${excerpt(text, 160)}"
            }
            val profile = WarpProfile.parseRegistration(text, keys.privateKey.toBase64())
            saveProfile(profile)
            Log.i(TAG, "Registered $profile")
            null
        } catch (e: SocketTimeoutException) {
            Log.w(TAG, "Registration timed out", e)
            "Cloudflare's registration API didn't answer (blocked?)"
        } catch (e: UnknownHostException) {
            Log.w(TAG, "Registration DNS failed", e)
            "Couldn't look up ${URL(API_BASE).host} (no internet, or DNS blocked?)"
        } catch (e: IOException) {
            Log.w(TAG, "Registration failed", e)
            "Cloudflare's registration API didn't answer (blocked?): ${e.message ?: e.javaClass.simpleName}"
        } catch (e: IllegalArgumentException) {
            Log.w(TAG, "Registration answer not understood", e)
            e.message ?: "Unexpected answer from Cloudflare"
        } catch (e: Exception) {
            Log.e(TAG, "Registration failed", e)
            "Registration failed: ${e.message ?: e.javaClass.simpleName}"
        }
    }

    private val tls12 by lazy { SSLContext.getInstance("TLSv1.2").apply { init(null, null, null) }.socketFactory }

    /**
     * POSTs [body] to [url]; returns (HTTP code, body), throws IOException (the last attempt's).
     * Tries every address the API host resolves to, IPv4 first: some networks block one of
     * Cloudflare's ranges but not the other. The TCP connection goes to the address, while SNI
     * and the certificate check use the host name.
     */
    private fun post(url: String, body: String): Pair<Int, String> {
        val u = URL(url)
        val addrs = InetAddress.getAllByName(u.host).sortedBy { it is Inet6Address }
        var last: IOException? = null
        for (addr in addrs) {
            try {
                return exchange(u, addr, body)
            } catch (e: IOException) {
                Log.i(TAG, "API ${addr.hostAddress}: $e")
                last = e
            }
        }
        throw last ?: IOException("no address for ${u.host}")
    }

    private fun exchange(u: URL, addr: InetAddress, body: String): Pair<Int, String> {
        Socket().use { sock ->
            sock.connect(InetSocketAddress(addr, 443), CONNECT_TIMEOUT_MS)
            sock.soTimeout = READ_TIMEOUT_MS
            // TLS 1.2 only, as wgcf/warp-plus do: the API has been reported to refuse other clients' TLS 1.3 hellos.
            val tls = tls12.createSocket(sock, u.host, 443, true) as SSLSocket
            tls.sslParameters = tls.sslParameters.apply { serverNames = listOf(SNIHostName(u.host)) }
            tls.use {
                it.startHandshake()
                if (!HttpsURLConnection.getDefaultHostnameVerifier().verify(u.host, it.session)) {
                    throw SSLPeerUnverifiedException("certificate is not for ${u.host}")
                }
                val payload = body.toByteArray()
                val head = "POST ${u.file} HTTP/1.1\r\nHost: ${u.host}\r\nUser-Agent: $USER_AGENT\r\n" +
                    "CF-Client-Version: $CLIENT_VERSION\r\nContent-Type: application/json; charset=UTF-8\r\n" +
                    "Content-Length: ${payload.size}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n"
                it.outputStream.apply { write(head.toByteArray()); write(payload); flush() }
                return parseHttpResponse(it.inputStream.readBytes())
            }
        }
    }

    // ---- Tunnel ------------------------------------------------------------------------------

    override fun up(endpoint: String?, excludedApps: Set<String>, timeoutSec: Int): String? = synchronized(opLock) {
        stopRequested = false
        reporting = false
        val ep = endpoint ?: savedEndpoint() ?: Defaults.WARP_ENDPOINTS.first()
        val error = try {
            connectRetrying(ep, excludedApps, timeoutSec)
        } catch (e: Exception) {
            Log.e(TAG, "up($ep) failed", e)
            setDown()
            "WARP failed: ${e.message ?: e.javaClass.simpleName}"
        }
        if (error == null) {
            saveEndpoint(ep)
            reporting = true
        }
        error
    }

    override fun down() {
        stopRequested = true
        reporting = false
        try {
            setDown()
        } catch (e: Exception) {
            Log.e(TAG, "down failed", e)
        }
    }

    override fun isUp(): Boolean = try {
        backend?.getState(tunnel) == Tunnel.State.UP
    } catch (e: Exception) {
        false
    }

    override fun handshakeAgeSec(): Long? {
        val millis = lastHandshakeMillis() ?: return null
        return ((System.currentTimeMillis() - millis) / 1000).coerceAtLeast(0)
    }

    override fun findEndpoint(excludedApps: Set<String>, maxTries: Int, progress: (Int, String) -> Unit): String? =
        synchronized(opLock) {
            stopRequested = false
            reporting = false
            searchError = null
            try {
                if (loadProfile() == null) {
                    Log.w(TAG, "findEndpoint: not registered")
                    return null
                }
                for ((i, ep) in Defaults.WARP_ENDPOINTS.take(maxTries).withIndex()) {
                    if (stopRequested) break
                    runCatching { progress(i + 1, ep) }.onFailure { Log.w(TAG, "progress callback failed", it) }
                    val error = connectRetrying(ep, excludedApps, SEARCH_TRY_SEC)
                    if (error == null) {
                        Log.i(TAG, "WARP connected via $ep")
                        saveEndpoint(ep)
                        reporting = true
                        return ep
                    }
                    Log.i(TAG, "WARP endpoint $ep: $error")
                    // Only a missing handshake says something about this endpoint; anything else
                    // (consent gone, app backgrounded, WireGuard failing) would fail them all.
                    if (!error.startsWith(NO_HANDSHAKE) && error != CANCELLED) {
                        searchError = error
                        break
                    }
                }
            } catch (e: Exception) {
                Log.e(TAG, "findEndpoint failed", e)
            }
            setDown()
            null
        }

    /** [connect], once more if the tunnel closed under us: a race with the previous VPN, not a verdict on [endpoint]. */
    private fun connectRetrying(endpoint: String, excludedApps: Set<String>, timeoutSec: Int): String? {
        val error = connect(endpoint, excludedApps, timeoutSec)
        return if (error == TUNNEL_CLOSED && !stopRequested) connect(endpoint, excludedApps, timeoutSec) else error
    }

    /**
     * Brings the tunnel up on [endpoint] and waits up to [timeoutSec] for a handshake.
     * Null on success; otherwise an error, with the tunnel down. Call with [opLock] held.
     */
    private fun connect(endpoint: String, excludedApps: Set<String>, timeoutSec: Int): String? {
        val profile = loadProfile() ?: return "WARP isn't registered yet."
        val b = backend() ?: return backendError ?: "WireGuard isn't available."
        if (VpnService.prepare(app) != null) return "Android hasn't given Splitwire VPN permission."
        // A running tunnel goes down first, and its VpnService must be gone before the next UP:
        // GoBackend's VpnService.onDestroy would otherwise tear the new tunnel down.
        setDown()
        waitForOldVpn()

        // WireGuard reaches Cloudflare through the reserved-bytes relay when the profile has a client id.
        var wgEndpoint = endpoint
        var listenPort: Int? = null
        val reserved = WarpRelay.reservedBytes(profile.clientId)
        val config = try {
            if (reserved != null) {
                val ep = InetEndpoint.parse(endpoint)
                // The relay's sockets are bound first, so WireGuard's port can't collide with them.
                val r = WarpRelay(reserved, InetSocketAddress(InetAddress.getByName(ep.host), ep.port))
                relay.getAndSet(r)?.close()
                val wgPort = WarpRelay.freeUdpPort()
                if (!r.start(wgPort)) {
                    closeRelay()
                    return "Android wouldn't let Splitwire's WARP relay bypass the VPN."
                }
                wgEndpoint = "127.0.0.1:${r.port}"
                listenPort = wgPort
            } else {
                Log.w(TAG, "No usable client id in the profile: plain WireGuard (Cloudflare may not answer)")
            }
            buildConfig(profile, wgEndpoint, listenPort, installed(excludedApps))
        } catch (e: Exception) {
            closeRelay()
            Log.e(TAG, "Bad config for $endpoint", e)
            return "Bad WARP settings for $endpoint: ${e.message ?: e.javaClass.simpleName}"
        }

        Log.i(TAG, "Connecting to $endpoint")
        synchronized(stateLock) {
            if (stopRequested) { closeRelay(); return CANCELLED }
            try {
                b.setState(tunnel, Tunnel.State.UP, config)
            } catch (e: Exception) {
                Log.w(TAG, "setState(UP) failed", e)
                closeRelay()
                return describe(e)
            }
        }
        peerKey = config.peers.first().publicKey

        val deadline = SystemClock.elapsedRealtime() + timeoutSec * 1000L
        while (true) {
            if (stopRequested) { setDown(); return CANCELLED }
            if (!isUp()) { closeRelay(); return TUNNEL_CLOSED }
            val stats = try { b.getStatistics(tunnel).peer(config.peers.first().publicKey) } catch (e: Exception) { null }
            if (stats != null && (stats.latestHandshakeEpochMillis() > 0 || stats.rxBytes() > 0)) {
                Log.i(TAG, "Handshake with $endpoint (rx ${stats.rxBytes()} B)")
                return null
            }
            if (SystemClock.elapsedRealtime() >= deadline) break
            Thread.sleep(POLL_MS)
        }
        setDown()
        return "No WireGuard handshake with $endpoint in $timeoutSec s (blocked by address?)"
    }

    private fun buildConfig(profile: WarpProfile, endpoint: String, listenPort: Int?, excludedApps: Collection<String>): Config {
        val iface = Interface.Builder()
            .apply { if (listenPort != null) setListenPort(listenPort) }
            .setKeyPair(KeyPair(Key.fromBase64(profile.privateKey)))
            .addAddresses(profile.addresses().map { InetNetwork.parse(it) })
            .addDnsServers(WarpProfile.DNS.map { InetAddress.getByName(it) }) // IP literals: no lookup
            .setMtu(WarpProfile.MTU)
            .excludeApplications(excludedApps)
            .build()
        val peer = Peer.Builder()
            .setPublicKey(Key.fromBase64(profile.peerPublicKey))
            .addAllowedIps(WarpProfile.ALLOWED_IPS.map { InetNetwork.parse(it) })
            .setEndpoint(InetEndpoint.parse(endpoint))
            .setPersistentKeepalive(WarpProfile.KEEPALIVE)
            .build()
        return Config.Builder().setInterface(iface).addPeer(peer).build()
    }

    /** Never this app (its checks go through WARP). Android refuses to start the VPN if an excluded package isn't installed or visible to us. */
    private fun installed(packages: Set<String>): List<String> = (packages - app.packageName).filter { pkg ->
        try {
            if (Build.VERSION.SDK_INT >= 33) app.packageManager.getPackageInfo(pkg, PackageManager.PackageInfoFlags.of(0))
            else @Suppress("DEPRECATION") app.packageManager.getPackageInfo(pkg, 0)
            true
        } catch (e: PackageManager.NameNotFoundException) {
            Log.w(TAG, "Not excluding $pkg: not installed or not visible")
            false
        }
    }

    private fun setDown() {
        setTunnelDown()
        closeRelay()
    }

    private fun closeRelay() {
        relay.getAndSet(null)?.close()
    }

    private fun setTunnelDown() {
        val b = backend ?: return
        synchronized(stateLock) {
            if (b.getState(tunnel) != Tunnel.State.UP) return
            try {
                b.setState(tunnel, Tunnel.State.DOWN, null)
            } catch (e: Exception) {
                Log.w(TAG, "setState(DOWN) failed", e)
            }
            lastDownAt = SystemClock.elapsedRealtime()
            peerKey = null
        }
    }

    /** After a recent DOWN, waits (≤ 3 s) for the old VPN network to disappear, then a little more. */
    private fun waitForOldVpn() {
        if (lastDownAt == 0L || SystemClock.elapsedRealtime() - lastDownAt > SETTLE_WINDOW_MS) return
        val cm = app.getSystemService(ConnectivityManager::class.java)
        val deadline = SystemClock.elapsedRealtime() + 3000
        while (!stopRequested && SystemClock.elapsedRealtime() < deadline) {
            val caps = try {
                cm?.activeNetwork?.let { cm.getNetworkCapabilities(it) }
            } catch (e: SecurityException) { // no ACCESS_NETWORK_STATE: just wait the full time
                Log.w(TAG, "can't read the active network", e)
                Thread.sleep((deadline - SystemClock.elapsedRealtime()).coerceAtLeast(0))
                break
            }
            if (caps?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) != true) break
            Thread.sleep(100)
        }
        Thread.sleep(300)
    }

    private fun lastHandshakeMillis(): Long? {
        val b = backend ?: return null
        val key = peerKey ?: return null
        return try {
            if (b.getState(tunnel) != Tunnel.State.UP) return null
            b.getStatistics(tunnel).peer(key)?.latestHandshakeEpochMillis()?.takeIf { it > 0 }
        } catch (e: Exception) {
            null
        }
    }

    /** The process-wide GoBackend; null (with [backendError]) if its native library won't load. Call with [opLock] held. */
    private fun backend(): GoBackend? {
        backend?.let { return it }
        return try {
            GoBackend(app).also { backend = it }
        } catch (t: Throwable) { // UnsatisfiedLinkError is an Error
            Log.e(TAG, "GoBackend failed to load", t)
            backendError = "WireGuard failed to load: ${t.message ?: t.javaClass.simpleName}"
            null
        }
    }

    private fun describe(e: Exception): String = when (e) {
        is BackendException -> when (e.reason) {
            BackendException.Reason.VPN_NOT_AUTHORIZED -> "Android hasn't given Splitwire VPN permission."
            BackendException.Reason.UNABLE_TO_START_VPN -> "Android didn't start WARP's VPN service."
            BackendException.Reason.TUN_CREATION_ERROR ->
                "Android refused to create the VPN (another app set as always-on VPN?)."
            BackendException.Reason.GO_ACTIVATION_ERROR_CODE ->
                "WireGuard failed to start (code ${e.format.firstOrNull()})."
            BackendException.Reason.DNS_RESOLUTION_FAILURE -> "Couldn't resolve ${e.format.firstOrNull()}."
            else -> "WireGuard error: ${e.reason}"
        }
        else -> "WARP failed to start: ${e.message ?: e.javaClass.simpleName}"
    }

    private fun excerpt(text: String, max: Int) =
        text.replace(Regex("\\s+"), " ").trim().let { if (it.length > max) it.take(max) + "…" else it }.ifEmpty { "(empty)" }

    companion object {
        private const val TAG = "Splitwire/WARP"
        private const val TUNNEL_NAME = "warp"

        /** Cloudflare client API (as used by warp-plus); the path's build is accepted independently of CF-Client-Version. */
        const val API_VERSION = "v0a4005"
        const val API_BASE = "https://api.cloudflareclient.com/$API_VERSION"
        const val CLIENT_VERSION = "a-6.30-3596"
        const val USER_AGENT = "okhttp/3.12.1"
        private const val CONNECT_TIMEOUT_MS = 5_000
        private const val READ_TIMEOUT_MS = 15_000

        private const val POLL_MS = 500L
        /** Per-candidate wait in [findEndpoint]: an open endpoint answers in < 1 s; 8 s covers a retried initiation (every 5 s). */
        private const val SEARCH_TRY_SEC = 8
        private const val SETTLE_WINDOW_MS = 5_000L

        private const val CANCELLED = "Stopped."
        private const val NO_HANDSHAKE = "No WireGuard handshake"
        private const val TUNNEL_CLOSED = "WARP's tunnel closed while connecting (another VPN took over?)"

        private const val PREFS = "warp"
        private const val K_ID = "id"
        private const val K_TOKEN = "token"
        private const val K_PRIVATE_KEY = "private_key"
        private const val K_PEER_KEY = "peer_public_key"
        private const val K_V4 = "v4"
        private const val K_V6 = "v6"
        private const val K_API_ENDPOINT = "api_endpoint"
        private const val K_CLIENT_ID = "client_id"
        private const val K_WARP_ENABLED = "warp_enabled"
        private const val K_ENDPOINT = "endpoint"

        @Volatile private var instance: WarpEngineImpl? = null

        fun get(context: Context): WarpEngineImpl =
            instance ?: synchronized(this) { instance ?: WarpEngineImpl(context).also { instance = it } }
    }
}
