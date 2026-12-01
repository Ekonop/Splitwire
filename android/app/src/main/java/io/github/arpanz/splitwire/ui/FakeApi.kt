package io.github.arpanz.splitwire.ui

import io.github.arpanz.splitwire.AppUpdate
import io.github.arpanz.splitwire.Defaults
import io.github.arpanz.splitwire.EndpointTest
import io.github.arpanz.splitwire.Phase
import io.github.arpanz.splitwire.Via
import io.github.arpanz.splitwire.SiteResult
import io.github.arpanz.splitwire.SplitwireApi
import io.github.arpanz.splitwire.UiState
import io.github.arpanz.splitwire.Verdict
import io.github.arpanz.splitwire.WarpState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Screenshot/demo stand-in for the controller: starts from a named preset and simulates the
 * intents (no VPN, no network). Selected by MainActivity when the launch intent has `demo`.
 *
 * Presets: terms, setup, off, starting, on, on-mixed, endpoints, update, failed, permission, searching.
 */
class FakeApi(preset: String) : SplitwireApi {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val _state = MutableStateFlow(stateFor(preset))
    override val state: StateFlow<UiState> = _state

    fun close() = scope.cancel()

    override fun setOn(on: Boolean) {
        if (on) start() else stop()
    }

    override fun toggle() = setOn(_state.value.phase !is Phase.On && _state.value.phase !is Phase.Starting)

    override fun checkNow() {
        scope.launch {
            _state.update { it.copy(checking = true) }
            delay(1500)
            _state.update { it.copy(checking = false, lastCheck = System.currentTimeMillis(), results = mixedResults(it.sites)) }
        }
    }

    override fun saveSites(text: String) {
        val sites = text.split('\n', ',', ' ').map { it.trim().lowercase() }.filter { it.isNotEmpty() }
        _state.update { it.copy(sites = sites.ifEmpty { Defaults.SITES }) }
    }

    override fun setExcludedApps(packages: Set<String>) = _state.update { it.copy(excludedApps = packages) }

    override fun acceptWarpTerms() = _state.update { it.copy(warp = it.warp.copy(termsAccepted = true)) }

    override fun registerWarp(overMobileData: Boolean) {
        scope.launch {
            _state.update { it.copy(warp = it.warp.copy(busy = "Registering with Cloudflare…", message = null)) }
            delay(2000)
            _state.update { it.copy(warp = it.warp.copy(busy = null, registered = true)) }
        }
    }

    override fun findWarpEndpoint() {
        scope.launch {
            val candidates = Defaults.WARP_ENDPOINTS.take(4)
            for ((i, e) in candidates.withIndex()) {
                _state.update { it.copy(warp = it.warp.copy(busy = "Trying $e (${i + 1} of 16)…", message = null)) }
                delay(1200)
            }
            _state.update { it.copy(warp = it.warp.copy(busy = null, endpoint = candidates.last())) }
        }
    }

    override fun testWarpEndpoints() {
        scope.launch {
            _state.update { it.copy(warp = it.warp.copy(busy = "Testing ${Defaults.PROBE_ENDPOINTS.size} endpoints…", message = null)) }
            delay(2500)
            _state.update { it.copy(warp = it.warp.copy(busy = null, test = demoTest(it.warp.endpoint))) }
        }
    }

    override fun useWarpEndpoint(endpoint: String) {
        _state.update { it.copy(warp = it.warp.copy(endpoint = endpoint)) }
        start()
    }

    override fun permissionGranted() = start()

    override fun checkForUpdate() {}

    override fun dismissUpdate() = _state.update { it.copy(update = null) }

    override fun setUpdateChecks(on: Boolean) = _state.update { it.copy(updateChecks = on, update = if (on) it.update else null) }

