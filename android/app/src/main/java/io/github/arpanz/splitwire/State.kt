package io.github.arpanz.splitwire

/*
 * Everything the UI shows: one immutable [UiState] snapshot, published by [SplitwireApi.state].
 *
 * Splitwire on Android is Cloudflare WARP: all traffic (but excluded apps') -> WireGuard
 * (wireguard-android's GoBackend) -> a local relay that adds WARP's reserved header bytes ->
 * Cloudflare, on an endpoint that gets past IP blocks.
 */

sealed interface Phase {
    data object Off : Phase
    data object Starting : Phase
    data object Stopping : Phase
    data object On : Phase
    /** Stopped after an error; the VPN is down, the phone goes direct. */
    data class Failed(val message: String) : Phase
    /** Android needs the user's VPN consent first; the UI launches [android.net.VpnService.prepare]'s intent. */
    data object NeedsPermission : Phase
}

enum class Verdict { PASS, BLOCKED, UNREACHABLE }

data class SiteResult(val host: String, val verdict: Verdict, val detail: String)

data class WarpState(
    /** A WARP device is registered (keys + config saved). */
    val registered: Boolean = false,
    /** The user accepted Cloudflare's terms in this app (required before registering). */
    val termsAccepted: Boolean = false,
    /** e.g. "188.114.97.1:854" — the endpoint in use or saved. */
    val endpoint: String? = null,
    /** Progress text while registering / searching endpoints, e.g. "Trying 188.114.98.1:500 (2 of 16)…". */
    val busy: String? = null,
    /** Shown in the WARP card after a failure. */
    val message: String? = null,
    /** Last handshake age in seconds while WARP is on, null if none yet. */
    val handshakeAgeSec: Long? = null,
)

data class UiState(
    val phase: Phase = Phase.Off,
    /** A start/stop is in flight: the switch shows a spinner and is disabled. */
    val busy: Boolean = false,
    val results: List<SiteResult> = emptyList(),
    /** System.currentTimeMillis() of the last finished check. */
    val lastCheck: Long? = null,
    val checking: Boolean = false,
    val warp: WarpState = WarpState(),
    val sites: List<String> = Defaults.SITES,
    /** Package names that bypass the VPN entirely (e.g. banking apps). */
    val excludedApps: Set<String> = emptySet(),
)

object Defaults {
    val SITES = listOf("store.steampowered.com", "steamcommunity.com", "epicgames.com", "gog.com", "discord.com", "www.reddit.com")
    /** Known-good first (worked on the network Splitwire was built on), then other WireGuard ports. */
    val WARP_ENDPOINTS: List<String> = run {
        val list = mutableListOf("188.114.97.1:854", "188.114.98.1:500")
        val ips = listOf("188.114.97.1", "188.114.98.1", "188.114.99.1", "188.114.96.1", "162.159.192.1")
        val ports = listOf(854, 500, 2408, 1701, 4500, 880, 894, 908, 939, 987, 1018, 1074, 2371, 3138, 4177, 5279, 7103, 8742)
        for (p in ports) for (ip in ips) { val e = "$ip:$p"; if (e !in list) list += e }
        list
    }
}
