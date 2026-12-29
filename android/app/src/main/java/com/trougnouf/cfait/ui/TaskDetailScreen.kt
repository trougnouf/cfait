// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./android/app/src/main/java/com/trougnouf/cfait/ui/TaskDetailScreen.kt
// Compose UI screen for editing task details.
package com.trougnouf.cfait.ui

import androidx.activity.compose.BackHandler
import android.app.AlarmManager
import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.util.Log
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.byValue
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.text.input.then
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.text.TextRange
import androidx.core.content.ContextCompat
import com.trougnouf.cfait.BuildConfig
import com.trougnouf.cfait.R
import com.trougnouf.cfait.core.AppIntent
import com.trougnouf.cfait.core.CfaitMobile
import com.trougnouf.cfait.core.MobileCalendar
import com.trougnouf.cfait.core.MobileTask
import com.trougnouf.cfait.core.MobileRelatedTask
import com.trougnouf.cfait.core.MobileSyntaxType
import com.trougnouf.cfait.util.GeofenceRegistrar
import com.trougnouf.cfait.util.LocationReminderChecker
import com.trougnouf.cfait.util.showToast
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private val journalDatePattern = Regex("""^\d{4}-\d{2}-\d{2}$""")
private val sessionDateFormatter = java.time.format.DateTimeFormatter.ofPattern("yyyy-MM-dd")
private val sessionTimeFormatter = java.time.format.DateTimeFormatter.ofPattern("HH:mm")

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TaskDetailScreen(
    api: CfaitMobile,
    uid: String,
    calendars: List<MobileCalendar>,
    onBack: () -> Unit,
    onSave: (String, String) -> Unit,
    onApply: (String, String) -> Unit,
    onNavigate: (String) -> Unit,
    onEditTree: (String) -> Unit,
    refreshTick: Long,
) {
    var task by remember { mutableStateOf<MobileTask?>(null) }
    val scope = rememberCoroutineScope()
    val smartInput = remember { TextFieldState() }
    val description = remember { TextFieldState() }
    
    var smartUndoStack by remember { mutableStateOf(listOf<FieldSnapshot>()) }
    var smartRedoStack by remember { mutableStateOf(listOf<FieldSnapshot>()) }
    var descUndoStack by remember { mutableStateOf(listOf<FieldSnapshot>()) }
    var descRedoStack by remember { mutableStateOf(listOf<FieldSnapshot>()) }
    var lastEdited by remember { mutableStateOf("smart") }

    var showMoveDialog by remember { mutableStateOf(false) }
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val uriHandler = LocalUriHandler.current
    val context = LocalContext.current

    // --- Geolocation State ---
    var pendingGeoInput by remember { mutableStateOf<String?>(null) }
    var pendingGeoDesc by remember { mutableStateOf<String?>(null) }
    var pendingGeoKeepOpen by remember { mutableStateOf(false) }
    var showReminderSheet by remember { mutableStateOf(false) }
    var showReminderPermissionRationale by remember { mutableStateOf(false) }
    var showExactAlarmRationale by remember { mutableStateOf(false) }

    val locationPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) { permissions ->
        val granted = permissions.entries.any { it.value }
        scope.launch {
            val input = pendingGeoInput ?: return@launch
            val desc = pendingGeoDesc ?: ""
            val keepOpen = pendingGeoKeepOpen
            pendingGeoInput = null
            pendingGeoDesc = null
            pendingGeoKeepOpen = false

            if (granted) {
                val loc = fetchCurrentLocation(context)
                if (loc != null) {
                    val resolved = input.replace(
                        Regex("geo:here", RegexOption.IGNORE_CASE),
                        "geo:${loc.latitude},${loc.longitude}"
                    )
                    if (keepOpen) onApply(resolved, desc) else onSave(resolved, desc)
                } else {
                    showToast(
                        context,
                        context.getString(R.string.could_not_determine_location),
                        Toast.LENGTH_SHORT
                    )
                    if (keepOpen) onApply(input, desc) else onSave(input, desc)
                }
            } else {
                if (keepOpen) onApply(input, desc) else onSave(input, desc)
            }
        }
    }

    // Shown when a location reminder is added from the picker but location
    // access is missing; on grant, geofences are registered right away.
    val reminderPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) {
        scope.launch {
            GeofenceRegistrar.register(context, api)
            LocationReminderChecker.check(context, api)
        }
    }

    val enabledCalendarCount =
        remember(calendars) {
            calendars.count { !it.isDisabled }
        }

    fun reload() {
        scope.launch(Dispatchers.IO) {
            // Use direct lookup instead of searching in the filtered view list.
            // This ensures completed/hidden tasks can still be opened and edited.
            val t = api.getTaskByUid(uid)
            if (t != null) {
                val newSmart = FieldSnapshot(t.smartString, TextRange(0))
                val newDesc = FieldSnapshot(t.description, TextRange(0))
                // TextFieldState edits notify the IME, so they must run on the main thread.
                withContext(Dispatchers.Main) {
                    task = t
                    smartInput.restore(newSmart)
                    smartUndoStack = listOf(newSmart)
                    smartRedoStack = emptyList()
                    description.restore(newDesc)
                    descUndoStack = listOf(newDesc)
                    descRedoStack = emptyList()
                    lastEdited = "smart"
                }
            } else {
                task = null
            }
        }
    }

    LaunchedEffect(uid) { reload() }

    // Re-read task metadata (without touching the text fields) so sections
    // like geo, dependencies and sessions reflect the latest save.
    fun refreshTaskMeta() {
        scope.launch(Dispatchers.IO) {
            task = api.getTaskByUid(uid)
        }
    }

    LaunchedEffect(refreshTick) {
        if (task != null) refreshTaskMeta()
    }

    BackHandler {
        onBack()
    }

    fun handleSaveWithGeo(input: String, desc: String, keepOpen: Boolean = false) {
        if (input.contains("geo:here", ignoreCase = true)) {
            val hasFine = ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.ACCESS_FINE_LOCATION
            ) == PackageManager.PERMISSION_GRANTED
            val hasCoarse = ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.ACCESS_COARSE_LOCATION
            ) == PackageManager.PERMISSION_GRANTED

            if (hasFine || hasCoarse) {
                scope.launch {
                    val loc = fetchCurrentLocation(context)
                    if (loc != null) {
                        val resolved = input.replace(
                            Regex("geo:here", RegexOption.IGNORE_CASE),
                            "geo:${loc.latitude},${loc.longitude}"
                        )
                        if (keepOpen) onApply(resolved, desc) else onSave(resolved, desc)
                    } else {
                        showToast(
                            context,
                            context.getString(R.string.could_not_determine_location),
                            Toast.LENGTH_SHORT
                        )
                        if (keepOpen) onApply(input, desc) else onSave(input, desc)
                    }
                }
            } else {
                pendingGeoInput = input
                pendingGeoDesc = desc
                pendingGeoKeepOpen = keepOpen
                locationPermissionLauncher.launch(
                    arrayOf(
                        Manifest.permission.ACCESS_FINE_LOCATION,
                        Manifest.permission.ACCESS_COARSE_LOCATION
                    )
                )
            }
        } else {
            if (keepOpen) onApply(input, desc) else onSave(input, desc)
        }
    }

    if (task == null) {
        Box(Modifier.fillMaxSize()) { CircularProgressIndicator(Modifier.align(Alignment.Center)) }
        return
    }

    if (showMoveDialog) {
        var moveTree by remember { mutableStateOf(task!!.hasSubtasks) }
        val targetCals =
            remember(calendars, task, moveTree) {
                calendars.filter { (moveTree || it.href != task!!.calendarHref) && !it.isDisabled && it.href != "local://trash" && it.href != "local://recovery" }
            }
        AlertDialog(
            onDismissRequest = { showMoveDialog = false },
            title = { Text(stringResource(if (moveTree && task!!.hasSubtasks) R.string.move_task_tree else R.string.move_task_title)) },
            text = {
                Column {
                    LazyColumn(modifier = Modifier.weight(1f, fill = false)) {
                        items(targetCals) { cal ->
                            TextButton(onClick = {
                                scope.launch {
                                    try {
                                        val intent = if (moveTree) AppIntent.MoveTaskTree(uid, cal.href) else AppIntent.MoveTask(uid, cal.href)
                                        withContext(Dispatchers.IO) { api.dispatch(intent) }
                                        showMoveDialog = false
                                        onBack()
                                        triggerBackgroundSync(context, api)
                                    } catch (e: Exception) {
                                        if (e is CancellationException) throw e
                                        showToast(
                                            context,
                                            context.getString(R.string.error_general, e.message ?: ""),
                                            Toast.LENGTH_SHORT
                                        )
                                    }
                                }
                            }, modifier = Modifier.fillMaxWidth()) { Text(cal.name) }
                        }
                    }
                    if (task!!.hasSubtasks) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier.fillMaxWidth().clickable { moveTree = !moveTree }.padding(top = 8.dp)
                        ) {
                            Checkbox(checked = moveTree, onCheckedChange = { moveTree = it })
                            Spacer(Modifier.width(8.dp))
                            Text(stringResource(R.string.move_task_tree))
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    showMoveDialog = false
                }) { Text(stringResource(R.string.cancel)) }
            },
        )
    }

    if (showReminderSheet) {
        ReminderSheet(
            api = api,
            getReminders = { findReminderTokens(api, smartInput.text.toString()) },
            onRemove = { start, end ->
                // Drop the token span (plus one adjacent space) and save right
                // away, so a removed reminder cannot linger unsaved.
                val current = smartInput.text.toString()
                var s = start
                var e = end
                if (e < current.length && current[e] == ' ') e++
                else if (s > 0 && current[s - 1] == ' ') s--
                val newText = current.removeRange(s, e)
                smartInput.edit {
                    replace(0, length, newText)
                    selection = TextRange(s.coerceAtMost(newText.length))
                }
                handleSaveWithGeo(newText, description.text.toString(), keepOpen = true)
                showToast(context, context.getString(R.string.reminder_removed), Toast.LENGTH_SHORT)
            },
            onDismiss = { showReminderSheet = false },
            onAdd = { token, isLocation, label ->
                val current = smartInput.text.toString()
                val sep = if (current.isEmpty() || current.endsWith(' ')) "" else " "
                val newText = current + sep + token + " "
                smartInput.edit {
                    replace(0, length, newText)
                    selection = TextRange(newText.length)
                }
                showReminderSheet = false
                // Save immediately so the reminder is never lost by backing
                // out without saving; the alarm gets scheduled on save.
                handleSaveWithGeo(newText, description.text.toString(), keepOpen = true)
                showToast(context, context.getString(R.string.reminder_added, label), Toast.LENGTH_SHORT)
                if (isLocation) {
                    // A location reminder can only fire with location access:
                    // ask now (Play builds only ask for foreground location).
                    if (!LocationReminderChecker.hasLocationPermission(context) ||
                        (!BuildConfig.PLAY_STORE_BUILD && !LocationReminderChecker.hasBackgroundLocationPermission(context))
                    ) {
                        showReminderPermissionRationale = true
                    }
                } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    // Without exact-alarm permission the reminder still fires,
                    // but possibly late under Doze; offer the system settings.
                    val alarmManager = context.getSystemService(AlarmManager::class.java)
                    if (alarmManager != null && !alarmManager.canScheduleExactAlarms()) {
                        showExactAlarmRationale = true
                    }
                }
            },
        )
    }

    // In-app rationale shown before the system location prompt (required by
    // Google Play's permissions declaration).
    if (showReminderPermissionRationale) {
        AlertDialog(
            onDismissRequest = { showReminderPermissionRationale = false },
            title = {
                Text(stringResource(if (BuildConfig.PLAY_STORE_BUILD) R.string.location_permission_rationale_play_title else R.string.location_permission_rationale_title))
            },
            text = {
                Text(stringResource(if (BuildConfig.PLAY_STORE_BUILD) R.string.location_permission_rationale_play else R.string.location_permission_rationale))
            },
            confirmButton = {
                TextButton(onClick = {
                    showReminderPermissionRationale = false
                    val missing = mutableListOf<String>()
                    if (!LocationReminderChecker.hasLocationPermission(context)) {
                        missing.add(Manifest.permission.ACCESS_FINE_LOCATION)
                        missing.add(Manifest.permission.ACCESS_COARSE_LOCATION)
                    } else if (!BuildConfig.PLAY_STORE_BUILD && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        // Android 11+ requires background location to be
                        // requested separately from foreground location.
                        missing.add(Manifest.permission.ACCESS_BACKGROUND_LOCATION)
                    }
                    if (missing.isNotEmpty()) {
                        reminderPermissionLauncher.launch(missing.toTypedArray())
                    } else {
                        val intent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
                            data = Uri.fromParts("package", context.packageName, null)
                        }
                        context.startActivity(intent)
                    }
                }) {
                    Text(stringResource(R.string.continue_label))
                }
            },
            dismissButton = {
                TextButton(onClick = { showReminderPermissionRationale = false }) {
                    Text(stringResource(R.string.cancel))
                }
            }
        )
    }

    // Shown when a time-based reminder is added but exact alarms are not
    // allowed (Android 12+): the reminder still fires, possibly late.
    if (showExactAlarmRationale) {
        AlertDialog(
            onDismissRequest = { showExactAlarmRationale = false },
            title = { Text(stringResource(R.string.exact_alarm_rationale_title)) },
            text = { Text(stringResource(R.string.exact_alarm_rationale)) },
            confirmButton = {
                TextButton(onClick = {
                    showExactAlarmRationale = false
                    try {
                        val intent = Intent(
                            Settings.ACTION_REQUEST_SCHEDULE_EXACT_ALARM,
                            Uri.fromParts("package", context.packageName, null)
                        )
                        context.startActivity(intent)
                    } catch (e: Exception) {
                        Log.w("Cfait", "Could not open exact-alarm settings", e)
                    }
                }) {
                    Text(stringResource(R.string.open_settings))
                }
            },
            dismissButton = {
                TextButton(onClick = { showExactAlarmRationale = false }) {
                    Text(stringResource(R.string.cancel))
                }
            }
        )
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { 
                    if (task != null && task!!.isJournal && task!!.summary.matches(journalDatePattern)) {
                        Text(
                            text = task!!.summary,
                            fontSize = 20.sp,
                            fontWeight = FontWeight.Bold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    } else {
                        Text(stringResource(R.string.edit_task_title), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                },
                navigationIcon = { IconButton(onClick = onBack) { NfIcon(NfIcons.BACK, 20.sp, contentDescription = stringResource(R.string.back)) } },
                actions = {
                    Row(
                        modifier = Modifier.horizontalScroll(rememberScrollState()),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        // Reminders only make sense where the smart syntax input
                        // is shown (not on date-based journal pages) and while
                        // the task is not done (alarms of done tasks never fire).
                        if (!task!!.isDone &&
                            !(task!!.isJournal && task!!.summary.matches(journalDatePattern))
                        ) {
                            IconButton(onClick = { showReminderSheet = true }) {
                                NfIcon(NfIcons.BELL, 20.sp, contentDescription = stringResource(R.string.reminders))
                            }
                        }
                        if (task!!.geo != null) {
                            IconButton(onClick = { uriHandler.openUri("geo:${task!!.geo}") }) {
                                NfIcon(NfIcons.MAP_LOCATION_DOT, 20.sp, contentDescription = stringResource(R.string.menu_open_location))
                            }
                        }
                        if (task!!.url != null) {
                            IconButton(onClick = { uriHandler.openUri(task!!.url!!) }) {
                                NfIcon(NfIcons.WEB_CHECK, 20.sp, contentDescription = stringResource(R.string.menu_open_link))
                            }
                        }

                        // The button is shown when either field has history; the
                        // click handler prefers the last-edited field and falls
                        // back to the other.
                        val canUndoDesc = descUndoStack.size > 1
                        val canUndoSmart = smartUndoStack.size > 1
                        val canUndo = canUndoSmart || canUndoDesc

                        if (canUndo) {
                            IconButton(onClick = {
                                if (lastEdited == "smart" && canUndoSmart) {
                                    val current = smartUndoStack.last()
                                    smartRedoStack = (smartRedoStack + current).takeLast(50)
                                    smartUndoStack = smartUndoStack.dropLast(1)
                                    smartInput.restore(smartUndoStack.last())
                                } else if (canUndoDesc) {
                                    val current = descUndoStack.last()
                                    descRedoStack = (descRedoStack + current).takeLast(50)
                                    descUndoStack = descUndoStack.dropLast(1)
                                    description.restore(descUndoStack.last())
                                } else if (canUndoSmart) {
                                    val current = smartUndoStack.last()
                                    smartRedoStack = (smartRedoStack + current).takeLast(50)
                                    smartUndoStack = smartUndoStack.dropLast(1)
                                    smartInput.restore(smartUndoStack.last())
                                }
                            }) { NfIcon(NfIcons.UNDO, 20.sp, contentDescription = stringResource(R.string.undo)) }
                        }
                        
                        val canRedoDesc = descRedoStack.isNotEmpty()
                        val canRedoSmart = smartRedoStack.isNotEmpty()
                        val canRedo = canRedoSmart || canRedoDesc

                        if (canRedo) {
                            IconButton(onClick = {
                                if (lastEdited == "smart" && canRedoSmart) {
                                    val next = smartRedoStack.last()
                                    smartRedoStack = smartRedoStack.dropLast(1)
                                    smartUndoStack = (smartUndoStack + next).takeLast(50)
                                    smartInput.restore(next)
                                } else if (canRedoDesc) {
                                    val next = descRedoStack.last()
                                    descRedoStack = descRedoStack.dropLast(1)
                                    descUndoStack = (descUndoStack + next).takeLast(50)
                                    description.restore(next)
                                } else if (canRedoSmart) {
                                    val next = smartRedoStack.last()
                                    smartRedoStack = smartRedoStack.dropLast(1)
                                    smartUndoStack = (smartUndoStack + next).takeLast(50)
                                    smartInput.restore(next)
                                }
                            }) { NfIcon(NfIcons.REDO, 20.sp, contentDescription = stringResource(R.string.redo)) }
                        }

                        IconButton(onClick = { onEditTree(task!!.uid) }) {
                            NfIcon(NfIcons.EDIT_TREE, 20.sp, contentDescription = stringResource(R.string.edit_tree_title))
                        }
                        if (enabledCalendarCount > 1) {
                            IconButton(onClick = { showMoveDialog = true }) {
                                NfIcon(NfIcons.MOVE, 20.sp, contentDescription = stringResource(R.string.move_task_title))
                            }
                        }
                        IconButton(
                            onClick = {
                                // Save and stay on this screen (like the GUI's
                                // "Save & Keep Editing" button).
                                handleSaveWithGeo(smartInput.text.toString(), description.text.toString(), keepOpen = true)
                            },
                        ) {
                            NfIcon(NfIcons.WRITE_TARGET, 20.sp, contentDescription = stringResource(R.string.save_and_keep_editing))
                        }
                        IconButton(
                            onClick = {
                                // Optimistic Save:
                                // We delegate the actual async work to the parent (MainActivity)
                                // so we can leave this screen immediately without killing the save process.
                                handleSaveWithGeo(smartInput.text.toString(), description.text.toString())
                            },
                        ) {
                            NfIcon(NfIcons.SAVE_AS, 20.sp, MaterialTheme.colorScheme.primary, contentDescription = stringResource(R.string.save_and_close))
                        }
                    }
                },
            )
        },
    ) { p ->
        val scrollState = rememberScrollState()
        Column(
            modifier = Modifier
                .padding(p)
                .imePadding()
                .padding(start = 16.dp, top = 16.dp, end = 16.dp)
                .verticalScroll(scrollState)
        ) {
            val isJournal = task!!.isJournal
            val isDateBasedJournal = isJournal && task!!.summary.matches(journalDatePattern)

            if (!isDateBasedJournal) {
                CursorContextBanner(api, smartInput, uid, onNavigate = onNavigate)
                OutlinedTextField(
                    state = smartInput,
                    // Manually block newlines
                    inputTransformation = InputTransformation.byValue { _, proposed ->
                        proposed.toString().replace("\n", "")
                    }.then(smartInput.undoPushTransform { snap ->
                        smartUndoStack = (smartUndoStack + snap).takeLast(50)
                        smartRedoStack = emptyList()
                        lastEdited = "smart"
                    }),
                    label = { Text(stringResource(R.string.task_smart_syntax_label)) },
                    modifier = Modifier.fillMaxWidth(),
                    outputTransformation = remember(isDark) { SmartSyntaxTransformation(api, isDark).asOutputTransformation() },
                    lineLimits = TextFieldLineLimits.MultiLine(1, 5),
                    keyboardOptions = KeyboardOptions.Default.copy(imeAction = ImeAction.Done),
                    onKeyboardAction = { _ ->
                        handleSaveWithGeo(smartInput.text.toString(), description.text.toString())
                    },
                )
                Text(
                    stringResource(R.string.help_syntax_short),
                    style = MaterialTheme.typography.bodySmall,
                    color = Color.Gray,
                    modifier = Modifier.padding(start = 4.dp, bottom = 16.dp),
                )
            } else {
                Text(
                    text = task!!.summary,
                    fontSize = 28.sp,
                    fontWeight = FontWeight.Bold,
                    modifier = Modifier.padding(bottom = 16.dp),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }

            if (task!!.parentUid != null) {
                val pUid = task!!.parentUid!!
                Text(
                    stringResource(R.string.parent),
                    color = MaterialTheme.colorScheme.primary,
                    fontWeight = FontWeight.Bold,
                    fontSize = 14.sp
                )

                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.padding(vertical = 2.dp)
                ) {
                    // DELETE BUTTON
                    IconButton(
                        onClick = {
                            val currentUid = task?.uid ?: return@IconButton
                            scope.launch(Dispatchers.IO) {
                                try {
                                    api.dispatch(AppIntent.RemoveParent(currentUid))
                                    refreshTaskMeta()
                                    triggerBackgroundSync(context, api)
                                } catch (e: Exception) {
                                    if (e is CancellationException) throw e
                                    showToast(
                                        context,
                                        context.getString(R.string.error_general, e.message ?: ""),
                                        Toast.LENGTH_SHORT
                                    )
                                }
                            }
                        },
                        modifier = Modifier.size(24.dp)
                    ) {
                        NfIcon(NfIcons.CROSS, 12.sp, MaterialTheme.colorScheme.error, contentDescription = stringResource(R.string.remove_parent))
                    }

                    Spacer(Modifier.width(8.dp))

                    // NAVIGATION AREA
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier
                            .clickable { onNavigate(pUid) }
                            .padding(4.dp)
                    ) {
                        NfIcon(NfIcons.ELEVATOR_UP, 12.sp, Color.Gray)
                        Spacer(Modifier.width(4.dp))
                        DynamicTaskName(api, stringResource(R.string.unknown_parent), pUid)
                    }
                }
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
            }

            if (task!!.blockedByNames.isNotEmpty()) {
                Text(
                    stringResource(R.string.blocked_by),
                    color = MaterialTheme.colorScheme.error,
                    fontWeight = FontWeight.Bold,
                    fontSize = 14.sp
                )

                val blockedPairs = task!!.blockedByNames.zip(task!!.blockedByUids)

                blockedPairs.forEach { (name, blockerUid) ->
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.padding(vertical = 2.dp)
                    ) {
                        // DELETE BUTTON
                        IconButton(
                            onClick = {
                                val currentUid = task?.uid ?: return@IconButton
                                scope.launch(Dispatchers.IO) {
                                    try {
                                        api.dispatch(AppIntent.RemoveDependency(currentUid, blockerUid))
                                        refreshTaskMeta()
                                        triggerBackgroundSync(context, api)
                                    } catch (e: Exception) {
                                        if (e is CancellationException) throw e
                                        showToast(
                                            context,
                                            context.getString(R.string.error_general, e.message ?: ""),
                                            Toast.LENGTH_SHORT
                                        )
                                    }
                                }
                            },
                            modifier = Modifier.size(24.dp)
                        ) {
                            NfIcon(NfIcons.CROSS, 12.sp, MaterialTheme.colorScheme.error, contentDescription = stringResource(R.string.remove_dependency))
                        }

                        Spacer(Modifier.width(8.dp))

                        // NAVIGATION AREA
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier
                                .clickable { onNavigate(blockerUid) }
                                .padding(4.dp)
                        ) {
                            NfIcon(NfIcons.BLOCKED, 12.sp, Color.Gray)
                            Spacer(Modifier.width(4.dp))
                            DynamicTaskName(api, name, blockerUid)
                        }
                    }
                }
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
            }

            // Blocking (Successors) - tasks that are blocked BY this task
            if (task!!.blockingNames.isNotEmpty()) {
                Text(
                    stringResource(R.string.blocking_label),
                    color = MaterialTheme.colorScheme.tertiary,
                    fontWeight = FontWeight.Bold,
                    fontSize = 14.sp
                )

                val blockingPairs = task!!.blockingNames.zip(task!!.blockingUids)

                blockingPairs.forEach { (name, blockedUid) ->
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.padding(vertical = 2.dp)
                    ) {
                        // UNLINK BUTTON (remove THIS task from the OTHER task's dependency list)
                        IconButton(
                            onClick = {
                                val currentUid = task?.uid ?: return@IconButton
                                scope.launch(Dispatchers.IO) {
                                    try {
                                        // To unblock, remove this task.uid from the blocked task's dependencies
                                        api.dispatch(AppIntent.RemoveDependency(blockedUid, currentUid))
                                        refreshTaskMeta()
                                        triggerBackgroundSync(context, api)
                                    } catch (e: Exception) {
                                        if (e is CancellationException) throw e
                                        showToast(
                                            context,
                                            context.getString(R.string.error_general, e.message ?: ""),
                                            Toast.LENGTH_SHORT
                                        )
                                    }
                                }
                            },
                            modifier = Modifier.size(24.dp)
                        ) {
                            NfIcon(NfIcons.UNLINK, 12.sp, MaterialTheme.colorScheme.tertiary, contentDescription = stringResource(R.string.unblock_remove_dependency))
                        }

                        Spacer(Modifier.width(8.dp))

                        // NAVIGATION AREA
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier
                                .clickable { onNavigate(blockedUid) }
                                .padding(4.dp)
                        ) {
                            // Use Down Arrow to indicate successor flow
                            NfIcon(NfIcons.HAND_STOP, 12.sp, Color.Gray)
                            Spacer(Modifier.width(4.dp))
                            DynamicTaskName(api, name, blockedUid)
                        }
                    }
                }
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
            }

            if (task!!.relatedToNames.isNotEmpty()) {
                Text(
                    stringResource(R.string.related_to_label),
                    color = MaterialTheme.colorScheme.primary,
                    fontWeight = FontWeight.Bold,
                    fontSize = 14.sp
                )

                val relatedPairs = task!!.relatedToNames.zip(task!!.relatedToUids)

                relatedPairs.forEach { (name, relatedUid) ->
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.padding(vertical = 2.dp)
                    ) {
                        // DELETE BUTTON
                        IconButton(
                            onClick = {
                                val currentUid = task?.uid ?: return@IconButton
                                scope.launch(Dispatchers.IO) {
                                    try {
                                        api.dispatch(AppIntent.RemoveRelatedTo(currentUid, relatedUid))
                                        refreshTaskMeta()
                                        triggerBackgroundSync(context, api)
                                    } catch (e: Exception) {
                                        if (e is CancellationException) throw e
                                        showToast(
                                            context,
                                            context.getString(R.string.error_general, e.message ?: ""),
                                            Toast.LENGTH_SHORT
                                        )
                                    }
                                }
                            },
                            modifier = Modifier.size(24.dp)
                        ) {
                            NfIcon(NfIcons.CROSS, 12.sp, MaterialTheme.colorScheme.error, contentDescription = stringResource(R.string.remove_relation))
                        }

                        Spacer(Modifier.width(8.dp))

                        // NAVIGATION AREA
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier
                                .clickable { onNavigate(relatedUid) }
                                .padding(4.dp)
                        ) {
                            NfIcon(
                                getRandomRelatedIcon(task!!.uid, relatedUid),
                                12.sp,
                                Color.Gray
                            )
                            Spacer(Modifier.width(4.dp))
                            DynamicTaskName(api, name, relatedUid)
                        }
                    }
                }
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
            }

            if (task!!.rruleHistoryStat != null || task!!.goalTargetStr != null || task!!.goalHistory.isNotEmpty()) {
                Text(
                    stringResource(R.string.habit_history),
                    color = MaterialTheme.colorScheme.primary,
                    fontWeight = FontWeight.Bold,
                    fontSize = 14.sp
                )

                if (task!!.rruleHistoryStat != null) {
                    Text("• ${task!!.rruleHistoryStat}", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }

                if (task!!.goalTargetStr != null) {
                    Text("- ${stringResource(R.string.goal_target_label)}: ${task!!.goalTargetStr}", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text("- ${stringResource(R.string.goal_progress_label)}: ${task!!.goalProgressStr}", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }

                if (task!!.goalHistory.isNotEmpty()) {
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 4.dp, bottom = 4.dp)) {
                        Text("- ${stringResource(R.string.goal_past_label)}: ", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        HeatmapRow(task!!.goalHistory)
                    }
                }
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
            }
            
            if (!task!!.isJournal) {
            // --- Work Sessions Block ---
            var showAddSession by remember { mutableStateOf(false) }
            val sessionInputState = remember { TextFieldState() }
            var showAllSessions by remember { mutableStateOf(false) }
            var editingSessionIdx by remember { mutableStateOf<Int?>(null) }
            val editSessionInputState = remember { TextFieldState() }

            Row(
                modifier = Modifier.fillMaxWidth().padding(top = 16.dp, bottom = 4.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                val totalMins = task!!.sessions.sumOf { (it.endMs - it.startMs) / 60000 }
                Text(
                    stringResource(R.string.time_tracked_duration, totalMins / 60, totalMins % 60),
                    color = MaterialTheme.colorScheme.primary,
                    fontWeight = FontWeight.Bold,
                    fontSize = 14.sp
                )
                if (!showAddSession) {
                    IconButton(onClick = { showAddSession = true }, modifier = Modifier.size(24.dp)) {
                        NfIcon(NfIcons.TIMER_PLUS, 16.sp, MaterialTheme.colorScheme.primary, contentDescription = stringResource(R.string.add_session))
                    }
                }
            }

            if (showAddSession) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp)
                ) {
                    OutlinedTextField(
                        state = sessionInputState,
                        placeholder = {
                            val example = remember { randomSessionExample() }
                            Text("${stringResource(R.string.eg)} $example", color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.5f))
                        },
                        modifier = Modifier.weight(1f),
                        lineLimits = TextFieldLineLimits.SingleLine
                    )
                    IconButton(
                        onClick = {
                            val input = sessionInputState.text.toString()
                            if (input.isNotBlank()) {
                                scope.launch(Dispatchers.IO) {
                                    try {
                                        api.addSession(uid, input)
                                        withContext(Dispatchers.Main) {
                                            sessionInputState.clearText()
                                            showAddSession = false
                                        }
                                        refreshTaskMeta()
                                        triggerBackgroundSync(context, api)
                                    } catch (e: Exception) {
                                        if (e is CancellationException) throw e
                                        val msg = e.message ?: ""
                                        if (msg.contains("Invalid time format") || msg.contains("Task not found")) {
                                            showToast(
                                                context,
                                                context.getString(R.string.error_format, msg),
                                                Toast.LENGTH_SHORT
                                            )
                                        } else {
                                            // The time session was successfully saved locally, but the
                                            // subsequent network sync encountered an error.
                                            // We gracefully swallow it to keep the UX seamless.
                                            Log.e("CfaitUI", "Sync delayed after session: $msg")
                                            withContext(Dispatchers.Main) {
                                                sessionInputState.clearText()
                                                showAddSession = false
                                            }
                                            refreshTaskMeta()
                                        }
                                    }
                                }
                            }
                        }
                    ) { NfIcon(NfIcons.CHECK, 16.sp, MaterialTheme.colorScheme.primary, contentDescription = stringResource(R.string.ok)) }
                    IconButton(onClick = { showAddSession = false }) {
                        NfIcon(NfIcons.CROSS, 16.sp, MaterialTheme.colorScheme.error, contentDescription = stringResource(R.string.cancel))
                    }
                }
            }

            val visibleSessions = if (showAllSessions) {
                task!!.sessions.reversed()
            } else {
                task!!.sessions.reversed().take(3)
            }

            visibleSessions.forEachIndexed { revIdx, session ->
                // Convert reversed index back to absolute index for deletion
                val absoluteIdx = task!!.sessions.size - 1 - revIdx

                if (editingSessionIdx == absoluteIdx) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth().padding(vertical = 2.dp)
                    ) {
                        OutlinedTextField(
                            state = editSessionInputState,
                            modifier = Modifier.weight(1f),
                            lineLimits = TextFieldLineLimits.SingleLine
                        )
                        IconButton(
                            onClick = {
                                val input = editSessionInputState.text.toString()
                                if (input.isNotBlank()) {
                                    scope.launch(Dispatchers.IO) {
                                        try {
                                            api.editSession(uid, absoluteIdx.toUInt(), input)
                                            editingSessionIdx = null
                                            refreshTaskMeta()
                                            triggerBackgroundSync(context, api)
                                        } catch (e: Exception) {
                                            if (e !is CancellationException) {
                                                showToast(context, context.getString(R.string.error_general, e.message ?: ""), Toast.LENGTH_SHORT)
                                            }
                                        }
                                    }
                                }
                            }
                        ) { NfIcon(NfIcons.CHECK, 16.sp, MaterialTheme.colorScheme.primary, contentDescription = stringResource(R.string.ok)) }
                        IconButton(onClick = { editingSessionIdx = null }) {
                            NfIcon(NfIcons.CROSS, 16.sp, MaterialTheme.colorScheme.error, contentDescription = stringResource(R.string.cancel))
                        }
                    }
                } else {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth().padding(vertical = 2.dp)
                    ) {
                        val startDt = Instant.ofEpochMilli(session.startMs)
                            .atZone(ZoneId.systemDefault())
                        val endDt = Instant.ofEpochMilli(session.endMs)
                            .atZone(ZoneId.systemDefault())
                        val durMins = (session.endMs - session.startMs) / 60000

                        val dateStr = startDt.format(sessionDateFormatter)
                        val timeRange = "${startDt.format(sessionTimeFormatter)}-${endDt.format(sessionTimeFormatter)}"

                        Text(
                            "$dateStr $timeRange",
                            fontSize = 12.sp,
                            color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.8f)
                        )
                        Spacer(Modifier.width(6.dp))
                        Text(
                            "(${formatDurationHuman(durMins)})",
                            fontSize = 12.sp,
                            color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.5f),
                            modifier = Modifier.padding(end = 8.dp)
                        )

                        IconButton(
                            onClick = {
                                val sDt = Instant.ofEpochMilli(session.startMs).atZone(ZoneId.systemDefault())
                                val eDt = Instant.ofEpochMilli(session.endMs).atZone(ZoneId.systemDefault())
                                editSessionInputState.setTextAndPlaceCursorAtEnd("${sDt.format(sessionDateFormatter)} ${sDt.format(sessionTimeFormatter)}-${eDt.format(sessionTimeFormatter)}")
                                editingSessionIdx = absoluteIdx
                            },
                            modifier = Modifier.size(24.dp)
                        ) {
                            NfIcon(NfIcons.EDIT, 12.sp, MaterialTheme.colorScheme.secondary, contentDescription = stringResource(R.string.edit))
                        }

                        IconButton(
                            onClick = {
                                scope.launch(Dispatchers.IO) {
                                    try {
                                        api.deleteSession(uid, absoluteIdx.toUInt())
                                        refreshTaskMeta()
                                        triggerBackgroundSync(context, api)
                                    } catch (e: Exception) {
                                        if (e is CancellationException) throw e
                                        showToast(
                                            context,
                                            context.getString(R.string.error_deleting_session, e.message ?: ""),
                                            Toast.LENGTH_SHORT
                                        )
                                    }
                                }
                            },
                            modifier = Modifier.size(24.dp)
                        ) {
                            NfIcon(NfIcons.CROSS, 12.sp, MaterialTheme.colorScheme.error, contentDescription = stringResource(R.string.delete))
                        }
                    }
                }
            }

            if (task!!.sessions.size > 3) {
                TextButton(
                    onClick = { showAllSessions = !showAllSessions },
                    contentPadding = PaddingValues(0.dp),
                    modifier = Modifier.height(24.dp)
                ) {
                    val count = task!!.sessions.size - 3
                    val toggleText = if (showAllSessions) {
                        stringResource(R.string.show_less)
                    } else {
                        resolvePluralMap(
                            stringResource(R.string.show_older_sessions, count),
                            count
                        )
                    }
                    Text(
                        toggleText,
                        fontSize = 12.sp,
                        color = MaterialTheme.colorScheme.secondary
                    )
                }
            }
            HorizontalDivider(Modifier.padding(vertical = 8.dp))
            } // Ends the !task!!.isJournal check

            var incomingRelated by remember { mutableStateOf<List<MobileRelatedTask>>(emptyList()) }

            LaunchedEffect(task) {
                incomingRelated = if (task != null) {
                    withContext(Dispatchers.IO) {
                        api.getTasksRelatedTo(task!!.uid)
                    }
                } else {
                    emptyList()
                }
            }
            if (incomingRelated.isNotEmpty()) {
                Text(
                    stringResource(R.string.related_from_label),
                    color = MaterialTheme.colorScheme.secondary,
                    fontWeight = FontWeight.Bold,
                    fontSize = 14.sp
                )

                incomingRelated.forEach { relatedTask ->
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.padding(vertical = 2.dp)
                    ) {
                        // DELETE BUTTON
                        IconButton(
                            onClick = {
                                val currentUid = task?.uid ?: return@IconButton
                                scope.launch(Dispatchers.IO) {
                                    try {
                                        api.dispatch(AppIntent.RemoveRelatedTo(relatedTask.uid, currentUid))
                                        refreshTaskMeta()
                                        triggerBackgroundSync(context, api)
                                    } catch (e: Exception) {
                                        if (e is CancellationException) throw e
                                        showToast(
                                            context,
                                            context.getString(R.string.error_general, e.message ?: ""),
                                            Toast.LENGTH_SHORT
                                        )
                                    }
                                }
                            },
                            modifier = Modifier.size(24.dp)
                        ) {
                            NfIcon(NfIcons.CROSS, 12.sp, MaterialTheme.colorScheme.error, contentDescription = stringResource(R.string.remove_relation))
                        }

                        Spacer(Modifier.width(8.dp))

                        // NAVIGATION AREA
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier
                                .clickable { onNavigate(relatedTask.uid) }
                                .padding(4.dp)
                        ) {
                            NfIcon(
                                getRandomRelatedIcon(task!!.uid, relatedTask.uid),
                                12.sp,
                                Color.Gray
                            )
                            Spacer(Modifier.width(4.dp))
                            DynamicTaskName(api, relatedTask.summary, relatedTask.uid)
                        }
                    }
                }
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
            }

            CursorContextBanner(api, description, uid, onNavigate = onNavigate)

            OutlinedTextField(
                state = description,
                inputTransformation = InputTransformation.listAutoIndent(api).then(description.undoPushTransform { snap ->
                    descUndoStack = (descUndoStack + snap).takeLast(50)
                    descRedoStack = emptyList()
                    lastEdited = "desc"
                }),
                label = { Text(stringResource(R.string.description_label)) },
                modifier = Modifier.fillMaxWidth().heightIn(min = 150.dp),
                textStyle = TextStyle(textAlign = TextAlign.Start),
                outputTransformation = remember(isDark) { MarkdownTransformation(isDark, api).asOutputTransformation() },
                // No imeAction here: an explicit one would replace the newline
                // key with a checkmark on this multi-line field. Saving without
                // leaving the screen is handled by the top bar button.
            )

            if (task!!.createdDateIso != null || task!!.lastModifiedDateIso != null) {
                val dateStrs = mutableListOf<String>()
                if (task!!.createdDateIso != null) {
                    val createdStr = task!!.createdDateDisplay.ifEmpty { formatIsoToLocal(task!!.createdDateIso!!) }
                    dateStrs.add("${stringResource(R.string.created_label)}: $createdStr")
                }
                if (task!!.lastModifiedDateIso != null && task!!.lastModifiedDateIso != task!!.createdDateIso) {
                    val modifiedStr = task!!.lastModifiedDateDisplay.ifEmpty { formatIsoToLocal(task!!.lastModifiedDateIso!!) }
                    dateStrs.add("${stringResource(R.string.last_modified_label)}: $modifiedStr")
                }
                if (dateStrs.isNotEmpty()) {
                    Text(
                        text = dateStrs.joinToString("  |  "),
                        fontSize = 12.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(top = 16.dp)
                    )
                }
            }

            Spacer(Modifier.height(24.dp))
        }
    }
}