    private fun start() {
        scope.launch {
            _state.update { it.copy(phase = Phase.Starting, busy = true, results = emptyList()) }
            delay(1200)
            _state.update { it.copy(phase = Phase.On, busy = false, checking = true, warp = it.warp.copy(handshakeAgeSec = 3)) }
            delay(1500)
            _state.update { it.copy(checking = false, lastCheck = System.currentTimeMillis(),
                results = it.sites.map { h -> SiteResult(h, Verdict.PASS, "HTTP 200") }) }
        }
    }

    private fun stop() {
        scope.launch {
            _state.update { it.copy(phase = Phase.Stopping, busy = true) }
            delay(600)
            _state.update { it.copy(phase = Phase.Off, busy = false, results = emptyList(),
                lastCheck = null, checking = false, warp = it.warp.copy(handshakeAgeSec = null)) }
        }
    }

    companion object {
        private val details = listOf(
            "connection reset after the TLS hello", "no answer (timed out)",
            "could not connect (no route)",
        )

        private fun mixedResults(sites: List<String>) = sites.mapIndexed { i, h ->
            when (i % 6) {
                1 -> SiteResult(h, Verdict.BLOCKED, details[0])
                4 -> SiteResult(h, Verdict.BLOCKED, details[1])
                5 -> SiteResult(h, Verdict.UNREACHABLE, details[2])
                else -> SiteResult(h, Verdict.PASS, "TLS handshake completed")
            }
        }

        private val registeredWarp = WarpState(registered = true, termsAccepted = true, endpoint = "188.114.97.1:854")

        /** A plausible test from a network that blocks WARP's default range. */
        private fun demoTest(current: String?): EndpointTest {
            val pings = listOf(
                "162.159.195.1:854" to 38, "162.159.193.1:500" to 41, "188.114.97.1:854" to 196,
                "188.114.98.1:500" to 201, "188.114.96.1:2408" to 204, "162.159.204.1:1701" to 63,
                "188.114.99.1:854" to 212, "162.159.192.1:2408" to null,
            )
            return EndpointTest(EndpointTest.rows(pings, current), answered = 21, tried = Defaults.PROBE_ENDPOINTS.size, at = System.currentTimeMillis())
        }

        fun stateFor(preset: String): UiState {
            val now = System.currentTimeMillis()
            val ready = UiState(warp = registeredWarp)
            return when (preset) {
                "terms" -> UiState()
                "setup" -> UiState(warp = WarpState(termsAccepted = true))
                "blocked" -> UiState(warp = WarpState(termsAccepted = true, message = "Cloudflare's registration API didn't answer (blocked?): connect timed out"))
                "starting" -> ready.copy(phase = Phase.Starting, busy = true)
                "on" -> ready.copy(phase = Phase.On, lastCheck = now - 12_000, warp = registeredWarp.copy(handshakeAgeSec = 14, via = Via.WIFI),
                    results = Defaults.SITES.map { SiteResult(it, Verdict.PASS, "HTTP 200") })
                "update" -> ready.copy(update = AppUpdate("0.3.0", "https://github.com/arpanz/Splitwire/releases/latest"))
                "endpoints" -> ready.copy(phase = Phase.On, lastCheck = now - 12_000,
                    warp = registeredWarp.copy(handshakeAgeSec = 14, via = Via.WIFI, test = demoTest(registeredWarp.endpoint)),
                    results = Defaults.SITES.map { SiteResult(it, Verdict.PASS, "HTTP 200") })
                "on-mixed" -> ready.copy(phase = Phase.On, lastCheck = now - 40_000, warp = registeredWarp.copy(handshakeAgeSec = 14),
                    results = mixedResults(Defaults.SITES))
                "failed" -> ready.copy(phase = Phase.Failed("No WireGuard handshake with 188.114.97.1:854 in 12 s (blocked by address?)"))
                "permission" -> ready.copy(phase = Phase.NeedsPermission)
                "searching" -> ready.copy(warp = registeredWarp.copy(
                    busy = "Trying 188.114.98.1:500 (2 of 16)…",
                    message = "No handshake through 162.159.192.1:2408. The network may block WARP's default addresses.",
                ))
                else -> ready
            }
        }
    }
}
