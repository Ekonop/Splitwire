package io.github.arpanz.splitwire

import android.content.Context
import android.net.VpnService
import android.util.Log
import io.github.arpanz.splitwire.check.parseHosts
import io.github.arpanz.splitwire.check.probeAll
import io.github.arpanz.splitwire.vpn.ToggleTile
import io.github.arpanz.splitwire.update.Updates
import io.github.arpanz.splitwire.warp.NetPathInfo
import io.github.arpanz.splitwire.warp.PathKind
import io.github.arpanz.splitwire.warp.WarpEngine
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

private const val TAG = "Splitwire"
private const val UPDATE_EVERY_MS = 24 * 60 * 60 * 1000L
private const val UPDATE_RETRY_MS = 60 * 60 * 1000L

/** Settings, in SharedPreferences "splitwire". */
internal class Prefs(context: Context) {
    private val p = context.applicationContext.getSharedPreferences("splitwire", Context.MODE_PRIVATE)

    var sites: List<String>
        get() = p.getString("sites", null)?.split('\n')?.filter { it.isNotEmpty() }?.ifEmpty { null } ?: Defaults.SITES
        set(v) = p.edit().putString("sites", v.joinToString("\n")).apply()
    var excludedApps: Set<String>
        get() = p.getStringSet("excludedApps", null)?.toSet() ?: emptySet()
        set(v) = p.edit().putStringSet("excludedApps", v).apply()
    var wantOn: Boolean
        get() = p.getBoolean("wantOn", false)
        set(v) = p.edit().putBoolean("wantOn", v).apply()
    var warpTermsAccepted: Boolean
        get() = p.getBoolean("warpTermsAccepted", false)
        set(v) = p.edit().putBoolean("warpTermsAccepted", v).apply()
    var updateChecks: Boolean
        get() = p.getBoolean("updateChecks", true)
        set(v) = p.edit().putBoolean("updateChecks", v).apply()
    /** System.currentTimeMillis() of the last update check that reached GitHub / of the last try. */
    var updateCheckedAt: Long
        get() = p.getLong("updateCheckedAt", 0L)
        set(v) = p.edit().putLong("updateCheckedAt", v).apply()
    var updateTriedAt: Long
        get() = p.getLong("updateTriedAt", 0L)
        set(v) = p.edit().putLong("updateTriedAt", v).apply()
    /** The latest release GitHub reported ("0.2.0" and its APK link), kept between checks. */
    var latestVersion: String?
        get() = p.getString("latestVersion", null)
        set(v) = p.edit().putString("latestVersion", v).apply()
    var latestUrl: String?
        get() = p.getString("latestUrl", null)
        set(v) = p.edit().putString("latestUrl", v).apply()
    /** The release whose banner the user closed. */
    var dismissedVersion: String?
        get() = p.getString("dismissedVersion", null)
        set(v) = p.edit().putString("dismissedVersion", v).apply()
}

/**
 * Implementation of [SplitwireApi]. Like the macOS controller, commands don't remember what
 * the user tapped: they record what is wanted ([Prefs.wantOn]) and queue a job that brings
 * WARP to that state ("reconcile"), so fast toggling always settles correctly. Jobs run one at
 * a time, in order ([work]).
 */
internal class Controller(private val context: Context) : SplitwireApi {
    private val prefs = Prefs(context)
    private val _state = MutableStateFlow(
        UiState(
            sites = prefs.sites, excludedApps = prefs.excludedApps, warp = WarpState(termsAccepted = prefs.warpTermsAccepted),
            updateChecks = prefs.updateChecks,
        )
    )
    override val state: StateFlow<UiState> = _state

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val work = Mutex()
    private val pending = AtomicInteger()

    // Touched only inside jobs (under [work]).
    @Volatile private var warpEngine: WarpEngine? = null
    private var warpLoadError: String? = null
    /** WARP was brought up by us, with these excluded apps. */
    private var warpExcluded: Set<String>? = null
    /** Picked in the endpoint list while VPN consent was missing: used by the next start. */
    @Volatile private var pendingEndpoint: String? = null
    private val updateRunning = AtomicBoolean(false)
    /** Last network-path line logged, to log only changes. */
    private var lastPathLog: String? = null

