// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./android/app/src/main/java/com/trougnouf/cfait/MainActivity.kt
package com.trougnouf.cfait

import android.Manifest
import android.app.UiModeManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.res.Resources
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.lifecycle.lifecycleScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.snapshots.SnapshotStateMap
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.*
import androidx.compose.runtime.livedata.observeAsState
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.core.content.ContextCompat
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.rememberNavController
import androidx.work.Data
import androidx.work.ExistingWorkPolicy
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.WorkInfo
import androidx.work.WorkManager
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.Constraints
import androidx.work.NetworkType
import java.util.concurrent.TimeUnit
import com.trougnouf.cfait.workers.PeriodicSyncWorker
import com.trougnouf.cfait.core.MobileCalendar
import com.trougnouf.cfait.core.MobileLocation
import com.trougnouf.cfait.core.MobileTag
import com.trougnouf.cfait.core.MobileTask
import com.trougnouf.cfait.ui.HelpScreen
import com.trougnouf.cfait.ui.HomeScreen
import com.trougnouf.cfait.ui.IcsImportScreen
import com.trougnouf.cfait.ui.SettingsScreen
import com.trougnouf.cfait.ui.AdvancedSettingsScreen
import com.trougnouf.cfait.ui.TaskDetailScreen
import com.trougnouf.cfait.util.AlarmScheduler
import com.trougnouf.cfait.util.showToast
import com.trougnouf.cfait.util.GeofenceRegistrar
import com.trougnouf.cfait.util.LocationReminderChecker
import com.trougnouf.cfait.util.NotificationHelper
import com.trougnouf.cfait.widget.EXTRA_CALENDAR_HREF
import com.trougnouf.cfait.widget.EXTRA_FOCUS_TASK_UID
import com.trougnouf.cfait.widget.EXTRA_JOURNAL_TODAY
import com.trougnouf.cfait.widget.EXTRA_PRESET_SEARCH
import com.trougnouf.cfait.widget.EXTRA_QUICK_ADD
import com.trougnouf.cfait.widget.TaskListWidget
import com.trougnouf.cfait.workers.AlarmWorker
import com.trougnouf.cfait.workers.CalendarMigrationWorker
import com.trougnouf.cfait.workers.CalendarSyncWorker
import com.trougnouf.cfait.workers.NotificationActionWorker
import com.trougnouf.cfait.widget.updateAllTaskListWidgets
import com.trougnouf.cfait.widget.updateAllTodayNoteWidgets
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import android.content.res.Configuration
import android.util.Log
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import com.trougnouf.cfait.core.CfaitMobile
import com.trougnouf.cfait.core.MobileFirstDayOfWeek
import com.trougnouf.cfait.core.MobileGoal
import com.trougnouf.cfait.core.MobileViewData
import com.trougnouf.cfait.ui.TreeEditorScreen
import com.trougnouf.cfait.ui.triggerBackgroundSync
import java.util.Locale
import kotlin.math.max
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

// The app's own Configuration.uiMode is the primary signal, but some ROMs
// (e.g. /e/OS, certain Samsung builds) don't propagate the night qualifier to
// every app's configuration when dark mode is toggled, which left the "auto"
// theme stuck on light. Fall back to the system-wide configuration and the raw
// UiModeManager night-mode setting.
private fun isSystemInDarkMode(context: Context, configuration: Configuration): Boolean {
    val nightMask = Configuration.UI_MODE_NIGHT_MASK
    if (configuration.uiMode and nightMask == Configuration.UI_MODE_NIGHT_YES) return true
    val systemNight = Resources.getSystem().configuration.uiMode and nightMask
    if (systemNight == Configuration.UI_MODE_NIGHT_YES) return true
    if (configuration.uiMode and nightMask == Configuration.UI_MODE_NIGHT_NO &&
        systemNight == Configuration.UI_MODE_NIGHT_NO
    ) {
        val uiModeManager = context.getSystemService(UiModeManager::class.java)
        return uiModeManager?.nightMode == UiModeManager.MODE_NIGHT_YES
    }
    return false
}

