package io.github.arpanz.splitwire

import android.content.Context
import android.net.VpnService
import android.util.Log
import io.github.arpanz.splitwire.check.parseHosts
import io.github.arpanz.splitwire.check.probeAll
import io.github.arpanz.splitwire.vpn.ToggleTile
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
import java.util.concurrent.atomic.AtomicInteger

private const val TAG = "Splitwire"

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
        UiState(sites = prefs.sites, excludedApps = prefs.excludedApps, warp = WarpState(termsAccepted = prefs.warpTermsAccepted))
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
            val n = minOf(16, Defaults.WARP_ENDPOINTS.size)
            searching = true
            val ep = try {
                w.findEndpoint(excluded, n) { i, e -> setWarp { it.copy(busy = "Trying $e ($i of $n)…") } }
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

    // endregion
    // region Jobs (under [work])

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
            else it.copy(phase = phase, warp = it.warp.copy(handshakeAgeSec = null), results = emptyList(), lastCheck = null)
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
                setWarp { it.copy(handshakeAgeSec = w?.handshakeAgeSec()) }
                delay(5_000)
            }
        }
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