    /** Bumped whenever earlier check results stop applying (new session, new sites). */
    private val session = AtomicInteger()
    @Volatile private var searching = false
    private var checkLoop: Job? = null
    private var warpLoop: Job? = null

    init {
        // Nothing of ours survives the process, so a stored "on" is stale: without this, an
        // excluded-apps change would turn WARP on unasked. App launch doesn't auto-start.
        prefs.wantOn = false
        enqueue { refreshWarp() }
    }

    // region Intents (any thread; never block)

    override fun setOn(on: Boolean) {
        prefs.wantOn = on
        if (!on) pendingEndpoint = null // a pick waiting for VPN consent is abandoned
        if (on && _state.value.phase != Phase.On) _state.update { it.copy(phase = Phase.Starting) }
        else if (!on && _state.value.phase == Phase.On) _state.update { it.copy(phase = Phase.Stopping) }
        // An endpoint search can take minutes and holds the queue: cut it short.
        if (!on && searching) scope.launch { warpEngine?.down() }
        enqueue(busy = true) { reconcile() }
    }

    override fun toggle() {
        val p = _state.value.phase
        setOn(!(p == Phase.On || p == Phase.Starting))
    }

    override fun permissionGranted() {
        enqueue(busy = true) { reconcile() }
    }

    override fun checkNow() = check()

    override fun saveSites(text: String) {
        val list = parseHosts(text).ifEmpty { Defaults.SITES }
        prefs.sites = list
        session.incrementAndGet() // a check in flight was for the old list
        _state.update { it.copy(sites = list, results = emptyList()) }
        check()
    }

    override fun setExcludedApps(packages: Set<String>) {
        prefs.excludedApps = packages
        _state.update { it.copy(excludedApps = packages) }
        // The running tunnel restarts with the new list.
        enqueue { if (prefs.wantOn && _state.value.phase == Phase.On) busy { reconcile() } }
    }

    override fun acceptWarpTerms() {
        prefs.warpTermsAccepted = true
        _state.update { it.copy(warp = it.warp.copy(termsAccepted = true)) }
    }

    override fun registerWarp(overMobileData: Boolean) {
        if (!prefs.warpTermsAccepted) {
            setWarp { it.copy(message = "Accept Cloudflare's terms first.") }
            return
        }
        setWarp { it.copy(busy = if (overMobileData) "Setting up over mobile data…" else "Registering…", message = null) }
        enqueue {
            val w = warp() ?: return@enqueue setWarp { it.copy(busy = null, message = warpLoadError) }
            val error = w.register(overMobileData)
            Log.i(TAG, if (error == null) "WARP registered" else "WARP registration failed: $error")
            setWarp { it.copy(busy = null, message = error) }
            refreshWarp()
        }
    }

    override fun findWarpEndpoint() {
        setWarp { it.copy(busy = "Finding an endpoint…", message = null) }
        enqueue(busy = true) {
            val w = warp() ?: return@enqueue setWarp { it.copy(busy = null, message = warpLoadError) }
            if (!w.isRegistered()) return@enqueue setWarp { it.copy(busy = null, message = "Register WARP first.") }
            prefs.wantOn = true
            if (VpnService.prepare(context) != null) {
                setWarp { it.copy(busy = null) }
                return@enqueue publish(Phase.NeedsPermission)
            }
            if (warpExcluded != null) { w.down(); warpExcluded = null }
            publish(Phase.Starting)
            val excluded = prefs.excludedApps
            searching = true
            val ep = try {
                w.findEndpoint(excluded, 16) { text -> setWarp { it.copy(busy = text) } }
            } finally {
                searching = false
            }
            refreshWarp()
            if (!prefs.wantOn) { // turned off during the search; the queued reconcile finishes it
                if (ep != null) warpExcluded = excluded
                return@enqueue setWarp { it.copy(busy = null) }
            }
            Log.i(TAG, if (ep != null) "WARP endpoint found: $ep" else "no WARP endpoint got through")
            val failed = w.lastSearchError() ?: "No endpoint got through. The network seems to block WARP by address."
            setWarp { it.copy(busy = null, message = if (ep == null) failed else null) }
            if (ep != null) { warpExcluded = excluded; publishOn() }
            else publish(Phase.Failed(failed))
        }
    }

