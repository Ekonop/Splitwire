package io.github.arpanz.splitwire.warp

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Build
import android.util.Log
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetSocketAddress
import java.net.NetworkInterface

/** Which kind of network WARP's packets leave the phone on. */
enum class PathKind { WIFI, MOBILE, ETHERNET, OTHER, NONE }

/** Where WARP's packets to [target] go right now; [error] when the phone has no route (kind NONE). */
data class NetPathInfo(val kind: PathKind, val iface: String?, val error: String? = null)

/**
 * Watches the phone's real networks (not the VPN) for WARP:
 * - [current] asks the kernel which network a packet to Cloudflare would leave on, the same way
 *   the relay's socket is routed (protected from the VPN, unbound, so on Android's default).
 * - while [start]ed, it logs every network change (validation, IPv4, NAT64), so a stall when
 *   Wi-Fi and mobile data are both on can be matched to what Android did at that moment.
 */
class NetPath(context: Context) {
    private val cm = context.applicationContext.getSystemService(ConnectivityManager::class.java)
    @Volatile private var callback: ConnectivityManager.NetworkCallback? = null

    fun start() {
        if (cm == null || callback != null) return
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) = log("available", network)
            override fun onLost(network: Network) = log("lost", network)
            override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) = log("changed", network, caps)
            override fun onLinkPropertiesChanged(network: Network, lp: LinkProperties) = log("link changed", network, lp = lp)
        }
        // NOT_VPN is in a new request by default: only the phone's real networks.
        val request = NetworkRequest.Builder().addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET).build()
        try {
            cm.registerNetworkCallback(request, cb)
            callback = cb
        } catch (e: Exception) {
            Log.w(TAG, "net: can't watch networks", e)
        }
    }

    fun stop() {
        val cb = callback ?: return
        callback = null
        runCatching { cm?.unregisterNetworkCallback(cb) }
    }

    /**
     * The network a protected socket to [target] is routed on now. Connecting a UDP socket
     * sends nothing; it only makes the kernel pick the route and source address.
     */
    fun current(target: InetSocketAddress): NetPathInfo {
        val local = try {
            DatagramSocket().use { s ->
                WarpRelay.protect(s)
                s.connect(target)
                s.localAddress
            }
        } catch (e: Exception) {
            return NetPathInfo(PathKind.NONE, null, e.message ?: e.javaClass.simpleName)
        }
        if (local == null || local.isAnyLocalAddress) return NetPathInfo(PathKind.NONE, null, "no source address")
        val iface = try { NetworkInterface.getByInetAddress(local)?.name } catch (e: Exception) { null }
        return NetPathInfo(kindOf(iface), iface)
    }

    /** By the interface the route uses: the matching non-VPN network's transport, else its name. */
    private fun kindOf(iface: String?): PathKind {
        if (iface == null) return PathKind.OTHER
        val cm = cm ?: return guess(iface)
        try {
            @Suppress("DEPRECATION")
            for (n in cm.allNetworks) {
                val lp = cm.getLinkProperties(n) ?: continue
                val name = lp.interfaceName ?: continue
                // 464XLAT's IPv4 interface is "v4-<name>" on top of the cellular one.
                if (iface != name && iface != "v4-$name") continue
                val caps = cm.getNetworkCapabilities(n) ?: continue
                if (caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) continue
                return when {
                    caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> PathKind.WIFI
                    caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> PathKind.MOBILE
                    caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> PathKind.ETHERNET
                    else -> PathKind.OTHER
                }
            }
        } catch (e: SecurityException) {
            Log.w(TAG, "net: can't read networks", e)
        }
        return guess(iface)
    }

    private fun guess(iface: String) = when {
        iface.startsWith("wlan") -> PathKind.WIFI
        iface.startsWith("rmnet") || iface.startsWith("ccmni") || iface.startsWith("v4-") -> PathKind.MOBILE
        iface.startsWith("eth") -> PathKind.ETHERNET
        else -> PathKind.OTHER
    }

    private fun log(event: String, network: Network, caps: NetworkCapabilities? = null, lp: LinkProperties? = null) {
        val c = caps ?: runCatching { cm?.getNetworkCapabilities(network) }.getOrNull()
        val l = lp ?: runCatching { cm?.getLinkProperties(network) }.getOrNull()
        val kind = when {
            c == null -> "?"
            c.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
            c.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "mobile"
            c.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "ethernet"
            else -> "other"
        }
        val validated = c?.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
        val ipv4 = l?.linkAddresses?.any { it.address is Inet4Address }
        val nat64 = if (Build.VERSION.SDK_INT >= 30) l?.nat64Prefix?.toString() else null
        Log.i(TAG, "net: $event $network $kind iface=${l?.interfaceName} validated=$validated ipv4=$ipv4 nat64=$nat64")
    }

    private companion object {
        const val TAG = "Splitwire/WARP"
    }
}
