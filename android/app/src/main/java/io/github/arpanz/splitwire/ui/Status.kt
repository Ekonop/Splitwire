package io.github.arpanz.splitwire.ui

import android.content.res.Resources
import io.github.arpanz.splitwire.Phase
import io.github.arpanz.splitwire.R
import io.github.arpanz.splitwire.SiteResult
import io.github.arpanz.splitwire.UiState
import io.github.arpanz.splitwire.Verdict

/** What the status shield shows. */
enum class Look { OFF, BUSY, BRAND, GOOD, WARN, BAD }

/** A WARP handshake younger than this counts as connected (WireGuard re-handshakes every 2 min). */
private const val FRESH_HANDSHAKE_SEC = 180L

val UiState.passCount: Int get() = results.count { it.verdict == Verdict.PASS }
val UiState.warpReady: Boolean get() = warp.termsAccepted && warp.registered
val UiState.warpConnected: Boolean
    get() = phase == Phase.On && (warp.handshakeAgeSec ?: Long.MAX_VALUE) < FRESH_HANDSHAKE_SEC

val UiState.look: Look
    get() = when (phase) {
        Phase.Off -> Look.OFF
        Phase.Stopping -> Look.OFF
        Phase.Starting -> Look.BUSY
        Phase.NeedsPermission -> Look.WARN
        is Phase.Failed -> Look.BAD
        Phase.On -> if (warpConnected) Look.GOOD else Look.BRAND
    }

/** Headline ("WARP is on"), with the Android-only phases. */
fun UiState.headline(res: Resources): String = res.getString(
    when (phase) {
        Phase.Off -> R.string.headline_warp_off
        Phase.On -> R.string.headline_warp_on
        Phase.Starting -> R.string.headline_starting
        Phase.Stopping -> R.string.headline_stopping
        is Phase.Failed -> R.string.headline_failed
        Phase.NeedsPermission -> R.string.headline_permission
    },
)

fun UiState.subline(res: Resources): String = when (phase) {
    Phase.Off -> if (!warpReady) res.getString(R.string.sub_warp_setup) else res.getString(R.string.sub_off)
    Phase.Starting -> res.getString(R.string.sub_starting)
    Phase.Stopping -> res.getString(R.string.sub_stopping)
    is Phase.Failed -> res.getString(R.string.sub_failed)
    Phase.NeedsPermission -> res.getString(R.string.sub_permission)
    Phase.On -> when {
        !warpConnected -> res.getString(R.string.sub_warp_no_handshake)
        warp.endpoint != null -> res.getString(R.string.sub_warp_via, warp.endpoint)
        else -> res.getString(R.string.sub_warp_all)
    }
}

/** "reset" / "timed out" / "no route", like the macOS rows; anything else shows as is. */
fun SiteResult.shortReason(res: Resources): String {
    val d = detail.lowercase()
    return when {
        "could not connect" in d || "no route" in d || "unreachable" in d -> res.getString(R.string.short_no_route)
        "dns" in d -> res.getString(R.string.short_dns)
        "reset" in d -> res.getString(R.string.short_reset)
        "timed out" in d || "timeout" in d -> res.getString(R.string.short_timeout)
        else -> detail
    }
}

fun agoText(res: Resources, then: Long, now: Long): String {
    val s = ((now - then) / 1000).coerceAtLeast(0)
    return when {
        s < 20 -> res.getString(R.string.just_now)
        s < 60 -> res.getString(R.string.seconds_ago, (s / 10 * 10).toInt())
        s < 3600 -> res.getString(R.string.minutes_ago, (s / 60).toInt())
        else -> res.getString(R.string.hours_ago, (s / 3600).toInt())
    }
}

fun secondsText(res: Resources, sec: Long): String = when {
    sec < 60 -> res.getString(R.string.seconds_ago, sec.toInt())
    sec < 3600 -> res.getString(R.string.minutes_ago, (sec / 60).toInt())
    else -> res.getString(R.string.hours_ago, (sec / 3600).toInt())
}
