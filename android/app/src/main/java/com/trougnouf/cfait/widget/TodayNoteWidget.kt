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
import androidx.glance.GlanceTheme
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
import com.trougnouf.cfait.ui.parseHexColor
import com.trougnouf.cfait.ui.triggerBackgroundSync
import com.trougnouf.cfait.util.NotificationHelper
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** Action parameter key carrying the collection href for today-note callbacks. */
internal val TodayNoteHrefKey = ActionParameters.Key<String>("today_note_href")

/** Action parameter key carrying the cycle direction (+1/-1) for the collection switcher. */
internal val TodayNoteDirKey = ActionParameters.Key<Int>("today_note_dir")

/**
 * How many collection buttons fit side by side in the widget header before
 * falling back to a single ‹ name › cycler.
 */
private const val MAX_HEADER_BUTTONS = 4

/** Today's date as YYYY-MM-DD, the daily-note key format. */
internal fun todayDateStr(): String = SimpleDateFormat("yyyy-MM-dd", Locale.US).format(Date())

private fun prefs(context: Context) = context.getSharedPreferences(
    TodayNoteWidgetConfigActivity.PREFS_NAME,
    Context.MODE_PRIVATE
)

private fun suffixOf(glanceId: GlanceId): String =
    if (glanceId is AppWidgetId) "_${glanceId.appWidgetId}" else ""

private fun stringSetPref(context: Context, key: String, suffix: String): Set<String> =
    prefs(context).getStringSet(key + suffix, emptySet())?.toSet() ?: emptySet()

private fun calColor(note: MobileTodayNote): Color =
    note.calendarColor?.let { parseHexColor(it) } ?: Color.Gray

/**
 * The collections this widget instance shows buttons for: the ones checked
 * as always-shown in the configuration, plus — when enabled there — the
 * ones that already have a note for the date. Falls back to all capable
 * collections when the result would be empty.
 */
internal fun shownNotes(
    notes: List<MobileTodayNote>,
    alwaysShown: Set<String>,
    showEntries: Boolean
): List<MobileTodayNote> {
    val shown = notes.filter {
        it.calendarHref in alwaysShown || (showEntries && it.entryUid != null)
    }
    return if (shown.isEmpty()) notes else shown
}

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
    if (href.isEmpty() || href !in stringSetPref(context, TodayNoteWidgetConfigActivity.KEY_ALWAYS_ON, suffix)) return
    try {
        app.api.getOrCreateDailyNote(todayDateStr(), href)
        triggerBackgroundSync(context, app.api)
    } catch (e: Throwable) {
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
        } catch (e: Throwable) {
            Log.e("CfaitWidget", "Failed to update TodayNote widget $id", e)
        }
    }
}