@Composable
fun DynamicTaskName(api: CfaitMobile, defaultName: String, uid: String) {
    var displayName by remember(uid, defaultName) { mutableStateOf(defaultName) }

    LaunchedEffect(uid, defaultName) {
        try {
            val t = withContext(Dispatchers.IO) { api.getTaskByUid(uid) }
            if (t != null && t.isDone) {
                val dateStr = if (t.completedDateDisplay.isNotEmpty()) t.completedDateDisplay else t.completedDateIso?.let { formatIsoToLocal(it) }
                displayName = if (dateStr != null) "${t.summary} (✓ $dateStr)" else "${t.summary} (✓)"
            } else if (t != null) {
                displayName = t.summary
            }
        } catch (e: Exception) {
            // Ignore, keep default
        }
    }

    val annotatedText = remember(displayName) {
        parseInlineMarkdown(displayName, Color.Unspecified, false)
    }
    Text(annotatedText, fontSize = 14.sp)
}

/// Quotes a value the same way the parser's `quote_value` does, so place names
/// with spaces or special characters survive tokenization.
private fun quoteValue(s: String): String =
    if (s.contains(' ') || s.contains('"') || s.contains('\\') || s.contains('#') || s.isEmpty()) {
        "\"" + s.replace("\\", "\\\\").replace("\"", "\\\"") + "\""
    } else {
        s
    }

