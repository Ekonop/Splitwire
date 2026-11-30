package io.github.arpanz.splitwire.ui

import android.app.Activity
import android.net.VpnService
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.arpanz.splitwire.Phase
import io.github.arpanz.splitwire.SplitwireApi

enum class Screen { Main, Settings, Apps }

/**
 * Root composable: one main screen plus Settings and the excluded-apps picker, switched with
 * plain state (no navigation library). Reads [SplitwireApi.state]; every action is an intent.
 */
@Composable
fun SplitwireApp(api: SplitwireApi, demo: Boolean, initialScreen: Screen, command: String?, onCommandDone: () -> Unit) {
    SplitwireTheme {
        val state by api.state.collectAsStateWithLifecycle()
        val context = LocalContext.current
        var screen by rememberSaveable { mutableStateOf(initialScreen) }
        val saveable = rememberSaveableStateHolder()
        BackHandler(enabled = screen != Screen.Main) {
            screen = if (screen == Screen.Apps) Screen.Settings else Screen.Main
        }

        // VPN consent: launched from "Allow VPN", or right away when the user's own switch tap
        // ended in NeedsPermission.
        var vpnDenied by remember { mutableStateOf(false) }
        var userTurnedOn by remember { mutableStateOf(false) }
        val vpnLauncher = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { r ->
            if (r.resultCode == Activity.RESULT_OK) { vpnDenied = false; api.permissionGranted() } else vpnDenied = true
        }
        val allowVpn = {
            val intent = if (demo) null else VpnService.prepare(context)
            if (intent == null) api.permissionGranted() else vpnLauncher.launch(intent)
        }
        LaunchedEffect(state.phase) {
            if (state.phase == Phase.NeedsPermission && userTurnedOn) { userTurnedOn = false; allowVpn() }
            if (state.phase == Phase.On) vpnDenied = false
        }
        val setOn = { on: Boolean ->
            // Already waiting for consent: ask right away (the phase won't change to re-trigger it).
            if (on && state.phase == Phase.NeedsPermission) allowVpn()
            else {
                userTurnedOn = on
                api.setOn(on)
            }
        }
        // A shortcut or the tile opened us with an action: run it like a tap on the switch.
        LaunchedEffect(command) {
            val on = state.phase == Phase.On || state.phase == Phase.Starting
            when (command) {
                Shortcuts.ACTION_ON -> if (!on) setOn(true)
                Shortcuts.ACTION_OFF -> if (on) setOn(false)
                Shortcuts.ACTION_TOGGLE -> setOn(!on)
            }
            if (command != null) onCommandDone()
        }

        Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.surface) {
            AnimatedContent(
                targetState = screen,
                transitionSpec = {
                    val forward = targetState.ordinal > initialState.ordinal
                    (slideInHorizontally(smooth()) { if (forward) it / 3 else -it / 3 } + fadeIn(smooth()) + scaleIn(smooth(), initialScale = 0.97f))
                        .togetherWith(slideOutHorizontally(smooth()) { if (forward) -it / 5 else it / 5 } + fadeOut(smooth()) + scaleOut(smooth(), targetScale = 0.97f))
                },
                label = "screen",
            ) { s ->
                // Each screen keeps its own saved state (scroll, expanded cards) across navigation.
                saveable.SaveableStateProvider(s) {
                when (s) {
                    Screen.Main -> MainScreen(
                        state = state, api = api, onSetOn = setOn, onAllowVpn = allowVpn, vpnDenied = vpnDenied,
                        onOpenSettings = { screen = Screen.Settings },
                    )
                    Screen.Settings -> SettingsScreen(
                        state = state, api = api, demo = demo, onBack = { screen = Screen.Main },
                        onOpenApps = { screen = Screen.Apps },
                    )
                    Screen.Apps -> AppsScreen(state = state, api = api, onBack = { screen = Screen.Settings })
                }
                }
            }
        }
    }
}

