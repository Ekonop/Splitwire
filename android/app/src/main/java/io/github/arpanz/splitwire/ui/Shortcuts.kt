package io.github.arpanz.splitwire.ui

import android.app.StatusBarManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.drawable.Icon
import android.os.Build
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import io.github.arpanz.splitwire.MainActivity
import io.github.arpanz.splitwire.R
import io.github.arpanz.splitwire.vpn.ToggleTile

/**
 * Ways to reach the switch without opening the app: the Quick Settings tile, a pinned
 * home-screen shortcut, and the static long-press shortcuts (res/xml/shortcuts.xml). They all
 * open [MainActivity] with one of the actions below, which it runs like a tap on the switch
 * (so a first turn-on can still ask for VPN consent).
 */
object Shortcuts {
    const val ACTION_ON = "io.github.arpanz.splitwire.action.ON"
    const val ACTION_OFF = "io.github.arpanz.splitwire.action.OFF"
    const val ACTION_TOGGLE = "io.github.arpanz.splitwire.action.TOGGLE"

    /** Asks Android to add the tile (13+); [onResult] gets a string resource to show. */
    fun addTile(context: Context, onResult: (Int) -> Unit) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return onResult(R.string.tile_manual)
        val sbm = context.getSystemService(StatusBarManager::class.java) ?: return onResult(R.string.tile_manual)
        try {
            sbm.requestAddTileService(
                ComponentName(context, ToggleTile::class.java),
                context.getString(R.string.app_name),
                Icon.createWithResource(context, R.drawable.ic_stat_shield),
                context.mainExecutor,
            ) { result ->
                onResult(
                    when (result) {
                        StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ADDED -> R.string.tile_added
                        StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED -> R.string.tile_already
                        StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_NOT_ADDED -> R.string.tile_detail
                        else -> R.string.tile_manual
                    },
                )
            }
        } catch (_: Exception) {
            onResult(R.string.tile_manual)
        }
    }

    /** Asks the launcher to pin a WARP on/off shortcut; false if it can't. */
    fun pinToggle(context: Context): Boolean {
        if (!ShortcutManagerCompat.isRequestPinShortcutSupported(context)) return false
        val info = ShortcutInfoCompat.Builder(context, "toggle")
            .setShortLabel(context.getString(R.string.shortcut_toggle_short))
            .setLongLabel(context.getString(R.string.shortcut_toggle_long))
            .setIcon(IconCompat.createWithResource(context, R.drawable.ic_shortcut_toggle))
            .setIntent(Intent(ACTION_TOGGLE).setClass(context, MainActivity::class.java))
            .build()
        return try { ShortcutManagerCompat.requestPinShortcut(context, info, null) } catch (_: Exception) { false }
    }
}
