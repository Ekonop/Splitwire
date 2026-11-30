package io.github.arpanz.splitwire.warp

import org.json.JSONException
import org.json.JSONObject

/**
 * A registered WARP device: what Cloudflare's `reg` call returned plus our private key.
 * No Android APIs here apart from org.json, so [wgQuick] is testable on the JVM.
 */
data class WarpProfile(
    val deviceId: String,
    val token: String,
    /** Base64 WireGuard private key (generated on the phone, never sent anywhere). */
    val privateKey: String,
    /** Base64 public key of Cloudflare's peer. */
    val peerPublicKey: String,
    /** Interface address without a mask, e.g. "172.16.0.2". */
    val v4: String,
    /** e.g. "2606:4700:110:8a1b::2"; null if Cloudflare sent none. */
    val v6: String?,
    /** The endpoint Cloudflare suggests, e.g. "engage.cloudflareclient.com:2408" (blocked on the target network). */
    val apiEndpoint: String?,
    /** Base64 client id (Cloudflare's "reserved" bytes; plain WireGuard can't send them). */
    val clientId: String?,
    /** As returned; false would explain a tunnel with no traffic. */
    val warpEnabled: Boolean?,
) {
    /** The wg-quick text for this device on [endpoint] (same values [WarpEngineImpl] builds the Config from). */
    fun wgQuick(endpoint: String, excludedApps: Collection<String> = emptyList()): String = buildString {
        append("[Interface]\n")
        append("PrivateKey = ").append(privateKey).append('\n')
        append("Address = ").append(addresses().joinToString(", ")).append('\n')
        append("DNS = ").append(DNS.joinToString(", ")).append('\n')
        append("MTU = ").append(MTU).append('\n')
        if (excludedApps.isNotEmpty()) append("ExcludedApplications = ").append(excludedApps.sorted().joinToString(", ")).append('\n')
        append("\n[Peer]\n")
        append("PublicKey = ").append(peerPublicKey).append('\n')
        append("AllowedIPs = ").append(ALLOWED_IPS.joinToString(", ")).append('\n')
        append("Endpoint = ").append(endpoint).append('\n')
        append("PersistentKeepalive = ").append(KEEPALIVE).append('\n')
    }

    /** "v4/32" and "v6/128" (a mask Cloudflare already sent is kept). */
    fun addresses(): List<String> = listOfNotNull(withMask(v4, 32), v6?.let { withMask(it, 128) })

    /** Keys and token stay out of logs. */
    override fun toString() =
        "WarpProfile(id=$deviceId, v4=$v4, v6=$v6, peer=$peerPublicKey, endpoint=$apiEndpoint, warp_enabled=$warpEnabled)"

    companion object {
        val DNS = listOf("1.1.1.1", "1.0.0.1")
        val ALLOWED_IPS = listOf("0.0.0.0/0", "::/0")
        const val MTU = 1280
        const val KEEPALIVE = 25

        /** Optional string field; null when missing, JSON null or empty (optString would give "null"). */
        private fun JSONObject.text(name: String): String? = if (isNull(name)) null else optString(name).ifEmpty { null }

        private fun withMask(address: String, bits: Int) = if ('/' in address) address else "$address/$bits"

        /**
         * Parses the JSON body of a successful `POST /reg`. Throws [IllegalArgumentException]
         * with a readable message if a needed field is missing.
         */
        fun parseRegistration(json: String, privateKey: String): WarpProfile {
            try {
                val root = JSONObject(json)
                val config = root.getJSONObject("config")
                val peers = config.getJSONArray("peers")
                require(peers.length() > 0) { "Cloudflare's answer has no peers" }
                val peer = peers.getJSONObject(0)
                val addresses = config.getJSONObject("interface").getJSONObject("addresses")
                return WarpProfile(
                    deviceId = root.getString("id"),
                    token = root.getString("token"),
                    privateKey = privateKey,
                    peerPublicKey = peer.getString("public_key"),
                    v4 = addresses.getString("v4"),
                    v6 = addresses.text("v6"),
                    apiEndpoint = peer.optJSONObject("endpoint")?.text("host"),
                    clientId = config.text("client_id"),
                    warpEnabled = if (root.has("warp_enabled")) root.optBoolean("warp_enabled") else null,
                )
            } catch (e: JSONException) {
                throw IllegalArgumentException("Unexpected answer from Cloudflare (${e.message})", e)
            }
        }
    }
}