/**
 * Home-screen widget showing today's daily note. The header shows one button
 * per shown collection (the ones checked in the configuration, plus those
 * with today's note when enabled there), like the journal tab in the app —
 * falling back to a ‹ name › cycler when there is no room, and to a plain
 * name when only one collection is shown. The body previews the note and
 * opens it in the app's journal tab on tap. Collections marked always-on in
 * the widget configuration get today's note created when opened from the
 * widget.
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
            val alwaysShown = stringSetPref(context, TodayNoteWidgetConfigActivity.KEY_SHOWN, suffix)
            val showEntries = prefs.getBoolean(TodayNoteWidgetConfigActivity.KEY_SHOW_ENTRIES + suffix, true)
            val maxLines = prefs.getInt(TodayNoteWidgetConfigActivity.KEY_MAX_LINES + suffix, 6)
            val bgColor = Color(prefs.getInt(TodayNoteWidgetConfigActivity.KEY_BG_COLOR + suffix, 0x80000000.toInt()))

            var notes by remember { mutableStateOf<List<MobileTodayNote>?>(null) }
            LaunchedEffect(refreshTick) {
                // The API call takes the store lock; run it on an IO thread so
                // a cold-start cache load can never block the widget thread.
                notes = withContext(Dispatchers.IO) {
                    try {
                        api.getTodayNotes(today)
                    } catch (e: Throwable) {
                        Log.w("CfaitWidget", "Failed to load today notes", e)
                        null
                    }
                }
            }

            val textColor = if (bgColor.luminance() > 0.5f) Color.Black else Color.White
            val shown = shownNotes(notes.orEmpty(), alwaysShown, showEntries)
            // Default to the first shown collection that already has today's
            // entry (mirrors resolve_journal_href), else the first one.
            val current = shown.firstOrNull { it.calendarHref == selectedHref }
                ?: shown.firstOrNull { it.entryUid != null }
                ?: shown.firstOrNull()
            val effectiveHref = current?.calendarHref ?: ""
            val currentColor = current?.let { calColor(it) } ?: Color.Gray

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
                    if (notes != null && notes!!.isEmpty()) {
                        Text(
                            text = strNoJournalCal,
                            style = TextStyle(fontSize = 13.sp, color = ColorProvider(textColor))
                        )
                    } else {
                        // Header: one button per shown collection, a ‹ name ›
                        // cycler when they don't fit, a plain name when only
                        // one is shown.
                        if (shown.size <= 1) {
                            Row(
                                modifier = GlanceModifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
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
                                        color = ColorProvider(currentColor)
                                    )
                                )
                            }
                        } else if (shown.size <= MAX_HEADER_BUTTONS) {
                            // Selected button is filled, collections without
                            // today's entry are dimmed (like the journal tab).
                            Row(
                                modifier = GlanceModifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                shown.forEach { note ->
                                    val isSelected = note.calendarHref == effectiveHref
                                    val hasEntry = note.entryUid != null
                                    val color = calColor(note).copy(
                                        alpha = when {
                                            isSelected -> 1f
                                            hasEntry -> 0.8f
                                            else -> 0.4f
                                        }
                                    )
                                    Box(
                                        modifier = GlanceModifier
                                            .defaultWeight()
                                            .clickable(
                                                actionRunCallback<SelectTodayNoteCollectionCallback>(
                                                    actionParametersOf(TodayNoteHrefKey to note.calendarHref)
                                                )
                                            )
                                            .background(if (isSelected) color.copy(alpha = 0.25f) else Color.Transparent)
                                            .padding(6.dp),
                                        contentAlignment = Alignment.Center
                                    ) {
                                        Text(
                                            text = note.calendarName,
                                            maxLines = 1,
                                            style = TextStyle(
                                                fontSize = 12.sp,
                                                fontWeight = if (isSelected) FontWeight.Bold else FontWeight.Normal,
                                                color = ColorProvider(color)
                                            )
                                        )
                                    }
                                }
                            }
                        } else {
                            // No room for all the buttons: a single cycler with
                            // generously sized touch targets. A dot marks that
                            // the shown collection already has today's note.
                            Row(
                                modifier = GlanceModifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Box(
                                    modifier = GlanceModifier
                                        .padding(8.dp)
                                        .clickable(
                                            actionRunCallback<SwitchTodayNoteCollectionCallback>(
                                                actionParametersOf(TodayNoteDirKey to -1)
                                            )
                                        ),
                                    contentAlignment = Alignment.Center
                                ) {
                                    Text(
                                        text = "‹",
                                        style = TextStyle(
                                            fontSize = 22.sp,
                                            fontWeight = FontWeight.Bold,
                                            color = ColorProvider(textColor)
                                        )
                                    )
                                }
                                Spacer(modifier = GlanceModifier.width(4.dp))
                                Text(
                                    text = (if (current?.entryUid != null) "● " else "") +
                                        (current?.calendarName ?: strLoading),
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
                                        color = ColorProvider(currentColor)
                                    )
                                )
                                Spacer(modifier = GlanceModifier.width(4.dp))
                                Box(
                                    modifier = GlanceModifier
                                        .padding(8.dp)
                                        .clickable(
                                            actionRunCallback<SwitchTodayNoteCollectionCallback>(
                                                actionParametersOf(TodayNoteDirKey to 1)
                                            )
                                        ),
                                    contentAlignment = Alignment.Center
                                ) {
                                    Text(
                                        text = "›",
                                        style = TextStyle(
                                            fontSize = 22.sp,
                                            fontWeight = FontWeight.Bold,
                                            color = ColorProvider(textColor)
                                        )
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
                                }
                            } else if (entry != null) {
                                val isAlwaysOn = entry.calendarHref in stringSetPref(context, TodayNoteWidgetConfigActivity.KEY_ALWAYS_ON, suffix)
                                Text(
                                    text = if (isAlwaysOn) "$strNoNote — $strTapToCreate" else strNoNote,
                                    style = TextStyle(
                                        fontSize = 14.sp,
                                        color = ColorProvider(textColor.copy(alpha = 0.7f))
                                    )
                                )
                            } else {
                                Text(
                                    text = strLoading,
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
                .remove(TodayNoteWidgetConfigActivity.KEY_SHOWN + s)
                .remove(TodayNoteWidgetConfigActivity.KEY_SHOW_ENTRIES + s)
                .remove(TodayNoteWidgetConfigActivity.KEY_ALWAYS_ON + s)
                .remove(TodayNoteWidgetConfigActivity.KEY_MAX_LINES + s)
                .remove(TodayNoteWidgetConfigActivity.KEY_BG_COLOR + s)
                .remove(TodayNoteWidgetConfigActivity.KEY_BG_COLOR_INDEX + s)
                .remove(TodayNoteWidgetConfigActivity.KEY_BG_OPACITY + s)
                .apply()
        }
    }
}

/** The collections shown by the widget instance that fired this action. */
private suspend fun currentShownNotes(
    context: Context,
    app: CfaitApplication,
    suffix: String
): List<MobileTodayNote> {
    val notes = withContext(Dispatchers.IO) {
        try {
            app.api.getTodayNotes(todayDateStr())
        } catch (e: Throwable) {
            Log.w("CfaitWidget", "Failed to load today notes", e)
            emptyList()
        }
    }
    val alwaysShown = stringSetPref(context, TodayNoteWidgetConfigActivity.KEY_SHOWN, suffix)
    val showEntries = prefs(context).getBoolean(TodayNoteWidgetConfigActivity.KEY_SHOW_ENTRIES + suffix, true)
    return shownNotes(notes, alwaysShown, showEntries)
}

