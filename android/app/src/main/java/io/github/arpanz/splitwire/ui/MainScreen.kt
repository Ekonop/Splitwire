package io.github.arpanz.splitwire.ui

import android.os.Build
import android.content.Context
import android.content.Intent
import android.provider.Settings
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.offset
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringArrayResource
import androidx.compose.ui.semantics.onLongClick
import io.github.arpanz.splitwire.WarpActivity
import io.github.arpanz.splitwire.WarpIssue
import android.view.HapticFeedbackConstants
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.foundation.Image
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.layout.ContentScale
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.arpanz.splitwire.Phase
import io.github.arpanz.splitwire.R
import io.github.arpanz.splitwire.SiteResult
import io.github.arpanz.splitwire.SplitwireApi
import io.github.arpanz.splitwire.UiState
import io.github.arpanz.splitwire.Verdict
import io.github.arpanz.splitwire.EndpointPing
import io.github.arpanz.splitwire.EndpointTest
import io.github.arpanz.splitwire.Via
import androidx.compose.foundation.clickable
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.material3.TextButton
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import kotlinx.coroutines.delay

@Composable
fun MainScreen(
    state: UiState,
    api: SplitwireApi,
    onSetOn: (Boolean) -> Unit,
    onAllowVpn: () -> Unit,
    vpnDenied: Boolean,
    onOpenSettings: () -> Unit,
) {
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .windowInsetsPadding(WindowInsets.safeDrawing)
            .padding(horizontal = 16.dp)
            .padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        TopBar(onOpenSettings)
        HeroCard(state, onSetOn, Modifier.entrance(0))

        AnimatedVisibility(state.update != null, enter = expandVertically(smooth()) + fadeIn(), exit = shrinkVertically(smooth()) + fadeOut()) {
            var last by remember { mutableStateOf(state.update) }
            state.update?.let { last = it }
            val update = last ?: return@AnimatedVisibility
            val uri = LocalUriHandler.current
            Banner(AppIcons.Download, stringResource(R.string.update_available, update.version), MaterialTheme.colorScheme.onSurface) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    PillButton(onClick = { runCatching { uri.openUri(update.url) } }) {
                        Text(stringResource(R.string.update_download), fontWeight = FontWeight.SemiBold)
                    }
                    IconButton(onClick = api::dismissUpdate) {
                        Icon(AppIcons.Close, stringResource(R.string.update_dismiss), Modifier.size(20.dp))
                    }
                }
            }
        }

        // The hero card says what went wrong; this holds its steps and buttons (shown once).
        val heroIssue = state.heroIssue
        val context = LocalContext.current
        AnimatedVisibility(heroIssue != null && hasActions(heroIssue, state.heroDetail(heroIssue)), enter = expandVertically(smooth()) + fadeIn(), exit = shrinkVertically(smooth()) + fadeOut()) {
            // The last problem stays while the panel animates out.
            var last by remember { mutableStateOf(heroIssue) }
            if (heroIssue != null) last = heroIssue
            val issue = last ?: return@AnimatedVisibility
            IssueCard(
                issue = issue, setup = false, detail = state.heroDetail(issue), showHeader = false,
                accent = if (state.phase is Phase.Failed) LocalStatusColors.current.bad else LocalStatusColors.current.warn,
                enabled = !state.busy,
                onAction = { action ->
                    when (action) {
                        IssueAction.TRY_AGAIN, IssueAction.MOBILE_DATA -> onSetOn(true)
                        IssueAction.TRY_OTHER_ADDRESSES -> api.findWarpEndpoint()
                        IssueAction.OPEN_VPN_SETTINGS -> openVpnSettings(context)
                    }
                },
            )
        }
        AnimatedVisibility(state.phase == Phase.NeedsPermission, enter = expandVertically(smooth()) + fadeIn(), exit = shrinkVertically(smooth()) + fadeOut()) {
            Banner(
                AppIcons.Info,
                stringResource(if (vpnDenied) R.string.permission_denied else R.string.permission_text),
                MaterialTheme.colorScheme.onSurface,
            ) {
                PillButton(onClick = onAllowVpn) { Text(stringResource(R.string.allow_vpn)) }
            }
        }

        WarpCard(state, api, onSetOn, Modifier.entrance(1))
        AnimatedVisibility(state.warpReady, enter = expandVertically(smooth()) + fadeIn(), exit = shrinkVertically(smooth()) + fadeOut()) {
            SitesCard(state, onCheck = api::checkNow, Modifier.entrance(2))
        }
    }
}

