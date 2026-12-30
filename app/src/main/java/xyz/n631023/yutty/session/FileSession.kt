package xyz.n631023.yutty.session

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.util.Log
import androidx.compose.runtime.Immutable
import java.io.FileNotFoundException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import xyz.n631023.yutty.core.ConnectStage
import xyz.n631023.yutty.core.Core
import xyz.n631023.yutty.core.FfiException
import xyz.n631023.yutty.core.RemoteEntry
import xyz.n631023.yutty.core.RemoteKind
import xyz.n631023.yutty.core.SftpSession
import xyz.n631023.yutty.core.TransferListener
import xyz.n631023.yutty.core.Vault
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.data.TerminalPrefs

/**
 * A remote path. Servers need not use UTF-8, so the bytes are kept exactly;
 * [key] maps them one-to-one onto a string for equality and list keys, and
 * [display] is the readable (possibly lossy) form.
 */
@Immutable
class RemotePath(bytes: ByteArray) {
    private val raw = bytes.copyOf()
    val key: String = String(raw, Charsets.ISO_8859_1)
    val display: String = String(raw, Charsets.UTF_8)

    val bytes: ByteArray get() = raw.copyOf()

    val isRoot: Boolean get() = key == "/"

    /** The last component, for display. */
    val name: String get() = if (isRoot) "/" else display.trimEnd('/').substringAfterLast('/')

    fun child(name: ByteArray): RemotePath {
        val sep = if (raw.isNotEmpty() && raw.last() != '/'.code.toByte()) byteArrayOf('/'.code.toByte()) else ByteArray(0)
        return RemotePath(raw + sep + name)
    }

    fun child(name: String): RemotePath = child(name.toByteArray(Charsets.UTF_8))

    /** `null` at the root (or for a relative single component). */
    fun parent(): RemotePath? {
        val trimmed = key.trimEnd('/')
        if (trimmed.isEmpty()) return null
        val cut = trimmed.lastIndexOf('/')
        return when {
            cut < 0 -> null
            cut == 0 -> RemotePath("/".toByteArray())
            else -> RemotePath(trimmed.substring(0, cut).toByteArray(Charsets.ISO_8859_1))
        }
    }

    /** From the root down to this path, for breadcrumbs. */
    fun ancestors(): List<RemotePath> = generateSequence(this) { it.parent() }.toList().asReversed()

    override fun equals(other: Any?) = other is RemotePath && other.key == key
    override fun hashCode() = key.hashCode()
    override fun toString() = display
}

@Immutable
data class FileItem(
    val name: String,
    val path: RemotePath,
    val kind: RemoteKind,
    /** A directory, or a link to one. */
    val isDir: Boolean,
    val size: Long?,
    /** Milliseconds since the epoch. */
    val modified: Long?,
    val mode: Int?,
) {
    val hidden: Boolean get() = name.startsWith('.')
}

@Immutable
data class Listing(
    val dir: RemotePath? = null,
    val items: List<FileItem> = emptyList(),
    val loading: Boolean = true,
    val error: FileError? = null,
)

/** What went wrong, in terms the UI has strings for. */
@Immutable
sealed interface FileError {
    data object NotFound : FileError
    data object PermissionDenied : FileError
    data object Exists : FileError
    data object Network : FileError
    data class Other(val detail: String) : FileError
}

enum class TransferDirection { Download, Upload }

@Immutable
sealed interface TransferStatus {
    data object Queued : TransferStatus
    data object Running : TransferStatus
    data object Done : TransferStatus
    data object Cancelled : TransferStatus
    /** Skipped because the name was taken and the user kept the remote file. */
    data object Skipped : TransferStatus
    data class Failed(val error: FileError) : TransferStatus
}

@Immutable
data class Transfer(
    val id: Long,
    val name: String,
    val direction: TransferDirection,
    val done: Long = 0,
    val total: Long? = null,
    val status: TransferStatus = TransferStatus.Queued,
) {
    val active: Boolean get() = status == TransferStatus.Queued || status == TransferStatus.Running
}

/** An upload would replace a remote file: asks the user first. */
class UploadConflict(val name: String, val answer: CompletableDeferred<ConflictChoice>)

data class ConflictChoice(val replace: Boolean, val applyToAll: Boolean)

/**
 * One SFTP browser: the connection (its own, or borrowed from a terminal),
 * the directory being shown and a queue of transfers. Owned by
 * [SessionRegistry], so transfers keep running when the UI goes away.
 */