private val locationReminderRadii = listOf("100m", "300m", "500m", "1000m")

/// One `rem:` token in the smart input, with its UTF-16 span (from the Rust
/// tokenizer, so multi-word forms like `rem:2026-09-05 09:30` or
/// `rem:in 2h 20m` are covered whole).
private data class ReminderToken(val text: String, val start: Int, val end: Int)

private fun findReminderTokens(api: CfaitMobile, input: String): List<ReminderToken> =
    api.parseSmartString(input, false)
        .filter { it.kind == MobileSyntaxType.REMINDER }
        .map { ReminderToken(input.substring(it.start, it.end), it.start, it.end) }

/// Bottom sheet behind the reminder (bell) button. Offers both location-based
/// reminders (`rem:@@place[:leave][:Nm]`, the main use-case, shown first) and
/// time-based ones (`rem:YYYY-MM-DD[ HH:mm]`, `rem:1h`); the built token is
/// inserted into the smart input by the caller.
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ReminderSheet(
    api: CfaitMobile,
    getReminders: () -> List<ReminderToken>,
    onRemove: (Int, Int) -> Unit,
    onDismiss: () -> Unit,
    onAdd: (String, Boolean, String) -> Unit,
) {
    var selectedTab by remember { mutableStateOf(0) }
    val reminders = getReminders()

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .padding(horizontal = 24.dp)
                .padding(bottom = 32.dp)
                .verticalScroll(rememberScrollState())
        ) {
            Text(
                stringResource(R.string.reminder_picker_title),
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.Bold
            )
            if (reminders.isNotEmpty()) {
                Spacer(Modifier.height(16.dp))
                Text(stringResource(R.string.reminder_current), fontWeight = FontWeight.Bold, fontSize = 14.sp)
                Spacer(Modifier.height(4.dp))
                reminders.forEach { r ->
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Text(r.text, modifier = Modifier.weight(1f), fontSize = 14.sp)
                        IconButton(onClick = { onRemove(r.start, r.end) }) {
                            NfIcon(NfIcons.CROSS, 18.sp, contentDescription = stringResource(R.string.remove_reminder))
                        }
                    }
                }
            }
            Spacer(Modifier.height(16.dp))
            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                SegmentedButton(
                    selected = selectedTab == 0,
                    onClick = { selectedTab = 0 },
                    shape = SegmentedButtonDefaults.itemShape(0, 2)
                ) { Text(stringResource(R.string.reminder_tab_place)) }
                SegmentedButton(
                    selected = selectedTab == 1,
                    onClick = { selectedTab = 1 },
                    shape = SegmentedButtonDefaults.itemShape(1, 2)
                ) { Text(stringResource(R.string.reminder_tab_time)) }
            }
            Spacer(Modifier.height(16.dp))
            if (selectedTab == 0) {
                LocationReminderTab(api = api, onAdd = { token -> onAdd(token, true, token) })
            } else {
                TimeReminderTab(api = api, onAdd = { token, label -> onAdd(token, false, label) })
            }
        }
    }
}

