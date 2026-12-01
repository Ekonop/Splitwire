package io.github.arpanz.splitwire.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.arpanz.splitwire.BuildConfig
import io.github.arpanz.splitwire.Defaults
import io.github.arpanz.splitwire.R
import io.github.arpanz.splitwire.SplitwireApi
import io.github.arpanz.splitwire.UiState
import io.github.arpanz.splitwire.check.parseHosts

/** Plain text for host names: no autocorrect, no capitals, no smart punctuation. */
val PlainKeyboard = KeyboardOptions(
    autoCorrectEnabled = false,
    capitalization = KeyboardCapitalization.None,
    keyboardType = KeyboardType.Ascii,
)

@Composable
fun ScreenTopBar(title: String, onBack: () -> Unit, actions: @Composable () -> Unit = {}) {
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(onClick = onBack) { Icon(AppIcons.Back, stringResource(R.string.back)) }
        Spacer(Modifier.width(4.dp))
        Text(title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
        actions()
    }
}

@Composable
fun SettingsScreen(state: UiState, api: SplitwireApi, demo: Boolean, onBack: () -> Unit, onOpenApps: () -> Unit) {
    Column(
        Modifier
            .fillMaxSize()
            .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
            .imePadding(),
    ) {
        ScreenTopBar(stringResource(R.string.settings), onBack)
        Column(
            Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom))
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            ShortcutsCard(demo)
            ExcludedAppsCard(state, onOpenApps)
            SitesEditor(state, api)
            AboutCard(state, api)
        }
    }
}

@Composable
private fun ShortcutsCard(demo: Boolean) {
    val context = LocalContext.current
    var tileNote by rememberSaveable { mutableStateOf<String?>(null) }
    var homeNote by rememberSaveable { mutableStateOf<String?>(null) }
    val res = LocalResources.current
    SectionCard(stringResource(R.string.shortcuts)) {
        ShortcutRow(AppIcons.Tile, stringResource(R.string.tile_title), tileNote ?: stringResource(R.string.tile_detail)) {
            PillButton(onClick = {
                if (!demo) Shortcuts.addTile(context) { tileNote = res.getString(it) }
            }) { Text(stringResource(R.string.tile_add), fontWeight = FontWeight.SemiBold) }
        }
        Spacer(Modifier.height(8.dp))
        ShortcutRow(AppIcons.Home, stringResource(R.string.home_title), homeNote ?: stringResource(R.string.home_detail)) {
            PillButton(onClick = {
                if (!demo && !Shortcuts.pinToggle(context)) homeNote = res.getString(R.string.home_unsupported)
            }) { Text(stringResource(R.string.home_add), fontWeight = FontWeight.SemiBold) }
        }
    }
}

@Composable
private fun ShortcutRow(icon: ImageVector, title: String, detail: String, action: @Composable () -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(
            Modifier.size(44.dp).clip(RoundedCornerShape(14.dp)).background(MaterialTheme.colorScheme.surfaceContainerHighest),
            contentAlignment = Alignment.Center,
        ) { Icon(icon, null, Modifier.size(22.dp), tint = MaterialTheme.colorScheme.onSurface) }
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f).padding(end = 8.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
            AnimatedContent(detail, transitionSpec = { fadeIn() togetherWith fadeOut() }, label = "note") { Caption(it) }
        }
        action()
    }
}

