// SPDX-License-Identifier: GPL-3.0-or-later
// Background worker for rescheduling alarms on boot.
package com.trougnouf.cfait.workers

import android.content.Context
import android.util.Log
import androidx.work.CoroutineWorker
import androidx.work.WorkerParameters
import com.trougnouf.cfait.CfaitApplication
import com.trougnouf.cfait.util.AlarmScheduler
import com.trougnouf.cfait.util.GeofenceRegistrar
import com.trougnouf.cfait.util.LocationReminderChecker
import com.trougnouf.cfait.util.NotificationHelper
import kotlinx.coroutines.CancellationException

class BootWorker(
    private val context: Context,
    params: WorkerParameters
) : CoroutineWorker(context, params) {

    override suspend fun doWork(): Result {
        return try {
            Log.d("CfaitBootWorker", "Rescheduling alarms after boot")

            // Use Singleton
            val app = context.applicationContext as CfaitApplication
            // Wait for the background cache load before touching the store
            app.dataLoaded.await()
            val api = app.api

            // Pull remote state before scheduling so an alarm dismissed or
            // completed on another device while the device was off is not
            // fired from the stale cache. Best-effort: when offline, fall
            // back to the cached state rather than skipping alarms entirely.
            try {
                api.sync()
            } catch (e: Exception) {
                Log.w("CfaitBootWorker", "Pre-schedule sync failed: ${e.message}")
            }

            AlarmScheduler.scheduleNextAlarm(context, api)
            AlarmScheduler.cleanupObsoleteNotifications(context, api)
            NotificationHelper.updateOngoingNotifications(context, api)
            // Proximity alerts do not survive a reboot: re-register, then also
            // run a polling evaluation in case the device moved while off.
            GeofenceRegistrar.register(context, api)
            LocationReminderChecker.check(context, api)
            Result.success()
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            Log.e("CfaitBootWorker", "Error", e)
            Result.retry()
        }
    }
}
