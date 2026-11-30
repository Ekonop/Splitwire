package io.github.arpanz.splitwire.warp

import android.content.Context

/**
 * Cloudflare WARP inside Splitwire, called by the Controller.
 * All functions block (call them off the main thread) and never throw (errors as results).
 */
interface WarpEngine {
    /** Saved registration (keys, addresses, peer key) exists. */
    fun isRegistered(): Boolean
    /** Endpoint to use ("ip:port"), saved from the last successful connect or search. */
    fun savedEndpoint(): String?
    /**
     * Registers a new WARP device with Cloudflare's client API and saves the result.
     * [overMobileData]: over the phone's mobile data even while Wi-Fi is connected (for a
     * Wi-Fi that blocks the API). Returns null on success, else an error text.
     */
    fun register(overMobileData: Boolean = false): String?
    /**
     * Brings the WireGuard tunnel up on [endpoint] (or the saved one, or the first candidate)
     * with [excludedApps] outside the tunnel (this app stays inside, so its checks go through WARP). Waits up to [timeoutSec] for a
     * handshake. Returns null on success, else an error text; on failure the tunnel is down.
     */
    fun up(endpoint: String?, excludedApps: Set<String>, timeoutSec: Int = 12): String?
    fun down()
    fun isUp(): Boolean
    /** Seconds since the last handshake, null if none / down. */
    fun handshakeAgeSec(): Long?
    /**
     * Tries [Defaults.WARP_ENDPOINTS] (first [maxTries]) until one handshakes; leaves it up and
     * saved. [progress] (i, endpoint) before each try. Returns the endpoint or null.
     */
    fun findEndpoint(excludedApps: Set<String>, maxTries: Int = 16, progress: (Int, String) -> Unit): String?
    /**
     * Called (on any thread) when a tunnel that [up]/[findEndpoint] reported as up goes down
     * without [down]: the user revoked the VPN or another VPN app took over. Null to clear.
     * Usually runs on the main thread: don't call blocking engine methods from it, post them.
     */
    fun setOnTunnelDown(listener: (() -> Unit)?) {}
    /** Why the last [findEndpoint] gave up before trying every endpoint (e.g. consent lost); null if it didn't. */
    fun lastSearchError(): String? = null

    companion object {
        fun create(context: Context): WarpEngine = WarpEngineImpl.get(context)
    }
}
