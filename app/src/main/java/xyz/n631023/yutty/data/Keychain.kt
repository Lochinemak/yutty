package xyz.n631023.yutty.data

import androidx.compose.runtime.Immutable
import kotlinx.coroutines.flow.StateFlow

/** A saved key, as lists show it. Never carries the key itself. */
@Immutable
data class KeySummary(
    val id: String,
    val label: String,
    val type: String,
    val size: Int?,
    val publicKey: String?,
    val fingerprint: String?,
    /** Usable on this device. */
    val usable: Boolean,
    /** Saved by another device in storage only it can read. */
    val elsewhere: Boolean,
    val hasPassphrase: Boolean,
    val isCertificate: Boolean,
    val usedBy: Int,
) {
    val title: String get() = label.ifBlank { type }
    val typeText: String get() = if (size != null) "$type $size" else type
}

@Immutable
data class IdentitySummary(
    val id: String,
    val label: String,
    val username: String,
    /** `password`, `key` or `certificate`. */
    val method: String,
    val keyId: String?,
    val hasPassword: Boolean,
    val passwordElsewhere: Boolean,
    val usedBy: Int,
) {
    val title: String get() = label.ifBlank { username }
}

@Immutable
data class IdentityDraft(
    val id: String?,
    val label: String = "",
    val username: String = "",
    /** `true`: sign in with [keyId]; `false`: with the password. */
    val useKey: Boolean = false,
    val keyId: String? = null,
    /** `null` keeps the stored password; empty clears it. */
    val newPassword: String? = null,
    val hasStoredPassword: Boolean = false,
    val usedBy: Int = 0,
)

/** What checking a pasted or picked private key found. */
sealed interface KeyStatus {
    data object Empty : KeyStatus
    data object Checking : KeyStatus
    data class Valid(val type: String, val fingerprint: String, val comment: String, val encrypted: Boolean) : KeyStatus
    data object NeedsPassphrase : KeyStatus
    data object WrongPassphrase : KeyStatus
    data class Invalid(val detail: String) : KeyStatus
}

interface Keychain {
    val keys: StateFlow<List<KeySummary>>
    val identities: StateFlow<List<IdentitySummary>>

    /** Parses without storing. Runs off the main thread. */
    suspend fun check(privateKey: String, passphrase: String?): KeyStatus

    /** Returns the key's ID and whether the same key was already saved. */
    suspend fun import(label: String, privateKey: String, passphrase: String?, savePassphrase: Boolean): Pair<String, Boolean>
    suspend fun renameKey(id: String, label: String)

    /** Throws while a host or identity still uses it. */
    suspend fun deleteKey(id: String)
    suspend fun identityDraft(id: String): IdentityDraft?
    suspend fun saveIdentity(draft: IdentityDraft): String

    /** Throws while a host still uses it. */
    suspend fun deleteIdentity(id: String)
}
