// SPDX-License-Identifier: GPL-3.0-or-later
// Screen for selecting which calendar to import ICS file into.
package com.trougnouf.cfait.ui

import android.widget.Toast
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.text.input.then
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.material3.MaterialTheme
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.ime
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import com.trougnouf.cfait.core.AppIntent
import com.trougnouf.cfait.core.CfaitMobile
import com.trougnouf.cfait.core.MobileCalendar
import com.trougnouf.cfait.core.MobileRelatedTask
import com.trougnouf.cfait.core.MobileViewData
import com.trougnouf.cfait.R
import com.trougnouf.cfait.ui.CursorContextBanner
import com.trougnouf.cfait.ui.formatDurationHuman
import com.trougnouf.cfait.ui.MarkdownTransformation
import com.trougnouf.cfait.ui.NfIcon
import com.trougnouf.cfait.ui.NfIcons
import com.trougnouf.cfait.ui.triggerBackgroundSync
import com.trougnouf.cfait.util.showToast
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale

@Composable
fun IcsImportScreen(
    api: CfaitMobile,
    icsContent: String,
    calendars: List<MobileCalendar>,
    onImportComplete: (String) -> Unit,
    onCancel: () -> Unit
) {
    var selectedCalendar by remember { mutableStateOf<String?>(null) }
    var taskCount by remember { mutableStateOf<Int?>(null) }
    var errorMessage by remember { mutableStateOf<String?>(null) }
    val context = LocalContext.current

    // Parse ICS content to count tasks
    LaunchedEffect(icsContent) {
        try {
            // Count VTODO and VJOURNAL entries off the main thread
            val count = withContext(Dispatchers.IO) {
                countOccurrences(icsContent, "BEGIN:VTODO") + countOccurrences(icsContent, "BEGIN:VJOURNAL")
            }
            taskCount = count
        } catch (e: Exception) {
            errorMessage = context.getString(R.string.import_failed_to_parse, e.message ?: "")
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(16.dp)
            .padding(bottom = 48.dp), // Extra padding to avoid navigation bar
        verticalArrangement = Arrangement.spacedBy(16.dp)
    ) {
        // Header
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Text(
                stringResource(R.string.import_action),
                fontSize = 24.sp,
                fontWeight = FontWeight.Bold
            )
        }

        // Info card
        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(
                containerColor = MaterialTheme.colorScheme.primaryContainer
            )
        ) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    NfIcon(NfIcons.IMPORT, 20.sp, MaterialTheme.colorScheme.onPrimaryContainer)
                    Text(
                        stringResource(R.string.ics_file_detected),
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onPrimaryContainer
                    )
                }
                val currentTaskCount = taskCount
                if (currentTaskCount != null) {
                    Text(
                        resolvePluralMap(
                            stringResource(R.string.found_tasks_to_import, currentTaskCount),
                            currentTaskCount
                        ),
                        color = MaterialTheme.colorScheme.onPrimaryContainer
                    )
                }
                if (errorMessage != null) {
                    Text(
                        errorMessage!!,
                        color = MaterialTheme.colorScheme.error
                    )
                }
            }
        }

        // Calendar selection
        Text(
            stringResource(R.string.select_target_collection),
            fontSize = 16.sp,
            fontWeight = FontWeight.SemiBold
        )

        // Calendar list
        Card(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f)
        ) {
            LazyColumn(
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                items(calendars.filter { !it.isDisabled }) { calendar ->
                    CalendarSelectionItem(
                        calendar = calendar,
                        isSelected = selectedCalendar == calendar.href,
                        onClick = { selectedCalendar = calendar.href }
                    )
                }
            }
        }

        // Action buttons
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            OutlinedButton(
                onClick = onCancel,
                modifier = Modifier.weight(1f)
            ) {
                Text(stringResource(R.string.cancel))
            }
            Button(
                onClick = {
                    selectedCalendar?.let { href ->
                        onImportComplete(href)
                    }
                },
                modifier = Modifier.weight(1f),
                enabled = selectedCalendar != null && (taskCount ?: 0) > 0
            ) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    NfIcon(NfIcons.IMPORT, 16.sp, MaterialTheme.colorScheme.onPrimary)
                    Text(stringResource(R.string.import_action))
                }
            }
        }
    }
}

