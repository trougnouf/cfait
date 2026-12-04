// SPDX-License-Identifier: GPL-3.0-or-later
package com.trougnouf.cfait.widget

import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.util.Log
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
import androidx.glance.GlanceId
import androidx.glance.GlanceModifier
import androidx.glance.ColorFilter
import androidx.glance.GlanceTheme
import androidx.glance.Image
import androidx.glance.ImageProvider
import androidx.glance.action.ActionParameters
import androidx.glance.action.actionParametersOf
import androidx.glance.action.clickable
import androidx.glance.appwidget.AppWidgetId
import androidx.glance.appwidget.GlanceAppWidget
import androidx.glance.appwidget.GlanceAppWidgetReceiver
import androidx.glance.appwidget.action.ActionCallback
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
import androidx.glance.text.FontWeight
import androidx.glance.text.Text
import androidx.glance.text.TextStyle
import androidx.glance.unit.ColorProvider
import com.trougnouf.cfait.CfaitApplication
import com.trougnouf.cfait.MainActivity
import com.trougnouf.cfait.R
import com.trougnouf.cfait.core.MobileTodayNote
import com.trougnouf.cfait.ui.triggerBackgroundSync
import com.trougnouf.cfait.util.NotificationHelper
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlinx.coroutines.withTimeoutOrNull

/** Action parameter key carrying the collection href for today-note callbacks. */
internal val TodayNoteHrefKey = ActionParameters.Key<String>("today_note_href")

/** Action parameter key carrying the cycle direction (+1/-1) for the collection switcher. */
internal val TodayNoteDirKey = ActionParameters.Key<Int>("today_note_dir")

/** Today's date as YYYY-MM-DD, the daily-note key format. */
internal fun todayDateStr(): String = SimpleDateFormat("yyyy-MM-dd", Locale.US).format(Date())

private fun prefs(context: Context) = context.getSharedPreferences(
    TodayNoteWidgetConfigActivity.PREFS_NAME,
    Context.MODE_PRIVATE
)

private fun suffixOf(glanceId: GlanceId): String =
    if (glanceId is AppWidgetId) "_${glanceId.appWidgetId}" else ""

private fun alwaysOnSet(context: Context, suffix: String): Set<String> =
    prefs(context).getStringSet(TodayNoteWidgetConfigActivity.KEY_ALWAYS_ON + suffix, emptySet())
        ?.toSet() ?: emptySet()

/**
 * When `href` is an always-on collection, make sure today's daily note exists
 * in it (creating it if needed) and kick a background sync so it reaches the
 * server. This is what makes an always-on collection get a fresh daily note
 * when opened from the widget.
 */
private suspend fun ensureAlwaysOnNote(
    context: Context,
    app: CfaitApplication,
    suffix: String,
    href: String
) {
    if (href !in alwaysOnSet(context, suffix)) return
    try {
        app.api.getOrCreateDailyNote(todayDateStr(), href)
        triggerBackgroundSync(context, app.api)
    } catch (e: Exception) {
        Log.w("CfaitWidget", "Failed to create today's note in $href", e)
        NotificationHelper.showWidgetErrorNotification(context)
    }
}

suspend fun updateAllTodayNoteWidgets(context: Context) {
    val manager = androidx.glance.appwidget.GlanceAppWidgetManager(context)
    val appWidgetManager = AppWidgetManager.getInstance(context)
    val componentName = ComponentName(context, TodayNoteWidgetReceiver::class.java)
    appWidgetManager.getAppWidgetIds(componentName).forEach { id ->
        try {
            val glanceId = manager.getGlanceIdBy(id)
            // Invalidate the Glance state before updating so a live session
            // recomposes and reloads the note data (see TaskListWidget).
            updateAppWidgetState(context, glanceId) { state ->
                state[RefreshTickKey] = maxOf(System.currentTimeMillis(), (state[RefreshTickKey] ?: 0L) + 1)
            }
            TodayNoteWidget().update(context, glanceId)
        } catch (e: Exception) {
            Log.e("CfaitWidget", "Failed to update TodayNote widget $id", e)
        }
    }
}