/// Time-based reminder tab: quick duration chips plus a custom duration field
/// (bare `rem:1h` — before the task's due/start date, or from now when it has
/// none), and an absolute date picker with an optional time (without a time
/// the reminder fires at the configured `default_reminder_time`).
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun TimeReminderTab(
    api: CfaitMobile,
    onAdd: (String, String) -> Unit,
) {
    val defaultTime = remember {
        val parts = api.getConfig().`defaultReminderTime`.split(":")
        (parts.getOrNull(0)?.toIntOrNull() ?: 9) to (parts.getOrNull(1)?.toIntOrNull() ?: 0)
    }
    val defaultLocalTime = LocalTime.of(defaultTime.first, defaultTime.second)
    // Start at today's default reminder time, or tomorrow's if that has
    // already passed, so the Add button is never born disabled.
    val initialDateTime = remember {
        var d = LocalDate.now()
        if (!d.atTime(defaultLocalTime).isAfter(LocalDateTime.now())) d = d.plusDays(1)
        d to defaultLocalTime
    }
    val datePickerState = rememberDatePickerState(
        initialSelectedDateMillis = initialDateTime.first
            .atStartOfDay(ZoneId.systemDefault())
            .toInstant()
            .toEpochMilli()
    )
    val timePickerState = rememberTimePickerState(
        initialHour = initialDateTime.second.hour,
        initialMinute = initialDateTime.second.minute,
    )
    var showDatePicker by remember { mutableStateOf(false) }
    var showTimePicker by remember { mutableStateOf(false) }
    var withTime by remember { mutableStateOf(true) }
    var customDuration by remember { mutableStateOf("") }

    // Bare durations: they anchor to the due/start date when the task has
    // one and count from now otherwise (unlike `rem:in 1h`, always from now).
    val quickReminders = listOf(
        stringResource(R.string.reminder_quick_15_min) to "rem:15m",
        stringResource(R.string.reminder_quick_1_hour) to "rem:1h",
        stringResource(R.string.reminder_quick_1_day) to "rem:1d",
    )

    Text(stringResource(R.string.reminder_quick_label), fontWeight = FontWeight.Bold, fontSize = 14.sp)
    Spacer(Modifier.height(4.dp))
    Row(modifier = Modifier.horizontalScroll(rememberScrollState())) {
        quickReminders.forEachIndexed { i, (label, token) ->
            if (i > 0) Spacer(Modifier.width(8.dp))
            FilterChip(selected = false, onClick = { onAdd(token, label) }, label = { Text(label) })
        }
    }
    Spacer(Modifier.height(4.dp))
    Text(
        stringResource(R.string.reminder_quick_hint),
        style = MaterialTheme.typography.bodySmall,
        color = Color.Gray
    )
    Spacer(Modifier.height(16.dp))

    val customMinutes = remember(customDuration) {
        customDuration.trim().takeIf { it.isNotEmpty() }
            ?.let { api.parseReminderDurationMinutes(it) }
    }
    val customDurationInvalid = customDuration.isNotBlank() && customMinutes == null
    Row(verticalAlignment = Alignment.CenterVertically) {
        OutlinedTextField(
            value = customDuration,
            onValueChange = { customDuration = it },
            label = { Text(stringResource(R.string.reminder_custom_duration_label)) },
            placeholder = { Text(stringResource(R.string.reminder_custom_duration_hint)) },
            singleLine = true,
            isError = customDurationInvalid,
            supportingText = {
                if (customDurationInvalid) {
                    Text(stringResource(R.string.reminder_duration_invalid))
                }
            },
            modifier = Modifier.weight(1f)
        )
        Spacer(Modifier.width(8.dp))
        Button(
            enabled = customDuration.isNotBlank() && !customDurationInvalid,
            onClick = {
                val text = customDuration.trim()
                onAdd("rem:$text", text)
                customDuration = ""
            }
        ) {
            Text(stringResource(R.string.reminder_add))
        }
    }
    Spacer(Modifier.height(16.dp))

    Text(stringResource(R.string.reminder_absolute_label), fontWeight = FontWeight.Bold, fontSize = 14.sp)
    Spacer(Modifier.height(4.dp))
    Row(verticalAlignment = Alignment.CenterVertically) {
        Checkbox(checked = withTime, onCheckedChange = { withTime = it })
        Text(stringResource(R.string.reminder_time_set_time))
    }
    Spacer(Modifier.height(4.dp))

    val selectedDate = datePickerState.selectedDateMillis?.let {
        Instant.ofEpochMilli(it).atZone(ZoneId.systemDefault()).toLocalDate()
    } ?: LocalDate.now()
    val selectedTime = LocalTime.of(timePickerState.hour, timePickerState.minute)
    // Without a time the reminder fires at the default reminder time.
    val targetTime = if (withTime) selectedTime else defaultLocalTime
    val selectedDateTime = selectedDate.atTime(targetTime)
    val isFuture = selectedDateTime
        .atZone(ZoneId.systemDefault())
        .toInstant()
        .toEpochMilli() > System.currentTimeMillis()

    Row(modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.weight(1f)) {
            Text(stringResource(R.string.reminder_time_date), fontWeight = FontWeight.Bold, fontSize = 14.sp)
            Spacer(Modifier.height(4.dp))
            OutlinedButton(
                onClick = { showDatePicker = true },
                modifier = Modifier.fillMaxWidth()
            ) {
                Text(selectedDate.format(DateTimeFormatter.ofLocalizedDate(FormatStyle.MEDIUM)))
            }
        }
        if (withTime) {
            Spacer(Modifier.width(8.dp))
            Column(modifier = Modifier.weight(1f)) {
                Text(stringResource(R.string.reminder_time_time), fontWeight = FontWeight.Bold, fontSize = 14.sp)
                Spacer(Modifier.height(4.dp))
                OutlinedButton(
                    onClick = { showTimePicker = true },
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text(selectedTime.format(DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT)))
                }
            }
        }
    }
    if (!withTime) {
        Spacer(Modifier.height(4.dp))
        Text(
            stringResource(
                R.string.reminder_time_default_hint,
                defaultLocalTime.format(DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT))
            ),
            style = MaterialTheme.typography.bodySmall,
            color = Color.Gray
        )
    }
    if (!isFuture) {
        Spacer(Modifier.height(4.dp))
        Text(
            stringResource(R.string.reminder_time_in_past),
            style = MaterialTheme.typography.bodySmall,
            color = Color.Gray
        )
    }

    if (showDatePicker) {
        DatePickerDialog(
            onDismissRequest = { showDatePicker = false },
            confirmButton = {
                TextButton(onClick = { showDatePicker = false }) { Text(stringResource(R.string.ok)) }
            },
            dismissButton = {
                TextButton(onClick = { showDatePicker = false }) { Text(stringResource(R.string.cancel)) }
            }
        ) {
            DatePicker(state = datePickerState)
        }
    }
    if (showTimePicker) {
        TimePickerDialog(
            onDismissRequest = { showTimePicker = false },
            title = { Text(stringResource(R.string.reminder_time_time)) },
            confirmButton = {
                TextButton(onClick = { showTimePicker = false }) { Text(stringResource(R.string.ok)) }
            },
            dismissButton = {
                TextButton(onClick = { showTimePicker = false }) { Text(stringResource(R.string.cancel)) }
            }
        ) {
            TimePicker(state = timePickerState)
        }
    }

    Spacer(Modifier.height(24.dp))
    Button(
        enabled = isFuture,
        onClick = {
            val date = selectedDate.format(DateTimeFormatter.ISO_LOCAL_DATE)
            val token = if (withTime) {
                "rem:$date ${selectedTime.format(DateTimeFormatter.ofPattern("HH:mm"))}"
            } else {
                "rem:$date"
            }
            val label = selectedDateTime.format(
                DateTimeFormatter.ofLocalizedDateTime(FormatStyle.MEDIUM, FormatStyle.SHORT)
            )
            onAdd(token, label)
        },
        modifier = Modifier.fillMaxWidth()
    ) {
        Text(stringResource(R.string.reminder_add))
    }
}

