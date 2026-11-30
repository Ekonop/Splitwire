package io.github.arpanz.splitwire.check

import io.github.arpanz.splitwire.SiteResult
import io.github.arpanz.splitwire.Verdict
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import java.io.IOException
import java.io.InputStream
import java.net.ConnectException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.NoRouteToHostException
import java.net.Socket
import java.net.SocketTimeoutException
import java.net.UnknownHostException
import java.security.cert.CertificateException
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SNIHostName
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory

/*
 * Health checks: HTTPS HEAD to https://host/ from this app, which is inside the WARP tunnel,
 * so they test what the phone gets through WARP. Same verdicts as the macOS/Windows curl
 * checks: any HTTP answer = pass; reset or timeout after the TLS hello = blocked (what SNI
 * filtering looks like); DNS or TCP failure = unreachable (an IP block or no network).
 */

private const val CONNECT_TIMEOUT_MS = 5_000
private const val READ_TIMEOUT_MS = 8_000

/** A failure in a known stage, already classified. */
private class ProbeFailure(val verdict: Verdict, val detail: String) : Exception(detail)

/** All hosts in parallel; input order kept. */
suspend fun probeAll(hosts: List<String>): List<SiteResult> = coroutineScope {
    hosts.map { async(Dispatchers.IO) { probe(it) } }.awaitAll()
}

/** Opens https://[host]/ and sends a HEAD request. */
fun probe(host: String): SiteResult {
    var connected = false
    val sock = Socket()
    return try {
        sock.soTimeout = READ_TIMEOUT_MS
        val addr = try { InetAddress.getByName(host) } catch (_: UnknownHostException) {
            throw ProbeFailure(Verdict.UNREACHABLE, "DNS lookup failed")
        }
        sock.connect(InetSocketAddress(addr, 443), CONNECT_TIMEOUT_MS)
        connected = true
        val tls = (SSLSocketFactory.getDefault() as SSLSocketFactory).createSocket(sock, host, 443, true) as SSLSocket
        tls.sslParameters = tls.sslParameters.apply { serverNames = listOf(SNIHostName(host)) }
        tls.use {
            it.startHandshake()
            if (!HttpsURLConnection.getDefaultHostnameVerifier().verify(host, it.session)) {
                return SiteResult(host, Verdict.PASS, "server reached (certificate problem)")
            }
            it.outputStream.write("HEAD / HTTP/1.1\r\nHost: $host\r\nUser-Agent: Splitwire\r\nConnection: close\r\n\r\n".toByteArray())
            it.outputStream.flush()
            val line = readLine(it.inputStream)
            val code = Regex("^HTTP/\\S+ (\\d{3})").find(line)?.groupValues?.get(1)
                ?: return SiteResult(host, Verdict.BLOCKED, if (line.isEmpty()) "empty reply" else "not an HTTP answer")
            SiteResult(host, Verdict.PASS, "HTTP $code")
        }
    } catch (e: ProbeFailure) {
        SiteResult(host, e.verdict, e.detail)
    } catch (e: Exception) {
        classify(host, e, connected)
    } finally {
        try { sock.close() } catch (_: IOException) { }
    }
}

private fun classify(host: String, e: Exception, connected: Boolean): SiteResult {
    val chain = generateSequence<Throwable>(e) { it.cause }.take(8).toList()
    val (verdict, detail) = when {
        chain.any { it is CertificateException } -> Verdict.PASS to "server reached (certificate problem)"
        // Like curl's exit 28, any timeout (connect included) counts as blocked.
        chain.any { it is SocketTimeoutException } -> Verdict.BLOCKED to "no answer (timed out)"
        // After TCP succeeded, a reset or close is what SNI filtering looks like.
        connected -> Verdict.BLOCKED to "connection reset after the TLS hello"
        chain.any { it is UnknownHostException } -> Verdict.UNREACHABLE to "DNS lookup failed"
        // Before that, any failure is TCP-level: an IP block or no network.
        else -> Verdict.UNREACHABLE to "could not connect (${reason(chain)})"
    }
    return SiteResult(host, verdict, detail)
}

private fun reason(chain: List<Throwable>): String = when {
    chain.any { it is NoRouteToHostException } -> "no route"
    chain.any { it is ConnectException } -> "refused"
    else -> chain.first().message ?: chain.first().javaClass.simpleName
}

/** One CRLF-terminated line (ASCII), at most 512 bytes; "" if the stream ends first. */
private fun readLine(inp: InputStream): String {
    val sb = StringBuilder()
    while (sb.length < 512) {
        val c = inp.read()
        if (c < 0 || c == '\n'.code) break
        if (c != '\r'.code) sb.append(c.toChar())
    }
    return sb.toString()
}
