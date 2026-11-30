package io.github.arpanz.splitwire.warp

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import java.io.IOException

class HttpTest {
    private fun parse(s: String) = parseHttpResponse(s.toByteArray())

    @Test fun contentLength() {
        assertEquals(200 to "{\"a\":1}", parse("HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\n{\"a\":1}"))
    }

    @Test fun chunked() {
        val r = parse("HTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n3;x=y\r\n:1}\r\n0\r\n\r\n")
        assertEquals(201 to "{\"a\":1}", r)
    }

    @Test fun untilClose() {
        assertEquals(403 to "denied", parse("HTTP/1.1 403 Forbidden\r\nconnection: close\r\n\r\ndenied"))
    }

    @Test fun garbage() {
        assertThrows(IOException::class.java) { parse("") }
        assertThrows(IOException::class.java) { parse("SSH-2.0\r\n\r\n") }
        assertThrows(IOException::class.java) { parse("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nff\r\nab") }
    }

    @Test fun truncatedContentLengthIsAnError() {
        assertThrows(IOException::class.java) { parse("HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n{\"a\":1}") }
    }
}
