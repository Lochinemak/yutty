package xyz.n631023.yutty.data

import xyz.n631023.yutty.core.GroupDefaultsInput
import xyz.n631023.yutty.core.GroupDefaultsRecord
import xyz.n631023.yutty.core.GroupEditProblem
import android.util.Log
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import xyz.n631023.yutty.core.CredentialChoice
import xyz.n631023.yutty.core.HostInput
import xyz.n631023.yutty.core.IconChoice
import xyz.n631023.yutty.core.HostRecord
import xyz.n631023.yutty.core.SnippetRecord
import xyz.n631023.yutty.core.ConflictRecord
import xyz.n631023.yutty.core.IdentityInput
import xyz.n631023.yutty.core.KeyCheck
import xyz.n631023.yutty.core.KeyImport
import xyz.n631023.yutty.core.PasswordChange
import xyz.n631023.yutty.core.Vault
import xyz.n631023.yutty.core.inspectPrivateKey

/**
 * Hosts, keys and identities backed by the Rust vault replica. Every call
 * into the vault runs on the IO dispatcher; after any write all three lists
 * are rebuilt there (a host edit changes a key's use count, and so on) and
 * published as immutable snapshots.
 */
class VaultRepository(private val vault: CompletableDeferred<Vault>, scope: CoroutineScope) : HostRepository, Keychain {
    private val hostState = MutableStateFlow<List<HostSummary>>(emptyList())
    private val keyState = MutableStateFlow<List<KeySummary>>(emptyList())
    private val identityState = MutableStateFlow<List<IdentitySummary>>(emptyList())
    override val hosts: StateFlow<List<HostSummary>> = hostState.asStateFlow()
    override val keys: StateFlow<List<KeySummary>> = keyState.asStateFlow()
    override val identities: StateFlow<List<IdentitySummary>> = identityState.asStateFlow()
    private val ruleState = MutableStateFlow<List<ForwardRule>>(emptyList())
    private val snippetState = MutableStateFlow<List<SnippetRecord>>(emptyList())
    private val groupState = MutableStateFlow<List<GroupSummary>>(emptyList())

    /** Every host group, sorted by path. */
    val groups: StateFlow<List<GroupSummary>> = groupState.asStateFlow()
    private val conflictCount = MutableStateFlow(0)

    /** The desktop's snippets. Read-only on the phone. */
    val snippets: StateFlow<List<SnippetRecord>> = snippetState.asStateFlow()

    /** How many fields devices wrote different values to; see [conflicts]. */
    val conflicts: StateFlow<Int> = conflictCount.asStateFlow()

    /** The desktop's port-forwarding rules. Read-only on the phone. */
    val forwardingRules: StateFlow<List<ForwardRule>> = ruleState.asStateFlow()

    init {
        scope.launch(Dispatchers.IO) {
            try {
                refresh(vault.await())
            } catch (e: Exception) {
                // A replica that cannot be opened stays closed: nothing is
                // overwritten. Surfacing this in the UI comes with sync.
                Log.e("YuttyVault", "vault unavailable: ${e.javaClass.simpleName}")
            }
        }
    }

    private fun refresh(v: Vault) {
        hostState.value = v.hosts().map { it.toSummary() }
        ruleState.value = v.forwardingRules().map { it.toRule() }
        snippetState.value = v.snippets()
        groupState.value = v.groups().map {
            GroupSummary(it.path, it.name, it.parent, it.hosts.toInt(), it.totalHosts.toInt())
        }
        conflictCount.value = runCatching { v.conflicts().size }.getOrDefault(0)
        keyState.value = v.keys().map {
            KeySummary(
                id = it.id,
                label = it.label,
                type = it.keyType,
                size = it.keySize?.toInt(),
                publicKey = it.publicKey,
                fingerprint = it.fingerprint,
                usable = it.usable,
                elsewhere = it.elsewhere,
                hasPassphrase = it.hasPassphrase,
                isCertificate = it.hasCertificate || it.category == "certificate",
                usedBy = it.usedBy.toInt(),
            )
        }
        identityState.value = v.identities().map {
            IdentitySummary(
                id = it.id,
                label = it.label,
                username = it.username,
                method = it.authMethod,
                keyId = it.keyId,
                hasPassword = it.hasPassword,
                passwordElsewhere = it.passwordElsewhere,
                usedBy = it.usedBy.toInt(),
            )
        }
    }