class MainActivity : ComponentActivity() {
    // Tracks the intent driving the UI so onNewIntent can update the
    // composition in place instead of recreating the whole activity.
    private val currentIntent = mutableStateOf<Intent?>(null)

    override fun attachBaseContext(newBase: Context) {
        val prefs = newBase.getSharedPreferences("cfait_prefs", Context.MODE_PRIVATE)
        val savedLang = prefs.getString("language", null)

        if (savedLang != null && savedLang != "auto" && Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            val locale = Locale.forLanguageTag(savedLang.replace("_", "-"))
            val config = Configuration(newBase.resources.configuration)
            config.setLocale(locale)
            super.attachBaseContext(newBase.createConfigurationContext(config))
        } else {
            super.attachBaseContext(newBase)
        }
    }

    override fun onResume() {
        super.onResume()
        // Evaluate location reminders (rem:@@loc) whenever the app comes to the
        // foreground; a no-op when none exist. Uses the cached last-known fix.
        val app = application as CfaitApplication
        CoroutineScope(Dispatchers.Main + SupervisorJob()).launch {
            app.dataLoaded.await()
            GeofenceRegistrar.register(this@MainActivity, app.api)
            LocationReminderChecker.check(this@MainActivity, app.api)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val app = application as CfaitApplication
        val api = app.api

        // Retrieve saved theme preference (defaulting to "auto")
        val sharedPrefs = getSharedPreferences("cfait_ui_prefs", Context.MODE_PRIVATE)
        val savedTheme = sharedPrefs.getString("app_theme", "auto") ?: "auto"
        val savedTabPos = sharedPrefs.getString("tab_position", "bottom") ?: "bottom"
        val savedActionBarPos = sharedPrefs.getString("action_bar_position", "top") ?: "top"
        val savedTabAutoHide = sharedPrefs.getBoolean("tab_auto_hide", true)
        val savedFontScale = sharedPrefs.getFloat("font_scale", 1.0f)

        currentIntent.value = intent
        setContent {
            // Lift theme state to root so SettingsScreen can update it
            var currentTheme by remember { mutableStateOf(savedTheme) }
            var tabPosition by remember { mutableStateOf(savedTabPos) }
            var actionBarPosition by remember { mutableStateOf(savedActionBarPos) }
            var tabAutoHide by remember { mutableStateOf(savedTabAutoHide) }
            var fontScale by remember { mutableFloatStateOf(savedFontScale) }

            // Determine the color scheme based on preference and system state
            val context = LocalContext.current
            val configuration = LocalConfiguration.current
            // Re-check the system night mode on any configuration change, even
            // when the activity itself is not recreated.
            var configTick by remember { mutableLongStateOf(0L) }
            DisposableEffect(Unit) {
                val receiver = object : BroadcastReceiver() {
                    override fun onReceive(ctx: Context?, intent: Intent?) {
                        configTick = System.currentTimeMillis()
                    }
                }
                val filter = IntentFilter(Intent.ACTION_CONFIGURATION_CHANGED)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
                } else {
                    context.registerReceiver(receiver, filter)
                }
                onDispose { context.unregisterReceiver(receiver) }
            }
            val systemInDark = remember(configuration.uiMode, configTick) {
                isSystemInDarkMode(context, configuration)
            }
            val dynamicAvailable = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S

            val colorScheme: ColorScheme = remember(currentTheme, systemInDark) {
                when (currentTheme) {
                    "light" -> lightColorScheme()
                    "dark" -> darkColorScheme()
                    "amoled" -> {
                        val base = if (dynamicAvailable) dynamicDarkColorScheme(context) else darkColorScheme()
                        base.copy(
                            background = Color.Black,
                            surface = Color.Black
                        )
                    }
                    "dynamic_light" -> if (dynamicAvailable) dynamicLightColorScheme(context) else lightColorScheme()
                    "dynamic_dark" -> if (dynamicAvailable) dynamicDarkColorScheme(context) else darkColorScheme()
                    // Auto: Prefer dynamic if available, otherwise standard
                    else -> {
                        if (dynamicAvailable) {
                            if (systemInDark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
                        } else {
                            if (systemInDark) darkColorScheme() else lightColorScheme()
                        }
                    }
                }
            }

            MaterialTheme(colorScheme = colorScheme) {
                val currentDensity = LocalDensity.current
                val customDensity = Density(
                    density = currentDensity.density,
                    fontScale = currentDensity.fontScale * fontScale
                )
                CompositionLocalProvider(
                    LocalDensity provides customDensity
                ) {
                    CfaitNavHost(
                        api = api,
                        intent = currentIntent,
                        currentTheme = currentTheme,
                        onThemeChange = { newTheme ->
                            currentTheme = newTheme
                            sharedPrefs.edit().putString("app_theme", newTheme).apply()
                        },
                        tabPosition = tabPosition,
                        onTabPositionChange = { newPos ->
                            tabPosition = newPos
                            sharedPrefs.edit().putString("tab_position", newPos).apply()
                        },
                        actionBarPosition = actionBarPosition,
                        onActionBarPositionChange = { newPos ->
                            actionBarPosition = newPos
                            sharedPrefs.edit().putString("action_bar_position", newPos).apply()
                        },
                        tabAutoHide = tabAutoHide,
                        onTabAutoHideChange = { newHide ->
                            tabAutoHide = newHide
                            sharedPrefs.edit().putBoolean("tab_auto_hide", newHide).apply()
                        },
                        fontScale = fontScale,
                        onFontScaleChange = { newScale ->
                            fontScale = newScale
                            sharedPrefs.edit().putFloat("font_scale", newScale).apply()
                        }
                    )
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        // Update the composition in place; a full recreate would re-run the
        // fastStart sync for every notification or widget tap.
        currentIntent.value = intent
    }
}

@Composable
fun CfaitNavHost(
    api: CfaitMobile,
    intent: State<Intent?> = mutableStateOf(null),
    currentTheme: String,
    onThemeChange: (String) -> Unit,
    tabPosition: String,
    onTabPositionChange: (String) -> Unit,
    actionBarPosition: String,
    onActionBarPositionChange: (String) -> Unit,
    tabAutoHide: Boolean,
    onTabAutoHideChange: (Boolean) -> Unit,
    fontScale: Float,
    onFontScaleChange: (Float) -> Unit
) {
    val navController = rememberNavController()
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val currentIntent by intent

    // Data State
    var calendars by remember { mutableStateOf<List<MobileCalendar>>(emptyList()) }
    val listStates = remember { mutableStateMapOf<String, LazyListState>() }
    var goals by remember { mutableStateOf<Map<String, MobileGoal>>(emptyMap()) }
    var defaultDurationGoalMins by remember { mutableIntStateOf(60) }
    var sessionsCountAsCompletions by remember { mutableStateOf(false) }
    var showCalendarsTab by remember { mutableStateOf(true) }
    var showTagsTab by remember { mutableStateOf(true) }
    var showLocationsTab by remember { mutableStateOf(true) }
    var showGoalsTab by remember { mutableStateOf(true) }
    var showJournalTab by remember { mutableStateOf(true) }
    var firstDayOfWeek by remember { mutableStateOf(MobileFirstDayOfWeek.MONDAY) }
    var viewData by remember { mutableStateOf<MobileViewData?>(null) }
    var aliases by remember { mutableStateOf<Map<String, List<String>>>(emptyMap()) }
    var defaultCalHref by remember { mutableStateOf<String?>(null) }
    var hasUnsynced by remember { mutableStateOf(false) }
    var lastSyncFailed by remember { mutableStateOf(false) }
    // Add state for default priority
    var defaultPriority by remember { mutableIntStateOf(5) }
    var autoScrollUid by remember { mutableStateOf<String?>(null) }
    var focusNewTask by remember { mutableStateOf(false) }
    var quickAddCalHref by remember { mutableStateOf<String?>(null) }
    var journalTodayHref by remember { mutableStateOf<String?>(null) }
    var presetSearch by remember { mutableStateOf<Pair<String, String?>?>(null) }
    var refreshTick by remember { mutableLongStateOf(System.currentTimeMillis()) }
    var isLoading by remember { mutableStateOf(false) }
    var showQuickFilter by remember { mutableStateOf(true) }
    var quickFilterTerm by remember { mutableStateOf("is:ready") }
    var quickFilterIcon by remember { mutableStateOf("f0fa9") }
    var strikethroughCompleted by remember { mutableStateOf(true) }
    var showInlineDescriptions by remember { mutableStateOf(true) }
    var dimFutureTasks by remember { mutableStateOf(false) }

    // ICS Import State
    var icsContentToImport by remember { mutableStateOf<String?>(null) }

    // --- WORK MANAGER OBSERVATION ---
    val workManager = WorkManager.getInstance(context)

    // Observe the specific unique work we queue for calendar sync
    val calendarWorkInfo by workManager
        .getWorkInfosForUniqueWorkLiveData(CalendarSyncWorker.UNIQUE_WORK_NAME)
        .observeAsState()

    val currentWorkInfo = calendarWorkInfo?.firstOrNull()
    val isCalendarSyncRunning =
        currentWorkInfo?.state == WorkInfo.State.RUNNING || currentWorkInfo?.state == WorkInfo.State.ENQUEUED

    // React to completion to show Toasts
    // NOTE: Suppress toasts on FAILED for periodic/background sync to avoid alarming the user.
    LaunchedEffect(currentWorkInfo?.state) {
        try {
            if (currentWorkInfo?.state == WorkInfo.State.SUCCEEDED) {
                val msg = currentWorkInfo.outputData.getString(CalendarSyncWorker.OUTPUT_MESSAGE)
                if (msg != null) {
                    showToast(context, msg, Toast.LENGTH_LONG)
                }
            } else if (currentWorkInfo?.state == WorkInfo.State.FAILED) {
                // Do not show a toast for periodic/background sync failures to avoid alarming the user.
                // Log the failure for diagnostics instead.
                val msg = currentWorkInfo.outputData.getString(CalendarSyncWorker.OUTPUT_MESSAGE) ?: "Unknown error"
                Log.w("CfaitMain", "Periodic calendar sync failed: $msg")
            }
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            Log.e("CfaitMain", "Error handling WorkManager state change", e)
        }
    }

    // --- OBSERVE MIGRATION WORKER ---
    val migrationWorkInfo by workManager
        .getWorkInfosForUniqueWorkLiveData(CalendarMigrationWorker.UNIQUE_WORK_NAME)
        .observeAsState()

    val currentMigration = migrationWorkInfo?.firstOrNull()

    LaunchedEffect(currentMigration?.state) {
        try {
            if (currentMigration?.state == WorkInfo.State.SUCCEEDED) {
                val msg = currentMigration.outputData.getString(CalendarMigrationWorker.OUTPUT_MESSAGE)
                showToast(context, msg ?: context.getString(R.string.migration_complete), Toast.LENGTH_LONG)

                // Force refresh UI
                val intent = Intent(NotificationActionWorker.BROADCAST_REFRESH)
                intent.setPackage(context.packageName)
                context.sendBroadcast(intent)

                // Prune the work so the Toast doesn't appear on next launch
                workManager.pruneWork()
            } else if (currentMigration?.state == WorkInfo.State.FAILED) {
                val msg = currentMigration.outputData.getString(CalendarMigrationWorker.OUTPUT_MESSAGE)
                showToast(context, msg ?: context.getString(R.string.migration_failed, "unknown error"), Toast.LENGTH_LONG)

                // Prune failed work too so user can retry immediately without UI glitch
                workManager.pruneWork()
            }
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            Log.e("CfaitMain", "Error observing migration worker", e)
        }
    }
    // --------------------------------

    val launcher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { }

    LaunchedEffect(Unit) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (ContextCompat.checkSelfPermission(
                    context,
                    Manifest.permission.POST_NOTIFICATIONS
                ) != PackageManager.PERMISSION_GRANTED
            ) {
                // Only prompt once; the user can still grant it in system settings.
                val uiPrefs = context.getSharedPreferences("cfait_ui_prefs", Context.MODE_PRIVATE)
                if (!uiPrefs.getBoolean("notif_perm_prompted", false)) {
                    uiPrefs.edit().putBoolean("notif_perm_prompted", true).apply()
                    launcher.launch(Manifest.permission.POST_NOTIFICATIONS)
                }
            }
        }
    }

    fun refreshLists() {
        Log.d("CfaitMain", "refreshLists() called")
        scope.launch(Dispatchers.IO) {
            try {
                refreshTick = System.currentTimeMillis()
                val config = api.getConfig()
                calendars = api.getCalendars()
                defaultCalHref = config.defaultCalendar
                defaultPriority = config.defaultPriority.toInt() // Fetch config value
                goals = config.goals
                defaultDurationGoalMins = config.defaultDurationGoalMins.toInt()
                sessionsCountAsCompletions = config.sessionsCountAsCompletions
                showCalendarsTab = config.showCalendarsTab
                showTagsTab = config.showTagsTab
                showLocationsTab = config.showLocationsTab
                showGoalsTab = config.showGoalsTab
                showJournalTab = config.showJournalTab
                firstDayOfWeek = config.firstDayOfWeek

                hasUnsynced = api.hasUnsyncedChanges()
                showQuickFilter = config.showQuickFilter
                quickFilterTerm = config.quickFilterTerm
                quickFilterIcon = config.quickFilterIcon
                strikethroughCompleted = config.strikethroughCompleted
                showInlineDescriptions = config.showInlineDescriptions
                dimFutureTasks = config.dimFutureTasks
                AlarmScheduler.scheduleNextAlarm(context, api)
                AlarmScheduler.cleanupObsoleteNotifications(context, api)
                NotificationHelper.updateOngoingNotifications(context, api)

                // Update widgets so they reflect mutations immediately
                updateAllTaskListWidgets(context)
                updateAllTodayNoteWidgets(context)

                // Dynamically update Background Sync Worker based on config
                val interval = config.autoRefreshInterval
                if (interval > 0u) {
                    val mins = max(15L, interval.toLong()) // Android enforces a 15 min minimum
                    val request = PeriodicWorkRequestBuilder<PeriodicSyncWorker>(mins, TimeUnit.MINUTES)
                        .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                        .build()

                    // UPDATE ensures we don't brutally reset the timer if it's already running
                    workManager.enqueueUniquePeriodicWork(
                        "cfait_periodic_sync",
                        ExistingPeriodicWorkPolicy.UPDATE,
                        request
                    )
                } else {
                    workManager.cancelUniqueWork("cfait_periodic_sync")
                }
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                Log.e("CfaitMain", "Exception in refreshLists", e)
            }
        }
    }

    DisposableEffect(Unit) {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) {
                if (intent?.action == NotificationActionWorker.BROADCAST_REFRESH) {
                    Log.d("CfaitMain", "Received REFRESH_UI broadcast")

                    val syncError = intent.getStringExtra(NotificationActionWorker.KEY_SYNC_ERROR)
                    if (syncError != null) {
                        lastSyncFailed = true
                        val authErrorStr = context?.getString(R.string.error_auth_failed) ?: "Authentication failed"
                        if (syncError.contains(authErrorStr) || syncError.contains("401") || syncError.contains("Unauthorized") || syncError.contains("403") || syncError.contains("Forbidden")) {
                            showToast(context, authErrorStr, Toast.LENGTH_LONG)
                        }
                    } else {
                        // We do not set lastSyncFailed to false here because a manual sync might be running
                        // and we don't want to clear its failure state incorrectly.
                    }
                    
                    refreshLists()
                }
            }
        }
        val filter = IntentFilter(NotificationActionWorker.BROADCAST_REFRESH)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            context.registerReceiver(receiver, filter)
        }
        onDispose {
            context.unregisterReceiver(receiver)
        }
    }

    fun fastStart() {
        refreshLists()
        scope.launch(Dispatchers.IO) {
            isLoading = true
            try {
                api.sync()
                lastSyncFailed = false
                refreshLists()
                val request = OneTimeWorkRequestBuilder<AlarmWorker>().build()
                WorkManager.getInstance(context).enqueueUniqueWork(
                    "cfait_manual_check",
                    ExistingWorkPolicy.KEEP,
                    request
                )
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                Log.e("CfaitMain", "fastStart failed", e)
                lastSyncFailed = true
                val syncError = e.message ?: ""
                val authErrorStr = context.getString(R.string.error_auth_failed)
                if (syncError.contains(authErrorStr) || syncError.contains("401") || syncError.contains("Unauthorized") || syncError.contains("403") || syncError.contains("Forbidden")) {
                    showToast(context, authErrorStr, Toast.LENGTH_LONG)
                }
            }
            isLoading = false
        }
    }

    fun saveTaskInBackground(uid: String, smart: String, desc: String) {
        scope.launch(Dispatchers.IO) {
            try {
                val current = api.getTaskByUid(uid)
                // Skip the FFI round-trips (and their journal writes) when
                // neither field actually changed. If we can't read the current
                // task, assume it changed and proceed with the save.
                val smartChanged = current?.smartString != smart
                val descChanged = current?.description != desc
                if (smartChanged) api.updateTaskSmart(uid, smart)
                if (descChanged) api.updateTaskDescription(uid, desc)
                if (smartChanged || descChanged) {
                    refreshLists()
                    triggerBackgroundSync(context, api)
                }
            } catch (e: Exception) {
                if (e is CancellationException) throw e // IGNORE CANCELLATION (don't show to user)
                showToast(
                    context,
                    context.getString(R.string.save_failed, e.message ?: ""),
                    Toast.LENGTH_LONG
                )
                refreshLists()
            }
        }
    }

    fun handleDeleteEvents() {
        val workRequest = OneTimeWorkRequestBuilder<CalendarSyncWorker>()
            .setInputData(Data.Builder().putString(CalendarSyncWorker.KEY_MODE, CalendarSyncWorker.MODE_DELETE).build())
            .build()

        workManager.enqueueUniqueWork(
            CalendarSyncWorker.UNIQUE_WORK_NAME,
            ExistingWorkPolicy.REPLACE,
            workRequest
        )
        showToast(context, context.getString(R.string.deleting_events_background), Toast.LENGTH_SHORT)
    }

    fun handleCreateMissingEvents() {
        val workRequest = OneTimeWorkRequestBuilder<CalendarSyncWorker>()
            .setInputData(Data.Builder().putString(CalendarSyncWorker.KEY_MODE, CalendarSyncWorker.MODE_CREATE).build())
            .build()

        workManager.enqueueUniqueWork(
            CalendarSyncWorker.UNIQUE_WORK_NAME,
            ExistingWorkPolicy.REPLACE,
            workRequest
        )
        showToast(context, context.getString(R.string.creating_events_background), Toast.LENGTH_SHORT)
    }

    fun handleMigration(sourceHref: String, targetHref: String) {
        val workRequest = OneTimeWorkRequestBuilder<CalendarMigrationWorker>()
            .setInputData(
                Data.Builder()
                    .putString(CalendarMigrationWorker.KEY_SOURCE_HREF, sourceHref)
                    .putString(CalendarMigrationWorker.KEY_TARGET_HREF, targetHref)
                    .build()
            )
            .build()

        workManager.enqueueUniqueWork(
            CalendarMigrationWorker.UNIQUE_WORK_NAME,
            ExistingWorkPolicy.KEEP,
            workRequest
        )
        showToast(context, context.getString(R.string.migrating_tasks_background), Toast.LENGTH_SHORT)
    }

    LaunchedEffect("fastStart") { fastStart() }

    LaunchedEffect(currentIntent) {
        currentIntent?.let {
            val focusUid = it.getStringExtra(EXTRA_FOCUS_TASK_UID)
            if (focusUid != null) {
                autoScrollUid = focusUid
                it.removeExtra(EXTRA_FOCUS_TASK_UID)
            }

            if (it.getStringExtra(EXTRA_QUICK_ADD) != null) {
                focusNewTask = true
                quickAddCalHref = it.getStringExtra(EXTRA_CALENDAR_HREF)
                journalTodayHref = null
                presetSearch = null
                it.removeExtra(EXTRA_QUICK_ADD)
                it.removeExtra(EXTRA_CALENDAR_HREF)
            }

            val journalToday = it.getStringExtra(EXTRA_JOURNAL_TODAY)
            if (journalToday != null) {
                journalTodayHref = it.getStringExtra(EXTRA_CALENDAR_HREF) ?: ""
                it.removeExtra(EXTRA_JOURNAL_TODAY)
                it.removeExtra(EXTRA_CALENDAR_HREF)
            }

            val presetSearchQuery = it.getStringExtra(EXTRA_PRESET_SEARCH)
            if (presetSearchQuery != null) {
                val calHref = it.getStringExtra(EXTRA_CALENDAR_HREF)
                presetSearch = presetSearchQuery to calHref
                it.removeExtra(EXTRA_PRESET_SEARCH)
                it.removeExtra(EXTRA_CALENDAR_HREF)
            }

            if (it.action == Intent.ACTION_VIEW) {
                val uri: Uri? = it.data
                uri?.let { fileUri ->
                    // Calendar exports can be large; read the file off the main thread
                    scope.launch(Dispatchers.IO) {
                        try {
                            val inputStream = context.contentResolver.openInputStream(fileUri)
                            val icsContent = inputStream?.bufferedReader()?.use { reader -> reader.readText() }

                            if (icsContent != null) {
                                icsContentToImport = icsContent
                                withContext(Dispatchers.Main) {
                                    navController.navigate("ics_import")
                                }
                            } else {
                                showToast(
                                    context,
                                    context.getString(R.string.failed_to_read_ics_file),
                                    Toast.LENGTH_LONG
                                )
                            }
                        } catch (e: Exception) {
                            if (e is CancellationException) throw e
                            showToast(
                                context,
                                context.getString(R.string.error_opening_file, e.message ?: ""),
                                Toast.LENGTH_LONG
                            )
                        }
                    }
                }
            }
        }
    }

    NavHost(navController, startDestination = "home") {
        composable("home") {
            HomeScreen(
                api = api,
                calendars = calendars,
                viewData = viewData,
                aliases = aliases,
                onUpdateViewData = { newViewData, newAliases ->
                    viewData = newViewData
                    aliases = newAliases
                },
                defaultCalHref = defaultCalHref,
                defaultPriority = defaultPriority, // Pass it here
                isLoading = isLoading,
                hasUnsynced = hasUnsynced,
                autoScrollUid = autoScrollUid,
                focusNewTask = focusNewTask,
                quickAddCalHref = quickAddCalHref,
                journalTodayHref = journalTodayHref,
                presetSearch = presetSearch,
                showQuickFilter = showQuickFilter,
                quickFilterTerm = quickFilterTerm,
                quickFilterIcon = quickFilterIcon,
                refreshTick = refreshTick,
                tabPosition = tabPosition,
                actionBarPosition = actionBarPosition,
                tabAutoHide = tabAutoHide,
                strikethroughCompleted = strikethroughCompleted,
                showInlineDescriptions = showInlineDescriptions,
                dimFutureTasks = dimFutureTasks,
                listStates = listStates,
                goals = goals,
                showCalendarsTab = showCalendarsTab,
                showTagsTab = showTagsTab,
                showLocationsTab = showLocationsTab,
                showGoalsTab = showGoalsTab,
                showJournalTab = showJournalTab,
                firstDayOfWeek = firstDayOfWeek,
                defaultDurationGoalMins = defaultDurationGoalMins,
                sessionsCountAsCompletions = sessionsCountAsCompletions,
                onGlobalRefresh = { fastStart() },
                onSettings = { navController.navigate("settings") },
                onTaskClick = { uid -> navController.navigate("detail/$uid") },
                onDataChanged = { refreshLists() },
                onMigrateLocal = { sourceHref, targetHref -> handleMigration(sourceHref, targetHref) },
                onAutoScrollComplete = { autoScrollUid = null },
                onNewTaskFocusComplete = { focusNewTask = false; quickAddCalHref = null },
                onJournalTodayComplete = { journalTodayHref = null },
                onPresetSearchComplete = { presetSearch = null }
            )
        }
        composable("detail/{uid}") { backStackEntry ->
            val uid = backStackEntry.arguments?.getString("uid")
            if (uid != null) {
                TaskDetailScreen(
                    api = api,
                    uid = uid,
                    calendars = calendars,
                    aliases = aliases,
                    onBack = {
                        navController.popBackStack()
                        refreshLists()
                    },
                    onSave = { smart, desc ->
                        saveTaskInBackground(uid, smart, desc)
                        autoScrollUid = uid
                        navController.popBackStack()
                    },
                    onApply = { smart, desc ->
                        // Save and stay on the detail screen. saveTaskInBackground
                        // calls refreshLists(), which bumps refreshTick and makes
                        // the detail screen re-read the task metadata in place.
                        saveTaskInBackground(uid, smart, desc)
                    },
                    refreshTick = refreshTick,
                    onNavigate = { targetUid ->
                        scope.launch(Dispatchers.IO) {
                            try {
                                api.revealTask(targetUid)
                            } catch (e: Exception) {
                                // Ignore
                            }
                            withContext(Dispatchers.Main) {
                                autoScrollUid = targetUid
                                navController.popBackStack("home", inclusive = false)
                            }
                        }
                    },
                    onEditTree = { targetUid ->
                        navController.navigate("edit_tree/$targetUid")
                    }
                )
            }
        }
        composable("edit_tree/{uid}") { backStackEntry ->
            val uid = backStackEntry.arguments?.getString("uid")
            if (uid != null) {
                TreeEditorScreen(
                    api = api,
                    uid = uid,
                    onBack = { navController.popBackStack() },
                    onSaveComplete = {
                        refreshLists()
                        navController.popBackStack("home", inclusive = false)
                    }
                )
            }
        }
        composable("settings") {
            SettingsScreen(
                api = api,
                onBack = {
                    navController.popBackStack()
                    refreshLists()
                },
                onHelp = { navController.navigate("help") },
                onAdvanced = { navController.navigate("settings/advanced") },
                isCalendarBusy = isLoading || isCalendarSyncRunning,
                onDeleteEvents = { handleDeleteEvents() },
                onCreateEvents = { handleCreateMissingEvents() },
                currentTheme = currentTheme,
                onThemeChange = onThemeChange,
                fontScale = fontScale,
                onFontScaleChange = onFontScaleChange
            )
        }

        composable("settings/advanced") {
            AdvancedSettingsScreen(
                api = api,
                tabPosition = tabPosition,
                actionBarPosition = actionBarPosition,
                tabAutoHide = tabAutoHide,
                onTabPositionChange = onTabPositionChange,
                onActionBarPositionChange = onActionBarPositionChange,
                onTabAutoHideChange = onTabAutoHideChange,
                onBack = {
                    navController.popBackStack()
                    refreshLists()
                }
            )
        }
        composable("help") {
            HelpScreen(
                api = api,
                onBack = { navController.popBackStack() }
            )
        }
        composable("ics_import") {
            val content = icsContentToImport
            if (content != null) {
                IcsImportScreen(
                    api = api,
                    icsContent = content,
                    calendars = calendars,
                    onImportComplete = { calendarHref ->
                        scope.launch(Dispatchers.IO) {
                            try {
                                val result = api.importLocalIcs(calendarHref, content)
                                showToast(context, result, Toast.LENGTH_LONG)
                                withContext(Dispatchers.Main) {
                                    icsContentToImport = null
                                    refreshLists()
                                    navController.popBackStack("home", inclusive = false)
                                }
                                triggerBackgroundSync(context, api)
                            } catch (e: Exception) {
                                if (e is CancellationException) throw e
                                showToast(
                                    context,
                                    context.getString(R.string.import_failed, e.message ?: ""),
                                    Toast.LENGTH_LONG
                                )
                            }
                        }
                    },
                    onCancel = {
                        icsContentToImport = null
                        navController.popBackStack("home", inclusive = false)
                    }
                )
            }
        }
    }
}
