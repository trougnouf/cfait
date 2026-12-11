// SPDX-License-Identifier: GPL-3.0-or-later
package com.trougnouf.cfait.widget

import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Context
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.longPreferencesKey
import androidx.glance.GlanceId
import androidx.glance.GlanceModifier
import androidx.glance.ColorFilter
import androidx.glance.GlanceTheme
import androidx.glance.Image
import androidx.glance.ImageProvider
import androidx.glance.action.ActionParameters
import androidx.glance.action.actionParametersOf
import androidx.glance.action.actionStartActivity
import androidx.glance.action.clickable
import androidx.glance.appwidget.GlanceAppWidget
import androidx.glance.appwidget.GlanceAppWidgetReceiver
import androidx.glance.appwidget.action.actionRunCallback
import androidx.glance.appwidget.provideContent
import androidx.glance.appwidget.state.updateAppWidgetState
import androidx.glance.background
import androidx.glance.currentState
import androidx.glance.layout.Alignment
import androidx.glance.layout.Box
import androidx.glance.layout.Column
import androidx.glance.layout.Row
import androidx.glance.layout.Spacer
import androidx.glance.layout.fillMaxSize
import androidx.glance.layout.fillMaxWidth
import androidx.glance.layout.height
import androidx.glance.layout.padding
import androidx.glance.layout.size
import androidx.glance.layout.width
import androidx.glance.state.PreferencesGlanceStateDefinition
import androidx.glance.text.FontStyle
import androidx.glance.text.FontWeight
import androidx.glance.text.Text
import androidx.glance.text.TextDecoration
import androidx.glance.text.TextStyle
import androidx.glance.unit.ColorProvider
import com.trougnouf.cfait.CfaitApplication
import com.trougnouf.cfait.MainActivity
import com.trougnouf.cfait.R
import com.trougnouf.cfait.core.MobileFilterOptions
import com.trougnouf.cfait.core.MobileTaskSummary
import android.os.Bundle
import android.util.Log
import androidx.compose.runtime.Composable
import androidx.glance.LocalContext
import androidx.glance.appwidget.AppWidgetId
import androidx.glance.appwidget.GlanceAppWidgetManager
import com.trougnouf.cfait.core.MobileViewData
import kotlinx.coroutines.withTimeoutOrNull

private val FocusTaskUidKey = ActionParameters.Key<String>(EXTRA_FOCUS_TASK_UID)

/** Action parameter key carrying the task uid for in-widget toggle callbacks. */
internal val TaskUidKey = ActionParameters.Key<String>("task_uid")

/** State key used to force widget recomposition after in-widget actions or config changes. */
internal val RefreshTickKey = longPreferencesKey("refresh_tick")

/** Glance throws when a Column/Row has more than 10 children. */
internal const val GLANCE_MAX_CHILDREN = 10

private val boldDoubleStar = Regex("""\*\*(.+?)\*\*""")
private val boldDoubleUnder = Regex("""__(.+?)__""")
private val strikeTilde = Regex("""~~(.+?)~~""")
private val italicStar = Regex("""\*(.+?)\*""")
private val italicUnder = Regex("""_(.+?)_""")
private val inlineCode = Regex("""`(.+?)`""")

/** Strip inline markdown markers (bold, italic, code, strikethrough) for plain display. */
internal fun stripMarkdown(text: String): String {
    return text
        .replace(boldDoubleStar, "$1")
        .replace(boldDoubleUnder, "$1")
        .replace(strikeTilde, "$1")
        .replace(italicStar, "$1")
        .replace(italicUnder, "$1")
        .replace(inlineCode, "$1")
}

