package io.github.arpanz.splitwire.check

/*
 * Site-list parsing (no Android APIs: unit-tested on the JVM).
 * Port of normalize_host / parse_hosts in ../windows/core/src/probe.rs.
 */

/** "https://store.steampowered.com/app/1" -> "store.steampowered.com"; null if not a host name. */
fun normalizeHost(raw: String): String? {
    var s = raw.trim()
    s.indexOf("://").let { if (it >= 0) s = s.substring(it + 3) }
    // Empty pieces are skipped, like Swift's split.
    s = s.split('/', '?', '#').firstOrNull { it.isNotEmpty() } ?: ""
    s = s.split('@').lastOrNull { it.isNotEmpty() } ?: ""
    s = s.split(':').firstOrNull { it.isNotEmpty() } ?: ""
    val host = s.lowercase().trim('.')
    val ok = host.contains('.') && host.all { it in 'a'..'z' || it in '0'..'9' || it == '.' || it == '-' }
    return if (ok) host else null
}

/** A list typed by the user (newlines, commas, spaces): normalised, de-duplicated, in order. */
fun parseHosts(text: String): List<String> =
    text.split(Regex("[,\\s]+")).mapNotNull(::normalizeHost).distinct()
