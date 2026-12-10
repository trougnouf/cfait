// SPDX-License-Identifier: GPL-3.0-or-later
package com.trougnouf.cfait.workers

import android.content.Context
import android.content.Intent
import android.util.Log
import com.trougnouf.cfait.widget.updateAllTaskListWidgets
import com.trougnouf.cfait.widget.updateAllTodayNoteWidgets
import androidx.work.CoroutineWorker
import androidx.work.WorkerParameters
import com.trougnouf.cfait.CfaitApplication
import com.trougnouf.cfait.util.AlarmScheduler
import com.trougnouf.cfait.util.GeofenceRegistrar
import com.trougnouf.cfait.util.LocationReminderChecker
import com.trougnouf.cfait.util.NotificationHelper
import com.trougnouf.cfait.widget.TaskListWidget
import kotlinx.coroutines.CancellationException

/**
 * Periodic background worker that performs a full sync and refreshes alarms/UI.
 *
 * This worker is intended to be scheduled via WorkManager (PeriodicWorkRequest).
 * It will call the mobile API's `sync()` method, reschedule the next alarm check,
 * and broadcast a UI refresh intent so any active UI can react.
 */
class PeriodicSyncWorker(
    private val context: Context,
    params: WorkerParameters
) : CoroutineWorker(context, params) {

    override suspend fun doWork(): Result {
        return try {
            Log.d("CfaitPeriodicSync", "Running background sync")

            val app = context.applicationContext as CfaitApplication
            // Wait for the background cache load before touching the store
            app.dataLoaded.await()
            val api = app.api

            // Perform sync with backend / local store
            api.sync()

            // Ensure alarms are up-to-date after sync
            AlarmScheduler.scheduleNextAlarm(context, api)
            AlarmScheduler.cleanupObsoleteNotifications(context, api)
            NotificationHelper.updateOngoingNotifications(context, api)

            // Re-register geofences (reminders/coords may have changed remotely)
            // and evaluate location reminders (rem:@@loc) after the sync, so a
            // task completed on another device is not reminded about. No-op
            // when no location reminders exist.
            GeofenceRegistrar.register(context, api)
            LocationReminderChecker.check(context, api)

            // Update widgets with fresh data after sync
            updateAllTaskListWidgets(context)
            updateAllTodayNoteWidgets(context)

            // Notify UI to refresh if open
            val intent = Intent(NotificationActionWorker.BROADCAST_REFRESH)
            intent.setPackage(context.packageName)
            context.sendBroadcast(intent)

            Result.success()
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            Log.e("CfaitPeriodicSync", "Sync failed", e)
            // Mirror the failure into the Rust logger so it also lands in
            // cfait.log (included in "Export debug data"), not just logcat.
            try {
                val app = context.applicationContext as CfaitApplication
                app.api.logMessage("ERROR", "CfaitPeriodicSync", "Sync failed: ${e.message ?: e.javaClass.simpleName}")
            } catch (_: Exception) {
            }

            val intent = Intent(NotificationActionWorker.BROADCAST_REFRESH)
            intent.putExtra(NotificationActionWorker.KEY_SYNC_ERROR, e.message)
            intent.setPackage(context.packageName)
            context.sendBroadcast(intent)

            Result.retry()
        }
    }
}