@Composable
private fun TopBar(onOpenSettings: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .padding(top = 8.dp, bottom = 4.dp, start = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            Modifier.size(34.dp).clip(RoundedCornerShape(10.dp)).background(MaterialTheme.colorScheme.onSurface),
            contentAlignment = Alignment.Center,
        ) { Icon(AppIcons.Brand, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.surface) }
        Spacer(Modifier.width(12.dp))
        Text(
            stringResource(R.string.app_name),
            style = MaterialTheme.typography.titleLarge,
            fontWeight = FontWeight.ExtraBold,
            letterSpacing = (-0.5).sp,
        )
        Spacer(Modifier.weight(1f))
        Panel(onClick = onOpenSettings, radius = 22.dp, color = MaterialTheme.colorScheme.surfaceContainerLow) {
            Box(Modifier.size(44.dp), contentAlignment = Alignment.Center) {
                Icon(AppIcons.Settings, stringResource(R.string.settings), Modifier.size(22.dp), tint = MaterialTheme.colorScheme.onSurface)
            }
        }
    }
}

@Composable
private fun lookTint(look: Look): Color {
    val s = LocalStatusColors.current
    val c = MaterialTheme.colorScheme
    return when (look) {
        Look.OFF -> c.onSurfaceVariant
        Look.BUSY, Look.BRAND -> c.onSurface
        Look.GOOD -> s.good
        Look.WARN -> s.warn
        Look.BAD -> s.bad
    }
}

