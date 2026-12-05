// SPDX-License-Identifier: GPL-3.0-or-later
package com.trougnouf.cfait.widget

import android.appwidget.AppWidgetManager
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.byValue
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.glance.appwidget.GlanceAppWidgetManager
import androidx.glance.appwidget.state.updateAppWidgetState
import androidx.lifecycle.lifecycleScope
import com.trougnouf.cfait.CfaitApplication
import com.trougnouf.cfait.R
import com.trougnouf.cfait.core.MobileTodayNote
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Configuration activity shown when the user places the today-note widget.
 * Two modes: "all collections" (the widget header shows a button per
 * collection, and each can be marked always-on) or "single collection" (the
 * widget is pinned to one collection, with an optional always-on switch).
 * Also sets the preview length and background.
 */
class TodayNoteWidgetConfigActivity : ComponentActivity() {

    private var appWidgetId = AppWidgetManager.INVALID_APPWIDGET_ID

    @OptIn(ExperimentalMaterial3Api::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        setResult(RESULT_CANCELED)

        appWidgetId = intent
            ?.extras
            ?.getInt(
                AppWidgetManager.EXTRA_APPWIDGET_ID,
                AppWidgetManager.INVALID_APPWIDGET_ID
            ) ?: AppWidgetManager.INVALID_APPWIDGET_ID

        if (appWidgetId == AppWidgetManager.INVALID_APPWIDGET_ID) {
            finish()
            return
        }

        val prefs = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val app = applicationContext as CfaitApplication
        val api = app.api
        val s = "_$appWidgetId"

        setContent {
            // VJOURNAL-capable collections in the normal collection order,
            // loaded off the main thread: the call takes the store lock,
            // which the background cache load may be holding.
            var notes by remember { mutableStateOf<List<MobileTodayNote>?>(null) }
            LaunchedEffect(Unit) {
                withTimeoutOrNull(10_000) { app.dataLoaded.await() }
                notes = withContext(Dispatchers.IO) {
                    try {
                        api.getTodayNotes(todayDateStr())
                    } catch (e: Throwable) {
                        Log.w("CfaitWidget", "Failed to load collections for config", e)
                        emptyList()
                    }
                }
            }
            var mode by remember {
                mutableStateOf(prefs.getInt(KEY_MODE + s, MODE_ALL_COLLECTIONS))
            }
            var selectedCalHref by remember {
                mutableStateOf(prefs.getString(KEY_CALENDAR_HREF + s, "") ?: "")
            }
            // In single mode, default the pinned collection to the first one.
            val singleHref = selectedCalHref.ifEmpty { notes?.firstOrNull()?.calendarHref ?: "" }
            var alwaysOn by remember {
                mutableStateOf(
                    prefs.getStringSet(KEY_ALWAYS_ON + s, emptySet())?.toSet() ?: emptySet()
                )
            }
            val maxLinesState = remember {
                TextFieldState(prefs.getInt(KEY_MAX_LINES + s, 6).toString())
            }
            val bgColors = listOf(
                Color.Black to stringResource(R.string.color_black),
                Color(0xFF1C1B1F) to stringResource(R.string.color_dark),
                Color(0xFFE6E1E5) to stringResource(R.string.color_light),
                Color(0xFF4E3390) to stringResource(R.string.color_purple),
                Color(0xFF1B5E20) to stringResource(R.string.color_green),
                Color(0xFF8C1D18) to stringResource(R.string.color_red),
            )
            var bgColorIndex by remember {
                mutableStateOf(prefs.getInt(KEY_BG_COLOR_INDEX + s, 0))
            }
            var bgOpacity by remember {
                mutableFloatStateOf(prefs.getFloat(KEY_BG_OPACITY + s, 0.5f))
            }

            MaterialTheme {
                Scaffold(
                    topBar = {
                        TopAppBar(title = { Text(stringResource(R.string.widget_title)) })
                    }
                ) { padding ->
                    Column(
                        modifier = Modifier
                            .padding(padding)
                            .padding(16.dp)
                            .verticalScroll(rememberScrollState()),
                        verticalArrangement = Arrangement.spacedBy(16.dp)
                    ) {
                        Text(stringResource(R.string.widget_mode), style = MaterialTheme.typography.labelLarge)
                        Row(
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            RadioButton(
                                selected = mode == MODE_ALL_COLLECTIONS,
                                onClick = { mode = MODE_ALL_COLLECTIONS }
                            )
                            Text(stringResource(R.string.widget_mode_all))
                        }
                        Row(
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            RadioButton(
                                selected = mode == MODE_SINGLE_COLLECTION,
                                onClick = { mode = MODE_SINGLE_COLLECTION }
                            )
                            Text(stringResource(R.string.widget_mode_single))
                        }

                        Spacer(modifier = Modifier.height(8.dp))

                        if (mode == MODE_SINGLE_COLLECTION) {
                            // One pinned collection + an always-on switch for it.
                            Text(stringResource(R.string.widget_collection), style = MaterialTheme.typography.labelLarge)
                            Row(
                                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                notes.orEmpty().forEach { note ->
                                    FilterChip(
                                        selected = note.calendarHref == selectedCalHref,
                                        onClick = { selectedCalHref = note.calendarHref },
                                        label = { Text(note.calendarName) }
                                    )
                                }
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(stringResource(R.string.widget_always_create))
                                Switch(
                                    checked = selectedCalHref in alwaysOn,
                                    onCheckedChange = { checked ->
                                        alwaysOn = if (checked) {
                                            alwaysOn + selectedCalHref
                                        } else {
                                            alwaysOn - selectedCalHref
                                        }
                                    }
                                )
                            }
                        } else {
                            // Always-on checkboxes, one per collection.
                            Text(stringResource(R.string.widget_always_on), style = MaterialTheme.typography.labelLarge)
                            notes.orEmpty().forEach { note ->
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    Checkbox(
                                        checked = note.calendarHref in alwaysOn,
                                        onCheckedChange = { checked ->
                                            alwaysOn = if (checked) {
                                                alwaysOn + note.calendarHref
                                            } else {
                                                alwaysOn - note.calendarHref
                                            }
                                        }
                                    )
                                    Text(note.calendarName)
                                }
                            }
                        }

                        Spacer(modifier = Modifier.height(8.dp))

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(stringResource(R.string.widget_max_lines) + ": ")
                            Spacer(modifier = Modifier.width(8.dp))
                            OutlinedTextField(
                                state = maxLinesState,
                                inputTransformation = InputTransformation.byValue { _, proposed ->
                                    proposed.filter(Char::isDigit).toString()
                                },
                                modifier = Modifier.width(80.dp),
                                lineLimits = TextFieldLineLimits.SingleLine,
                                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number)
                            )
                        }

                        Spacer(modifier = Modifier.height(8.dp))

                        Text(stringResource(R.string.widget_background), style = MaterialTheme.typography.labelLarge)
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            bgColors.forEachIndexed { index, (color, label) ->
                                Column(
                                    horizontalAlignment = Alignment.CenterHorizontally
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(32.dp)
                                            .background(
                                                color = color.copy(alpha = bgOpacity),
                                                shape = CircleShape
                                            )
                                            .then(
                                                if (index == bgColorIndex)
                                                    Modifier.border(2.dp, MaterialTheme.colorScheme.primary, CircleShape)
                                                else Modifier
                                            )
                                            .clickable { bgColorIndex = index }
                                    )
                                    Text(label, style = MaterialTheme.typography.labelSmall)
                                }
                            }
                        }