@Composable
fun CalendarSelectionItem(
    calendar: MobileCalendar,
    isSelected: Boolean,
    onClick: () -> Unit
) {
    Card(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick),
        colors = CardDefaults.cardColors(
            containerColor = if (isSelected) {
                MaterialTheme.colorScheme.secondaryContainer
            } else {
                MaterialTheme.colorScheme.surface
            }
        ),
        border = if (isSelected) {
            BorderStroke(
                2.dp,
                MaterialTheme.colorScheme.secondary
            )
        } else null
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            RadioButton(
                selected = isSelected,
                onClick = onClick
            )
            Column(
                modifier = Modifier.weight(1f)
            ) {
                Text(
                    text = calendar.name,
                    fontWeight = FontWeight.Medium,
                    fontSize = 16.sp
                )
                Text(
                    text = if (calendar.isLocal) stringResource(R.string.local_collection) else calendar.href,
                    fontSize = 12.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun JournalMainView(
    api: CfaitMobile,
    href: String,
    calendars: List<MobileCalendar>,
    onCollectionSelect: (String) -> Unit,
    viewData: MobileViewData?,
    journalDateStr: String,
    journalWikiUid: String?,
    journalWikiTitle: String,
    focusTitleToken: Int = 0,
    onDateChange: (String) -> Unit,
    onOpenWikiPage: (String, String) -> Unit,
    onCloseWikiPage: () -> Unit,
    onTaskClick: (String) -> Unit,
    onDataChanged: () -> Unit,
    onToggleCollapse: ((String) -> Unit)? = null
) {
    val text = remember { TextFieldState() }
    var initialText by remember { mutableStateOf("") }
    val titleInputState = remember(journalWikiTitle) { TextFieldState(journalWikiTitle) }
    val titleFocusRequester = remember { FocusRequester() }
    var initialTitle by remember { mutableStateOf("") }
    var uid by remember { mutableStateOf<String?>(null) }
    var isLoading by remember { mutableStateOf(true) }
    var isSaving by remember { mutableStateOf(false) }

    var undoStack by remember { mutableStateOf(listOf<FieldSnapshot>()) }
    var redoStack by remember { mutableStateOf(listOf<FieldSnapshot>()) }
    var showMoveDialog by remember { mutableStateOf(false) }
    val pageParentUid = remember(viewData, journalWikiUid) {
        viewData?.journalPages?.find { it.uid == journalWikiUid }?.parentUid
    }

    val scope = rememberCoroutineScope()
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val context = LocalContext.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val isImeVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    var isMaximized by remember { mutableStateOf(false) }
    val hideExtras = isMaximized || isImeVisible
    
    val enabledCalendarCount = remember(calendars) {
        calendars.count { !it.isDisabled && it.href != "local://trash" && it.href != "local://recovery" }
    }

    LaunchedEffect(href, journalDateStr, journalWikiUid) {
        isLoading = true
        withContext(Dispatchers.IO) {
            val targetUid = if (journalWikiUid != null) {
                journalWikiUid
            } else {
                api.getDailyNoteUid(journalDateStr, href)
            }

            val content = if (targetUid != null) {
                api.getTaskTreeMarkdown(targetUid)
            } else {
                ""
            }
            val snap = FieldSnapshot(content, TextRange(0))
            withContext(Dispatchers.Main) {
                uid = targetUid
                text.restore(snap)
                initialText = content
                initialTitle = journalWikiTitle
                titleInputState.setTextAndPlaceCursorAtEnd(journalWikiTitle)
                undoStack = listOf(snap)
                redoStack = emptyList()
                isLoading = false
            }
        }
    }

    // A new page was just created: put the cursor in the title field so the
    // user can start typing immediately (also raises the keyboard).
    LaunchedEffect(focusTitleToken) {
        if (focusTitleToken > 0) {
            // A tiny delay ensures the title TextField is fully laid out in the
            // Compose tree (it is composed only once journalWikiUid is set).
            delay(50)
            try {
                titleFocusRequester.requestFocus()
                keyboardController?.show()
            } catch (_: Exception) {
            }
        }
    }

    suspend fun flushSave() {
        if (isSaving) return
        if (text.text.toString() == initialText && titleInputState.text.toString() == initialTitle) return
        isSaving = true
        var saved = false
        try {
            withContext(Dispatchers.IO) {
                val savedText = text.text.toString()
                val savedTitle = titleInputState.text.toString()
                val targetUid = if (uid != null) uid!! else {
                    if (journalWikiUid != null) {
                        api.createWikiPage(savedTitle, href, null)
                    } else {
                        api.getOrCreateDailyNote(journalDateStr, href)
                    }
                }

                if (journalWikiUid != null) {
                    val t = api.getTaskByUid(targetUid)
                    if (t != null && t.summary != savedTitle) {
                        api.updateTaskSmart(targetUid, "is:page $savedTitle")
                    }
                }

                api.syncTaskTreeFromMarkdown(targetUid, savedText)
                saved = true
                withContext(Dispatchers.Main) {
                    uid = targetUid
                    initialText = savedText
                    initialTitle = savedTitle
                    onDataChanged()
                }
            }
        } catch (e: Exception) {
            // Ignore
        } finally {
            isSaving = false
            // A keystroke can land between the IO read and the Main write above; resave so it is not lost.
            if (saved && (text.text.toString() != initialText || titleInputState.text.toString() != initialTitle)) {
                scope.launch { flushSave() }
            }
        }
    }

    val saveContent = {
        scope.launch { flushSave() }
    }

    LaunchedEffect(text.text.toString(), titleInputState.text.toString()) {
        if (isLoading || isSaving) return@LaunchedEffect
        if (text.text.toString() == initialText && titleInputState.text.toString() == initialTitle) return@LaunchedEffect
        delay(1000)
        saveContent()
    }

    if (showMoveDialog) {
        val targetUid = uid ?: journalWikiUid
        if (targetUid != null) {
            val targetCals = remember(calendars) {
                calendars.filter { !it.isDisabled && it.href != "local://trash" && it.href != "local://recovery" }
            }
            AlertDialog(
                onDismissRequest = { showMoveDialog = false },
                title = { Text(stringResource(R.string.move_task_title)) },
                text = {
                    Column {
                        LazyColumn(modifier = Modifier.weight(1f, fill = false)) {
                            items(targetCals) { cal ->
                                TextButton(onClick = {
                                    scope.launch {
                                        try {
                                            api.dispatch(AppIntent.MoveTaskTree(targetUid, cal.href))
                                            showMoveDialog = false
                                            onDataChanged()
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
                    }
                },
                confirmButton = {
                    TextButton(onClick = {
                        showMoveDialog = false
                    }) { Text(stringResource(R.string.cancel)) }
                },
            )
        }
    }

    Column(Modifier.fillMaxSize().imePadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            if (journalWikiUid != null) {
                Box(modifier = Modifier.padding(horizontal = 8.dp)) {
                    NfIcon(NfIcons.JOURNAL, 20.sp, MaterialTheme.colorScheme.primary)
                }
                OutlinedTextField(
                    state = titleInputState,
                    modifier = Modifier.weight(1f).focusRequester(titleFocusRequester),
                    lineLimits = TextFieldLineLimits.SingleLine,
                    colors = TextFieldDefaults.colors(
                        focusedContainerColor = Color.Transparent,
                        unfocusedContainerColor = Color.Transparent,
                        focusedIndicatorColor = Color.Transparent,
                        unfocusedIndicatorColor = Color.Transparent
                    ),
                    textStyle = TextStyle(fontWeight = FontWeight.Bold, fontSize = 18.sp)
                )
            } else {
                IconButton(onClick = {
                    val sdf = SimpleDateFormat("yyyy-MM-dd", Locale.US)
                    val c = Calendar.getInstance()
                    c.time = sdf.parse(journalDateStr) ?: Date()
                    c.add(Calendar.DAY_OF_MONTH, -1)
                    onDateChange(sdf.format(c.time))
                }, modifier = Modifier.size(40.dp)) { NfIcon(NfIcons.ARROW_LEFT, 20.sp, contentDescription = stringResource(R.string.previous_day)) }

                Text(
                    journalDateStr, 
                    fontWeight = FontWeight.Bold, 
                    fontSize = 18.sp, 
                    modifier = Modifier.padding(horizontal = 4.dp)
                )

                IconButton(onClick = {
                    val sdf = SimpleDateFormat("yyyy-MM-dd", Locale.US)
                    val c = Calendar.getInstance()
                    c.time = sdf.parse(journalDateStr) ?: Date()
                    c.add(Calendar.DAY_OF_MONTH, 1)
                    onDateChange(sdf.format(c.time))
                }, modifier = Modifier.size(40.dp)) { NfIcon(NfIcons.ARROW_RIGHT, 20.sp, contentDescription = stringResource(R.string.next_day)) }
            }

            Box(
                modifier = Modifier.weight(1f, fill = false),
                contentAlignment = Alignment.CenterEnd
            ) {
                Row(
                    modifier = Modifier.horizontalScroll(rememberScrollState()),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    if (journalWikiUid != null) {
                        IconButton(onClick = {
                            scope.launch(Dispatchers.IO) {
                                try {
                                    api.dispatch(AppIntent.DeleteTaskTree(journalWikiUid))
                                    withContext(Dispatchers.Main) {
                                        onDataChanged()
                                        onCloseWikiPage()
                                    }
                                } catch (e: Exception) {}
                            }
                        }, modifier = Modifier.size(40.dp)) {
                            NfIcon(NfIcons.DELETE, 20.sp, MaterialTheme.colorScheme.error, contentDescription = stringResource(R.string.delete))
                        }
                        IconButton(onClick = {
                            scope.launch {
                                flushSave()
                                val newUid = withContext(Dispatchers.IO) {
                                    api.createWikiPage("", href, journalWikiUid)
                                }
                                onOpenWikiPage(newUid, "")
                                // Refresh so the new subpage appears in the sidebar list.
                                onDataChanged()
                            }
                        }, modifier = Modifier.size(40.dp)) {
                            NfIcon(NfIcons.CHILD, 20.sp, contentDescription = stringResource(R.string.create_subpage))
                        }
                        if (pageParentUid != null) {
                            IconButton(onClick = {
                                scope.launch {
                                    flushSave()
                                    withContext(Dispatchers.IO) {
                                        try { api.setParent(journalWikiUid, null) } catch (e: Exception) {}
                                    }
                                    onDataChanged()
                                    triggerBackgroundSync(context, api)
                                }
                            }, modifier = Modifier.size(40.dp)) {
                                NfIcon(NfIcons.ELEVATOR_UP, 20.sp, contentDescription = stringResource(R.string.remove_parent))
                            }
                        }
                        if (enabledCalendarCount > 1) {
                            IconButton(onClick = { showMoveDialog = true }, modifier = Modifier.size(40.dp)) {
                                NfIcon(NfIcons.MOVE, 20.sp, contentDescription = stringResource(R.string.move_task_title))
                            }
                        }
                    } else {
                        IconButton(onClick = {
                            scope.launch {
                                flushSave()
                                val parentUid = uid ?: withContext(Dispatchers.IO) {
                                    api.getOrCreateDailyNote(journalDateStr, href)
                                }
                                val newUid = withContext(Dispatchers.IO) {
                                    api.createWikiPage("", href, parentUid)
                                }
                                onOpenWikiPage(newUid, "")
                                // Refresh so the new subpage appears in the sidebar list.
                                onDataChanged()
                            }
                        }, modifier = Modifier.size(40.dp)) {
                            NfIcon(NfIcons.CHILD, 20.sp, contentDescription = stringResource(R.string.create_subpage))
                        }

                        if (uid != null) {
                            IconButton(onClick = {
                                scope.launch(Dispatchers.IO) {
                                    try {
                                        api.dispatch(AppIntent.DeleteTaskTree(uid!!))
                                        withContext(Dispatchers.Main) {
                                            onDataChanged()
                                            text.clearText()
                                            initialText = ""
                                            uid = null
                                        }
                                    } catch (e: Exception) {}
                                }
                            }, modifier = Modifier.size(40.dp)) {
                                NfIcon(NfIcons.DELETE, 20.sp, MaterialTheme.colorScheme.error, contentDescription = stringResource(R.string.delete))
                            }
                            if (enabledCalendarCount > 1) {
                                IconButton(onClick = { showMoveDialog = true }, modifier = Modifier.size(40.dp)) {
                                    NfIcon(NfIcons.MOVE, 20.sp, contentDescription = stringResource(R.string.move_task_title))
                                }
                            }
                        }
                    }

                    IconButton(onClick = { isMaximized = !isMaximized }, modifier = Modifier.size(40.dp)) {
                        NfIcon(
                            NfIcons.FOCUS_FIELD,
                            20.sp,
                            if (isMaximized) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                            contentDescription = stringResource(if (isMaximized) R.string.unmaximize else R.string.maximize)
                        )
                    }

                    if (isSaving || isLoading) {
                        Box(Modifier.size(40.dp), contentAlignment = Alignment.Center) {
                            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                        }
                    } else if (text.text.toString() != initialText || titleInputState.text.toString() != initialTitle) {
                        IconButton(onClick = { saveContent() }, modifier = Modifier.size(40.dp)) {
                            NfIcon(NfIcons.SAVE_AS, 20.sp, MaterialTheme.colorScheme.primary, contentDescription = stringResource(R.string.save))
                        }
                    } else {
                        IconButton(onClick = {  }, modifier = Modifier.size(40.dp)) {
                            NfIcon(NfIcons.CHECK, 20.sp, MaterialTheme.colorScheme.primary.copy(alpha = 0.5f), contentDescription = stringResource(R.string.save))
                        }
                    }
                }
            }
        }

        if (journalWikiUid == null && !hideExtras) {
            val activeCals = calendars.filter { cal ->
                cal.isVisible && !cal.isDisabled &&
                cal.href != "local://trash" &&
                cal.href != "local://recovery"
            }
            var calHasEntry by remember { mutableStateOf(mapOf<String, Boolean>()) }

            LaunchedEffect(journalDateStr, activeCals) {
                withContext(Dispatchers.IO) {
                    val map = mutableMapOf<String, Boolean>()
                    for (c in activeCals) {
                        if (api.getDailyNoteUid(journalDateStr, c.href) != null) {
                            map[c.href] = true
                        }
                    }
                    withContext(Dispatchers.Main) {
                        calHasEntry = map
                    }
                }
            }

            val sortedCals = activeCals.sortedByDescending { calHasEntry[it.href] == true }

            LazyRow(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                items(sortedCals, key = { it.href }) { cal ->
                    val isSelected = cal.href == href
                    val hasEntry = calHasEntry[cal.href] == true
                    val marker = if (hasEntry) " 📝" else ""
                    val calColorStr = cal.color
                    val calColor = if (calColorStr != null) {
                        parseHexColor(calColorStr)
                    } else {
                        MaterialTheme.colorScheme.primary
                    }

                    FilterChip(
                        selected = isSelected,
                        onClick = { onCollectionSelect(cal.href) },
                        label = { Text(cal.name + marker, fontSize = 13.sp) },
                        colors = FilterChipDefaults.filterChipColors(
                            selectedContainerColor = calColor.copy(alpha = 0.2f),
                            selectedLabelColor = calColor,
                            selectedLeadingIconColor = calColor
                        ),
                        border = FilterChipDefaults.filterChipBorder(
                            enabled = true,
                            selected = isSelected,
                            borderColor = calColor.copy(alpha = 0.5f),
                            selectedBorderColor = calColor
                        )
                    )
                }
            }
        }

        HorizontalDivider()

        if (isLoading) {
            Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                CircularProgressIndicator()
            }
        } else {
            OutlinedTextField(
                state = text,
                modifier = Modifier.weight(1f).fillMaxWidth().padding(8.dp),
                placeholder = { Text(stringResource(R.string.notes_placeholder)) },
                inputTransformation = InputTransformation.listAutoIndent(api)
                    .then(text.undoPushTransform { snap ->
                        undoStack = (undoStack + snap).takeLast(50)
                        redoStack = emptyList()
                    }),
                outputTransformation = remember(isDark) { MarkdownTransformation(isDark, api).asOutputTransformation() },
                textStyle = TextStyle(fontSize = 15.sp),
                colors = TextFieldDefaults.colors(
                    focusedContainerColor = Color.Transparent,
                    unfocusedContainerColor = Color.Transparent,
                    focusedIndicatorColor = Color.Transparent,
                    unfocusedIndicatorColor = Color.Transparent
                )
            )
            CursorContextBanner(api, text, uid, onNavigate = onTaskClick)
        }

        if (journalWikiUid == null && viewData != null && !hideExtras) {
            val ctxData = viewData.journalContext
            if (ctxData.totalTrackedMins > 0u || ctxData.dueTasks.isNotEmpty() || ctxData.startedTasks.isNotEmpty() || ctxData.ongoingTasks.isNotEmpty() || ctxData.completedTasks.isNotEmpty()) {
                HorizontalDivider()
                LazyColumn(Modifier.fillMaxWidth().heightIn(max = 200.dp).padding(8.dp)) {
                    item {
                        Text(stringResource(R.string.journal_activity), fontWeight = FontWeight.Bold, modifier = Modifier.padding(bottom = 4.dp))
                    }
                    if (ctxData.totalTrackedMins > 0u) {
                        item {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                NfIcon(NfIcons.TIMER_SETTINGS, 12.sp, Color(0xFF4CAF50))
                                Spacer(Modifier.width(4.dp))
                                Text(stringResource(R.string.journal_time_tracked) + ": " + formatDurationHuman(ctxData.totalTrackedMins.toLong()), fontSize = 13.sp, color = Color(0xFF4CAF50))
                            }
                        }
                    }

                    val renderList = @Composable { titleRes: Int, icon: String, iconColor: Color, items: List<MobileRelatedTask> ->
                        if (items.isNotEmpty()) {
                            Column(Modifier.padding(top = 4.dp)) {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    NfIcon(icon, 10.sp, iconColor)
                                    Spacer(Modifier.width(4.dp))
                                    Text(stringResource(titleRes) + ":", fontSize = 12.sp, color = Color.Gray)
                                }
                                val styledText = buildAnnotatedString {
                                    items.forEachIndexed { index, task ->
                                        withLink(LinkAnnotation.Clickable(tag = "task", linkInteractionListener = { onTaskClick(task.uid) })) {
                                            pushStyle(SpanStyle(color = Color(0xFF2196F3)))
                                            append(task.summary)
                                            pop()
                                        }
                                        if (index < items.size - 1) {
                                            withStyle(SpanStyle(color = Color.Gray)) {
                                                append(", ")
                                            }
                                        }
                                    }
                                }
                                Text(styledText, style = TextStyle(fontSize = 13.sp))
                            }
                        }
                    }

                    item { renderList(R.string.journal_started_today, NfIcons.PLAY, Color(0xFF4CAF50), ctxData.startedTasks) }
                    
                    val workedOn = (ctxData.ongoingTasks + ctxData.sessionTasks).distinctBy { it.uid }
                    item { renderList(R.string.journal_worked_on_today, NfIcons.TIMER_SETTINGS, Color(0xFF4CAF50), workedOn) }
                    
                    item { renderList(R.string.journal_completed_today, NfIcons.CHECK, Color(0xFF4CAF50), ctxData.completedTasks) }
                    item { renderList(R.string.journal_due_today, NfIcons.CALENDAR, Color(0xFFFFA000), ctxData.dueTasks) }
                }
            }
        }
    }
}

private fun countOccurrences(haystack: String, needle: String): Int {
    var count = 0
    var index = haystack.indexOf(needle)
    while (index != -1) {
        count++
        index = haystack.indexOf(needle, index + needle.length)
    }
    return count
}
