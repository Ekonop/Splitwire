package io.github.arpanz.splitwire

import io.github.arpanz.splitwire.check.classify
import io.github.arpanz.splitwire.ui.IssueAction
import io.github.arpanz.splitwire.ui.cardDetail
import io.github.arpanz.splitwire.ui.cardIssue
import io.github.arpanz.splitwire.ui.heroDetail
import io.github.arpanz.splitwire.ui.copyFor
import io.github.arpanz.splitwire.ui.heroIssue
import io.github.arpanz.splitwire.ui.labelFor
import io.github.arpanz.splitwire.ui.offerSearchLink
import io.github.arpanz.splitwire.ui.searchProgress
import io.github.arpanz.splitwire.ui.warpConnected
import io.github.arpanz.splitwire.ui.warpNoReplies
import io.github.arpanz.splitwire.warp.RegisterResult
import io.github.arpanz.splitwire.warp.UpError
import io.github.arpanz.splitwire.warp.registerFailure
import io.github.arpanz.splitwire.warp.startFailure
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException
import java.net.ConnectException
import java.net.SocketTimeoutException
import java.net.UnknownHostException
import javax.net.ssl.SSLException

/** Typed problems: what the engine reports, how it maps to a card, and when each card shows. */
class WarpIssueTest {
    // region Time left in a search

    @Test fun timeLeftMatchesTheWorkedExample() {
        // i=5, n=20, 8 s each: 16 tries left, 128 s, so "Up to 3 minutes left".
        assertEquals(3, searchMinutesLeft(5, 20, 8))
    }

    @Test fun timeLeftRoundsUpAndSaysLessThanAMinute() {
        assertEquals(2, searchMinutesLeft(13, 20, 8)) // 8 tries, 64 s
        assertNull(searchMinutesLeft(14, 20, 8)) // 7 tries, 56 s
        assertNull(searchMinutesLeft(15, 20, 10)) // exactly 60 s
        assertEquals(2, searchMinutesLeft(14, 20, 10)) // 70 s
        assertNull(searchMinutesLeft(20, 20, 8))
        assertNull(searchMinutesLeft(21, 20, 8)) // past the end: never negative
        assertEquals(3, searchMinutesLeft(1, 20, Defaults.SEARCH_TRY_SEC)) // a whole search: about 3 minutes
    }

    @Test fun searchProgressIsAShareOfTries() {
        val s = UiState(phase = Phase.Starting, warp = WarpState(activity = WarpActivity.Trying(5, 20)))
        assertEquals(0.25f, s.searchProgress!!, 0.0001f)
        assertNull(UiState(phase = Phase.Starting).searchProgress)
        assertNull(UiState(warp = WarpState(activity = WarpActivity.Testing(32))).searchProgress)
    }

    // endregion
    // region Engine errors to problems

    @Test fun startErrorsMapToIssues() {
        assertEquals(WarpIssue.AddressBlocked, issueOf(UpError(UpError.Kind.NO_REPLY, "No WireGuard handshake with x")))
        assertEquals(WarpIssue.OtherVpn, issueOf(UpError(UpError.Kind.OTHER_VPN, "relay refused")))
        assertEquals(WarpIssue.OtherVpn, issueOf(UpError(UpError.Kind.TUNNEL_CLOSED, "tunnel closed")))
        assertEquals(WarpIssue.NotSetUp, issueOf(UpError(UpError.Kind.NOT_SET_UP, "not registered")))
        assertEquals(WarpIssue.Internal("boom"), issueOf(UpError(UpError.Kind.INTERNAL, "boom")))
        // Android wouldn't start the VPN service with Splitwire off screen: keep it open, not "reinstall".
        assertEquals(WarpIssue.KeepOpen, issueOf(UpError(UpError.Kind.BACKGROUND, "Android didn't start WARP's VPN service.")))
        // Stopping on purpose and missing consent aren't failures to show.
        assertNull(issueOf(UpError(UpError.Kind.STOPPED, "Stopped.")))
        assertNull(issueOf(UpError(UpError.Kind.NO_PERMISSION, "no consent")))
    }