    override fun testWarpEndpoints() {
        setWarp { it.copy(busy = "Testing ${Defaults.PROBE_ENDPOINTS.size} endpoints…", message = null) }
        enqueue(busy = true) {
            val w = warp() ?: return@enqueue setWarp { it.copy(busy = null, message = warpLoadError) }
            if (!w.isRegistered()) return@enqueue setWarp { it.copy(busy = null, message = "Register WARP first.") }
            val wasOn = warpExcluded != null
            if (wasOn) publish(Phase.Starting) // WARP pauses: the ping can't share its key with a live tunnel
            val saved = w.savedEndpoint()
            val candidates = Defaults.PROBE_ENDPOINTS + listOfNotNull(saved).filter { it !in Defaults.PROBE_ENDPOINTS }
            searching = true
            val results = try { w.probeEndpoints(candidates) } finally { searching = false }
            warpExcluded = null // the probe took the tunnel down
            if (results == null) {
                setWarp { it.copy(busy = null, message = if (prefs.wantOn) "Couldn't test the endpoints." else null) }
            } else {
                val pairs = results.map { it.endpoint to it.rttMs }
                val answered = results.count { it.rttMs != null }
                Log.i(TAG, "endpoint test: $answered of ${results.size} answered")
                setWarp {
                    it.copy(
                        busy = null,
                        message = if (answered == 0) "No endpoint answered. This network may block WARP by address and port." else null,
                        test = EndpointTest(EndpointTest.rows(pairs, saved), answered, results.size, System.currentTimeMillis()),
                    )
                }
            }
            if (!prefs.wantOn) return@enqueue if (wasOn) publish(Phase.Off) else Unit
            if (VpnService.prepare(context) != null) return@enqueue publish(Phase.NeedsPermission)
            // Back on: through the saved endpoint if it answered, else the fastest one.
            val fastest = results?.filter { it.rttMs != null }?.minByOrNull { it.rttMs!! }?.endpoint
            val savedAnswered = results?.any { it.endpoint == saved && it.rttMs != null } == true
            connectTo(w, if (savedAnswered || fastest == null) saved else fastest, previous = saved)
        }
    }

    override fun useWarpEndpoint(endpoint: String) {
        prefs.wantOn = true
        setWarp { it.copy(message = null) }
        if (_state.value.phase != Phase.On) _state.update { it.copy(phase = Phase.Starting) }
        enqueue(busy = true) {
            val w = warp() ?: return@enqueue publish(Phase.Failed(warpLoadError ?: "WARP is not available."))
            if (!w.isRegistered()) return@enqueue publish(Phase.Failed("Register WARP first."))
            if (VpnService.prepare(context) != null) {
                pendingEndpoint = endpoint
                return@enqueue publish(Phase.NeedsPermission)
            }
            val previous = w.savedEndpoint()
            if (warpExcluded != null) { w.down(); warpExcluded = null }
            connectTo(w, endpoint, previous)
        }
    }

    override fun checkForUpdate() = checkForUpdate(force = false)

    /** [force]: ask GitHub even if it was asked recently (the user just turned checks on). */
    private fun checkForUpdate(force: Boolean) {
        publishUpdate() // what the last check found, right away
        if (!prefs.updateChecks || updateRunning.getAndSet(true)) return
        scope.launch {
            try {
                val now = System.currentTimeMillis()
                // Once a day; after a failed try (GitHub unreachable here), not again for an hour.
                val recent = now - prefs.updateCheckedAt < UPDATE_EVERY_MS || now - prefs.updateTriedAt < UPDATE_RETRY_MS
                if (recent && !force) return@launch
                prefs.updateTriedAt = now
                val latest = Updates.fetchLatest() ?: return@launch
                prefs.updateCheckedAt = now
                prefs.latestVersion = latest.version
                prefs.latestUrl = latest.url
                Log.i(TAG, "update check: latest ${latest.version}, installed ${BuildConfig.VERSION_NAME}")
                publishUpdate()
            } finally {
                updateRunning.set(false)
            }
        }
    }

    override fun dismissUpdate() {
        prefs.dismissedVersion = prefs.latestVersion
        publishUpdate()
    }

    override fun setUpdateChecks(on: Boolean) {
        prefs.updateChecks = on
        _state.update { it.copy(updateChecks = on) }
        if (on) checkForUpdate(force = true) else publishUpdate()
    }

