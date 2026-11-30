package io.github.arpanz.splitwire.warp

import java.io.ByteArrayOutputStream
import java.io.IOException

/*
 * Just enough HTTP/1.1 for the WARP API's answers (no Android APIs: unit-tested on the JVM).
 */

/** Parses a whole HTTP/1.1 response ("Connection: close", read to EOF) into (code, body). */
fun parseHttpResponse(raw: ByteArray): Pair<Int, String> {
    val split = indexOf(raw, "\r\n\r\n".toByteArray(), 0)
    if (split < 0) throw IOException(if (raw.isEmpty()) "empty answer" else "incomplete HTTP answer")
    val lines = String(raw, 0, split, Charsets.ISO_8859_1).split("\r\n")
    val code = Regex("^HTTP/\\S+ (\\d{3})").find(lines[0])?.groupValues?.get(1)?.toInt()
        ?: throw IOException("not an HTTP answer")
    val headers = lines.drop(1).mapNotNull { line ->
        line.indexOf(':').takeIf { it > 0 }?.let { line.substring(0, it).trim().lowercase() to line.substring(it + 1).trim() }
    }.toMap()
    var body = raw.copyOfRange(split + 4, raw.size)
    if (headers["transfer-encoding"]?.lowercase()?.contains("chunked") == true) body = unchunk(body)
    else headers["content-length"]?.toIntOrNull()?.let {
        if (it > body.size) throw IOException("truncated body (${body.size} of $it bytes)")
        if (it >= 0) body = body.copyOf(it)
    }
    return code to String(body, Charsets.UTF_8)
}

private fun unchunk(data: ByteArray): ByteArray {
    val out = ByteArrayOutputStream()
    var pos = 0
    while (true) {
        val eol = indexOf(data, "\r\n".toByteArray(), pos)
        if (eol < 0) throw IOException("bad chunked body")
        val size = String(data, pos, eol - pos, Charsets.ISO_8859_1).substringBefore(';').trim().toIntOrNull(16)
            ?: throw IOException("bad chunk size")
        if (size == 0) return out.toByteArray()
        val start = eol + 2
        if (start + size > data.size) throw IOException("truncated chunked body")
        out.write(data, start, size)
        pos = start + size + 2
    }
}

private fun indexOf(data: ByteArray, needle: ByteArray, from: Int): Int {
    outer@ for (i in from..data.size - needle.size) {
        for (j in needle.indices) if (data[i + j] != needle[j]) continue@outer
        return i
    }
    return -1
}
