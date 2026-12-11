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
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.ui.res.stringResource
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.byValue
import androidx.compose.ui.text.input.KeyboardType
import com.trougnouf.cfait.R
import com.trougnouf.cfait.CfaitApplication
import com.trougnouf.cfait.core.MobileCalendar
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
import androidx.compose.ui.unit.dp
import androidx.glance.appwidget.GlanceAppWidgetManager
import androidx.glance.appwidget.state.updateAppWidgetState
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Configuration activity shown when the user places the task-list widget.
 * Lets them pick a search query, hide checked tasks, and set a max task count.
 */
class TaskListWidgetConfigActivity : ComponentActivity() {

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
        val api = (applicationContext as CfaitApplication).api
        val s = "_$appWidgetId"

        setContent {
            var calendars by remember { mutableStateOf<List<MobileCalendar>>(emptyList()) }
            // Load calendars off the main thread: getCalendars() takes the
            // store lock, which the background cache load may be holding.
            LaunchedEffect(Unit) {
                calendars = withContext(Dispatchers.IO) {
                    try { api.getCalendars().filter { !it.isDisabled } } catch (_: Exception) { emptyList() }
                }
            }
            val searchQueryState = remember {
                TextFieldState(prefs.getString(KEY_SEARCH_QUERY + s, "is:ready") ?: "is:ready")
            }
            var selectedCalHref by remember {
                mutableStateOf(prefs.getString(KEY_CALENDAR_HREF + s, "") ?: "")
            }
            val customTitleState = remember {
                TextFieldState(prefs.getString(KEY_CUSTOM_TITLE + s, "") ?: "")
            }
            var hideChecked by remember {
                mutableStateOf(prefs.getBoolean(KEY_HIDE_CHECKED + s, false))
            }
            val maxTasksState = remember {
                TextFieldState(prefs.getInt(KEY_MAX_TASKS + s, 8).toString())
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
            var respectCollapse by remember {
                mutableStateOf(prefs.getBoolean(KEY_RESPECT_COLLAPSE + s, true))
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
                        Text(stringResource(R.string.widget_search_query), style = MaterialTheme.typography.labelLarge)
                        OutlinedTextField(
                            state = searchQueryState,
                            modifier = Modifier.fillMaxWidth(),
                            lineLimits = TextFieldLineLimits.SingleLine,
                            placeholder = { Text("is:ready") }
                        )

                        Spacer(modifier = Modifier.height(8.dp))

                        Text(stringResource(R.string.widget_collection), style = MaterialTheme.typography.labelLarge)
                        Row(
                            modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            FilterChip(
                                selected = selectedCalHref.isEmpty(),
                                onClick = { selectedCalHref = "" },
                                label = { Text(stringResource(R.string.any)) }
                            )
                            calendars.forEach { cal ->
                                FilterChip(
                                    selected = cal.href == selectedCalHref,
                                    onClick = { selectedCalHref = cal.href },
                                    label = { Text(cal.name) }
                                )
                            }
                        }

                        Spacer(modifier = Modifier.height(8.dp))

                        Text(stringResource(R.string.widget_label), style = MaterialTheme.typography.labelLarge)
                        OutlinedTextField(
                            state = customTitleState,
                            modifier = Modifier.fillMaxWidth(),
                            lineLimits = TextFieldLineLimits.SingleLine,
                            placeholder = { Text(stringResource(R.string.widget_label_task_list)) }
                        )

                        Spacer(modifier = Modifier.height(8.dp))

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(stringResource(R.string.widget_hide_checked))
                            Switch(
                                checked = hideChecked,
                                onCheckedChange = { hideChecked = it }
                            )
                        }

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(stringResource(R.string.widget_respect_collapse))
                            Switch(
                                checked = respectCollapse,
                                onCheckedChange = { respectCollapse = it }
                            )
                        }

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(stringResource(R.string.widget_max_tasks) + ": ")
                            Spacer(modifier = Modifier.width(8.dp))
                            OutlinedTextField(
                                state = maxTasksState,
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
                                val max = maxTasksState.text.toString().toIntOrNull()?.coerceIn(1, MAX_TASKS_LIMIT) ?: 8
                                val bgColor = bgColors.getOrElse(bgColorIndex) { bgColors.first() }.first
                                val bgColorArgb = (bgColor.copy(alpha = bgOpacity)).toArgb()
                                prefs.edit()
                                    .putString(KEY_SEARCH_QUERY + s, searchQueryState.text.toString().ifBlank { "is:ready" })
                                    .putString(KEY_CALENDAR_HREF + s, selectedCalHref)
                                    .putString(KEY_CUSTOM_TITLE + s, customTitleState.text.toString())
                                    .putBoolean(KEY_HIDE_CHECKED + s, hideChecked)
                                    .putBoolean(KEY_RESPECT_COLLAPSE + s, respectCollapse)
                                    .putInt(KEY_MAX_TASKS + s, max)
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
                                        val manager = GlanceAppWidgetManager(this@TaskListWidgetConfigActivity)
                                        val glanceId = manager.getGlanceIdBy(appWidgetId)
                                        // Bump the refresh tick so the running Glance session
                                        // recomposes and re-reads the updated SharedPreferences.
                                        updateAppWidgetState(this@TaskListWidgetConfigActivity, glanceId) {
                                            it[RefreshTickKey] = System.currentTimeMillis()
                                        }
                                        TaskListWidget().update(this@TaskListWidgetConfigActivity, glanceId)
                                    } catch (e: Exception) {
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
        const val KEY_SEARCH_QUERY = "search_query"
        const val KEY_CALENDAR_HREF = "calendar_href"
        const val KEY_CUSTOM_TITLE = "custom_title"
        const val KEY_HIDE_CHECKED = "hide_checked"
        const val KEY_MAX_TASKS = "max_tasks"
        /** Upper bound for the max-tasks setting; the widget chunks rows to stay within Glance's 10-child container limit. */
        const val MAX_TASKS_LIMIT = 20
        const val KEY_BG_COLOR = "bg_color"
        const val KEY_BG_COLOR_INDEX = "bg_color_index"
        const val KEY_BG_OPACITY = "bg_opacity"
        const val KEY_RESPECT_COLLAPSE = "respect_collapse"
    }
}