/// Location-based reminder tab: builds a `rem:@@place[:leave][:Nm]` token from
/// a picked place, trigger event and radius, without requiring the user to
/// know the syntax. Only places with resolvable coordinates are listed (from
/// the `geo:` values of the location aliases) — a reminder on a place without
/// coordinates could never fire.
@Composable
private fun LocationReminderTab(
    api: CfaitMobile,
    onAdd: (String) -> Unit,
) {
    val coords = remember { api.getLocationCoords() }
    val places = remember(coords) {
        coords.keys.map { it.trim('"') }.filter { it.isNotEmpty() }.distinct().sorted()
    }

    var selectedPlace by remember { mutableStateOf<String?>(null) }
    var customName by remember { mutableStateOf("") }
    var onLeave by remember { mutableStateOf(false) }
    var presetRadius by remember { mutableStateOf<String?>(null) }
    var customRadius by remember { mutableStateOf("") }

    val place = customName.trim().ifEmpty { selectedPlace.orEmpty() }
    // A typed place name without coordinates would produce a reminder that
    // never fires; warn instead of failing silently.
    val customPlaceNoCoords = customName.isNotBlank() && customName.trim() !in places

    val customRadiusM = remember(customRadius) {
        customRadius.trim().takeIf { it.isNotEmpty() }
            ?.let { api.parseLocationReminderRadiusM(it) }
    }
    val customRadiusInvalid = customRadius.isNotBlank() && customRadiusM == null
    val radiusMod = when {
        customRadiusM != null -> "${customRadiusM}m"
        customRadius.isNotBlank() -> null
        else -> presetRadius
    }

    Text(stringResource(R.string.location_reminder_place), fontWeight = FontWeight.Bold, fontSize = 14.sp)
    Spacer(Modifier.height(4.dp))
    if (places.isEmpty()) {
        Text(
            stringResource(R.string.location_reminder_no_places),
            style = MaterialTheme.typography.bodySmall,
            color = Color.Gray
        )
    } else {
        LazyColumn(modifier = Modifier.heightIn(max = 180.dp)) {
            items(places) { p ->
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { selectedPlace = p }
                        .padding(vertical = 8.dp)
                ) {
                    RadioButton(selected = selectedPlace == p, onClick = { selectedPlace = p })
                    Spacer(Modifier.width(8.dp))
                    Text("@@$p", modifier = Modifier.weight(1f))
                }
            }
        }
    }
    OutlinedTextField(
        value = customName,
        onValueChange = { customName = it },
        label = { Text(stringResource(R.string.location_reminder_custom_place_hint)) },
        singleLine = true,
        supportingText = {
            if (customPlaceNoCoords) {
                Text(stringResource(R.string.location_reminder_custom_no_coords))
            }
        },
        modifier = Modifier.fillMaxWidth()
    )
    Spacer(Modifier.height(16.dp))

    Text(stringResource(R.string.location_reminder_when), fontWeight = FontWeight.Bold, fontSize = 14.sp)
    Row(verticalAlignment = Alignment.CenterVertically) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            RadioButton(selected = !onLeave, onClick = { onLeave = false })
            Text(stringResource(R.string.location_reminder_on_arrive))
        }
        Spacer(Modifier.width(16.dp))
        Row(verticalAlignment = Alignment.CenterVertically) {
            RadioButton(selected = onLeave, onClick = { onLeave = true })
            Text(stringResource(R.string.location_reminder_on_leave))
        }
    }
    Spacer(Modifier.height(16.dp))

    Text(stringResource(R.string.location_reminder_radius), fontWeight = FontWeight.Bold, fontSize = 14.sp)
    Spacer(Modifier.height(4.dp))
    Row(modifier = Modifier.horizontalScroll(rememberScrollState())) {
        FilterChip(
            selected = customRadius.isBlank() && presetRadius == null,
            onClick = { presetRadius = null; customRadius = "" },
            label = { Text(stringResource(R.string.location_reminder_radius_default)) }
        )
        locationReminderRadii.forEach { r ->
            Spacer(Modifier.width(8.dp))
            FilterChip(
                selected = customRadius.isBlank() && presetRadius == r,
                onClick = { presetRadius = r; customRadius = "" },
                label = { Text(r) }
            )
        }
    }
    Spacer(Modifier.height(8.dp))
    OutlinedTextField(
        value = customRadius,
        onValueChange = {
            customRadius = it
            if (it.isNotBlank()) presetRadius = null
        },
        label = { Text(stringResource(R.string.location_reminder_radius_custom_label)) },
        placeholder = { Text(stringResource(R.string.location_reminder_radius_custom_hint)) },
        singleLine = true,
        isError = customRadiusInvalid,
        supportingText = {
            if (customRadiusInvalid) {
                Text(stringResource(R.string.location_reminder_radius_invalid))
            }
        },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
        modifier = Modifier.fillMaxWidth()
    )
    Spacer(Modifier.height(24.dp))

    Button(
        enabled = place.isNotEmpty() && !customRadiusInvalid,
        onClick = {
            val token = buildString {
                append("rem:@@")
                append(quoteValue(place))
                if (onLeave) append(":leave")
                radiusMod?.let { append(":$it") }
            }
            onAdd(token)
        },
        modifier = Modifier.fillMaxWidth()
    ) {
        Text(stringResource(R.string.reminder_add))
    }
}