class FileSession(
    val id: String,
    val host: HostSummary,
    private val core: CompletableDeferred<Core>,
    private val vault: CompletableDeferred<Vault>,
    private val prefs: TerminalPrefs,
    private val terminal: TerminalSession?,
    private val context: Context,
    parent: CoroutineScope,
    private val onChanged: (FileSession) -> Unit,
) {
    private val scope = CoroutineScope(parent.coroutineContext + SupervisorJob(parent.coroutineContext[Job]) + Dispatchers.Default)
    private val resolver get() = context.contentResolver

    private val _state = MutableStateFlow<SessionState>(SessionState.Connecting(ConnectStage.CONNECTING))
    val state: StateFlow<SessionState> = _state.asStateFlow()

    private val prompts = PromptBroker { stage, hop ->
        if (_state.value is SessionState.Connecting) _state.value = SessionState.Connecting(stage, hop)
    }
    val prompt: StateFlow<PendingPrompt?> = prompts.prompt

    private val _listing = MutableStateFlow(Listing())
    val listing: StateFlow<Listing> = _listing.asStateFlow()

    private val _transfers = MutableStateFlow<List<Transfer>>(emptyList())
    val transfers: StateFlow<List<Transfer>> = _transfers.asStateFlow()

    private val _conflict = MutableStateFlow<UploadConflict?>(null)
    val conflict: StateFlow<UploadConflict?> = _conflict.asStateFlow()

    @Volatile private var sftp: SftpSession? = null
    private val ready = CompletableDeferred<SftpSession>()
    private var listJob: Job? = null
    private val queue = Channel<Job>(Channel.UNLIMITED)
    private val ids = AtomicLong()
    private val cancelled = ConcurrentHashMap.newKeySet<Long>()
    private val notifier = TransferNotifier(context, this)

    /** Close once the last transfer finishes (the user left the browser). */
    @Volatile private var closeWhenIdle = false

    val viaTerminal: Boolean get() = terminal != null
    val terminalId: String? get() = terminal?.id
    val canSendToTerminal: Boolean get() = terminal?.state?.value is SessionState.Connected

    fun insertPathInTerminal(path: RemotePath): Boolean {
        val t = terminal?.takeIf { it.state.value is SessionState.Connected } ?: return false
        t.sendText("${shellQuote(path.display)} ")
        return true
    }

    fun cdInTerminal(dir: RemotePath): Boolean {
        val t = terminal?.takeIf { it.state.value is SessionState.Connected } ?: return false
        t.sendText("cd ${shellQuote(dir.display)}\r")
        return true
    }

    val busy: Boolean get() = _transfers.value.any { it.active }

    fun start() {
        scope.launch { connect() }
        scope.launch {
            // One transfer at a time: SFTP pipelines each transfer already,
            // and a single stream keeps progress and failures easy to follow.
            for (job in queue) {
                job.start()
                job.join()
                if (!busy) {
                    notifier.finish(_transfers.value)
                    if (closeWhenIdle) close() else onChanged(this@FileSession)
                }
            }
        }
    }

    private suspend fun connect() {
        val session = try {
            terminal?.openSftp()?.also { _state.value = SessionState.Connecting(ConnectStage.OPENING_SHELL) }
                ?: core.await().connectHostSftp(
                    vault.await(),
                    host.id,
                    prefs.keepaliveSecs.toUInt(),
                    prefs.keepaliveMax.toUInt(),
                    prompts,
                )
        } catch (e: FfiException) {
            end(TerminalSession.endReason(e), e.detailText())
            return
        }
        sftp = session
        ready.complete(session)
        _state.value = SessionState.Connected
        val home = try {
            RemotePath(session.home())
        } catch (_: FfiException) {
            RemotePath("/".toByteArray())
        }
        open(home)
    }

    private fun end(reason: EndReason, detail: String?) {
        prompts.clear()
        if (_state.value !is SessionState.Ended) _state.value = SessionState.Ended(reason, detail)
        Log.i(TAG, "files $id ended: $reason")
        onChanged(this)
    }

    // ---- browsing ----

    fun open(dir: RemotePath) {
        listJob?.cancel()
        _listing.update { it.copy(loading = true, error = null, dir = it.dir ?: dir) }
        listJob = scope.launch {
            val s = ready.await()
            try {
                val canonical = RemotePath(s.canonicalize(dir.bytes))
                val items = s.list(canonical.bytes).map { it.toItem(canonical) }.sortedWith(ORDER)
                _listing.value = Listing(canonical, items, loading = false)
            } catch (e: FfiException) {
                _listing.update { it.copy(loading = false, error = e.toFileError()) }
                checkAlive(e)
            }
        }
    }

    fun refresh() {
        _listing.value.dir?.let(::open)
    }

    fun up(): Boolean {
        val parent = _listing.value.dir?.parent() ?: return false
        open(parent)
        return true
    }

    /** Runs a remote change, then reloads the directory. */
    private suspend fun change(block: suspend (SftpSession) -> Unit): FileError? {
        val s = ready.await()
        return try {
            block(s)
            null
        } catch (e: FfiException) {
            checkAlive(e)
            e.toFileError()
        } finally {
            refresh()
        }
    }

    suspend fun mkdir(name: String): FileError? {
        val dir = _listing.value.dir ?: return FileError.NotFound
        return change { it.mkdir(dir.child(name).bytes) }
    }

    suspend fun rename(item: FileItem, newName: String): FileError? {
        val dir = item.path.parent() ?: return FileError.NotFound
        return change { it.rename(item.path.bytes, dir.child(newName).bytes) }
    }

    suspend fun delete(item: FileItem): FileError? =
        // A link to a folder is removed as a link, never followed.
        change { it.remove(item.path.bytes, item.kind == RemoteKind.DIR) }

    private fun checkAlive(e: FfiException) {
        if (e is FfiException.Network || sftp?.isConnected() == false) end(EndReason.Network, e.detailText())
    }

    // ---- transfers ----

    fun download(item: FileItem, target: Uri) {
        val id = ids.incrementAndGet()
        add(Transfer(id, item.name, TransferDirection.Download, total = item.size))
        enqueue(id) { s ->
            set(id, TransferStatus.Running)
            val ok = try {
                // Rust gets a duplicate and closes it; closing the original
                // here afterwards is what tells the provider the file is
                // complete (MediaStore refreshes its size on that close).
                openForWrite(target).use { pfd ->
                    s.download(item.path.bytes, pfd.dup().detachFd(), listener(id))
                }
                true
            } catch (e: FfiException) {
                fail(id, e)
                false
            } catch (e: Exception) {
                set(id, TransferStatus.Failed(FileError.Other(e.message ?: e.javaClass.simpleName)))
                false
            }
            if (ok) {
                set(id, TransferStatus.Done)
            } else {
                // Never leave a truncated copy behind under the real name.
                runCatching { DocumentsContract.deleteDocument(resolver, target) }
            }
        }
    }

    /** Queues uploads of picked documents into the directory being shown. */
    fun upload(sources: List<Uri>) {
        val dir = _listing.value.dir ?: return
        var replaceAll: Boolean? = null
        for (uri in sources) {
            val (name, size) = describe(uri)
            val id = ids.incrementAndGet()
            add(Transfer(id, name, TransferDirection.Upload, total = size))
            enqueue(id) { s ->
                val path = dir.child(name)
                try {
                    var replace = false
                    if (s.exists(path.bytes)) {
                        replace = replaceAll ?: ask(name).let { c ->
                            if (c.applyToAll) replaceAll = c.replace
                            c.replace
                        }
                        if (!replace) {
                            set(id, TransferStatus.Skipped)
                            return@enqueue
                        }
                    }
                    set(id, TransferStatus.Running)
                    val pfd = resolver.openFileDescriptor(uri, "r") ?: throw FileNotFoundException(uri.toString())
                    pfd.use { s.upload(path.bytes, it.dup().detachFd(), size?.toULong(), replace, listener(id)) }
                    set(id, TransferStatus.Done)
                } catch (e: FfiException) {
                    fail(id, e)
                } catch (e: Exception) {
                    set(id, TransferStatus.Failed(FileError.Other(e.message ?: e.javaClass.simpleName)))
                }
                if (_listing.value.dir == dir) refresh()
            }
        }
    }

    fun cancel(id: Long) {
        cancelled += id
        _transfers.value.firstOrNull { it.id == id && it.status == TransferStatus.Queued }?.let {
            set(id, TransferStatus.Cancelled)
        }
    }

    fun clearFinished() {
        _transfers.update { list -> list.filter { it.active } }
    }

    private fun enqueue(id: Long, work: suspend (SftpSession) -> Unit) {
        val job = scope.launch(start = CoroutineStart.LAZY) {
            if (id in cancelled) return@launch
            work(ready.await())
        }
        queue.trySend(job)
        onChanged(this)
    }

    private suspend fun ask(name: String): ConflictChoice {
        val answer = CompletableDeferred<ConflictChoice>()
        _conflict.value = UploadConflict(name, answer)
        return try {
            answer.await()
        } finally {
            _conflict.value = null
        }
    }

    private fun listener(id: Long) = object : TransferListener {
        override fun onProgress(done: ULong, total: ULong?): Boolean {
            _transfers.update { list ->
                list.map { if (it.id == id) it.copy(done = done.toLong(), total = total?.toLong() ?: it.total) else it }
            }
            notifier.progress(_transfers.value)
            return id !in cancelled
        }
    }

    private fun add(t: Transfer) {
        _transfers.update { it + t }
        notifier.progress(_transfers.value)
    }

    private fun set(id: Long, status: TransferStatus) {
        _transfers.update { list -> list.map { if (it.id == id) it.copy(status = status) else it } }
        notifier.progress(_transfers.value)
    }

    private fun fail(id: Long, e: FfiException) {
        set(id, if (e is FfiException.Cancelled) TransferStatus.Cancelled else TransferStatus.Failed(e.toFileError()))
        checkAlive(e)
    }

    private fun openForWrite(uri: Uri) =
        // "wt" truncates; a few providers only understand "w".
        (runCatching { resolver.openFileDescriptor(uri, "wt") }.getOrNull() ?: resolver.openFileDescriptor(uri, "w"))
            ?: throw FileNotFoundException(uri.toString())

    private fun describe(uri: Uri): Pair<String, Long?> {
        var name: String? = null
        var size: Long? = null
        runCatching {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    val n = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    val s = c.getColumnIndex(OpenableColumns.SIZE)
                    if (n >= 0 && !c.isNull(n)) name = c.getString(n)
                    // Providers report 0 for sizes they have not measured.
                    if (s >= 0 && !c.isNull(s)) size = c.getLong(s).takeIf { it > 0 }
                }
            }
        }
        // A display name is a file name, never a path.
        val safe = name?.substringAfterLast('/')?.takeIf { it.isNotBlank() && it != "." && it != ".." }
        return (safe ?: uri.lastPathSegment?.substringAfterLast('/') ?: "upload") to size
    }

    // ---- lifecycle ----

    /** The user left the browser: close now, or after the queue drains. */
    fun closeWhenIdle() {
        if (busy) closeWhenIdle = true else close()
    }

    /** Reopened before it closed: keep it. */
    fun keep() {
        closeWhenIdle = false
    }

    private val closed = AtomicBoolean(false)

    fun close() {
        if (!closed.compareAndSet(false, true)) return
        _transfers.value.filter { it.active }.forEach { cancel(it.id) }
        _conflict.value?.answer?.complete(ConflictChoice(replace = false, applyToAll = true))
        val s = sftp
        sftp = null
        end(EndReason.Disconnected, null)
        scope.launch(NonCancellable) {
            if (s != null) {
                withContext(Dispatchers.IO) { s.disconnect() }
                s.destroy()
            }
            notifier.finish(_transfers.value)
            scope.cancel()
        }
    }

    private companion object {
        const val TAG = "YuttyFiles"

        /** Folders first, then by name, ignoring case. */
        val ORDER = compareByDescending<FileItem> { it.isDir }.thenBy(String.CASE_INSENSITIVE_ORDER) { it.name }
    }
}

private fun RemoteEntry.toItem(dir: RemotePath) = FileItem(
    name = name,
    path = dir.child(rawName),
    kind = kind,
    isDir = isDir,
    size = size?.toLong(),
    modified = mtime?.toLong()?.times(1000),
    mode = permissions?.toInt(),
)

fun FfiException.toFileError(): FileError = when (this) {
    is FfiException.NotFound -> FileError.NotFound
    is FfiException.PermissionDenied -> FileError.PermissionDenied
    is FfiException.Exists -> FileError.Exists
    is FfiException.Network, is FfiException.Timeout -> FileError.Network
    is FfiException.Remote -> FileError.Other(detail)
    else -> FileError.Other(detailText())
}

/** POSIX-shell-safe single-argument quoting (leaves simple paths unquoted). */
fun shellQuote(arg: String): String {
    if (arg.isEmpty()) return "''"
    if (arg.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it in "_./:@%+=,-" }) {
        return arg
    }
    return "'" + arg.replace("'", "'\\''") + "'"
}
