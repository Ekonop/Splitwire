package io.github.arpanz.splitwire

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import io.github.arpanz.splitwire.ui.FakeApi
import io.github.arpanz.splitwire.ui.Screen
import io.github.arpanz.splitwire.ui.Shortcuts
import io.github.arpanz.splitwire.ui.SplitwireApp

/**
 * The only activity. Normally it shows the process-wide controller ([Splitwire.get]).
 * Shortcuts and the tile open it with a [Shortcuts] action, run like a tap on the switch.
 *
 * Demo mode for screenshots: launch with `--es demo <preset>` (see [FakeApi]) to show a fixed,
 * simulated state instead; the real controller is never created then. `--es screen settings`
 * (or `apps`) opens that screen.
 *
 * Debug builds only, for testing over adb without touching the screen: `--es test <cmd>` with
 * on, off, check, register, find, terms (terms only records that the person at the phone
 * accepted Cloudflare's terms; it's how they accept from the test script).
 */
class MainActivity : ComponentActivity() {
    private var fake: FakeApi? = null
    private var command by mutableStateOf<String?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val demo = intent.getStringExtra("demo")
        val api: SplitwireApi = if (demo != null) FakeApi(demo).also { fake = it } else Splitwire.get(this)
        val screen = when (intent.getStringExtra("screen")) {
            "settings" -> Screen.Settings
            "apps" -> Screen.Apps
            else -> Screen.Main
        }
        // Not when reopened from Recents: the task's first intent would run the shortcut again.
        val fromHistory = intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0
        if (savedInstanceState == null && !fromHistory) command = intent.action
        setContent {
            SplitwireApp(api, demo = demo != null, initialScreen = screen, command = command, onCommandDone = { command = null })
        }
        runTestCommand(intent)
    }

    private fun runTestCommand(intent: Intent) {
        if (!BuildConfig.DEBUG || intent.hasExtra("demo")) return
        val api = Splitwire.get(this)
        when (intent.getStringExtra("test")) {
            "on" -> api.setOn(true)
            "off" -> api.setOn(false)
            "check" -> api.checkNow()
            "terms" -> api.acceptWarpTerms()
            "register" -> api.registerWarp()
            "register-mobile" -> api.registerWarp(overMobileData = true)
            "find" -> api.findWarpEndpoint()
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        command = intent.action
        runTestCommand(intent)
        // A new demo preset (am start on the running activity) needs a fresh FakeApi and fresh UI
        // state (recreate() would restore the old screen), so restart the task.
        if (intent.hasExtra("demo") || this.intent.hasExtra("demo")) {
            startActivity(Intent(intent).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK))
        }
    }

    override fun onStart() {
        super.onStart()
        // The process can live for days behind the VPN, so check on each visit (the controller
        // limits it to once a day). Never in demo mode: no network there.
        if (fake == null) Splitwire.get(this).checkForUpdate()
    }

    override fun onDestroy() {
        fake?.close()
        super.onDestroy()
    }
}
