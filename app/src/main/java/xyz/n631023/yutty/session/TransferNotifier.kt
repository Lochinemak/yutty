package xyz.n631023.yutty.session

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.SystemClock
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import xyz.n631023.yutty.MainActivity
import xyz.n631023.yutty.R

/**
 * One notification per file session: the running transfer's progress while
 * the queue works, then a summary of what finished.
 */
class TransferNotifier(private val context: Context, private val session: FileSession) {
    private val nm = NotificationManagerCompat.from(context)
    private val notificationId = 1000 + (session.id.hashCode() and 0xFFFF)
    private var lastPost = 0L
    private var lastRunning: Long? = null
    /** A progress notification is up and must be replaced or removed. */
    private var progressShown = false
    private val reported = HashSet<Long>()

    @Synchronized
    fun progress(transfers: List<Transfer>) {
        val running = transfers.firstOrNull { it.status == TransferStatus.Running } ?: return
        val now = SystemClock.elapsedRealtime()
        // Android drops updates posted faster than a few per second.
        if (running.id == lastRunning && now - lastPost < UPDATE_EVERY_MS) return
        lastPost = now
        lastRunning = running.id
        val queued = transfers.count { it.status == TransferStatus.Queued }
        val title = context.getString(
            if (running.direction == TransferDirection.Upload) R.string.files_notify_uploading else R.string.files_notify_downloading,
            running.name,
        )
        val total = running.total
        val builder = base()
            .setContentTitle(title)
            .setSubText(session.host.title)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setProgress(
                PROGRESS_MAX,
                if (total != null && total > 0) ((running.done * PROGRESS_MAX) / total).toInt().coerceIn(0, PROGRESS_MAX) else 0,
                total == null || total <= 0,
            )
        if (queued > 0) builder.setContentText(context.resources.getQuantityString(R.plurals.files_notify_queued, queued, queued))
        post(builder)
        progressShown = true
    }

    @Synchronized
    fun finish(transfers: List<Transfer>) {
        lastRunning = null
        val fresh = transfers.filter { !it.active && it.id !in reported }
        fresh.forEach { reported += it.id }
        val done = fresh.count { it.status == TransferStatus.Done }
        val failed = fresh.count { it.status is TransferStatus.Failed }
        if (done == 0 && failed == 0) {
            // Only cancels or skips: take the progress bar down, but never
            // remove a summary posted by an earlier call.
            if (progressShown) nm.cancel(notificationId)
            progressShown = false
            return
        }
        progressShown = false
        val title = if (failed > 0) {
            context.resources.getQuantityString(R.plurals.files_notify_failed, failed, failed)
        } else {
            context.resources.getQuantityString(R.plurals.files_notify_done, done, done)
        }
        post(base().setContentTitle(title).setSubText(session.host.title).setAutoCancel(true))
    }

    private fun base(): NotificationCompat.Builder {
        ensureChannel()
        val open = PendingIntent.getActivity(
            context,
            0,
            Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        return NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_terminal)
            .setSilent(true)
            .setContentIntent(open)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
    }

    private fun post(builder: NotificationCompat.Builder) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        nm.notify(notificationId, builder.build())
    }

    private fun ensureChannel() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val sys = context.getSystemService(NotificationManager::class.java)
        if (sys.getNotificationChannel(CHANNEL_ID) == null) {
            sys.createNotificationChannel(
                NotificationChannel(CHANNEL_ID, context.getString(R.string.channel_transfers), NotificationManager.IMPORTANCE_LOW),
            )
        }
    }

    private companion object {
        const val CHANNEL_ID = "transfers"
        const val UPDATE_EVERY_MS = 500L
        const val PROGRESS_MAX = 1000
    }
}
