package dev.clawseed.demo

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import dev.clawseed.sdk.core.model.ChatEvent
import java.util.concurrent.ConcurrentHashMap

object BackgroundJobNotifier {
    private val deliveredJobs = ConcurrentHashMap.newKeySet<String>()
    private val deliveredA2aTasks = ConcurrentHashMap.newKeySet<String>()
    private val deliveredChatEvents = ConcurrentHashMap.newKeySet<String>()
    private val deliveredTurns = ConcurrentHashMap.newKeySet<String>()

    @Volatile
    private var appInForeground = false

    fun setAppInForeground(inForeground: Boolean) {
        appInForeground = inForeground
    }

    fun notifyIfBackground(
        context: Context,
        event: ChatEvent.BackgroundJobCompleted,
        sessionId: String?,
    ) {
        if (appInForeground || event.jobId.isBlank() || !deliveredJobs.add(event.jobId)) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) return

        val notificationManager =
            context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        notificationManager.createNotificationChannel(
            NotificationChannel(
                CHANNEL_ID,
                context.getString(R.string.background_job_channel),
                NotificationManager.IMPORTANCE_DEFAULT,
            ).apply {
                description = context.getString(R.string.background_job_channel_description)
            },
        )

        val intent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            sessionId?.let { putExtra(MainActivity.EXTRA_SESSION_ID, it) }
        }
        val pendingIntent = PendingIntent.getActivity(
            context,
            event.jobId.hashCode(),
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val succeeded = event.status == "succeeded"
        val title = if (succeeded) {
            context.getString(R.string.background_job_succeeded)
        } else {
            context.getString(R.string.background_job_finished, event.status)
        }
        val detail = when {
            event.error != null -> event.error
            event.exitCode != null -> context.getString(R.string.background_job_exit_code, event.exitCode)
            else -> context.getString(R.string.background_job_status, event.status)
        }
        val notification = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(if (succeeded) android.R.drawable.ic_dialog_info else android.R.drawable.ic_dialog_alert)
            .setContentTitle(title)
            .setContentText(detail)
            .setAutoCancel(true)
            .setContentIntent(pendingIntent)
            .build()
        notificationManager.notify(event.jobId.hashCode(), notification)
    }

    fun notifyA2aTask(context: Context, event: dev.clawseed.sdk.core.model.ChatEvent.A2aTaskUpdated) {
        val terminalStates = setOf("completed", "failed", "canceled", "rejected", "expired")
        val actionStates = setOf("waiting_input", "needs_auth")
        if (event.state !in terminalStates && event.state !in actionStates) return
        if (appInForeground || event.taskId.isBlank()) return
        val dedupeKey = "${event.taskId}:${event.state}:${event.resultText?.take(80).orEmpty()}"
        if (!deliveredA2aTasks.add(dedupeKey)) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) return
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.createNotificationChannel(
            NotificationChannel(
                A2A_CHANNEL_ID,
                context.getString(R.string.a2a_task_channel),
                NotificationManager.IMPORTANCE_DEFAULT,
            ).apply {
                description = context.getString(R.string.a2a_task_channel_description)
            },
        )
        val title = when (event.state) {
            "completed" -> context.getString(R.string.a2a_task_notification_completed)
            "waiting_input" -> context.getString(R.string.a2a_task_notification_needs_input)
            "needs_auth" -> context.getString(R.string.a2a_task_notification_needs_auth)
            else -> context.getString(R.string.a2a_task_notification_failed, event.state)
        }
        val detail = (event.resultText ?: event.lastError ?: event.progress
            ?: "${event.agentId} · ${event.skill}")
            .replace(Regex("\\s+"), " ")
            .trim()
            .take(180)
        val intent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val pendingIntent = PendingIntent.getActivity(
            context,
            event.taskId.hashCode(),
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = NotificationCompat.Builder(context, A2A_CHANNEL_ID)
            .setSmallIcon(if (event.state == "completed") android.R.drawable.ic_dialog_info else android.R.drawable.ic_dialog_alert)
            .setContentTitle(title)
            .setContentText(detail)
            .setStyle(NotificationCompat.BigTextStyle().bigText(detail))
            .setAutoCancel(true)
            .setContentIntent(pendingIntent)
            .build()
        val notificationId = (event.taskId + ":" + event.state).hashCode()
        manager.notify(notificationId, notification)
    }

    fun notifyChatCompleted(context: Context, sessionId: String?, response: String, turnId: String? = null) {
        notifyChatResult(context, sessionId, succeeded = true, detail = response, turnId = turnId)
    }

    fun notifyChatFailed(context: Context, sessionId: String?, error: String, turnId: String? = null) {
        notifyChatResult(context, sessionId, succeeded = false, detail = error, turnId = turnId)
    }

    private fun notifyChatResult(
        context: Context,
        sessionId: String?,
        succeeded: Boolean,
        detail: String,
        turnId: String? = null,
    ) {
        if (appInForeground || sessionId.isNullOrBlank()) return
        val cleanDetail = detail.replace(Regex("\\s+"), " ").trim()
        val eventKey = "$sessionId:$succeeded:$cleanDetail"
        if (turnId != null) {
            if (!deliveredTurns.add("$sessionId:$turnId")) return
        } else if (!deliveredChatEvents.add(eventKey)) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) return

        val notificationManager =
            context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        notificationManager.createNotificationChannel(
            NotificationChannel(
                CHAT_CHANNEL_ID,
                context.getString(R.string.chat_background_channel),
                NotificationManager.IMPORTANCE_DEFAULT,
            ).apply {
                description = context.getString(R.string.chat_background_channel_description)
            },
        )

        val intent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra(MainActivity.EXTRA_SESSION_ID, sessionId)
        }
        val pendingIntent = PendingIntent.getActivity(
            context,
            sessionId.hashCode(),
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val title = context.getString(
            if (succeeded) R.string.chat_background_completed else R.string.chat_background_failed,
        )
        val visibleDetail = cleanDetail.ifBlank {
            context.getString(R.string.chat_background_response_empty)
        }.take(180)
        val notification = NotificationCompat.Builder(context, CHAT_CHANNEL_ID)
            .setSmallIcon(if (succeeded) android.R.drawable.ic_dialog_info else android.R.drawable.ic_dialog_alert)
            .setContentTitle(title)
            .setContentText(visibleDetail)
            .setStyle(NotificationCompat.BigTextStyle().bigText(visibleDetail))
            .setAutoCancel(true)
            .setContentIntent(pendingIntent)
            .build()
        notificationManager.notify(sessionId.hashCode(), notification)
    }

    private const val CHANNEL_ID = "background_jobs"
    private const val CHAT_CHANNEL_ID = "chat_completions"
    private const val A2A_CHANNEL_ID = "a2a_tasks"
}