@Composable
private fun SitesEditor(state: UiState, api: SplitwireApi) {
    val saved = state.sites.joinToString("\n")
    var text by rememberSaveable { mutableStateOf(saved) }
    LaunchedEffect(saved) { text = saved }
    val lines = parseHosts(text)
    val dirty = lines != state.sites

    SectionCard(stringResource(R.string.test_sites)) {
        Caption(stringResource(R.string.sites_info))
        Spacer(Modifier.height(12.dp))
        OutlinedTextField(
            value = text,
            onValueChange = { text = it },
            modifier = Modifier.fillMaxWidth(),
            textStyle = monoStyle(),
            colors = fieldColors(),
            minLines = 6,
            maxLines = 14,
            keyboardOptions = PlainKeyboard,
        )
        Caption(pluralStringResource(R.plurals.entries, lines.size, lines.size), Modifier.padding(top = 8.dp))
        // Its own line, and the buttons wrap: their labels are too long to share a row on a phone.
        FlowRow(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.End),
            itemVerticalAlignment = Alignment.CenterVertically,
        ) {
            TextButton(onClick = { text = Defaults.SITES.joinToString("\n") }, enabled = lines != Defaults.SITES) {
                Text(stringResource(R.string.restore_defaults))
            }
            TextButton(onClick = { text = saved }, enabled = dirty) { Text(stringResource(R.string.revert)) }
            Button(onClick = { api.saveSites(lines.joinToString("\n")) }, enabled = dirty && lines.isNotEmpty()) {
                Text(stringResource(R.string.save))
            }
        }
    }
}

@Composable
private fun ExcludedAppsCard(state: UiState, onOpenApps: () -> Unit) {
    SectionCard(stringResource(R.string.excluded_apps)) {
        Caption(stringResource(R.string.excluded_info))
        Spacer(Modifier.height(8.dp))
        Row(
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(16.dp))
                .clickable(onClick = onOpenApps)
                .heightIn(min = 52.dp)
                .padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text(stringResource(R.string.choose_apps), style = MaterialTheme.typography.titleMedium)
                val n = state.excludedApps.size
                Caption(if (n == 0) stringResource(R.string.excluded_none) else pluralStringResource(R.plurals.excluded_count, n, n))
            }
            Icon(AppIcons.ChevronRight, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun AboutCard(state: UiState, api: SplitwireApi) {
    val uri = LocalUriHandler.current
    val url = stringResource(R.string.github_url)
    val version = BuildConfig.VERSION_NAME
    SectionCard(stringResource(R.string.about)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(AppIcons.Brand, null, Modifier.size(36.dp), tint = MaterialTheme.colorScheme.primary)
            Spacer(Modifier.width(14.dp))
            Column {
                Text(stringResource(R.string.app_name), style = MaterialTheme.typography.titleMedium)
                Caption(stringResource(R.string.version, version))
            }
        }
        Spacer(Modifier.height(12.dp))
        Row(Modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).padding(end = 12.dp)) {
                Text(stringResource(R.string.update_checks), style = MaterialTheme.typography.titleMedium)
                Caption(stringResource(R.string.update_checks_detail))
            }
            val label = stringResource(R.string.update_checks)
            SpringSwitch(
                checked = state.updateChecks,
                onCheckedChange = api::setUpdateChecks,
                enabled = true,
                busy = false,
                modifier = Modifier.semantics { contentDescription = label },
            )
        }
        Spacer(Modifier.height(12.dp))
        Text(stringResource(R.string.about_text), style = MaterialTheme.typography.bodyMedium)
        Spacer(Modifier.height(4.dp))
        TextButton(onClick = { uri.openUri(url) }) {
            Text(stringResource(R.string.github))
            Spacer(Modifier.width(6.dp))
            Icon(AppIcons.OpenInNew, null, Modifier.size(16.dp))
        }
    }
}

@Composable
private fun monoStyle() = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace, fontSize = 13.sp, lineHeight = 19.sp)

@Composable
private fun fieldColors() = OutlinedTextFieldDefaults.colors(
    unfocusedContainerColor = MaterialTheme.colorScheme.surface,
    focusedContainerColor = MaterialTheme.colorScheme.surface,
    disabledContainerColor = MaterialTheme.colorScheme.surface,
)

@Composable
fun Caption(text: String, modifier: Modifier = Modifier, color: Color = MaterialTheme.colorScheme.onSurfaceVariant) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = color, modifier = modifier)
}