    @Test fun setupFailuresAreClassifiedByType() {
        fun issue(e: Exception) = registerFailure(e).issue
        assertEquals(WarpIssue.SetupBlocked, issue(SocketTimeoutException("connect timed out")))
        assertEquals(WarpIssue.SetupBlocked, issue(SSLException("Connection reset")))
        assertEquals(WarpIssue.SetupBlocked, issue(IOException("unexpected end of stream")))
        assertEquals(WarpIssue.NoInternet, issue(UnknownHostException("api.cloudflareclient.com")))
        // Cloudflare's answer (after TLS checked out) couldn't be read: not a sign-in page.
        assertTrue(issue(IllegalArgumentException("not JSON")) is WarpIssue.Internal)
        assertTrue(issue(IllegalStateException("odd")) is WarpIssue.Internal)
        // The raw text goes to the detail only.
        val failed: RegisterResult.Failed = registerFailure(SocketTimeoutException("connect timed out"))
        assertTrue(failed.detail.contains("connect timed out"))
    }

    @Test fun aRefusedStartInTheBackgroundIsKeepOpen() {
        // BackgroundServiceStartNotAllowedException (Android 12+) is an IllegalStateException.
        val bg = startFailure(IllegalStateException("Not allowed to start service Intent"))
        assertEquals(UpError.Kind.BACKGROUND, bg.kind)
        assertTrue(bg.detail.contains("Not allowed to start service"))
        assertEquals(WarpIssue.KeepOpen, issueOf(bg))
        assertEquals(UpError.Kind.INTERNAL, startFailure(RuntimeException("odd")).kind)
    }

    @Test fun setupOverMobileDataThatFailsSaysSo() {
        // Over mobile data, "blocked" or "no internet" would send the user back to mobile data.
        assertEquals(WarpIssue.MobileSetupFailed, setupIssue(WarpIssue.SetupBlocked, overMobileData = true))
        assertEquals(WarpIssue.MobileSetupFailed, setupIssue(WarpIssue.NoInternet, overMobileData = true))
        // On Wi-Fi they stay as they are.
        assertEquals(WarpIssue.SetupBlocked, setupIssue(WarpIssue.SetupBlocked, overMobileData = false))
        assertEquals(WarpIssue.NoInternet, setupIssue(WarpIssue.NoInternet, overMobileData = false))
        // Other setup problems keep their own card, over mobile data too.
        assertEquals(WarpIssue.MobileDataOff, setupIssue(WarpIssue.MobileDataOff, overMobileData = true))
        assertEquals(WarpIssue.CloudflareRefused(429), setupIssue(WarpIssue.CloudflareRefused(429), overMobileData = true))
        assertEquals(WarpIssue.Internal("x"), setupIssue(WarpIssue.Internal("x"), overMobileData = true))
    }

    // endregion
    // region Which card shows, once

    private val ready = UiState(warp = WarpState(registered = true, termsAccepted = true, endpoint = "188.114.97.1:854"))

    @Test fun noReplyYetIsNotNoReplies() {
        val waiting = ready.copy(phase = Phase.On, warp = ready.warp.copy(handshakeAgeSec = null))
        assertFalse(waiting.warpConnected)
        assertFalse(waiting.warpNoReplies)
        assertNull(waiting.heroIssue)

        val fresh = ready.copy(phase = Phase.On, warp = ready.warp.copy(handshakeAgeSec = 179))
        assertTrue(fresh.warpConnected)
        assertFalse(fresh.warpNoReplies)

        val stale = ready.copy(phase = Phase.On, warp = ready.warp.copy(handshakeAgeSec = 180))
        assertFalse(stale.warpConnected)
        assertTrue(stale.warpNoReplies)
        assertEquals(WarpIssue.NoReplies, stale.heroIssue)

        // Only while on.
        assertFalse(ready.copy(phase = Phase.Off, warp = ready.warp.copy(handshakeAgeSec = 500)).warpNoReplies)
    }

    @Test fun aFailedStartShowsOnlyInTheHero() {
        val s = ready.copy(phase = Phase.Failed(WarpIssue.AddressBlocked), warp = ready.warp.copy(issue = WarpIssue.NoneAnswered))
        assertEquals(WarpIssue.AddressBlocked, s.heroIssue)
        assertNull(s.cardIssue)
    }

