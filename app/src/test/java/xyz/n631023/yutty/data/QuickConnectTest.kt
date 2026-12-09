package xyz.n631023.yutty.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class QuickConnectTest {
    private fun t(user: String, host: String, port: Int = 22) = QuickTarget(user, host, port)

    @Test
    fun readsTheUsualWaysOfWritingAServer() {
        assertEquals(t("gene", "129.153.100.38", 22238), QuickTarget.parse("ssh gene@129.153.100.38 -p 22238"))
        assertEquals(t("root", "example.com"), QuickTarget.parse("  ssh   root@example.com  "))
        assertEquals(t("demo", "10.0.2.2", 2222), QuickTarget.parse("ssh demo@10.0.2.2 -p 2222"))
        assertEquals(t("root", "example.com", 2222), QuickTarget.parse("root@example.com:2222"))
        assertEquals(t("me", "box", 2200), QuickTarget.parse("ssh -p 2200 -l me box"))
        assertEquals(t("me", "box", 2200), QuickTarget.parse("ssh -p2200 -lme box"))
        assertEquals(t("me", "::1", 2022), QuickTarget.parse("me@[::1]:2022"))
        assertEquals(t("me", "fe80::1%eth0"), QuickTarget.parse("me@fe80::1%eth0"))
        // -p wins over :port.
        assertEquals(t("a", "h", 1), QuickTarget.parse("ssh a@h:2 -p 1"))
        // A username may contain @ (user@domain logins).
        assertEquals(t("a@corp", "h"), QuickTarget.parse("a@corp@h"))
    }

    @Test
    fun anythingElseIsASearch() {
        for (s in listOf("", "prod", "ssh", "ssh example.com", "example.com:22", "ssh -p x a@h", "ssh -p 70000 a@h",
            "ssh -i key a@h", "a@h extra", "@h", "a@", "a@h:", "a@[::1", "a@ho st", "a@h:0")) {
            assertNull(s, QuickTarget.parse(s))
        }
    }

    @Test
    fun idsRoundTrip() {
        for (q in listOf(t("gene", "1.2.3.4", 22238), t("a@corp", "h"), t("me", "::1", 2022))) {
            assertEquals(q, QuickTarget.fromId(q.id))
        }
        assertNull(QuickTarget.fromId("8f1c-host-uuid"))
    }

    @Test
    fun showsHostsAsAnSshCommand() {
        assertEquals("ssh gene@129.153.100.38 -p 22238", t("gene", "129.153.100.38", 22238).toHost().sshCommand())
    }
}
