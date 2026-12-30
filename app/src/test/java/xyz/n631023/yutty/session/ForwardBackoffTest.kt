package xyz.n631023.yutty.session

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ForwardBackoffTest {
    @Test
    fun exponentialBackoffGrowsAndCaps() {
        // Mid-point jitter (0.5 -> factor 1.0) yields the exact exponential curve.
        assertEquals(2_000L, ForwardSession.retryDelayMs(1, jitter = 0.5))
        assertEquals(4_000L, ForwardSession.retryDelayMs(2, jitter = 0.5))
        assertEquals(8_000L, ForwardSession.retryDelayMs(3, jitter = 0.5))
        assertEquals(16_000L, ForwardSession.retryDelayMs(4, jitter = 0.5))
        assertEquals(30_000L, ForwardSession.retryDelayMs(5, jitter = 0.5))
        assertEquals(30_000L, ForwardSession.retryDelayMs(8, jitter = 0.5))
    }

    @Test
    fun jitterStaysWithinBoundsAndCap() {
        for (attempt in 1..ForwardSession.MAX_ATTEMPTS) {
            val low = ForwardSession.retryDelayMs(attempt, jitter = 0.0)
            val high = ForwardSession.retryDelayMs(attempt, jitter = 1.0)
            assertTrue("attempt $attempt low=$low", low >= ForwardSession.INITIAL_RETRY_DELAY_MS / 2)
            assertTrue("attempt $attempt high=$high", high <= ForwardSession.MAX_RETRY_DELAY_MS)
            assertTrue("attempt $attempt low=$low high=$high", low <= high)
        }
    }
}