    @Test fun setupProblemShowsEvenAfterAShortcutFailedBeforeSetup() {
        // The tile turned WARP on before setup (Failed(NotSetUp)), then setup was blocked.
        val s = UiState(
            phase = Phase.Failed(WarpIssue.NotSetUp),
            warp = WarpState(termsAccepted = true, issue = WarpIssue.SetupBlocked, issueDetail = "timed out"),
        )
        assertEquals(WarpIssue.SetupBlocked, s.cardIssue)
        assertEquals("timed out", s.cardDetail(WarpIssue.SetupBlocked))
        // The hero's NotSetUp has no detail of its own, so it shows no leftover setup text.
        assertNull(s.heroDetail(WarpIssue.NotSetUp))
    }

    @Test fun detailsComeOnlyFromTheirOwnProblem() {
        val failed = ready.copy(phase = Phase.Failed(WarpIssue.AddressBlocked, "No WireGuard handshake with x"),
            warp = ready.warp.copy(issueDetail = "old pick detail"))
        assertEquals("No WireGuard handshake with x", failed.heroDetail(WarpIssue.AddressBlocked))
        val noReplies = ready.copy(phase = Phase.On, warp = ready.warp.copy(handshakeAgeSec = 300, issue = WarpIssue.PickBlocked(true), issueDetail = "pick"))
        assertNull(noReplies.heroDetail(WarpIssue.NoReplies))
        assertEquals("pick", noReplies.cardDetail(WarpIssue.PickBlocked(true)))
        assertEquals("ENETUNREACH", noReplies.cardDetail(WarpIssue.NoRoute("ENETUNREACH")))
    }

    @Test fun cardShowsSetupTestAndRouteProblems() {
        assertEquals(WarpIssue.NoneAnswered, ready.copy(warp = ready.warp.copy(issue = WarpIssue.NoneAnswered)).cardIssue)
        val noRoute = ready.copy(phase = Phase.On, warp = ready.warp.copy(handshakeAgeSec = 5, pathError = "ENETUNREACH"))
        assertEquals(WarpIssue.NoRoute("ENETUNREACH"), noRoute.cardIssue)
        // A route error only counts while on.
        assertNull(ready.copy(warp = ready.warp.copy(pathError = "ENETUNREACH")).cardIssue)
        // Busy: no stale card meanwhile.
        assertNull(ready.copy(warp = ready.warp.copy(issue = WarpIssue.TestFailed, activity = WarpActivity.Testing(32))).cardIssue)
    }

    @Test fun searchLinkOnlyWhenNothingAnsweredAndWarpIsNotOn() {
        val none = EndpointTest(rows = emptyList(), answered = 0, tried = 32, at = 0L)
        val offNone = ready.copy(warp = ready.warp.copy(test = none))
        assertTrue(offNone.offerSearchLink)
        // On and connected after a test elsewhere found nothing: no bare link (a tap would drop the tunnel).
        assertFalse(offNone.copy(phase = Phase.On, warp = offNone.warp.copy(handshakeAgeSec = 5)).offerSearchLink)
        // The NoneAnswered card already offers the search; a failed start shows in the hero.
        assertFalse(offNone.copy(warp = offNone.warp.copy(issue = WarpIssue.NoneAnswered)).offerSearchLink)
        assertFalse(offNone.copy(phase = Phase.Failed(WarpIssue.AddressBlocked)).offerSearchLink)
        // Busy, or some address answered: no link.
        assertFalse(offNone.copy(warp = offNone.warp.copy(activity = WarpActivity.Testing(32))).offerSearchLink)
        assertFalse(ready.copy(warp = ready.warp.copy(test = none.copy(answered = 3))).offerSearchLink)
        assertFalse(ready.offerSearchLink)
    }

