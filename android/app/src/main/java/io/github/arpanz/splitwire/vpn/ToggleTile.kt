package io.github.arpanz.splitwire.vpn

import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import io.github.arpanz.splitwire.MainActivity
import io.github.arpanz.splitwire.Phase
import io.github.arpanz.splitwire.R
import io.github.arpanz.splitwire.Splitwire
import io.github.arpanz.splitwire.UiState
import io.github.arpanz.splitwire.ui.Shortcuts
import io.github.arpanz.splitwire.ui.warpNoReplies
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** Quick Settings tile: turns WARP on and off and shows its state. */
class ToggleTile : TileService() {
    private var watch: Job? = null

    override fun onStartListening() {
        super.onStartListening()
        watch?.cancel()
        watch = CoroutineScope(Dispatchers.Main).launch { Splitwire.get(this@ToggleTile).state.collect(::render) }
    }

    override fun onDestroy() {
        watch?.cancel()
        super.onDestroy()
    }

    override fun onStopListening() {
        watch?.cancel()
        watch = null
        super.onStopListening()
    }

    override fun onClick() {
        if (isLocked) unlockAndRun(::click) else click()
    }

    private fun click() {
        val api = Splitwire.get(this)
        val s = api.state.value
        val turningOn = !(s.phase == Phase.On || s.phase == Phase.Starting)
        // WARP's GoBackend starts its VpnService with startService, which needs the app in the
        // foreground (and VPN consent can only be asked for from an activity): turning on opens
        // the app, which turns WARP on right away.
        if (turningOn) openApp() else api.setOn(false)
    }

    private fun openApp() {
        val intent = Intent(Shortcuts.ACTION_ON).setClass(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (Build.VERSION.SDK_INT >= 34) {
            startActivityAndCollapse(PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE))
        } else {
            @Suppress("DEPRECATION")
            startActivityAndCollapse(intent)
        }
    }

    private fun render(s: UiState) {
        val tile = qsTile ?: return
        tile.label = getString(R.string.app_name)
        tile.state = when (s.phase) {
            Phase.On, Phase.Starting -> Tile.STATE_ACTIVE
            else -> Tile.STATE_INACTIVE
        }
        tile.subtitle = getString(
            when (s.phase) {
                Phase.Starting -> R.string.tile_turning_on
                Phase.Stopping -> R.string.tile_turning_off
                is Phase.Failed -> R.string.tile_failed // a tap opens the app and tries again
                Phase.NeedsPermission -> R.string.tile_permission
                Phase.On -> if (s.warpNoReplies) R.string.tile_no_reply else R.string.tile_on
                Phase.Off -> R.string.tile_off
            },
        )
        tile.updateTile()
    }

    companion object {
        /** Asks Android to refresh the tile (it only listens while the shade is open). */
        fun refresh(context: Context) {
            try { requestListeningState(context, ComponentName(context, ToggleTile::class.java)) } catch (_: Exception) { }
        }
    }
}