/**
 * Home-screen widget showing today's daily note for one collection. The
 * header's ‹ › buttons cycle through the visible VJOURNAL-capable collections
 * (the name itself opens the note in the app); the checkbox on the right
 * marks the shown collection as always-on, so opening it creates today's
 * note when missing. The body previews the note and opens it in the app's
 * journal tab on tap.
 */
class TodayNoteWidget : GlanceAppWidget() {

    override val stateDefinition = PreferencesGlanceStateDefinition

    override suspend fun provideGlance(context: Context, id: GlanceId) {
        val app = context.applicationContext as CfaitApplication
        // Wait (with a timeout) for the background cache load so a
        // cold-process widget render doesn't show an empty store.
        withTimeoutOrNull(10_000) { app.dataLoaded.await() }
        val api = app.api
        val prefs = prefs(context)
        val suffix = suffixOf(id)
        val today = todayDateStr()

        provideContent {
            val refreshTick = currentState<Preferences>()[RefreshTickKey] ?: 0L

            val selectedHref = prefs.getString(TodayNoteWidgetConfigActivity.KEY_CALENDAR_HREF + suffix, "") ?: ""
            val alwaysOn = alwaysOnSet(context, suffix)
            val maxLines = prefs.getInt(TodayNoteWidgetConfigActivity.KEY_MAX_LINES + suffix, 6)
            val bgColor = Color(prefs.getInt(TodayNoteWidgetConfigActivity.KEY_BG_COLOR + suffix, 0x80000000.toInt()))

            var notes by remember { mutableStateOf<List<MobileTodayNote>?>(null) }
            LaunchedEffect(refreshTick) {
                notes = try {
                    api.getTodayNotes(today)
                } catch (e: Exception) {
                    Log.w("CfaitWidget", "Failed to load today notes", e)
                    null
                }
            }

            val textColor = if (bgColor.luminance() > 0.5f) Color.Black else Color.White
            val current = notes?.firstOrNull { it.calendarHref == selectedHref } ?: notes?.firstOrNull()
            val effectiveHref = current?.calendarHref ?: selectedHref
            val isAlwaysOn = effectiveHref in alwaysOn
            val calColor = current?.calendarColor?.let { hex ->
                try { Color(android.graphics.Color.parseColor(hex)) } catch (_: Exception) { null }
            } ?: Color.Gray

            val strLoading = context.getString(R.string.loading)
            val strNoNote = context.getString(R.string.widget_today_no_note)
            val strTapToCreate = context.getString(R.string.widget_today_tap_to_create)
            val strNoJournalCal = context.getString(R.string.journal_no_remote_vjournal)

            GlanceTheme(colors = WidgetColorScheme) {
                Column(
                    modifier = GlanceModifier
                        .fillMaxWidth()
                        .background(bgColor)
                        .padding(12.dp)
                ) {
                    val notesList = notes
                    if (notesList != null && notesList.isEmpty()) {
                        Text(
                            text = strNoJournalCal,
                            style = TextStyle(fontSize = 13.sp, color = ColorProvider(textColor))
                        )
                    } else {
                        // Header: collection switcher on top, always-on toggle at the end.
                        Row(
                            modifier = GlanceModifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                text = "‹",
                                modifier = GlanceModifier.clickable(
                                    actionRunCallback<SwitchTodayNoteCollectionCallback>(
                                        actionParametersOf(TodayNoteDirKey to -1)
                                    )
                                ),
                                style = TextStyle(
                                    fontSize = 18.sp,
                                    fontWeight = FontWeight.Bold,
                                    color = ColorProvider(textColor)
                                )
                            )
                            Spacer(modifier = GlanceModifier.width(6.dp))
                            Text(
                                text = current?.calendarName ?: strLoading,
                                modifier = GlanceModifier
                                    .defaultWeight()
                                    .clickable(
                                        actionRunCallback<OpenTodayNoteCallback>(
                                            actionParametersOf(TodayNoteHrefKey to effectiveHref)
                                        )
                                    ),
                                maxLines = 1,
                                style = TextStyle(
                                    fontSize = 15.sp,
                                    fontWeight = FontWeight.Bold,
                                    color = ColorProvider(calColor)
                                )
                            )
                            Spacer(modifier = GlanceModifier.width(6.dp))
                            Text(
                                text = "›",
                                modifier = GlanceModifier.clickable(
                                    actionRunCallback<SwitchTodayNoteCollectionCallback>(
                                        actionParametersOf(TodayNoteDirKey to 1)
                                    )
                                ),
                                style = TextStyle(
                                    fontSize = 18.sp,
                                    fontWeight = FontWeight.Bold,
                                    color = ColorProvider(textColor)
                                )
                            )
                            Spacer(modifier = GlanceModifier.width(8.dp))
                            // Always-on checkbox, drawn like the task checkboxes
                            // (glyphs would render as color emoji on many devices).
                            Box(
                                modifier = GlanceModifier
                                    .size(16.dp)
                                    .clickable(
                                        actionRunCallback<ToggleTodayNoteAlwaysOnCallback>(
                                            actionParametersOf(TodayNoteHrefKey to effectiveHref)
                                        )
                                    ),
                                contentAlignment = Alignment.Center
                            ) {
                                if (isAlwaysOn) {
                                    Image(
                                        provider = ImageProvider(R.drawable.widget_box_rounded),
                                        contentDescription = null,
                                        modifier = GlanceModifier.fillMaxSize(),
                                        colorFilter = ColorFilter.tint(ColorProvider(calColor)),
                                    )
                                    Image(
                                        provider = ImageProvider(R.drawable.widget_check),
                                        contentDescription = null,
                                        modifier = GlanceModifier.size(12.dp),
                                        colorFilter = ColorFilter.tint(ColorProvider(textColor)),
                                    )
                                } else {
                                    Image(
                                        provider = ImageProvider(R.drawable.widget_box_stroke),
                                        contentDescription = null,
                                        modifier = GlanceModifier.fillMaxSize(),
                                        colorFilter = ColorFilter.tint(ColorProvider(calColor)),
                                    )
                                }
                            }
                        }

                        Spacer(modifier = GlanceModifier.height(8.dp))

                        // Body: today's note preview, tappable to open in the app.
                        Column(
                            modifier = GlanceModifier.clickable(
                                actionRunCallback<OpenTodayNoteCallback>(
                                    actionParametersOf(TodayNoteHrefKey to effectiveHref)
                                )
                            )
                        ) {
                            val entry = current
                            if (entry?.entryUid != null) {
                                val lines = entry.preview
                                    .lines()
                                    .map { stripMarkdown(it.trimEnd()) }
                                    .take(maxLines)
                                if (lines.any { it.isNotBlank() }) {
                                    lines.forEach { line ->
                                        Text(
                                            text = line.ifBlank { " " },
                                            maxLines = 1,
                                            style = TextStyle(
                                                fontSize = 13.sp,
                                                color = ColorProvider(textColor)
                                            )
                                        )
                                    }
                                } else {
                                    Text(
                                        text = strNoNote,
                                        style = TextStyle(
                                            fontSize = 14.sp,
                                            color = ColorProvider(textColor.copy(alpha = 0.7f))
                                        )
                                    )
                                }
                            } else {
                                Text(
                                    text = if (isAlwaysOn) "$strNoNote — $strTapToCreate" else strNoNote,
                                    style = TextStyle(
                                        fontSize = 14.sp,
                                        color = ColorProvider(textColor.copy(alpha = 0.7f))
                                    )
                                )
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
            prefs(context)
                .edit()
                .remove(TodayNoteWidgetConfigActivity.KEY_CALENDAR_HREF + s)
                .remove(TodayNoteWidgetConfigActivity.KEY_ALWAYS_ON + s)
                .remove(TodayNoteWidgetConfigActivity.KEY_MAX_LINES + s)
                .remove(TodayNoteWidgetConfigActivity.KEY_BG_COLOR + s)
                .remove(TodayNoteWidgetConfigActivity.KEY_BG_COLOR_INDEX + s)
                .remove(TodayNoteWidgetConfigActivity.KEY_BG_OPACITY + s)
                .apply()
        }
    }
}

/** Cycle the widget's shown collection through the VJOURNAL-capable ones. */
class SwitchTodayNoteCollectionCallback : ActionCallback {
    override suspend fun onAction(
        context: Context,
        glanceId: GlanceId,
        parameters: ActionParameters
    ) {
        val dir = parameters[TodayNoteDirKey] ?: 1
        val app = context.applicationContext as CfaitApplication
        app.dataLoaded.await()
        val suffix = suffixOf(glanceId)
        val today = todayDateStr()
        val notes = try {
            app.api.getTodayNotes(today)
        } catch (e: Exception) {
            Log.w("CfaitWidget", "Failed to load today notes for switch", e)
            return
        }
        if (notes.isEmpty()) return

        val current = prefs(context).getString(TodayNoteWidgetConfigActivity.KEY_CALENDAR_HREF + suffix, "") ?: ""
        val idx = notes.indexOfFirst { it.calendarHref == current }
        val base = if (idx >= 0) idx else if (dir >= 0) -1 else 0
        val next = notes[(base + dir).mod(notes.size)]

        prefs(context).edit()
            .putString(TodayNoteWidgetConfigActivity.KEY_CALENDAR_HREF + suffix, next.calendarHref)
            .apply()

        // Opening an always-on collection creates today's note in it.
        ensureAlwaysOnNote(context, app, suffix, next.calendarHref)

        updateAppWidgetState(context, glanceId) { state ->
            state[RefreshTickKey] = System.currentTimeMillis()
        }
        updateAllTodayNoteWidgets(context)
    }
}

/** Toggle whether the given collection is always-on for this widget. */
class ToggleTodayNoteAlwaysOnCallback : ActionCallback {
    override suspend fun onAction(
        context: Context,
        glanceId: GlanceId,
        parameters: ActionParameters
    ) {
        val href = parameters[TodayNoteHrefKey] ?: return
        val suffix = suffixOf(glanceId)
        val current = alwaysOnSet(context, suffix)
        val updated = if (href in current) current - href else current + href
        prefs(context).edit()
            .putStringSet(TodayNoteWidgetConfigActivity.KEY_ALWAYS_ON + suffix, updated)
            .apply()

        updateAppWidgetState(context, glanceId) { state ->
            state[RefreshTickKey] = System.currentTimeMillis()
        }
        updateAllTodayNoteWidgets(context)
    }
}

/**
 * Open the app's journal tab at today for the given collection. When the
 * collection is always-on, today's daily note is created first if missing.
 */
class OpenTodayNoteCallback : ActionCallback {
    override suspend fun onAction(
        context: Context,
        glanceId: GlanceId,
        parameters: ActionParameters
    ) {
        val href = parameters[TodayNoteHrefKey] ?: return
        val app = context.applicationContext as CfaitApplication
        app.dataLoaded.await()
        ensureAlwaysOnNote(context, app, suffixOf(glanceId), href)

        val intent = Intent(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            .putExtra(EXTRA_JOURNAL_TODAY, "1")
            .putExtra(EXTRA_CALENDAR_HREF, href)
        context.startActivity(intent)
    }
}

class TodayNoteWidgetReceiver : GlanceAppWidgetReceiver() {
    override val glanceAppWidget = TodayNoteWidget()

    private fun isOwnId(context: Context, appWidgetId: Int): Boolean {
        val info = AppWidgetManager.getInstance(context).getAppWidgetInfo(appWidgetId)
        val ownComponent = ComponentName(context.packageName, javaClass.name)
        val isOwn = info?.provider == ownComponent
        if (!isOwn) {
            Log.w("CfaitWidget", "TodayNoteReceiver ignoring id=$appWidgetId provider=${info?.provider} (expected $ownComponent)")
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