    @Test fun cardsHaveTheRightButtons() {
        // Setup blocked: only "Set up over mobile data", no separate "Try again".
        val blocked = copyFor(WarpIssue.SetupBlocked, setup = true)
        assertEquals(IssueAction.MOBILE_DATA, blocked.primary)
        assertNull(blocked.secondary)
        assertTrue(blocked.picture)
        assertEquals(R.array.steps_setup_blocked, blocked.steps)

        val dataOff = copyFor(WarpIssue.MobileDataOff, setup = true)
        assertEquals(R.string.issue_mobile_data_off_title, dataOff.title)
        assertEquals(IssueAction.TRY_AGAIN, dataOff.secondary)

        // Other short setup cards: no picture.
        for (i in listOf(WarpIssue.NoInternet, WarpIssue.CloudflareRefused(429), WarpIssue.MobileSetupFailed, WarpIssue.Internal("x"))) {
            assertFalse(copyFor(i, setup = true).picture)
        }
        assertEquals(R.string.issue_setup_other_title, copyFor(WarpIssue.Internal("x"), setup = true).title)
        assertEquals(R.string.issue_internal_title, copyFor(WarpIssue.Internal("x"), setup = false).title)

        // The dead end is gone: a blocked address offers the search first.
        val address = copyFor(WarpIssue.AddressBlocked)
        assertEquals(IssueAction.TRY_OTHER_ADDRESSES, address.primary)
        assertEquals(IssueAction.TRY_AGAIN, address.secondary)

        // After a full search, its button reads "Try again" (and runs the search again).
        assertEquals(IssueAction.TRY_OTHER_ADDRESSES, copyFor(WarpIssue.AllBlocked).primary)
        assertEquals(R.string.try_again, labelFor(IssueAction.TRY_OTHER_ADDRESSES, WarpIssue.AllBlocked))
        assertEquals(R.string.try_other_addresses, labelFor(IssueAction.TRY_OTHER_ADDRESSES, WarpIssue.NoReplies))

        val vpn = copyFor(WarpIssue.OtherVpn)
        assertEquals(IssueAction.OPEN_VPN_SETTINGS, vpn.primary)
        assertEquals(R.array.steps_other_vpn, vpn.steps)

        // Mobile data failed too: try it again, or another network.
        val mobileFailed = copyFor(WarpIssue.MobileSetupFailed, setup = true)
        assertEquals(R.string.issue_mobile_setup_failed_title, mobileFailed.title)
        assertEquals(IssueAction.MOBILE_DATA, mobileFailed.primary)
        assertEquals(IssueAction.TRY_AGAIN, mobileFailed.secondary)

        // Left Splitwire mid-start: keep it open and try again (no "reinstall").
        val keepOpen = copyFor(WarpIssue.KeepOpen)
        assertEquals(R.string.issue_keep_open_title, keepOpen.title)
        assertEquals(IssueAction.TRY_AGAIN, keepOpen.primary)
        assertEquals(IssueAction.TRY_OTHER_ADDRESSES, keepOpen.secondary)

        assertNull(copyFor(WarpIssue.PickBlocked(wentBack = true)).primary)
        assertEquals(IssueAction.TRY_OTHER_ADDRESSES, copyFor(WarpIssue.PickBlocked(wentBack = false)).primary)
    }

    // endregion
    // region Test sites

    @Test fun siteReasonsAreTypedAndDetailsUnchanged() {
        val timeout = classify("a.com", SocketTimeoutException("t"), connected = false)
        assertEquals(Verdict.BLOCKED, timeout.verdict)
        assertEquals("no answer (timed out)", timeout.detail)
        assertEquals(SiteReason.NO_ANSWER, timeout.reason)

        val reset = classify("a.com", IOException("reset"), connected = true)
        assertEquals("connection reset after the TLS hello", reset.detail)
        assertEquals(SiteReason.CONNECTION_CUT, reset.reason)

        val dns = classify("a.com", UnknownHostException("a.com"), connected = false)
        assertEquals(Verdict.UNREACHABLE, dns.verdict)
        assertEquals("DNS lookup failed", dns.detail)
        assertEquals(SiteReason.NAME_NOT_FOUND, dns.reason)

        val refused = classify("a.com", ConnectException("refused"), connected = false)
        assertEquals("could not connect (refused)", refused.detail)
        assertEquals(SiteReason.NO_CONNECTION, refused.reason)
    }

    // endregion
}