    /** Rebuilds every list after a change made outside this class (a sync pull). */
    suspend fun reload() = withContext(Dispatchers.IO) { refresh(vault.await()) }

    private val changes = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /** Fires after every local edit (not after sync merges). */
    val localChanges: SharedFlow<Unit> = changes.asSharedFlow()

    /** Fields devices wrote different values to, in the desktop's order. */
    suspend fun conflictList(): List<ConflictRecord> = withContext(Dispatchers.IO) { vault.await().conflicts() }

    /** What would stop renaming [path] to [name] under [parent], or `null`. */
    suspend fun checkGroupEdit(path: String, name: String, parent: String?): GroupEditProblem? =
        withContext(Dispatchers.IO) { vault.await().checkGroupEdit(path, name, parent) }

    /**
     * Renames or moves a group with everything in it, as the desktop does;
     * returns the new path.
     */
    suspend fun editGroup(path: String, name: String, parent: String?): String = write { it.editGroup(path, name, parent) }

    /** SSH defaults configured directly on group [path]. */
    suspend fun groupDefaults(path: String): GroupDefaultsRecord = withContext(Dispatchers.IO) {
        vault.await().groupDefaults(path)
    }

    /** Saves SSH defaults on group [path], keeping desktop-only fields intact. */
    suspend fun saveGroupDefaults(path: String, input: GroupDefaultsInput) = write {
        it.saveGroupDefaults(path, input)
    }

    /** Keeps one value of a conflict on every device (once uploaded). */
    suspend fun resolveConflict(key: String, dot: String) = write { it.resolveConflict(key, dot) }

    private suspend fun <T> write(block: (Vault) -> T): T = withContext(Dispatchers.IO) {
        val v = vault.await()
        try {
            block(v)
        } finally {
            refresh(v)
            changes.tryEmit(Unit)
        }
    }

    // ---------------------------------------------------------------- hosts

    override suspend fun draft(id: String): HostDraft? = withContext(Dispatchers.IO) {
        vault.await().hosts().firstOrNull { it.id == id }?.let {
            HostDraft(
                id = it.id,
                label = it.label,
                hostname = it.hostname,
                port = it.port.toString(),
                username = it.username,
                group = it.group.orEmpty(),
                authMode = if (it.identityId != null) AuthMode.Identity else authMode(it.authMethod),
                hasStoredPassword = it.hasPassword,
                keyId = it.keyId,
                identityId = it.identityId,
                iconSource = it.icon.source,
                iconColor = it.icon.color,
                detectedOs = it.icon.detectedOs,
                manualOs = it.icon.manualOs,
                directProxy = it.directProxy,
                startupCommand = it.startupCommand.orEmpty(),
            )
        }
    }

    override suspend fun save(original: HostDraft, edited: HostDraft): String = write { v ->
        val existing = edited.id?.let { id -> v.hosts().firstOrNull { it.id == id } }
        val unchanged = existing != null && edited.credential == original.credential
        v.saveHost(
            HostInput(
                id = edited.id,
                label = edited.label.trim(),
                hostname = edited.hostname.trim(),
                port = (edited.port.toIntOrNull() ?: 22).toUShort(),
                username = edited.username.trim(),
                group = edited.group.trim().ifBlank { null },
                // Keep a desktop-only method ("certificate") unless the user
                // picked another way to sign in.
                authMethod = if (unchanged && existing != null) existing.authMethod else edited.authMode.wire,
                password = passwordChange(edited.newPassword),
                credential = when {
                    unchanged -> CredentialChoice.Keep
                    edited.authMode == AuthMode.Identity && edited.identityId != null ->
                        CredentialChoice.Identity(edited.identityId)
                    edited.authMode == AuthMode.Key && edited.keyId != null -> CredentialChoice.Key(edited.keyId)
                    else -> CredentialChoice.Manual
                },
                // Untouched, the icon fields stay as they are.
                icon = if (edited.id == null || edited.iconSource != original.iconSource || edited.iconColor != original.iconColor) {
                    IconChoice(edited.iconSource, edited.iconColor)
                } else {
                    null
                },
                directProxy = edited.directProxy,
                startupCommand = edited.startupCommand.trim().ifEmpty { null },
            ),
        )
    }