                        Text(stringResource(R.string.widget_opacity, (bgOpacity * 100).toInt()) + "%")
                        Slider(
                            value = bgOpacity,
                            onValueChange = { bgOpacity = it },
                            valueRange = 0f..1f,
                        )

                        Spacer(modifier = Modifier.height(8.dp))

                        Button(
                            onClick = {
                                val max = maxLinesState.text.toString().toIntOrNull()?.coerceIn(1, 20) ?: 6
                                val bgColor = bgColors.getOrElse(bgColorIndex) { bgColors.first() }.first
                                val bgColorArgb = (bgColor.copy(alpha = bgOpacity)).toArgb()
                                prefs.edit()
                                    .putInt(KEY_MODE + s, mode)
                                    .putString(
                                        KEY_CALENDAR_HREF + s,
                                        if (mode == MODE_SINGLE_COLLECTION) singleHref else selectedCalHref
                                    )
                                    .putStringSet(KEY_ALWAYS_ON + s, alwaysOn)
                                    .putInt(KEY_MAX_LINES + s, max)
                                    .putInt(KEY_BG_COLOR + s, bgColorArgb)
                                    .putInt(KEY_BG_COLOR_INDEX + s, bgColorIndex)
                                    .putFloat(KEY_BG_OPACITY + s, bgOpacity)
                                    .apply()

                                val resultValue = Intent().putExtra(
                                    AppWidgetManager.EXTRA_APPWIDGET_ID,
                                    appWidgetId
                                )
                                setResult(RESULT_OK, resultValue)

                                lifecycleScope.launch {
                                    try {
                                        val manager = GlanceAppWidgetManager(this@TodayNoteWidgetConfigActivity)
                                        val glanceId = manager.getGlanceIdBy(appWidgetId)
                                        // Bump the refresh tick so the running Glance session
                                        // recomposes and re-reads the updated SharedPreferences.
                                        updateAppWidgetState(this@TodayNoteWidgetConfigActivity, glanceId) {
                                            it[RefreshTickKey] = System.currentTimeMillis()
                                        }
                                        TodayNoteWidget().update(this@TodayNoteWidgetConfigActivity, glanceId)
                                    } catch (e: Throwable) {
                                        Log.w("CfaitWidget", "Widget update after config failed", e)
                                    } finally {
                                        finish()
                                    }
                                }
                            },
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Text(stringResource(R.string.widget_add_button))
                        }
                    }
                }
            }
        }
    }

    companion object {
        const val PREFS_NAME = "cfait_widget_prefs"
        const val KEY_MODE = "today_note_mode"
        const val KEY_CALENDAR_HREF = "today_note_cal_href"
        const val KEY_ALWAYS_ON = "today_note_always_on"
        const val KEY_MAX_LINES = "today_note_max_lines"
        const val KEY_BG_COLOR = "today_note_bg_color"
        const val KEY_BG_COLOR_INDEX = "today_note_bg_color_index"
        const val KEY_BG_OPACITY = "today_note_bg_opacity"
    }
}
