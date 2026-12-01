package io.github.arpanz.splitwire.update

import android.util.Log
import java.net.HttpURLConnection
import java.net.URL

/** The newest release on GitHub: its version ("0.2.0") and where to get the APK. */
data class Release(val version: String, val url: String)

/**
 * Asks GitHub which release is the latest. One request to github.com with no account and
 * nothing about the phone in it (GitHub sees the address it comes from).
 */
object Updates {
    private const val TAG = "Splitwire"
    /** The Android asset's name in each release. */
    const val APK_NAME = "Splitwire-android.apk"

    /** "v0.2.0", "0.2", "0.2.0-beta" to [0, 2, 0] etc. (suffix ignored); null if it isn't a version. */
    fun parse(version: String): List<Int>? {
        val core = version.trim().removePrefix("v").removePrefix("V").substringBefore('-').substringBefore('+')
        val parts = core.split('.')
        if (parts.size !in 1..4) return null
        return parts.map { it.toIntOrNull()?.takeIf { n -> n >= 0 } ?: return null }
    }

    /** Whether [latest] is a higher version than [installed]; false if either isn't a version. */
    fun isNewer(latest: String, installed: String): Boolean {
        val a = parse(latest) ?: return false
        val b = parse(installed) ?: return false
        for (i in 0 until maxOf(a.size, b.size)) {
            val x = a.getOrElse(i) { 0 }
            val y = b.getOrElse(i) { 0 }
            if (x != y) return x > y
        }
        return false
    }

    /**
     * The latest release, or null if GitHub couldn't be reached or answered oddly. Blocks.
     *
     * Reads where github.com's /releases/latest redirects (…/releases/tag/v0.2.0) rather than
     * calling GitHub's API: the API allows 60 requests an hour per address without an account,
     * and a campus or office network shares one address among everyone (measured: used up).
     * Like the API, /releases/latest skips drafts and pre-releases.
     */
    fun fetchLatest(): Release? = try {
        val conn = URL(LATEST_PAGE).openConnection() as HttpURLConnection
        try {
            conn.instanceFollowRedirects = false
            conn.requestMethod = "HEAD"
            conn.connectTimeout = 10_000
            conn.readTimeout = 10_000
            conn.setRequestProperty("User-Agent", "Splitwire-Android")
            val location = conn.getHeaderField("Location")
            val tag = if (conn.responseCode in 300..399 && location != null) tagFromLocation(location) else null
            if (tag == null) Log.i(TAG, "update check: HTTP ${conn.responseCode}, location $location")
            tag?.let { Release(it.removePrefix("v").removePrefix("V"), apkUrl(it)) }
        } finally {
            conn.disconnect()
        }
    } catch (e: Exception) {
        Log.i(TAG, "update check failed: $e")
        null
    }

    /** "https://github.com/arpanz/Splitwire/releases/tag/v0.2.0" to "v0.2.0"; null if it isn't a version tag. */
    fun tagFromLocation(location: String): String? {
        val tag = location.substringAfter("/releases/tag/", "").substringBefore('?').substringBefore('#').trimEnd('/')
        return tag.takeIf { it.isNotEmpty() && '/' !in it && parse(it) != null }
    }

    /** The Android APK of release [tag] (every release has one named [APK_NAME]). */
    fun apkUrl(tag: String) = "https://github.com/arpanz/Splitwire/releases/download/$tag/$APK_NAME"

    private const val LATEST_PAGE = "https://github.com/arpanz/Splitwire/releases/latest"
}
