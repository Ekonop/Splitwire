package io.github.arpanz.splitwire.warp

import android.content.Context
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.VpnService
import android.net.NetworkRequest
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
import io.github.arpanz.splitwire.WarpActivity
import io.github.arpanz.splitwire.WarpIssue
import java.io.IOException
import java.net.Inet6Address
import java.util.concurrent.atomic.AtomicReference
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException
import java.net.URL
import javax.net.ssl.SSLContext
import java.net.UnknownHostException
import java.time.OffsetDateTime
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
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
    /** Logs the phone's networks while the tunnel is up, and tells which one WARP rides. */
    private val netPath = NetPath(app)
    /** The reserved-bytes relay of the current tunnel, if any. */
    private val relay = AtomicReference<WarpRelay?>(null)
    /** Why the last [findEndpoint] stopped early (not "no handshake"); null if it didn't. */
    @Volatile private var searchError: UpError? = null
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
                netPath.stop()
                closeRelay()
                onTunnelDown?.let { runCatching(it).onFailure { e -> Log.w(TAG, "onTunnelDown failed", e) } }
            }
        }
    }

    // ---- Saved state ---------------------------------------------------------------------

    override fun isRegistered() = loadProfile() != null

    override fun savedEndpoint(): String? = prefs.getString(K_ENDPOINT, null)

    override fun setOnTunnelDown(listener: (() -> Unit)?) { onTunnelDown = listener }

    override fun lastSearchError(): UpError? = searchError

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

    override fun register(overMobileData: Boolean): RegisterResult = synchronized(opLock) {
        if (overMobileData) registerOverMobileData() else registerOn(null)
    }

    /** Registers with every socket (and DNS lookup) on [net], or the default network if null. */
    private fun registerOn(net: Network?): RegisterResult {
        return try {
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
            val (code, text) = post("$API_BASE/reg", body.toString(), net)
            if (code !in 200..299) {
                Log.w(TAG, "Registration HTTP $code: ${excerpt(text, 500)}")
                return RegisterResult.Failed(WarpIssue.CloudflareRefused(code), "HTTP $code: ${excerpt(text, 160)}")
            }
            val profile = WarpProfile.parseRegistration(text, keys.privateKey.toBase64())
            saveProfile(profile)
            Log.i(TAG, "Registered $profile")
            RegisterResult.Ok
        } catch (e: Exception) {
            registerFailure(e).also { Log.w(TAG, "Registration failed: ${it.issue}: ${it.detail}", e) }
        }
    }

    private val tls12 by lazy { SSLContext.getInstance("TLSv1.2").apply { init(null, null, null) } }

    /**
     * POSTs [body] to [url]; returns (HTTP code, body), throws IOException (the last attempt's).
     *
     * The ways a network blocks the API, and what this does about each:
     * - one of Cloudflare's address ranges blocked: tries every address the host resolves to;
     * - all of them blocked, or DNS blocked or faked: also tries [API_FALLBACK] addresses, other
     *   Cloudflare addresses that serve the API too (checked 2026-12-01);
     * - the name blocked (a reset after the TLS hello): sends the hello split in two
     *   ([TlsConn]), and only then tries a plain hello, on the resolved addresses. Split comes
     *   first because a plain hello that gets reset can make the filter block that server for
     *   a while.
     * The certificate is checked against the host name whatever the address, so a wrong
     * address can't pretend to be Cloudflare.
     */
    private fun post(url: String, body: String, net: Network?): Pair<Int, String> {
        val u = URL(url)
        val resolved = try {
            (net?.getAllByName(u.host) ?: InetAddress.getAllByName(u.host)).sortedBy { it is Inet6Address }
        } catch (e: UnknownHostException) {
            Log.i(TAG, "API DNS failed: $e; trying known addresses")
            emptyList()
        }
        val fallback = API_FALLBACK.map { InetAddress.getByName(it) }.filter { it !in resolved }
        val start = SystemClock.elapsedRealtime()
        val deadline = start + REGISTER_BUDGET_MS
        // The split pass gets part of the budget, so the plain pass always gets a turn (some
        // middleboxes might drop a fragmented hello and pass a whole one).
        val splitDeadline = start + SPLIT_BUDGET_MS
        var last: IOException? = null
        var refused: Pair<Int, String>? = null
        var timeoutsInARow = 0
        for ((addr, split) in (resolved + fallback).map { it to true } + resolved.map { it to false }) {
            val now = SystemClock.elapsedRealtime()
            if (now > deadline) break
            if (split && (now > splitDeadline || timeoutsInARow >= 3)) continue
            val how = if (split) " (split hello)" else ""
            try {
                val answer = exchange(u, addr, body, split, net, deadline)
                timeoutsInARow = 0
                // An edge address may answer for itself (403, 421, 5xx) without reaching the API.
                if (answer.first == 403 || answer.first == 421 || answer.first == 429 || answer.first >= 500) {
                    Log.i(TAG, "API ${addr.hostAddress}$how: HTTP ${answer.first}")
                    refused = answer
                    continue
                }
                Log.i(TAG, "API answered via ${addr.hostAddress}$how")
                return answer
            } catch (e: IOException) {
                Log.i(TAG, "API ${addr.hostAddress}$how: $e")
                if (e is SocketTimeoutException) timeoutsInARow++ else timeoutsInARow = 0
                last = e
            }
        }
        refused?.let { return it }
        if (resolved.isEmpty() && last != null) throw UnknownHostException(u.host)
        throw last ?: IOException("no address for ${u.host}")
    }

    private fun exchange(u: URL, addr: InetAddress, body: String, split: Boolean, net: Network?, deadline: Long): Pair<Int, String> {
        /** [ms], but not past the deadline (at least 1 s, so an attempt can still start). */
        fun upTo(ms: Int) = minOf(ms.toLong(), deadline - SystemClock.elapsedRealtime()).coerceAtLeast(1_000L).toInt()
        Socket().use { sock ->
            net?.bindSocket(sock)
            sock.connect(InetSocketAddress(addr, 443), upTo(CONNECT_TIMEOUT_MS))
            sock.soTimeout = upTo(HANDSHAKE_TIMEOUT_MS)
            val tls = TlsConn(sock, u.host, tls12, split)
            tls.handshake()
            sock.soTimeout = upTo(READ_TIMEOUT_MS)
            val payload = body.toByteArray()
            val head = "POST ${u.file} HTTP/1.1\r\nHost: ${u.host}\r\nUser-Agent: $USER_AGENT\r\n" +
                "CF-Client-Version: $CLIENT_VERSION\r\nContent-Type: application/json; charset=UTF-8\r\n" +
                "Content-Length: ${payload.size}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n"
            tls.write(head.toByteArray() + payload)
            return tls.use { parseHttpResponse(it.readAll()) }
        }
    }

    /**
     * Registers over the phone's mobile data network, even while Wi-Fi is connected, and
     * releases that network afterwards. Like [registerOn].
     */
    private fun registerOverMobileData(): RegisterResult {
        val noMobileData = RegisterResult.Failed(WarpIssue.MobileDataOff, "no mobile data network")
        val cm = app.getSystemService(ConnectivityManager::class.java) ?: return noMobileData
        val request = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_CELLULAR)
            .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .build()
        val found = CompletableFuture<Network?>()
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) { found.complete(network) }
            override fun onUnavailable() { found.complete(null) }
        }
        return try {
            cm.requestNetwork(request, callback, MOBILE_DATA_WAIT_MS)
            val network = try {
                found.get(MOBILE_DATA_WAIT_MS + 2_000L, TimeUnit.MILLISECONDS)
            } catch (e: TimeoutException) {
                null
            }
            if (network == null) {
                Log.i(TAG, "Mobile data not available")
                noMobileData
            } else {
                Log.i(TAG, "Registering over mobile data")
                registerOn(network)
            }
        } catch (e: InterruptedException) {
            Thread.currentThread().interrupt()
            noMobileData
        } catch (e: Exception) {
            Log.w(TAG, "Couldn't use mobile data", e)
            noMobileData
        } finally {
            runCatching { cm.unregisterNetworkCallback(callback) }
        }
    }

    // ---- Tunnel ------------------------------------------------------------------------------

    override fun up(endpoint: String?, excludedApps: Set<String>, timeoutSec: Int): UpError? = synchronized(opLock) {
        stopRequested = false
        reporting = false
        val ep = endpoint ?: savedEndpoint() ?: Defaults.WARP_ENDPOINTS.first()
        val error = try {
            connectRetrying(ep, excludedApps, timeoutSec)
        } catch (e: Exception) {
            Log.e(TAG, "up($ep) failed", e)
            setDown()
            UpError(UpError.Kind.INTERNAL, "WARP failed: ${e.message ?: e.javaClass.simpleName}")
        }
        if (error == null) {
            saveEndpoint(ep)
            reporting = true
            netPath.start()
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

    override fun probeEndpoints(endpoints: List<String>): List<ProbeResult>? = synchronized(opLock) {
        stopRequested = false
        reporting = false
        probeLocked(endpoints)
    }

    /** Tunnel down, then [EndpointProbe]. Call with [opLock] held. */
    private fun probeLocked(endpoints: List<String>): List<ProbeResult>? {
        val profile = loadProfile() ?: return null
        return try {
            setDown()
            waitForOldVpn()
            if (stopRequested) return null
            val probe = EndpointProbe(
                Key.fromBase64(profile.privateKey).bytes,
                Key.fromBase64(profile.peerPublicKey).bytes,
                WarpRelay.reservedBytes(profile.clientId),
            )
            probe.run(endpoints) { stopRequested }.takeUnless { stopRequested }
        } catch (e: Exception) {
            Log.e(TAG, "probe failed", e)
            null
        }
    }

    override fun networkPath(endpoint: String): NetPathInfo? {
        val target = EndpointProbe.parse(endpoint) ?: return null
        val path = netPath.current(target)
        // The route can look fine while sends still fail (e.g. a network with no IPv4 behind it).
        val recent = relay.get()?.lastSendError?.takeIf { SystemClock.elapsedRealtime() - it.first < 10_000 }
        return if (recent != null && path.error == null) path.copy(error = recent.second) else path
    }

    override fun findEndpoint(excludedApps: Set<String>, maxTries: Int, progress: (WarpActivity) -> Unit): String? =
        synchronized(opLock) {
            stopRequested = false
            reporting = false
            searchError = null
            fun say(step: WarpActivity) = runCatching { progress(step) }.onFailure { Log.w(TAG, "progress callback failed", it) }
            /** Connected (true), no handshake there (false), or an error that would fail every endpoint (null). */
            fun attempt(ep: String): Boolean? {
                val error = connectRetrying(ep, excludedApps, SEARCH_TRY_SEC)
                if (error == null) {
                    Log.i(TAG, "WARP connected via $ep")
                    saveEndpoint(ep)
                    reporting = true
                    netPath.start()
                    return true
                }
                Log.i(TAG, "WARP endpoint $ep: $error")
                // Only a missing handshake says something about this endpoint; anything else
                // (consent gone, app backgrounded, WireGuard failing) would fail them all.
                if (error.kind != UpError.Kind.NO_REPLY && error.kind != UpError.Kind.STOPPED) {
                    searchError = error
                    return null
                }
                return false
            }
            try {
                if (loadProfile() == null) {
                    Log.w(TAG, "findEndpoint: not registered")
                    return null
                }
                // First a quick ping of many endpoints at once; then a tunnel through the fastest few.
                say(WarpActivity.Testing(Defaults.PROBE_ENDPOINTS.size))
                val answered = probeLocked(Defaults.PROBE_ENDPOINTS).orEmpty()
                    .filter { it.rttMs != null }.sortedBy { it.rttMs }.map { it.endpoint }.take(MAX_PROBED_TRIES)
                // Then the slow way, one by one, for whatever the ping didn't settle.
                val rest = Defaults.WARP_ENDPOINTS.take(maxTries).filter { it !in answered }
                val steps = answered + rest
                for ((i, ep) in steps.withIndex()) {
                    if (stopRequested) break
                    Log.i(TAG, "search: ${if (ep in answered) "connecting through" else "trying"} $ep (${i + 1} of ${steps.size})")
                    say(WarpActivity.Trying(i + 1, steps.size, SEARCH_TRY_SEC))
                    when (attempt(ep)) {
                        true -> return ep
                        null -> break
                        false -> {}
                    }
                }
            } catch (e: Exception) {
                Log.e(TAG, "findEndpoint failed", e)
            }
            setDown()
            null
        }

    /** [connect], once more if the tunnel closed under us: a race with the previous VPN, not a verdict on [endpoint]. */
    private fun connectRetrying(endpoint: String, excludedApps: Set<String>, timeoutSec: Int): UpError? {
        val error = connect(endpoint, excludedApps, timeoutSec)
        return if (error?.kind == UpError.Kind.TUNNEL_CLOSED && !stopRequested) connect(endpoint, excludedApps, timeoutSec) else error
    }

    /**
     * Brings the tunnel up on [endpoint] and waits up to [timeoutSec] for a handshake.
     * Null on success; otherwise an error, with the tunnel down. Call with [opLock] held.
     */
    private fun connect(endpoint: String, excludedApps: Set<String>, timeoutSec: Int): UpError? {
        val profile = loadProfile() ?: return UpError(UpError.Kind.NOT_SET_UP, "WARP isn't registered yet.")
        val b = backend() ?: return UpError(UpError.Kind.INTERNAL, backendError ?: "WireGuard isn't available.")
        if (VpnService.prepare(app) != null) return UpError(UpError.Kind.NO_PERMISSION, "Android hasn't given Splitwire VPN permission.")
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
                    return UpError(UpError.Kind.OTHER_VPN, "Android wouldn't let Splitwire's WARP relay bypass the VPN.")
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
            return UpError(UpError.Kind.INTERNAL, "Bad WARP settings for $endpoint: ${e.message ?: e.javaClass.simpleName}")
        }

        Log.i(TAG, "Connecting to $endpoint")
        synchronized(stateLock) {
            if (stopRequested) { closeRelay(); return UpError(UpError.Kind.STOPPED, CANCELLED) }
            try {
                b.setState(tunnel, Tunnel.State.UP, config)
            } catch (e: Exception) {
                Log.w(TAG, "setState(UP) failed", e)
                closeRelay()
                return startFailure(e)
            }
        }
        peerKey = config.peers.first().publicKey

        val deadline = SystemClock.elapsedRealtime() + timeoutSec * 1000L
        while (true) {
            if (stopRequested) { setDown(); return UpError(UpError.Kind.STOPPED, CANCELLED) }
            if (!isUp()) { closeRelay(); return UpError(UpError.Kind.TUNNEL_CLOSED, TUNNEL_CLOSED) }
            val stats = try { b.getStatistics(tunnel).peer(config.peers.first().publicKey) } catch (e: Exception) { null }
            if (stats != null && (stats.latestHandshakeEpochMillis() > 0 || stats.rxBytes() > 0)) {
                Log.i(TAG, "Handshake with $endpoint (rx ${stats.rxBytes()} B)")
                return null
            }
            if (SystemClock.elapsedRealtime() >= deadline) break
            Thread.sleep(POLL_MS)
        }
        setDown()
        return UpError(UpError.Kind.NO_REPLY, "$NO_HANDSHAKE with $endpoint in $timeoutSec s (blocked by address?)")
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
        netPath.stop()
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
        private const val HANDSHAKE_TIMEOUT_MS = 8_000
        private const val READ_TIMEOUT_MS = 15_000
        /** All registration attempts together stop starting new ones after this. */
        private const val REGISTER_BUDGET_MS = 75_000L
        /** Split-hello attempts stop after this, leaving the rest for plain ones. */
        private const val SPLIT_BUDGET_MS = 40_000L
        private const val MOBILE_DATA_WAIT_MS = 10_000

        /**
         * Other Cloudflare addresses that also serve the client API, after the ones DNS gives.
         * The first two are what api.cloudflareclient.com resolved to on 2026-12-01; the rest
         * are shared Cloudflare ranges (WARP's own 188.114.96.0/22 among them) that a network
         * can't block without breaking a large part of the web.
         */
        private val API_FALLBACK = listOf(
            "162.159.143.174", "172.66.3.170",
            "188.114.96.3", "188.114.97.3", "188.114.98.3", "188.114.99.3",
            "172.66.0.1", "162.159.140.1",
        )

        private const val POLL_MS = 500L
        /** Per-candidate wait in [findEndpoint]: an open endpoint answers in < 1 s; 8 s covers a retried initiation (every 5 s). */
        private const val SEARCH_TRY_SEC = Defaults.SEARCH_TRY_SEC
        /** Endpoints that answered the ping, tried by tunnel before falling back to the slow search. */
        private const val MAX_PROBED_TRIES = 4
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

/**
 * A failed setup, by exception type: timeouts and resets mean this network blocks Cloudflare's
 * setup; a failed DNS lookup means no internet. Anything else is an internal error, including
 * an answer that isn't Cloudflare's JSON (IllegalArgumentException): it only comes after TLS to
 * Cloudflare's API checked out, so a Wi-Fi sign-in or block page can't cause it (that fails TLS,
 * an IOException). [RegisterResult.Failed.detail] is the raw text (log and technical details).
 */
internal fun registerFailure(e: Exception): RegisterResult.Failed {
    val raw = e.message ?: e.javaClass.simpleName
    return when (e) {
        is SocketTimeoutException -> RegisterResult.Failed(WarpIssue.SetupBlocked, "timed out: $raw")
        is UnknownHostException -> RegisterResult.Failed(WarpIssue.NoInternet, "DNS lookup failed: $raw")
        is IOException -> RegisterResult.Failed(WarpIssue.SetupBlocked, "${e.javaClass.simpleName}: $raw")
        else -> RegisterResult.Failed(WarpIssue.Internal("${e.javaClass.simpleName}: $raw"), "${e.javaClass.simpleName}: $raw")
    }
}

/**
 * Why bringing WireGuard's tunnel up threw, as an [UpError]. Android refuses to start the VPN
 * service while the app isn't on screen (BackgroundServiceStartNotAllowedException, an
 * IllegalStateException, or GoBackend's UNABLE_TO_START_VPN): that is [UpError.Kind.BACKGROUND],
 * not an internal error, since it works again with Splitwire open.
 */
internal fun startFailure(e: Exception): UpError = when (e) {
    is BackendException -> when (e.reason) {
        BackendException.Reason.VPN_NOT_AUTHORIZED ->
            UpError(UpError.Kind.NO_PERMISSION, "Android hasn't given Splitwire VPN permission.")
        BackendException.Reason.UNABLE_TO_START_VPN -> UpError(UpError.Kind.BACKGROUND, "Android didn't start WARP's VPN service.")
        BackendException.Reason.TUN_CREATION_ERROR ->
            UpError(UpError.Kind.OTHER_VPN, "Android refused to create the VPN (another app set as always-on VPN?).")
        BackendException.Reason.GO_ACTIVATION_ERROR_CODE ->
            UpError(UpError.Kind.INTERNAL, "WireGuard failed to start (code ${e.format.firstOrNull()}).")
        BackendException.Reason.DNS_RESOLUTION_FAILURE ->
            UpError(UpError.Kind.INTERNAL, "Couldn't resolve ${e.format.firstOrNull()}.")
        else -> UpError(UpError.Kind.INTERNAL, "WireGuard error: ${e.reason}")
    }
    is IllegalStateException ->
        UpError(UpError.Kind.BACKGROUND, "Android didn't start WARP's VPN service: ${e.message ?: e.javaClass.simpleName}")
    else -> UpError(UpError.Kind.INTERNAL, "WARP failed to start: ${e.message ?: e.javaClass.simpleName}")
}