suspend fun updateAllTaskListWidgets(context: Context) {
    val manager = GlanceAppWidgetManager(context)
    val appWidgetManager = AppWidgetManager.getInstance(context)
    val componentName = ComponentName(context, TaskListWidgetReceiver::class.java)
    appWidgetManager.getAppWidgetIds(componentName).forEach { id ->
        try {
            val glanceId = manager.getGlanceIdBy(id)
            // Invalidate the Glance state before updating: while a Glance
            // session is alive, update() only recomposes if the state has
            // changed, and the task data is reloaded only when the refresh
            // tick changes. Keep the tick strictly increasing so two
            // refreshes within the same millisecond still trigger a reload.
            updateAppWidgetState(context, glanceId) { prefs ->
                prefs[RefreshTickKey] = maxOf(System.currentTimeMillis(), (prefs[RefreshTickKey] ?: 0L) + 1)
            }
            TaskListWidget().update(context, glanceId)
        } catch (e: Exception) {
            Log.e("CfaitWidget", "Failed to update TaskList widget $id", e)
        }
    }
}

class TaskListWidget : GlanceAppWidget() {

    override val stateDefinition = PreferencesGlanceStateDefinition

    override suspend fun provideGlance(context: Context, id: GlanceId) {
        val app = context.applicationContext as CfaitApplication
        // Wait (with a timeout) for the background cache load so a
        // cold-process widget render doesn't show an empty store.
        withTimeoutOrNull(10_000) { app.dataLoaded.await() }
        val api = app.api
        val calendars = try { api.getCalendars() } catch (_: Exception) { emptyList() }

        val prefs = context.getSharedPreferences(TaskListWidgetConfigActivity.PREFS_NAME, Context.MODE_PRIVATE)
        val suffix = if (id is AppWidgetId) "_${id.appWidgetId}" else ""

        provideContent {
            // Read the refresh tick from Glance state. When the state
            // changes (after a toggle or config change), Glance recomposes
            // and this value updates, triggering a fresh data load.
            val refreshTick = currentState<Preferences>()[RefreshTickKey] ?: 0L

            // Re-read prefs on every recomposition so config changes take effect.
            val searchQuery = prefs.getString(TaskListWidgetConfigActivity.KEY_SEARCH_QUERY + suffix, "is:ready") ?: "is:ready"
            val calHref = prefs.getString(TaskListWidgetConfigActivity.KEY_CALENDAR_HREF + suffix, "") ?: ""
            val customTitle = prefs.getString(TaskListWidgetConfigActivity.KEY_CUSTOM_TITLE + suffix, "") ?: ""
            val maxTasks = prefs.getInt(TaskListWidgetConfigActivity.KEY_MAX_TASKS + suffix, 8)
                .coerceIn(1, TaskListWidgetConfigActivity.MAX_TASKS_LIMIT)
            val hideChecked = prefs.getBoolean(TaskListWidgetConfigActivity.KEY_HIDE_CHECKED + suffix, false)
            val bgColorInt = prefs.getInt(TaskListWidgetConfigActivity.KEY_BG_COLOR + suffix, 0x80000000.toInt())
            val respectCollapse = prefs.getBoolean(TaskListWidgetConfigActivity.KEY_RESPECT_COLLAPSE + suffix, true)
            val bgColor = Color(bgColorInt)

            var baseQuery = searchQuery
            if (calHref.isNotEmpty()) {
                val cal = calendars.firstOrNull { it.href == calHref }
                if (cal != null) {
                    val quoted = if (cal.name.contains(" ")) "\"${cal.name}\"" else cal.name
                    baseQuery = "$baseQuery col:$quoted"
                }
            }

            val effectiveQuery = if (hideChecked && !baseQuery.contains("is:done")) {
                "$baseQuery -is:done"
            } else {
                baseQuery
            }

            val displayTitle = customTitle.ifBlank { context.getString(R.string.widget_label_task_list) }

            // Calculate perceived brightness to ensure text remains readable.
            // Luminance accounts for proper human eye perception of RGB components.
            val textColor = if (bgColor.luminance() > 0.5f) {
                Color.Black
            } else {
                Color.White
            }

            // Hold the loaded data in state, keyed to refreshTick so it
            // reloads whenever the state changes.
            var viewData by remember { mutableStateOf<MobileViewData?>(null) }
            var calColorMap by remember { mutableStateOf<Map<String, Color>>(emptyMap()) }

            LaunchedEffect(refreshTick) {
                viewData = try {
                    api.getViewTasks(
                        MobileFilterOptions(
                            filterTags = emptyList(),
                            filterLocations = emptyList(),
                            searchQuery = effectiveQuery,
                            expandedGroups = emptyList(),
                            matchAllCategories = false,
                            expandedTags = emptyList(),
                            expandedLocations = emptyList(),
                            offset = 0u,
                            limit = maxTasks.toUInt(),
                            respectTreeCollapse = respectCollapse
                        )
                    )
                } catch (e: Exception) {
                    Log.w("CfaitWidget", "Failed to load widget data", e)
                    null
                }
                calColorMap = calendars.associate { c ->
                    c.href to (c.color?.let { hex ->
                        try { Color(android.graphics.Color.parseColor(hex)) } catch (_: Exception) { Color.Gray }
                    } ?: Color.Gray)
                }
            }

            val strDueToday = context.getString(R.string.widget_due_today)
            val strActive = context.getString(R.string.widget_active)
            val strLoading = context.getString(R.string.loading)
            val strNoTasks = context.getString(R.string.widget_no_tasks)

            GlanceTheme(colors = WidgetColorScheme) {
                Column(
                    modifier = GlanceModifier
                        .fillMaxWidth()
                        .background(bgColor)
                        .padding(12.dp)
                ) {
                    val headerParams = actionParametersOf(
                        ActionParameters.Key<String>(EXTRA_PRESET_SEARCH) to effectiveQuery,
                        ActionParameters.Key<String>(EXTRA_CALENDAR_HREF) to calHref
                    )
                    // Header: app name + counts
                    Row(
                        modifier = GlanceModifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Row(
                            modifier = GlanceModifier.clickable(
                                actionStartActivity(
                                    MainActivity::class.java,
                                    headerParams
                                )
                            ),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                text = displayTitle,
                                style = TextStyle(
                                    fontSize = 16.sp,
                                    fontWeight = FontWeight.Bold,
                                    color = ColorProvider(textColor),
                                )
                            )
                            Spacer(modifier = GlanceModifier.width(8.dp))
                            val vd = viewData
                            if (vd != null) {
                                val tasks = vd.tasks
                                val dueToday = tasks.count { it.isDueToday && !it.isDone }
                                // "Active" means the timer is currently running (InProcess),
                                // not merely started-and-paused.
                                val ongoing = tasks.count { it.statusString == "InProcess" }
                                if (dueToday > 0) {
                                    Text(
                                        text = "$dueToday $strDueToday",
                                        style = TextStyle(
                                            fontSize = 13.sp,
                                            color = ColorProvider(textColor),
                                        )
                                    )
                                    Spacer(modifier = GlanceModifier.width(8.dp))
                                }
                                if (ongoing > 0) {
                                    Text(
                                        text = "$ongoing $strActive",
                                        style = TextStyle(
                                            fontSize = 13.sp,
                                            color = ColorProvider(textColor),
                                        )
                                    )
                                }
                            }
                        }
                        Spacer(modifier = GlanceModifier.defaultWeight())
                        Text(
                            text = "＋",
                            modifier = GlanceModifier.clickable(
                                actionStartActivity(
                                    MainActivity::class.java,
                                    actionParametersOf(
                                        ActionParameters.Key<String>(EXTRA_QUICK_ADD) to "1",
                                        ActionParameters.Key<String>(EXTRA_CALENDAR_HREF) to calHref
                                    )
                                )
                            ),
                            style = TextStyle(
                                fontSize = 18.sp,
                                fontWeight = FontWeight.Bold,
                                color = ColorProvider(textColor)
                            )
                        )
                    }

                    Spacer(modifier = GlanceModifier.height(8.dp))

                    val vd = viewData
                    if (vd == null || vd.tasks.isEmpty()) {
                        Text(
                            text = if (vd == null) strLoading else strNoTasks,
                            modifier = GlanceModifier.padding(top = 4.dp),
                            style = TextStyle(
                                fontSize = 14.sp,
                                color = ColorProvider(textColor),
                            )
                        )
                    } else {
                        // The outer Column already holds the header and spacer,
                        // and Glance containers accept at most 10 children, so
                        // split the rows into nested Columns of at most 10.
                        vd.tasks.take(maxTasks).chunked(GLANCE_MAX_CHILDREN).forEach { chunk ->
                            Column {
                                chunk.forEach { task ->
                                    TaskRow(task, textColor, calColorMap[task.calendarHref] ?: Color.Gray)
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    override suspend fun onDelete(context: Context, glanceId: GlanceId) {
        if (glanceId is AppWidgetId) {
            val s = "_${glanceId.appWidgetId}"
            context.getSharedPreferences(TaskListWidgetConfigActivity.PREFS_NAME, Context.MODE_PRIVATE)
                .edit()
                .remove(TaskListWidgetConfigActivity.KEY_SEARCH_QUERY + s)
                .remove(TaskListWidgetConfigActivity.KEY_CALENDAR_HREF + s)
                .remove(TaskListWidgetConfigActivity.KEY_CUSTOM_TITLE + s)
                .remove(TaskListWidgetConfigActivity.KEY_HIDE_CHECKED + s)
                .remove(TaskListWidgetConfigActivity.KEY_MAX_TASKS + s)
                .remove(TaskListWidgetConfigActivity.KEY_BG_COLOR + s)
                .remove(TaskListWidgetConfigActivity.KEY_BG_COLOR_INDEX + s)
                .remove(TaskListWidgetConfigActivity.KEY_BG_OPACITY + s)
                .remove(TaskListWidgetConfigActivity.KEY_RESPECT_COLLAPSE + s)
                .apply()
        }
    }
}

@Composable
private fun TaskRow(task: MobileTaskSummary, textColor: Color, calColor: Color) {
    val indent = (task.depth.toInt() * 12).dp
    val displaySummary = stripMarkdown(task.summary)
    val isNote = task.isNote

    Row(
        modifier = GlanceModifier
            .fillMaxWidth()
            .padding(start = indent, top = 3.dp, bottom = 3.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        // Collapse/expand indicator for tasks with subtasks
        if (task.hasSubtasks) {
            Text(
                text = if (task.isCollapsed) "▶" else "▼",
                modifier = GlanceModifier.clickable(
                    actionRunCallback<ToggleTreeCollapseActionCallback>(
                        actionParametersOf(TaskUidKey to task.uid)
                    )
                ),
                style = TextStyle(
                    fontSize = 10.sp,
                    color = ColorProvider(textColor),
                )
            )
            Spacer(modifier = GlanceModifier.width(4.dp))
        } else {
            Spacer(modifier = GlanceModifier.width(14.dp))
        }

        // Checkbox (skip for notes). Drawn as tinted shapes like the in-app
        // TaskCheckbox instead of ☑/☐ glyphs, which many devices render as
        // color emoji that ignore the requested color.
        if (!isNote) {
            val fillColor =
                when {
                    task.statusString == "Cancelled" -> Color(0xFF4D3333)
                    task.statusString == "InProcess" -> Color(0xFF99CC99)
                    task.isPaused -> Color(0xFFFFD54F)
                    task.isDone -> Color(0xFF009900)
                    else -> null
                }
            Box(
                modifier = GlanceModifier
                    .size(16.dp)
                    .clickable(
                        actionRunCallback<ToggleTaskActionCallback>(
                            actionParametersOf(TaskUidKey to task.uid)
                        )
                    ),
                contentAlignment = Alignment.Center
            ) {
                if (fillColor != null) {
                    // Collection-colored rounded box with status fill
                    Image(
                        provider = ImageProvider(R.drawable.widget_box_rounded),
                        contentDescription = null,
                        modifier = GlanceModifier.fillMaxSize(),
                        colorFilter = ColorFilter.tint(ColorProvider(calColor)),
                    )
                    Image(
                        provider = ImageProvider(R.drawable.widget_box_rounded),
                        contentDescription = null,
                        modifier = GlanceModifier.size(13.dp),
                        colorFilter = ColorFilter.tint(ColorProvider(fillColor)),
                    )
                } else {
                    // Unchecked: collection-colored ring, like the in-app border
                    Image(
                        provider = ImageProvider(R.drawable.widget_box_stroke),
                        contentDescription = null,
                        modifier = GlanceModifier.fillMaxSize(),
                        colorFilter = ColorFilter.tint(ColorProvider(calColor)),
                    )
                }
                // Status icon
                when {
                    task.statusString == "Cancelled" -> Image(
                        provider = ImageProvider(R.drawable.widget_cross),
                        contentDescription = null,
                        modifier = GlanceModifier.size(12.dp),
                    )
                    task.statusString == "InProcess" -> Image(
                        provider = ImageProvider(R.drawable.widget_play),
                        contentDescription = null,
                        modifier = GlanceModifier.size(10.dp),
                    )
                    task.isPaused -> Image(
                        provider = ImageProvider(R.drawable.widget_pause),
                        contentDescription = null,
                        modifier = GlanceModifier.size(10.dp),
                    )
                    task.isDone -> Image(
                        provider = ImageProvider(R.drawable.widget_check),
                        contentDescription = null,
                        modifier = GlanceModifier.size(12.dp),
                    )
                }
            }
            Spacer(modifier = GlanceModifier.width(6.dp))
        }

        // Title (tappable to open the app at this task)
        Column(
            modifier = GlanceModifier.clickable(
                actionStartActivity(
                    MainActivity::class.java,
                    actionParametersOf(FocusTaskUidKey to task.uid)
                )
            )
        ) {
            Text(
                text = displaySummary,
                maxLines = 1,
                style = TextStyle(
                    fontSize = 14.sp,
                    color = ColorProvider(textColor),
                    textDecoration = if (task.isDone) TextDecoration.LineThrough else TextDecoration.None,
                    fontStyle = if (isNote) FontStyle.Italic else FontStyle.Normal,
                )
            )
            if (task.dueDateIso != null && task.isDueToday) {
                val context = LocalContext.current
                Text(
                    text = context.getString(R.string.widget_due_today),
                    style = TextStyle(
                        fontSize = 12.sp,
                        color = ColorProvider(textColor.copy(alpha = 0.7f)),
                    )
                )
            }
        }
    }
}

class TaskListWidgetReceiver : GlanceAppWidgetReceiver() {
    override val glanceAppWidget = TaskListWidget()

    private fun isOwnId(context: Context, appWidgetId: Int): Boolean {
        val info = AppWidgetManager.getInstance(context).getAppWidgetInfo(appWidgetId)
        val ownComponent = ComponentName(context.packageName, javaClass.name)
        val isOwn = info?.provider == ownComponent
        if (!isOwn) {
            Log.w("CfaitWidget", "ListReceiver ignoring id=$appWidgetId provider=${info?.provider} (expected $ownComponent)")
        }
        return isOwn
    }

    override fun onUpdate(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetIds: IntArray
    ) {
        val ownIds = appWidgetIds.filter { isOwnId(context, it) }.toIntArray()
        if (ownIds.isNotEmpty()) super.onUpdate(context, appWidgetManager, ownIds)
    }

    override fun onAppWidgetOptionsChanged(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetId: Int,
        newOptions: Bundle
    ) {
        if (isOwnId(context, appWidgetId)) {
            super.onAppWidgetOptionsChanged(context, appWidgetManager, appWidgetId, newOptions)
        }
    }
}