@Composable
private fun HeroCard(state: UiState, onSetOn: (Boolean) -> Unit, modifier: Modifier) {
    val res = LocalResources.current
    val look = state.look
    val tint by animateColorAsState(lookTint(look), smooth(), label = "tint")
    val checked = state.phase == Phase.On || state.phase == Phase.Starting
    // Locked while turning on, so a stray tap can't cancel a 3-minute search: "Stop" does that.
    // Turning WARP on needs terms accepted and a registered device.
    val canToggle = when (state.phase) {
        Phase.On -> true
        Phase.Starting, Phase.Stopping -> false
        else -> !state.busy && state.warpReady
    }
    val view = LocalView.current
    val toggle = { on: Boolean ->
        val feedback = if (Build.VERSION.SDK_INT >= 34) {
            if (on) HapticFeedbackConstants.TOGGLE_ON else HapticFeedbackConstants.TOGGLE_OFF
        } else HapticFeedbackConstants.CONTEXT_CLICK
        view.performHapticFeedback(feedback)
        onSetOn(on)
    }
    val headline = state.headline(res)
    val switchDesc = res.getString(R.string.switch_desc, res.getString(R.string.mode_warp))

    // The whole card is the switch's touch target.
    Panel(onClick = { toggle(!checked) }, enabled = canToggle, modifier = modifier.fillMaxWidth(), radius = 32.dp) {
        Column(Modifier.padding(20.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                StatusOrb(tint, live = look == Look.GOOD, busy = state.busy || state.phase == Phase.Starting) {
                    StatusShield(look, tint, glyph = MaterialTheme.colorScheme.surfaceContainerLow, size = 38)
                }
                Spacer(Modifier.weight(1f))
                SpringSwitch(
                    checked = checked,
                    onCheckedChange = toggle,
                    enabled = canToggle,
                    busy = state.busy,
                    modifier = Modifier.semantics {
                        contentDescription = switchDesc
                        stateDescription = headline
                    },
                )
            }
            Spacer(Modifier.height(18.dp))
            // Word roll: the new headline slides up into place.
            AnimatedContent(
                targetState = headline,
                transitionSpec = {
                    (slideInVertically(bouncy()) { it } + fadeIn()) togetherWith (slideOutVertically(smooth()) { -it } + fadeOut()) using
                        SizeTransform(clip = true)
                },
                label = "headline",
            ) { h ->
                Text(
                    h,
                    style = MaterialTheme.typography.headlineMedium,
                    fontWeight = FontWeight.ExtraBold,
                    letterSpacing = (-0.8).sp,
                    color = MaterialTheme.colorScheme.onSurface,
                )
            }
            Spacer(Modifier.height(4.dp))
            AnimatedContent(state.subline(res), transitionSpec = { fadeIn(smooth()) togetherWith fadeOut(smooth()) }, label = "sub") { sub ->
                Text(sub, style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            AnimatedVisibility(
                state.phase == Phase.On && state.warp.handshakeAgeSec != null,
                enter = expandVertically(smooth()) + fadeIn(),
                exit = shrinkVertically(smooth()) + fadeOut(),
            ) {
                Row(Modifier.padding(top = 14.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    state.warp.handshakeAgeSec?.let {
                        Chip(stringResource(R.string.chip_last_reply, secondsText(res, it)))
                    }
                }
            }
            // Turning on: a progress line (filling up during a search) and the only way to cancel.
            AnimatedVisibility(
                state.phase == Phase.Starting,
                enter = expandVertically(smooth()) + fadeIn(),
                exit = shrinkVertically(smooth()) + fadeOut(),
            ) {
                Column(Modifier.padding(top = 14.dp)) {
                    val progress = state.searchProgress
                    val c = MaterialTheme.colorScheme
                    if (progress != null) {
                        val shown by animateFloatAsState(progress, smooth(), label = "search")
                        LinearProgressIndicator(
                            progress = { shown },
                            modifier = Modifier.fillMaxWidth().height(6.dp).clip(CircleShape),
                            color = c.onSurface, trackColor = c.surfaceContainerHighest,
                            drawStopIndicator = {},
                        )
                    } else {
                        LinearProgressIndicator(
                            Modifier.fillMaxWidth().height(6.dp).clip(CircleShape),
                            color = c.onSurface, trackColor = c.surfaceContainerHighest,
                        )
                    }
                    TextButton(
                        onClick = { toggle(false) },
                        modifier = Modifier.padding(top = 4.dp).offset(x = (-12).dp),
                    ) { Text(stringResource(R.string.stop), fontWeight = FontWeight.SemiBold) }
                }
            }
        }
    }
}

/** Shield whose shape/glyph follows [look]; pops between states. */
@Composable
fun StatusShield(look: Look, tint: Color, glyph: Color, size: Int) {
    AnimatedContent(
        targetState = look,
        transitionSpec = { (scaleIn(bouncy(), initialScale = 0.6f) + fadeIn()) togetherWith (scaleOut(smooth(), targetScale = 0.6f) + fadeOut()) },
        label = "shield",
    ) { l ->
        Box(Modifier.size(size.dp), contentAlignment = Alignment.Center) {
            val m = Modifier.size(size.dp)
            when (l) {
                Look.OFF -> Icon(AppIcons.ShieldOff, null, m, tint = tint)
                Look.BUSY -> Icon(AppIcons.ShieldOutline, null, m, tint = tint)
                Look.BRAND -> Icon(AppIcons.Brand, null, m, tint = tint)
                Look.GOOD, Look.WARN, Look.BAD -> {
                    Icon(AppIcons.Shield, null, m, tint = tint)
                    val g = when (l) { Look.GOOD -> AppIcons.GlyphCheck; Look.WARN -> AppIcons.GlyphBang; else -> AppIcons.GlyphCross }
                    Icon(g, null, m, tint = glyph)
                }
            }
        }
    }
}

@Composable
fun Banner(icon: ImageVector, text: String, color: Color, action: (@Composable () -> Unit)? = null) {
    Panel(Modifier.fillMaxWidth(), radius = 24.dp, border = color.copy(alpha = 0.35f)) {
        Row(Modifier.padding(start = 16.dp, end = 10.dp, top = 12.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(34.dp).clip(CircleShape).background(color.copy(alpha = 0.14f)), contentAlignment = Alignment.Center) {
                Icon(icon, null, Modifier.size(18.dp), tint = color)
            }
            Spacer(Modifier.width(12.dp))
            Text(
                text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier
                    .weight(1f)
                    .padding(end = 8.dp),
            )
            action?.invoke()
        }
    }
}

@Composable
fun SectionCard(
    title: String,
    modifier: Modifier = Modifier,
    trailing: @Composable () -> Unit = {},
    content: @Composable () -> Unit,
) {
    Panel(modifier.fillMaxWidth()) {
        Column(Modifier.padding(start = 20.dp, end = 12.dp, top = 8.dp, bottom = 18.dp)) {
            Row(Modifier.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                SectionTitle(title, Modifier.weight(1f))
                trailing()
            }
            Column(Modifier.padding(end = 8.dp)) { content() }
        }
    }
}

@Composable
private fun SectionTitle(title: String, modifier: Modifier = Modifier) = Text(
    title,
    style = MaterialTheme.typography.titleMedium,
    fontWeight = FontWeight.Bold,
    letterSpacing = (-0.2).sp,
    color = MaterialTheme.colorScheme.onSurface,
    modifier = modifier,
)

// MARK: Test sites

/** Collapsed to a one-line summary by default; tap the header to expand. */
@Composable
private fun SitesCard(state: UiState, onCheck: () -> Unit, modifier: Modifier) {
    val on = state.phase == Phase.On
    var open by rememberSaveable { mutableStateOf(false) }
    // Expanding near the bottom of the screen scrolls the new rows into view.
    val reveal = remember { BringIntoViewRequester() }
    LaunchedEffect(open) {
        if (open) { delay(120); reveal.bringIntoView() }
    }
    val s = LocalStatusColors.current
    val c = MaterialTheme.colorScheme
    val pass = state.passCount
    val total = state.results.size
    val (summary, summaryColor) = when {
        !on -> stringResource(R.string.sites_summary_off) to c.onSurfaceVariant
        total == 0 -> stringResource(R.string.sites_checking) to c.onSurfaceVariant
        else -> stringResource(R.string.sites_summary, pass, total) to when (pass) {
            total -> s.good
            0 -> s.bad
            else -> s.warn
        }
    }
    Panel(modifier.fillMaxWidth()) {
        Column {
            Panel(
                onClick = { open = !open },
                radius = 28.dp,
                color = Color.Transparent,
                border = Color.Transparent,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Row(
                    Modifier.heightIn(min = 64.dp).padding(start = 20.dp, end = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    SectionTitle(stringResource(R.string.test_sites))
                    Spacer(Modifier.width(10.dp))
                    AnimatedContent(summary, transitionSpec = { fadeIn(smooth()) togetherWith fadeOut(smooth()) }, label = "summary") {
                        Chip(it, color = summaryColor, background = summaryColor.copy(alpha = 0.12f))
                    }
                    Spacer(Modifier.weight(1f))
                    AnimatedVisibility(open && on, enter = fadeIn() + scaleIn(bouncy()), exit = fadeOut() + scaleOut(smooth())) {
                        Box(Modifier.size(44.dp), contentAlignment = Alignment.Center) {
                            if (state.checking) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = c.onSurface)
                            else IconButton(onClick = onCheck) {
                                Icon(AppIcons.Refresh, stringResource(R.string.check_now), Modifier.size(20.dp))
                            }
                        }
                    }
                    Box(Modifier.size(44.dp), contentAlignment = Alignment.Center) {
                        SpringRotate(if (open) 90f else 0f) {
                            Icon(AppIcons.ChevronRight, stringResource(R.string.expand), Modifier.size(22.dp), tint = c.onSurfaceVariant)
                        }
                    }
                }
            }
            AnimatedVisibility(open, enter = expandVertically(smooth()) + fadeIn(smooth()), exit = shrinkVertically(smooth()) + fadeOut(smooth())) {
                Column(Modifier.bringIntoViewRequester(reveal).padding(start = 20.dp, end = 20.dp, bottom = 16.dp)) {
                    Hairline(Modifier.fillMaxWidth())
                    Spacer(Modifier.height(8.dp))
                    val showResults = on && state.results.isNotEmpty()
                    val pending = (on || state.phase == Phase.Starting) && !showResults
                    if (showResults) state.results.forEachIndexed { i, r -> SiteRow(r.host, r, pending = false, Modifier.entrance(i)) }
                    else state.sites.forEach { h -> SiteRow(h, null, pending) }
                    if (on && state.lastCheck != null) {
                        Spacer(Modifier.height(6.dp))
                        AgoLabel(state.lastCheck)
                    }
                    if (!on && state.phase != Phase.Starting) {
                        Spacer(Modifier.height(8.dp))
                        Caption(stringResource(R.string.sites_hint_off))
                    }
                }
            }
        }
    }
}

/** "40 s ago", re-rendered on its own every few seconds so the card doesn't recompose. */
@Composable
private fun AgoLabel(then: Long) {
    val res = LocalResources.current
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(then) {
        while (true) { now = System.currentTimeMillis(); delay(5_000) }
    }
    Caption(stringResource(R.string.checked_through_warp, agoText(res, then, now)))
}

@Composable
private fun SiteRow(host: String, result: SiteResult?, pending: Boolean, modifier: Modifier = Modifier) {
    val s = LocalStatusColors.current
    // Only Open or Blocked; why it didn't open shows on long-press.
    val open = result?.verdict == Verdict.PASS
    val color = when {
        result == null -> MaterialTheme.colorScheme.outline
        open -> s.good
        else -> s.bad
    }
    val label = result?.let { stringResource(if (open) R.string.verdict_open else R.string.verdict_blocked) }
    val reason = result?.reason?.takeIf { !open }?.let { stringResource(reasonText(it)) }
    var showReason by rememberSaveable(host) { mutableStateOf(false) }
    val showWhy = stringResource(R.string.site_show_reason)
    Column(
        modifier
            .fillMaxWidth()
            .heightIn(min = 44.dp)
            .then(
                if (reason == null) Modifier
                else Modifier
                    .pointerInput(reason) { detectTapGestures(onLongPress = { showReason = !showReason }) }
                    .semantics { onLongClick(showWhy) { showReason = !showReason; true } },
            )
            .semantics(mergeDescendants = true) {},
        verticalArrangement = Arrangement.Center,
    ) {
        Row(Modifier.heightIn(min = 44.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(22.dp), contentAlignment = Alignment.Center) {
                when {
                    result != null -> Box(Modifier.size(10.dp).clip(CircleShape).background(color).semantics { contentDescription = label.orEmpty() })
                    pending -> CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.outline)
                    else -> Box(Modifier.size(10.dp).clip(CircleShape).background(color.copy(alpha = 0.4f)))
                }
            }
            Spacer(Modifier.width(10.dp))
            Text(
                host,
                style = MaterialTheme.typography.bodyLarge,
                fontWeight = FontWeight.Medium,
                color = if (result == null) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
                overflow = TextOverflow.MiddleEllipsis,
                modifier = Modifier.weight(1f),
            )
            if (label != null) {
                Spacer(Modifier.width(8.dp))
                Text(
                    label,
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = color,
                    maxLines = 1,
                )
            }
        }
        AnimatedVisibility(showReason && reason != null) {
            Caption(reason.orEmpty(), Modifier.padding(start = 32.dp, bottom = 6.dp))
        }
    }
}

// MARK: WARP

@Composable
private fun WarpCard(state: UiState, api: SplitwireApi, onSetOn: (Boolean) -> Unit, modifier: Modifier) {
    val w = state.warp
    val res = LocalResources.current
    val context = LocalContext.current
    val s = LocalStatusColors.current
    val c = MaterialTheme.colorScheme
    // "Agree and turn on": once the device is set up, turn WARP on (asks for VPN consent the
    // first time). A failed setup cancels it; the problem card's buttons start it again.
    var turnOnWhenReady by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(w.registered, w.activity, w.issue) {
        if (!turnOnWhenReady || w.activity != null) return@LaunchedEffect
        if (w.registered) {
            turnOnWhenReady = false
            onSetOn(true)
        } else if (w.issue != null) {
            turnOnWhenReady = false // setup failed; the card says why
        }
    }
    val setUp = { overMobileData: Boolean ->
        api.acceptWarpTerms()
        turnOnWhenReady = true
        api.registerWarp(overMobileData)
    }
    val issue = state.cardIssue
    val onAction = { action: IssueAction ->
        when (action) {
            IssueAction.TRY_AGAIN -> if (w.registered) onSetOn(true) else setUp(false)
            IssueAction.MOBILE_DATA -> setUp(true)
            IssueAction.TRY_OTHER_ADDRESSES -> api.findWarpEndpoint()
            IssueAction.OPEN_VPN_SETTINGS -> openVpnSettings(context)
        }
    }
    SectionCard(title = stringResource(R.string.warp_title), modifier = modifier) {
        AnimatedContent(
            targetState = if (w.registered) 1 else 0,
            transitionSpec = { (fadeIn(smooth()) + scaleIn(smooth(), initialScale = 0.96f)) togetherWith fadeOut(smooth()) using SizeTransform(clip = false) },
            label = "warpStage",
        ) { stage ->
            Column {
                when (stage) {
                    0 -> {
                        val text = buildAnnotatedString {
                            append(stringResource(R.string.warp_terms_text))
                            withLink(
                                LinkAnnotation.Url(
                                    stringResource(R.string.warp_terms_url),
                                    TextLinkStyles(SpanStyle(color = c.onSurface, fontWeight = FontWeight.SemiBold, textDecoration = TextDecoration.Underline)),
                                ),
                            ) { append(stringResource(R.string.warp_terms_link)) }
                            append(".")
                        }
                        Text(text, style = MaterialTheme.typography.bodyMedium, color = c.onSurfaceVariant)
                        // After a failed setup, its card (below) holds the buttons instead.
                        val settingUp = w.activity as? WarpActivity.SettingUp
                        AnimatedVisibility(issue == null || settingUp != null) {
                            Column {
                                Spacer(Modifier.height(14.dp))
                                PillButton(onClick = { setUp(false) }, enabled = settingUp == null) {
                                    if (settingUp != null) {
                                        CircularProgressIndicator(Modifier.size(16.dp), color = LocalContentColor.current, strokeWidth = 2.dp)
                                        Spacer(Modifier.width(10.dp))
                                        Text(
                                            stringResource(if (settingUp.overMobileData) R.string.warp_setting_up_mobile else R.string.warp_setting_up),
                                            fontWeight = FontWeight.SemiBold,
                                        )
                                    } else {
                                        Text(stringResource(R.string.warp_agree_turn_on), fontWeight = FontWeight.SemiBold)
                                    }
                                }
                            }
                        }
                        CardIssue(issue, setup = true, state = state, onAction = onAction)
                    }
                    else -> {
                        val phase = state.phase
                        val (icon, color, title) = when {
                            phase is Phase.Failed -> Triple(AppIcons.CloudOutline, s.bad, stringResource(copyFor(phase.issue).title))
                            phase == Phase.NeedsPermission -> Triple(AppIcons.CloudOutline, s.warn, stringResource(R.string.warp_waiting_ok))
                            phase == Phase.Starting -> Triple(AppIcons.Cloud, s.warn, stringResource(R.string.warp_connecting))
                            phase == Phase.Stopping -> Triple(AppIcons.CloudOutline, c.onSurfaceVariant, stringResource(R.string.headline_stopping))
                            state.warpConnected -> Triple(AppIcons.CloudDone, s.good, stringResource(R.string.warp_connected))
                            state.warpNoReplies -> Triple(AppIcons.Cloud, s.warn, stringResource(R.string.warp_no_reply))
                            phase == Phase.On -> Triple(AppIcons.Cloud, s.warn, stringResource(R.string.warp_connecting))
                            else -> Triple(AppIcons.CloudOutline, c.onSurfaceVariant, stringResource(R.string.warp_ready))
                        }
                        val on = phase == Phase.On
                        val endpoint = w.endpoint?.let { stringResource(R.string.warp_endpoint, it) } ?: stringResource(R.string.warp_endpoint_default)
                        val via = w.via?.let { stringResource(viaLabel(it)) }
                        val detail = when {
                            on && via != null -> endpoint + "\n" + stringResource(R.string.warp_via, via)
                            phase == Phase.Off -> endpoint + "\n" + stringResource(R.string.warp_ready_detail)
                            else -> endpoint
                        }
                        WarpStatusRow(icon, color, title, detail, busy = false)
                        Spacer(Modifier.height(14.dp))
                        // While turning on, the hero card shows the progress; otherwise the button
                        // morphs into a progress line while testing.
                        val busyText = w.activity?.takeIf { phase != Phase.Starting }?.let { state.startingText(res) }
                        AnimatedContent(
                            targetState = busyText,
                            transitionSpec = { (fadeIn(smooth()) + scaleIn(bouncy(), initialScale = 0.92f)) togetherWith fadeOut(smooth()) using SizeTransform(clip = false) },
                            label = "warpBusy",
                        ) { busy ->
                            if (busy != null) {
                                Column(Modifier.fillMaxWidth().padding(vertical = 6.dp)) {
                                    LinearProgressIndicator(
                                        Modifier.fillMaxWidth().height(6.dp).clip(CircleShape),
                                        color = c.onSurface, trackColor = c.surfaceContainerHighest,
                                    )
                                    Spacer(Modifier.height(10.dp))
                                    Caption(busy)
                                }
                            } else {
                                Column {
                                    PillButton(onClick = api::testWarpEndpoints, primary = false, enabled = !state.busy) {
                                        Icon(AppIcons.Speed, null, Modifier.size(18.dp))
                                        Spacer(Modifier.width(8.dp))
                                        Text(stringResource(R.string.warp_test), fontWeight = FontWeight.SemiBold)
                                    }
                                    Spacer(Modifier.height(10.dp))
                                    Caption(stringResource(if (on) R.string.warp_test_hint_on else R.string.warp_test_hint))
                                }
                            }
                        }
                        EndpointList(
                            test = w.test,
                            current = w.endpoint,
                            on = on,
                            enabled = w.activity == null && !state.busy,
                            onPick = api::useWarpEndpoint,
                        )
                        CardIssue(issue, setup = false, state = state, onAction = onAction)
                        // Nothing answered the last test (and no card offers it): offer the slow search.
                        AnimatedVisibility(state.offerSearchLink) {
                            TextButton(onClick = api::findWarpEndpoint, enabled = !state.busy, modifier = Modifier.padding(top = 6.dp)) {
                                Icon(AppIcons.Search, null, Modifier.size(18.dp))
                                Spacer(Modifier.width(8.dp))
                                Text(stringResource(R.string.try_other_addresses))
                            }
                        }
                    }
                }
            }
        }
    }
}

/** The WARP card's problem, if any, animated in and out (the last one stays while it leaves). */
@Composable
private fun CardIssue(issue: WarpIssue?, setup: Boolean, state: UiState, onAction: (IssueAction) -> Unit) {
    AnimatedVisibility(issue != null, enter = expandVertically(smooth()) + fadeIn(), exit = shrinkVertically(smooth()) + fadeOut()) {
        var last by remember { mutableStateOf(issue) }
        if (issue != null) last = issue
        val shown = last ?: return@AnimatedVisibility
        Column {
            Spacer(Modifier.height(16.dp))
            IssueCard(
                issue = shown, setup = setup, detail = state.cardDetail(shown), showHeader = true,
                accent = LocalStatusColors.current.warn, enabled = !state.busy && state.warp.activity == null, onAction = onAction,
            )
        }
    }
}

private fun viaLabel(via: Via) = when (via) {
    Via.WIFI -> R.string.via_wifi
    Via.MOBILE -> R.string.via_mobile
    Via.ETHERNET -> R.string.via_ethernet
    Via.OTHER -> R.string.via_other
}

/**
 * The last endpoint test: the fastest addresses from this network, each with its round trip
 * and a bar to compare them at a glance. Tapping one connects through it.
 */
@Composable
private fun EndpointList(test: EndpointTest?, current: String?, on: Boolean, enabled: Boolean, onPick: (String) -> Unit) {
    val c = MaterialTheme.colorScheme
    AnimatedVisibility(test != null && test.rows.isNotEmpty(), enter = expandVertically(smooth()) + fadeIn(), exit = shrinkVertically(smooth()) + fadeOut()) {
        var last by remember { mutableStateOf(test) }
        if (test != null && test.rows.isNotEmpty()) last = test
        val t = last ?: return@AnimatedVisibility
        val slowest = t.rows.mapNotNull { it.rttMs }.maxOrNull() ?: 1
        Column {
            Spacer(Modifier.height(14.dp))
            Panel(color = c.surfaceContainerHigh, radius = 20.dp) {
                Column(Modifier.padding(start = 16.dp, end = 12.dp, top = 12.dp, bottom = 8.dp)) {
                    Text(stringResource(R.string.endpoints_title), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Bold)
                    Caption(stringResource(R.string.endpoints_answered, t.answered, t.tried))
                    Spacer(Modifier.height(6.dp))
                    for (row in t.rows) {
                        EndpointRow(row, slowest, isCurrent = row.endpoint == current, on = on, enabled = enabled, onPick = onPick)
                    }
                    Caption(stringResource(R.string.endpoints_hint), Modifier.padding(top = 6.dp, bottom = 6.dp, end = 4.dp))
                }
            }
        }
    }
}

@Composable
private fun EndpointRow(row: EndpointPing, slowest: Int, isCurrent: Boolean, on: Boolean, enabled: Boolean, onPick: (String) -> Unit) {
    val s = LocalStatusColors.current
    val c = MaterialTheme.colorScheme
    val rtt = row.rttMs
    val color = when {
        rtt == null -> c.outline
        rtt < 80 -> s.good
        rtt < 180 -> s.warn
        else -> s.bad
    }
    val pickable = enabled && !(isCurrent && on)
    val latency = if (rtt != null) stringResource(R.string.endpoint_ms, rtt) else stringResource(R.string.endpoint_silent)
    // The clickable merges the row's texts (endpoint, In use/Saved, latency) for TalkBack.
    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .clickable(enabled = pickable, onClickLabel = stringResource(R.string.endpoint_use)) { onPick(row.endpoint) }
            .heightIn(min = 48.dp)
            .padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(10.dp).clip(CircleShape).background(color))
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(
                row.endpoint,
                style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                fontWeight = if (isCurrent) FontWeight.Bold else FontWeight.Medium,
                color = if (rtt == null) c.onSurfaceVariant else c.onSurface,
                maxLines = 1,
            )
            if (isCurrent) {
                Text(
                    stringResource(if (on) R.string.endpoint_in_use else R.string.endpoint_saved),
                    style = MaterialTheme.typography.labelSmall,
                    color = c.onSurfaceVariant,
                )
            }
        }
        // Relative to the slowest row: enough to compare without reading numbers.
        if (rtt != null) {
            Box(Modifier.width(44.dp).height(4.dp).clip(CircleShape).background(c.surfaceContainerHighest)) {
                Box(Modifier.fillMaxWidth((rtt.toFloat() / slowest).coerceIn(0.08f, 1f)).height(4.dp).clip(CircleShape).background(color))
            }
            Spacer(Modifier.width(10.dp))
        }
        Text(
            latency,
            style = MaterialTheme.typography.labelLarge,
            fontWeight = FontWeight.SemiBold,
            color = if (rtt == null) c.onSurfaceVariant else color,
            modifier = Modifier.widthIn(min = 52.dp),
            textAlign = TextAlign.End,
        )
    }
}

