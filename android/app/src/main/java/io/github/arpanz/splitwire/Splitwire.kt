package io.github.arpanz.splitwire

import android.content.Context
import kotlinx.coroutines.flow.StateFlow

/**
 * The app's single controller (process-wide). The UI only reads [state] and calls these
 * intents; none of them block (work runs on a background dispatcher). WARP itself is
 * [io.github.arpanz.splitwire.warp.WarpEngine].
 */
interface SplitwireApi {
    val state: StateFlow<UiState>

    /** Turn WARP on/off. Off -> On may end in [Phase.NeedsPermission]. */
    fun setOn(on: Boolean)
    fun toggle()
    /** Probes the sites through WARP (only while on). */
    fun checkNow()
    fun saveSites(text: String)
    fun setExcludedApps(packages: Set<String>)
    /** User tapped "Accept" on Cloudflare's terms in the WARP card. */
    fun acceptWarpTerms()
    /**
     * Register a WARP device (needs terms accepted). [overMobileData]: over mobile data even
     * while Wi-Fi is connected, for a Wi-Fi that blocks Cloudflare's API.
     */
    fun registerWarp(overMobileData: Boolean = false)
    /** Try candidate endpoints until a handshake succeeds; saves the winner. */
    fun findWarpEndpoint()
    /**
     * Pings WARP's endpoints and lists the fastest ([WarpState.test]). WARP pauses for a few
     * seconds meanwhile, then comes back (on the fastest endpoint if its own didn't answer).
     */
    fun testWarpEndpoints()
    /** Turn WARP on through [endpoint] (from the list), keeping it if it connects. */
    fun useWarpEndpoint(endpoint: String)
    /** Called after the user granted VPN permission. */
    fun permissionGranted()
    /** The app came to the front: asks GitHub for a newer release if a day has passed (and checks are on). */
    fun checkForUpdate()
    /** Hide the update banner until a release newer than the one shown comes out. */
    fun dismissUpdate()
    fun setUpdateChecks(on: Boolean)
}

/** Access point: `Splitwire.get(context)`. */
object Splitwire {
    @Volatile private var instance: SplitwireApi? = null
    fun get(context: Context): SplitwireApi =
        instance ?: synchronized(this) { instance ?: Controller(context.applicationContext).also { instance = it } }
}
