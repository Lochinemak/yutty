package xyz.n631023.yutty.update

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

/** A published Yutty release, as the update check needs it. */
data class AppRelease(
    /** `0.1.6`, without the tag's `v`. */
    val version: String,
    /** The release's page on GitHub, for downloading by hand. */
    val pageUrl: String,
    val notes: String,
    val apk: ApkAsset?,
    /** `SHA256SUMS`, when the APK carries no digest of its own. */
    val sumsUrl: String?,
)

data class ApkAsset(val name: String, val url: String, val size: Long, val sha256: String?)

/** Where Yutty's releases are published, and how to read them. */
object Releases {
    const val REPO = "Lochinemak/yutty"
    const val PAGE = "https://github.com/$REPO/releases"
    const val LATEST_API = "https://api.github.com/repos/$REPO/releases/latest"

    private val json = Json { ignoreUnknownKeys = true }

    @Serializable
    private data class GhRelease(
        @SerialName("tag_name") val tag: String,
        @SerialName("html_url") val page: String = PAGE,
        val body: String? = null,
        val assets: List<GhAsset> = emptyList(),
    )

    @Serializable
    private data class GhAsset(
        val name: String,
        val size: Long = 0,
        @SerialName("browser_download_url") val url: String,
        /** `sha256:<hex>`; GitHub fills it in for assets uploaded since 2025. */
        val digest: String? = null,
    )

    /** Reads GitHub's `releases/latest` answer. */
    fun parse(body: String): AppRelease {
        val r = json.decodeFromString<GhRelease>(body)
        val version = r.tag.removePrefix("v")
        val apks = r.assets.filter { it.name.endsWith(".apk", ignoreCase = true) }
        val apk = apks.firstOrNull { it.name == "Yutty-$version.apk" } ?: apks.firstOrNull()
        return AppRelease(
            version = version,
            pageUrl = r.page,
            notes = notes(r.body.orEmpty()),
            apk = apk?.let {
                ApkAsset(it.name, it.url, it.size, it.digest?.removePrefix("sha256:")?.takeIf(::isSha256))
            },
            sumsUrl = r.assets.firstOrNull { it.name == "SHA256SUMS" }?.url,
        )
    }

    /**
     * Release notes as plain text: GitHub's generated "Full Changelog" link
     * goes (the release page has it), and so do Markdown's `**` and `#`.
     */
    fun notes(body: String): String = body.lineSequence()
        .filterNot { it.trim().startsWith("**Full Changelog**") }
        .map { it.replace("**", "").replace(Regex("^#+\\s*"), "").trimEnd() }
        .joinToString("\n")
        .trim()

    /** The hash `sha256sum` gave [name] in a SHA256SUMS file. */
    fun sumFor(sums: String, name: String): String? = sums.lineSequence()
        .map { it.trim().split(Regex("\\s+"), limit = 2) }
        .firstOrNull { it.size == 2 && it[1].removePrefix("*") == name && isSha256(it[0]) }
        ?.get(0)?.lowercase()

    /**
     * Whether [latest] is a later release than [current]. Versions are
     * `MAJOR.MINOR.PATCH`; a development build (`0.0.0-dev`) is older than
     * any release. Anything unreadable is never newer.
     */
    fun isNewer(latest: String, current: String): Boolean {
        val l = parts(latest) ?: return false
        val c = parts(current) ?: return true
        return compareValuesBy(l, c, { it[0] }, { it[1] }, { it[2] }) > 0
    }

    private fun parts(v: String): List<Int>? = Regex("""^v?(\d+)\.(\d+)\.(\d+)(?:-.*)?$""")
        .matchEntire(v.trim())?.destructured?.toList()?.map { it.toInt() }

    private fun isSha256(s: String) = s.length == 64 && s.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }
}