    override suspend fun delete(id: String) = write { it.deleteHost(id) }

    /** Exports every SSH host in the vault as an OpenSSH client config file. */
    suspend fun exportOpenSshConfig(): String = withContext(Dispatchers.IO) {
        vault.await().exportOpensshConfig()
    }

    override suspend fun recordDetectedOs(id: String, os: String) = withContext(Dispatchers.IO) {
        val v = vault.await()
        if (v.recordDetectedOs(id, os)) {
            refresh(v)
            changes.tryEmit(Unit)
        }
    }

    // ------------------------------------------------------------- keychain

    override suspend fun check(privateKey: String, passphrase: String?): KeyStatus =
        if (privateKey.isBlank()) {
            KeyStatus.Empty
        } else {
            withContext(Dispatchers.Default) {
                when (val r = inspectPrivateKey(privateKey, passphrase?.ifEmpty { null })) {
                    is KeyCheck.Valid -> KeyStatus.Valid(
                        type = r.info.keySize?.let { "${r.info.keyType} $it" } ?: r.info.keyType,
                        fingerprint = r.info.fingerprint,
                        comment = r.info.comment,
                        encrypted = r.info.encrypted,
                    )
                    KeyCheck.NeedsPassphrase -> KeyStatus.NeedsPassphrase
                    KeyCheck.WrongPassphrase -> KeyStatus.WrongPassphrase
                    is KeyCheck.Invalid -> KeyStatus.Invalid(r.detail)
                }
            }
        }

    override suspend fun import(label: String, privateKey: String, passphrase: String?, savePassphrase: Boolean) = write { v ->
        val r = v.importKey(KeyImport(label.trim(), privateKey, passphrase?.ifEmpty { null }, savePassphrase))
        r.id to r.reused
    }

    override suspend fun renameKey(id: String, label: String) = write { it.renameKey(id, label.trim()) }

    override suspend fun deleteKey(id: String) = write { it.deleteKey(id) }

    override suspend fun identityDraft(id: String): IdentityDraft? = withContext(Dispatchers.IO) {
        vault.await().identities().firstOrNull { it.id == id }?.let {
            IdentityDraft(
                id = it.id,
                label = it.label,
                username = it.username,
                useKey = it.authMethod != "password",
                keyId = it.keyId,
                hasStoredPassword = it.hasPassword,
                usedBy = it.usedBy.toInt(),
            )
        }
    }

    override suspend fun saveIdentity(draft: IdentityDraft): String = write { v ->
        val existing = draft.id?.let { id -> v.identities().firstOrNull { it.id == id } }
        val method = when {
            !draft.useKey -> "password"
            // Keep "certificate" while the key stays the same.
            existing != null && existing.authMethod == "certificate" && existing.keyId == draft.keyId -> "certificate"
            else -> "key"
        }
        v.saveIdentity(
            IdentityInput(
                id = draft.id,
                label = draft.label.trim(),
                username = draft.username.trim(),
                authMethod = method,
                keyId = draft.keyId.takeIf { draft.useKey },
                password = passwordChange(draft.newPassword),
            ),
        )
    }

    override suspend fun deleteIdentity(id: String) = write { it.deleteIdentity(id) }

    private companion object {
        val AuthMode.wire: String
            get() = when (this) {
                AuthMode.Auto -> "auto"
                AuthMode.Password -> "password"
                AuthMode.Key -> "key"
                // Rust takes the method from the identity.
                AuthMode.Identity -> "auto"
            }

        fun authMode(wire: String) = when (wire) {
            "password" -> AuthMode.Password
            "key", "certificate" -> AuthMode.Key
            else -> AuthMode.Auto
        }

        fun passwordChange(p: String?) = when (p) {
            null -> PasswordChange.Keep
            "" -> PasswordChange.Clear
            else -> PasswordChange.Set(p)
        }

        fun HostRecord.toSummary() = HostSummary(
            id = id,
            label = label,
            hostname = hostname,
            port = port.toInt(),
            username = username,
            group = group,
            protocol = protocol,
            authMode = if (identityId != null) AuthMode.Identity else authMode(authMethod),
            hasPassword = hasPassword,
            hasKey = hasKey,
            jumpHosts = jumpHosts,
            proxy = proxy,
            encoding = encoding,
            icon = icon,
        )
    }
}