@Composable
private fun WarpStatusRow(icon: ImageVector, color: Color, title: String, detail: String, busy: Boolean) {
    val tint by animateColorAsState(color, smooth(), label = "warpTint")
    Row(verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(44.dp).clip(RoundedCornerShape(14.dp)).background(tint.copy(alpha = 0.14f)), contentAlignment = Alignment.Center) {
            if (busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onSurface)
            else Icon(icon, null, Modifier.size(24.dp), tint = tint)
        }
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, color = MaterialTheme.colorScheme.onSurface)
            Text(detail, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/** Whether a hero problem has anything to show below the hero (steps, buttons or details). */
private fun hasActions(issue: WarpIssue, detail: String?): Boolean {
    val copy = copyFor(issue)
    return copy.steps != null || copy.primary != null || copy.secondary != null || detail != null
}

/** Android's VPN settings, where another app's "Always-on VPN" is turned off. */
fun openVpnSettings(context: Context) {
    runCatching {
        context.startActivity(Intent(Settings.ACTION_VPN_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }.onFailure { runCatching { context.startActivity(Intent(Settings.ACTION_WIRELESS_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) } }
}

/**
 * One problem, one card: the mobile-data picture (setup only), title and body ([showHeader]:
 * false when the hero card already shows them), numbered steps, at most two buttons, and a
 * "What does this mean?" line that shows the raw [detail] (local text only, no links).
 */
@Composable
fun IssueCard(
    issue: WarpIssue,
    setup: Boolean,
    detail: String?,
    showHeader: Boolean,
    accent: Color,
    enabled: Boolean,
    onAction: (IssueAction) -> Unit,
) {
    val c = MaterialTheme.colorScheme
    val copy = copyFor(issue, setup)
    Panel(Modifier.fillMaxWidth(), color = c.surfaceContainerHigh, radius = 24.dp, border = accent.copy(alpha = 0.35f)) {
        Column(Modifier.padding(start = 18.dp, end = 18.dp, top = 16.dp, bottom = 12.dp)) {
            if (copy.picture) {
                Image(
                    painterResource(R.drawable.illustration_mobile_data),
                    contentDescription = stringResource(R.string.mobile_data_picture),
                    colorFilter = ColorFilter.tint(c.onSurface),
                    contentScale = ContentScale.Fit,
                    modifier = Modifier.fillMaxWidth().height(96.dp),
                )
                Spacer(Modifier.height(16.dp))
            }
            if (showHeader) {
                Row(verticalAlignment = Alignment.Top) {
                    if (!copy.picture) {
                        Icon(AppIcons.Warning, null, Modifier.padding(top = 2.dp, end = 10.dp).size(18.dp), tint = accent)
                    }
                    Text(stringResource(copy.title), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                }
                copy.body?.let {
                    Spacer(Modifier.height(6.dp))
                    Text(stringResource(it), style = MaterialTheme.typography.bodyMedium, color = c.onSurfaceVariant)
                }
            }
            copy.steps?.let { steps ->
                if (showHeader) Spacer(Modifier.height(14.dp))
                Steps(stringArrayResource(steps).toList())
            }
            val buttons = listOfNotNull(copy.primary, copy.secondary)
            if (buttons.isNotEmpty()) {
                Spacer(Modifier.height(if (showHeader || copy.steps != null) 16.dp else 4.dp))
                // Wraps to a second line when both buttons don't fit (e.g. "Set up over mobile data").
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    buttons.forEachIndexed { i, action ->
                        PillButton(onClick = { onAction(action) }, primary = i == 0, enabled = enabled) {
                            if (action == IssueAction.MOBILE_DATA) {
                                Icon(AppIcons.Cellular, null, Modifier.size(18.dp))
                                Spacer(Modifier.width(8.dp))
                            }
                            Text(stringResource(labelFor(action, issue)), fontWeight = FontWeight.SemiBold, maxLines = 1)
                        }
                    }
                }
            }
            if (detail != null) WhatDoesThisMean(detail)
            else if (buttons.isNotEmpty() || copy.steps != null || showHeader) Spacer(Modifier.height(4.dp))
        }
    }
}

/** Numbered steps, each a number in a small circle and one short sentence. */
@Composable
private fun Steps(steps: List<String>) {
    val c = MaterialTheme.colorScheme
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        steps.forEachIndexed { i, step ->
            Row(verticalAlignment = Alignment.Top) {
                Box(
                    Modifier.size(22.dp).clip(CircleShape).background(c.onSurface),
                    contentAlignment = Alignment.Center,
                ) { Text("${i + 1}", style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.Bold, color = c.surface) }
                Spacer(Modifier.width(12.dp))
                Text(step, style = MaterialTheme.typography.bodyMedium, color = c.onSurface, modifier = Modifier.padding(top = 1.dp))
            }
        }
    }
}

/** "What does this mean?": opens a small grey "Technical details" line. */
@Composable
private fun WhatDoesThisMean(detail: String) {
    var open by rememberSaveable { mutableStateOf(false) }
    Column {
        TextButton(onClick = { open = !open }, modifier = Modifier.offset(x = (-12).dp)) {
            Text(stringResource(R.string.what_does_this_mean))
            Spacer(Modifier.width(4.dp))
            SpringRotate(if (open) 90f else 0f) { Icon(AppIcons.ChevronRight, null, Modifier.size(18.dp)) }
        }
        AnimatedVisibility(open) {
            Caption(stringResource(R.string.technical_details, detail), Modifier.padding(bottom = 6.dp), color = MaterialTheme.colorScheme.outline)
        }
    }
}
