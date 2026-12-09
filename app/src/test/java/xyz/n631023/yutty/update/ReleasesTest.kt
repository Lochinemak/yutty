package xyz.n631023.yutty.update

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ReleasesTest {
    private val sha = "d9842afe6f5bf2cc172bf9fce3e008c0fa6cd8c2471a4a52d02eac7d5ab77448"

    // Trimmed from GitHub's real answer for v0.1.5.
    private val latest = """
        {"tag_name":"v0.1.5","html_url":"https://github.com/Lochinemak/yutty/releases/tag/v0.1.5",
         "draft":false,"prerelease":false,"body":"**Full Changelog**: v0.1.4...v0.1.5\n",
         "assets":[
          {"name":"SHA256SUMS","size":82,"digest":"sha256:755c057d626b5f7e27963a6437cd038fef6878fdd8a5cbfd478b9dddb1705680",
           "browser_download_url":"https://github.com/Lochinemak/yutty/releases/download/v0.1.5/SHA256SUMS"},
          {"name":"Yutty-0.1.5.apk","size":19527298,"digest":"sha256:$sha","content_type":"application/vnd.android.package-archive",
           "browser_download_url":"https://github.com/Lochinemak/yutty/releases/download/v0.1.5/Yutty-0.1.5.apk"}]}
    """.trimIndent()

    @Test
    fun readsTheLatestRelease() {
        val r = Releases.parse(latest)
        assertEquals("0.1.5", r.version)
        assertEquals("https://github.com/Lochinemak/yutty/releases/tag/v0.1.5", r.pageUrl)
        // Only GitHub's changelog link: nothing to show.
        assertEquals("", r.notes)
        assertEquals(ApkAsset(
            "Yutty-0.1.5.apk",
            "https://github.com/Lochinemak/yutty/releases/download/v0.1.5/Yutty-0.1.5.apk",
            19527298,
            sha,
        ), r.apk)
        assertEquals("https://github.com/Lochinemak/yutty/releases/download/v0.1.5/SHA256SUMS", r.sumsUrl)
    }

    @Test
    fun aReleaseWithoutDigestsOrAnApk() {
        val noDigest = Releases.parse("""{"tag_name":"v1.0.0","assets":[{"name":"other.apk","browser_download_url":"u"}]}""")
        assertEquals("other.apk", noDigest.apk?.name)
        assertNull(noDigest.apk?.sha256)
        assertEquals(Releases.PAGE, noDigest.pageUrl)
        assertNull(Releases.parse("""{"tag_name":"v1.0.0","assets":[]}""").apk)
    }

    @Test
    fun releaseNotesAsPlainText() {
        val body = "## What's Changed\r\n* **Local terminal** by @a in #3\r\n\r\n**Full Changelog**: https://x/compare/a...b"
        assertEquals("What's Changed\n* Local terminal by @a in #3", Releases.notes(body))
    }

    @Test
    fun findsAFileInSha256Sums() {
        val sums = "$sha  Yutty-0.1.5.apk\n${"0".repeat(64)} *other.bin\n"
        assertEquals(sha, Releases.sumFor(sums, "Yutty-0.1.5.apk"))
        assertEquals("0".repeat(64), Releases.sumFor(sums, "other.bin"))
        assertNull(Releases.sumFor(sums, "missing.apk"))
        assertNull(Releases.sumFor("nothex  Yutty-0.1.5.apk", "Yutty-0.1.5.apk"))
    }

    @Test
    fun comparesVersions() {
        assertTrue(Releases.isNewer("0.1.6", "0.1.5"))
        assertTrue(Releases.isNewer("v0.2.0", "0.1.99"))
        assertTrue(Releases.isNewer("1.0.0", "0.10.10"))
        assertTrue(Releases.isNewer("0.1.10", "0.1.9"))
        assertFalse(Releases.isNewer("0.1.5", "0.1.5"))
        assertFalse(Releases.isNewer("0.1.4", "0.1.5"))
        // A development build is older than any release.
        assertTrue(Releases.isNewer("0.0.1", "0.0.0-dev"))
        // Nothing unreadable is offered.
        assertFalse(Releases.isNewer("nightly", "0.1.5"))
    }
}
