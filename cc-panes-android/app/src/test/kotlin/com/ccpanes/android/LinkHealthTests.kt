package com.ccpanes.android

import com.ccpanes.core.RefreshOutcome
import java.time.Instant
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import kotlinx.coroutines.test.TestScope
import org.junit.Test

/** iOS `MeshReviewFixesTests.LinkHealthTests`：在线连接的健康度记账。 */
class LinkHealthTests {
    private val now: Instant = Instant.parse("2026-01-01T00:00:00Z")

    private fun onlineLink() = ComputerLink("a", TestScope()) { now }.apply { setStatusForTesting(ComputerLink.Status.Online) }

    @Test
    fun testRepeatedFailuresDemoteOnlineLink() {
        val link = ComputerLink("a", TestScope()) { now }
        link.setStatusForTesting(ComputerLink.Status.Online)
        link.recordRefresh(RefreshOutcome.Ok)
        repeat(ComputerLink.maxRefreshFailures - 1) { link.recordRefresh(RefreshOutcome.Failed) }
        assertEquals(ComputerLink.Status.Online, link.status)
        link.recordRefresh(RefreshOutcome.Ok)
        assertEquals(0, link.refreshFailures, "成功即清零：必须是连续失败")
        repeat(ComputerLink.maxRefreshFailures) { link.recordRefresh(RefreshOutcome.Failed) }
        assertEquals(ComputerLink.Status.Offline, link.status)
        assertTrue(link.isDue(now), "降级后立即到期，下一轮重新择优")
    }

    @Test
    fun testNetworkErrorDemotesImmediately() {
        val link = onlineLink()
        link.recordRefresh(RefreshOutcome.Skipped)
        assertEquals(ComputerLink.Status.Online, link.status)
        link.recordRefresh(RefreshOutcome.Network)
        assertEquals(ComputerLink.Status.Offline, link.status)
        assertTrue(link.isDue(now))
    }

    @Test
    fun testRequestReconnectMakesOnlineLinkDue() {
        val link = onlineLink()
        link.requestReconnect()
        assertEquals(ComputerLink.Status.Online, link.status, "强制重连不清空在线状态（画面保留）")
        assertTrue(link.isDue(now))
    }

    @Test
    fun testUnauthorizedLinkIgnoresRefreshOutcomes() {
        val link = ComputerLink("a", TestScope()) { now }
        link.setStatusForTesting(ComputerLink.Status.Unauthorized)
        link.recordRefresh(RefreshOutcome.Network)
        assertEquals(ComputerLink.Status.Unauthorized, link.status)
    }

    @Test
    fun testFreshLinkIsDueAndHealthyOnlineLinkIsNot() {
        val fresh = ComputerLink("a", TestScope()) { now }
        assertEquals(ComputerLink.Status.Connecting, fresh.status)
        assertTrue(fresh.isDue(now), "新建的连接第一轮就连")
        assertFalse(onlineLink().isDue(now))
        assertFalse(onlineLink().linkFailing, "没有镜像模型时不算链路可疑")
    }
}