    /** Shows the stored latest release if it's newer than this app and not dismissed (and checks are on). */
    private fun publishUpdate() {
        val version = prefs.latestVersion
        val url = prefs.latestUrl
        val show = prefs.updateChecks && version != null && url != null &&
            version != prefs.dismissedVersion && Updates.isNewer(version, BuildConfig.VERSION_NAME)
        _state.update { it.copy(update = if (show) AppUpdate(version!!, url!!) else null) }
    }

    // endregion
    // region Jobs (under [work])

    /**
     * Brings WARP up through [endpoint] (null: the saved one). If that fails and [previous]
     * differs, goes back to [previous] and says what happened in the WARP card.
     */
    private fun connectTo(w: WarpEngine, endpoint: String?, previous: String?) {
        val error = tryUp(w, endpoint) ?: return
        Log.w(TAG, "WARP via $endpoint failed: $error")
        if (!prefs.wantOn) return publish(Phase.Off)
        if (previous != null && endpoint != null && previous != endpoint) {
            val again = tryUp(w, previous)
                ?: return setWarp { it.copy(message = "Couldn't connect through $endpoint, so WARP went back to $previous. $error") }
            if (!prefs.wantOn) return publish(Phase.Off)
            setWarp { it.copy(message = "Couldn't connect through $endpoint ($error), nor back through $previous.") }
            return publish(Phase.Failed(again))
        }
        publish(Phase.Failed(error))
    }

    /** One start through [endpoint]: On and null, or the error (phase left at Starting). */
    private fun tryUp(w: WarpEngine, endpoint: String?): String? {
        publish(Phase.Starting)
        val excluded = prefs.excludedApps
        searching = true
        val error = try { w.up(endpoint, excluded) } finally { searching = false }
        refreshWarp()
        if (error == null) {
            Log.i(TAG, "WARP up on ${w.savedEndpoint()}")
            warpExcluded = excluded
            publishOn()
        }
        return error
    }

    /** Queues [job]; jobs run one at a time, in order. [busy]: show the switch spinner meanwhile. */
    private fun enqueue(busy: Boolean = false, job: suspend () -> Unit) {
        if (busy) setBusy(pending.incrementAndGet())
        scope.launch {
            try {
                work.withLock { job() }
            } catch (e: Exception) {
                Log.e(TAG, "job failed", e)
            } finally {
                if (busy) setBusy(pending.decrementAndGet())
            }
        }
    }

    private suspend fun busy(job: suspend () -> Unit) {
        setBusy(pending.incrementAndGet())
        try { job() } finally { setBusy(pending.decrementAndGet()) }
    }

    private fun setBusy(n: Int) = _state.update { it.copy(busy = n > 0) }

    /** Brings WARP to [Prefs.wantOn] (restarting it if the excluded apps changed). */
    private fun reconcile() {
        val want = prefs.wantOn
        val excluded = prefs.excludedApps
        val w = warp()
        if (warpExcluded != null && (!want || warpExcluded != excluded)) {
            publish(Phase.Stopping)
            w?.down()
            warpExcluded = null
            Log.i(TAG, "WARP stopped")
        }
        if (!want) return publish(Phase.Off)
        if (VpnService.prepare(context) != null) return publish(Phase.NeedsPermission)
        if (warpExcluded != null && w?.isUp() == true) publishOn() else startWarp(w)
    }

    private fun startWarp(w: WarpEngine?) {
        publish(Phase.Starting)
        if (w == null) return publish(Phase.Failed(warpLoadError ?: "WARP is not available."))
        if (!w.isRegistered()) return publish(Phase.Failed("WARP is not registered yet: register it in the WARP card first."))
        // An endpoint picked from the list just before Android asked for VPN consent: like a
        // pick with consent, it falls back to the saved endpoint if it doesn't connect.
        pendingEndpoint?.let { picked ->
            pendingEndpoint = null
            return connectTo(w, picked, previous = w.savedEndpoint())
        }
        val excluded = prefs.excludedApps
        val error = w.up(w.savedEndpoint(), excluded)
        refreshWarp()
        if (error != null) {
            Log.e(TAG, "WARP failed: $error")
            return publish(Phase.Failed(error))
        }
        Log.i(TAG, "WARP up on ${w.savedEndpoint()}")
        warpExcluded = excluded
        publishOn()
    }

