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
    /** The last "Test endpoints" result; null before the first test. */
    val test: EndpointTest? = null,
    /** While on: the network WARP's packets leave on (null if not known yet). */
    val via: Via? = null,
    /** While on: why WARP's packets can't get out right now (no route on this network), else null. */
    val pathError: String? = null,
)

enum class Via { WIFI, MOBILE, ETHERNET, OTHER }

/** One row of the endpoint list: [rttMs] null = didn't answer. */
data class EndpointPing(val endpoint: String, val rttMs: Int?)

data class EndpointTest(
    /** Fastest first, one per address, at most [EndpointTest.ROWS]; the endpoint in use is always listed. */
    val rows: List<EndpointPing>,
    val answered: Int,
    val tried: Int,
    /** System.currentTimeMillis() of the test. */
    val at: Long,
) {
    companion object {
        const val ROWS = 6

        /**
         * The rows to show for ping [results] (endpoint to round trip in ms, null = silent):
         * the fastest port of each address (addresses can route to different data centres;
         * ports of one address only tell open from blocked), fastest first, and [current]
         * always among them, as the last row if it didn't make the cut.
         */
        fun rows(results: List<Pair<String, Int?>>, current: String?, max: Int = ROWS): List<EndpointPing> {
            val byAddress = results.filter { it.second != null }
                .sortedBy { it.second }
                .distinctBy { it.first.substringBeforeLast(':') }
                .map { EndpointPing(it.first, it.second) }
            val rows = byAddress.take(max).toMutableList()
            if (current != null && rows.none { it.endpoint == current }) {
                val mine = EndpointPing(current, results.firstOrNull { it.first == current }?.second)
                if (rows.size >= max) rows[rows.lastIndex] = mine else rows += mine
            }
            return rows
        }
    }
}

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
    /** A newer release on GitHub that the user hasn't dismissed; null if none (or not checked). */
    val update: AppUpdate? = null,
    /** Check GitHub for a newer release (once a day, when the app opens). */
    val updateChecks: Boolean = true,
)

/** A newer Splitwire on GitHub: its version and the APK's download link. */
data class AppUpdate(val version: String, val url: String)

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

    /**
     * What "Test endpoints" pings: every WARP address range Cloudflare serves (they can route to
     * different data centres, so their round trips differ), on the ports most often open.
     * Port by port, so pings sent one after another go to different addresses.
     */
    val PROBE_ENDPOINTS: List<String> = run {
        val ips = listOf(
            "188.114.97.1", "188.114.98.1", "188.114.96.1", "188.114.99.1",
            "162.159.192.1", "162.159.193.1", "162.159.195.1", "162.159.204.1",
        )
        val ports = listOf(854, 500, 2408, 1701)
        ports.flatMap { port -> ips.map { "$it:$port" } }
    }
}