private suspend fun selectCollection(
    context: Context,
    app: CfaitApplication,
    glanceId: GlanceId,
    suffix: String,
    href: String
) {
    prefs(context).edit()
        .putString(TodayNoteWidgetConfigActivity.KEY_CALENDAR_HREF + suffix, href)
        .apply()
    // Opening an always-on collection creates today's note in it.
    ensureAlwaysOnNote(context, app, suffix, href)
    updateAppWidgetState(context, glanceId) { state ->
        state[RefreshTickKey] = System.currentTimeMillis()
    }
    updateAllTodayNoteWidgets(context)
}

/** Show a specific collection (tapped its button in the widget header). */
class SelectTodayNoteCollectionCallback : ActionCallback {
    override suspend fun onAction(
        context: Context,
        glanceId: GlanceId,
        parameters: ActionParameters
    ) {
        val href = parameters[TodayNoteHrefKey] ?: return
        val app = context.applicationContext as CfaitApplication
        app.dataLoaded.await()
        selectCollection(context, app, glanceId, suffixOf(glanceId), href)
    }
}

/** Cycle the shown collection (‹ › arrows when the buttons don't fit). */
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
        val shown = currentShownNotes(context, app, suffix)
        if (shown.isEmpty()) return

        val current = prefs(context).getString(TodayNoteWidgetConfigActivity.KEY_CALENDAR_HREF + suffix, "") ?: ""
        val idx = shown.indexOfFirst { it.calendarHref == current }
        val base = if (idx >= 0) idx else if (dir >= 0) -1 else 0
        val next = shown[(base + dir).mod(shown.size)]

        selectCollection(context, app, glanceId, suffix, next.calendarHref)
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
        if (href.isEmpty()) return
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