    /** WarpEngine, created on first use; null (with [warpLoadError]) if it can't be. */
    private fun warp(): WarpEngine? {
        warpEngine?.let { return it }
        return try {
            WarpEngine.create(context).also {
                warpEngine = it
                it.setOnTunnelDown { enqueue { onWarpDown() } }
            }
        } catch (e: Throwable) {
            Log.e(TAG, "WARP unavailable", e)
            warpLoadError = "WARP is not available: ${e.message}"
            null
        }
    }

    /** WARP went down on its own: the user revoked the VPN or another VPN took over. */
    private fun onWarpDown() {
        if (warpExcluded == null || warpEngine?.isUp() == true) return
        Log.i(TAG, "WARP went down (VPN revoked or taken over)")
        warpExcluded = null
        prefs.wantOn = false
        publish(Phase.Off)
    }

    private fun refreshWarp() {
        val w = warp() ?: return
        val registered = w.isRegistered()
        val endpoint = w.savedEndpoint()
        setWarp { it.copy(registered = registered, endpoint = endpoint) }
    }

    // endregion
    // region State

    private fun setWarp(f: (WarpState) -> WarpState) = _state.update { it.copy(warp = f(it.warp)) }

    /** On. A fresh start begins a new check session. */
    private fun publishOn() {
        if (_state.value.phase != Phase.On) {
            session.incrementAndGet()
            _state.update { it.copy(results = emptyList()) }
        }
        publish(Phase.On)
    }

    private fun publish(phase: Phase) {
        val on = phase == Phase.On
        _state.update {
            if (on) it.copy(phase = phase)
            else it.copy(phase = phase, warp = it.warp.copy(handshakeAgeSec = null, via = null, pathError = null), results = emptyList(), lastCheck = null)
        }
        Log.i(TAG, "phase: $phase")
        ToggleTile.refresh(context)
        checkLoop?.cancel()
        warpLoop?.cancel()
        if (!on) return
        // Checks right away, then every 90 s while on; the handshake age every 5 s.
        checkLoop = scope.launch {
            while (isActive) {
                check()
                delay(90_000)
            }
        }
        warpLoop = scope.launch {
            while (isActive) {
                val w = warpEngine
                // A tunnel that went down unseen (no callback in a reconnect gap) still ends as Off.
                if (w != null && !w.isUp()) { enqueue { onWarpDown() }; break }
                val path = w?.savedEndpoint()?.let { w.networkPath(it) }
                logPath(path, w?.handshakeAgeSec())
                setWarp {
                    it.copy(
                        handshakeAgeSec = w?.handshakeAgeSec(),
                        via = path?.kind?.let(::viaOf),
                        pathError = path?.error,
                    )
                }
                delay(5_000)
            }
        }
    }

    private fun viaOf(kind: PathKind): Via? = when (kind) {
        PathKind.WIFI -> Via.WIFI
        PathKind.MOBILE -> Via.MOBILE
        PathKind.ETHERNET -> Via.ETHERNET
        PathKind.OTHER -> Via.OTHER
        PathKind.NONE -> null
    }

    /** Logs the network WARP rides when it changes (or loses its route), with the handshake age. */
    private fun logPath(path: NetPathInfo?, handshakeAge: Long?) {
        val line = path?.let { "${it.kind} ${it.iface ?: "-"}${it.error?.let { e -> " ($e)" } ?: ""}" } ?: return
        if (line == lastPathLog) return
        lastPathLog = line
        Log.i(TAG, "WARP path: $line, last handshake ${handshakeAge ?: "-"} s ago")
    }

    /**
     * Probes the sites through WARP (this app is inside the tunnel); only while on. Results
     * from an earlier session are dropped.
     */
    private fun check() {
        val st = _state.value
        if (st.checking || st.phase != Phase.On) return
        val sess = session.get()
        val sites = st.sites
        _state.update { it.copy(checking = true) }
        scope.launch {
            val results = probeAll(sites)
            var stale = false
            _state.update {
                stale = sess != session.get() || it.phase != Phase.On
                if (stale) it.copy(checking = false)
                else it.copy(checking = false, results = results, lastCheck = System.currentTimeMillis())
            }
            if (!stale) Log.i(TAG, "check: " + results.joinToString(" ") { "${it.host}=${it.verdict}" })
            else if (_state.value.phase == Phase.On && _state.value.results.isEmpty()) check()
        }
    }

    // endregion
}
