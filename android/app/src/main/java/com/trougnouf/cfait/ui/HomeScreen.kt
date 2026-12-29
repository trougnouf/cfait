// SPDX-License-Identifier: GPL-3.0-or-later
package com.trougnouf.cfait.ui

import android.Manifest
import android.content.ClipData
import android.content.pm.PackageManager
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.material3.*
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.snapshots.SnapshotStateMap
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.ime
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.trougnouf.cfait.R
import com.trougnouf.cfait.core.*
import com.trougnouf.cfait.ui.StableTaskSummary
import com.trougnouf.cfait.widget.updateAllTodayNoteWidgets
import androidx.core.content.ContextCompat
import com.trougnouf.cfait.util.showToast
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import android.content.Intent
import androidx.core.content.FileProvider
import androidx.compose.ui.text.TextStyle
import kotlin.math.abs
import java.io.File
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import java.util.concurrent.atomic.AtomicInteger

data class TabInfo(
    val id: String,
    val name: String,
    val hrefs: Set<String>,
    val color: Color?,
    val isWriteTarget: String?
)

// Uids to show on a tab: the tab's own tasks plus the ancestor chain of any
// task that belongs to the tab (parents may live in other collections and are
// returned by the backend as dimmed search context), plus the virtual
// expand/collapse rows whose payload task is visible.
private fun tabVisibleUids(tasks: List<StableTaskSummary>, tab: TabInfo): Set<String> {
    val uidToParent = HashMap<String, String?>()
    val inTab = HashSet<String>()
    for (task in tasks) {
        val uid = task.task.uid
        if (uid.startsWith("virtual-")) continue
        uidToParent[uid] = task.task.parentUid
        if (tab.hrefs.contains(task.task.calendarHref)) inTab.add(uid)
    }
    val visible = HashSet(inTab)
    val queue = ArrayDeque<String>(inTab)
    while (queue.isNotEmpty()) {
        val uid = queue.removeFirst()
        val parentUid = uidToParent[uid] ?: continue
        if (visible.add(parentUid)) queue.add(parentUid)
    }
    for (task in tasks) {
        val uid = task.task.uid
        val payload = when {
            uid.startsWith("virtual-expand-") -> uid.removePrefix("virtual-expand-")
            uid.startsWith("virtual-collapse-") -> uid.removePrefix("virtual-collapse-")
            else -> null
        } ?: continue
        if (payload.isEmpty()) {
            if (inTab.isNotEmpty()) visible.add(uid)
        } else if (visible.contains(payload)) {
            visible.add(uid)
        }
    }
    return visible
}

data class JournalCalendarData(
    val parsedDate: Date,
    val currentDay: Int,
    val startOffset: Int,
    val daysInMonth: Int,
    val weekStartIndex: Int,
    val todayDay: Int,
    val monthStr: String
)

@Composable
fun ColoredOverflowDots() {
    Row(verticalAlignment = Alignment.Bottom) {
        Text(".", color = Color(0xFFFF4444), fontSize = 13.sp)
        Text(".", color = Color(0xFF66BB6A), fontSize = 13.sp)
        Text(".", color = Color(0xFF42A5F5), fontSize = 13.sp)
    }
}

fun parseIcon(s: String): String {
    val trimmed = s.trim()
    if (trimmed.length == 1) return trimmed
    try {
        val hex = trimmed.removePrefix("0x").removePrefix("U+")
        val code = hex.toInt(16)
        return String(Character.toChars(code))
    } catch (e: Exception) {
        return String(Character.toChars(0xf0fa9)) // nf-md-clock_check
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun HomeScreen(
    api: CfaitMobile,
    calendars: List<MobileCalendar>,
    viewData: MobileViewData?,
    aliases: Map<String, List<String>>,
    onUpdateViewData: (MobileViewData, Map<String, List<String>>) -> Unit,
    defaultCalHref: String?,
    defaultPriority: Int,
    isLoading: Boolean,
    hasUnsynced: Boolean,
    autoScrollUid: String? = null,
    focusNewTask: Boolean = false,
    quickAddCalHref: String? = null,
    journalTodayHref: String? = null,
    presetSearch: Pair<String, String?>? = null,
    refreshTick: Long,
    showQuickFilter: Boolean,
    quickFilterTerm: String,
    quickFilterIcon: String,
    tabPosition: String,
    actionBarPosition: String = "top",
    tabAutoHide: Boolean = true,
    listStates: SnapshotStateMap<String, LazyListState>,
    goals: Map<String, MobileGoal>,
    showCalendarsTab: Boolean,
    showTagsTab: Boolean,
    showLocationsTab: Boolean,
    showGoalsTab: Boolean,
    showJournalTab: Boolean,
    firstDayOfWeek: MobileFirstDayOfWeek,
    defaultDurationGoalMins: Int,
    sessionsCountAsCompletions: Boolean,
    onGlobalRefresh: () -> Unit,
    onSettings: () -> Unit,
    strikethroughCompleted: Boolean,
    showInlineDescriptions: Boolean,
    dimFutureTasks: Boolean,
    onTaskClick: (String) -> Unit,
    onDataChanged: () -> Unit,
    onMigrateLocal: (String, String) -> Unit,
    onAutoScrollComplete: () -> Unit = {},
    onNewTaskFocusComplete: () -> Unit = {},
    onJournalTodayComplete: () -> Unit = {},
    onPresetSearchComplete: () -> Unit = {},
) {
    val tasks = remember(viewData?.tasks) { 
        viewData?.tasks?.map { StableTaskSummary(it) } ?: emptyList() 
    }
    val tags = viewData?.tags ?: emptyList()
    val locations = viewData?.locations ?: emptyList()
    val viewGoals = viewData?.goals ?: emptyList()
    val sortedGoals = remember(viewGoals) { viewGoals.sortedBy { it.key } }
    val focusedTaskUid = viewData?.focusedTaskUid
    val drawerState = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val hapticFeedback = LocalHapticFeedback.current
    val isImeVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0

    // --- State Declarations ---
    var sidebarTab by rememberSaveable { mutableIntStateOf(0) }
    var journalDateStr by rememberSaveable { mutableStateOf(SimpleDateFormat("yyyy-MM-dd", Locale.US).format(Date())) }
    var journalWikiUid by rememberSaveable { mutableStateOf<String?>(null) }
    var journalWikiTitle by rememberSaveable { mutableStateOf("") }
    // Bumped whenever a brand-new wiki page is opened so the journal view can
    // focus the title field and let the user start typing immediately.
    var newPageFocusToken by remember { mutableIntStateOf(0) }
    var isManualSyncing by remember { mutableStateOf(false) }
    var activeOpCount by remember { mutableIntStateOf(0) }
    var journalSelectedHref by rememberSaveable { mutableStateOf<String?>(null) }
    var lastSyncFailed by remember { mutableStateOf(false) }
    var localHasUnsynced by remember { mutableStateOf(hasUnsynced) }
    var syncErrorDetail by remember { mutableStateOf<MobileSyncError?>(null) }
    var showSyncErrorDialog by remember { mutableStateOf(false) }
    var isPullRefreshing by remember { mutableStateOf(false) }
    val goalIcon = rememberSaveable { NfIcons.GOAL_ICONS.random() }
    var showDeleteAllDialog by rememberSaveable { mutableStateOf(false) }

    val enabledCals = remember(calendars) {
        val filtered = calendars.filter { !it.isDisabled }
        filtered.filter { !it.isLocal } + filtered.filter { it.isLocal }
    }
    // The "All" tab (and "show all") never includes the Trash collection unless
    // Trash is the default calendar — matches toggleAllCalendars and the GUI/CLI.
    // Trash stays in enabledCals so it remains listed and can be opened directly.
    val excludeTrash = defaultCalHref != "local://trash"
    val allHrefs = remember(enabledCals, excludeTrash) {
        enabledCals.map { it.href }.filter { !excludeTrash || it != "local://trash" }.toSet()
    }
    val backendVisibleHrefs = remember(enabledCals, excludeTrash) {
        enabledCals.filter { it.isVisible && (!excludeTrash || it.href != "local://trash") }.map { it.href }.toSet()
    }

    var customHrefs by rememberSaveable { mutableStateOf<Set<String>>(emptySet()) }
    var customWriteTarget by rememberSaveable { mutableStateOf<String?>(null) }
    var localDefaultCalHref by remember(defaultCalHref) { mutableStateOf(defaultCalHref) }

    var pendingTabId by remember { mutableStateOf<String?>(null) }

    var hasInitializedCustom by rememberSaveable { mutableStateOf(false) }
    var hasInitWriteTarget by rememberSaveable { mutableStateOf(false) }

    // Initialize the custom write target from the backend config on startup,
    // so it isn't null and properly restores when swiping back from isolated tabs.
    LaunchedEffect(defaultCalHref) {
        if (!hasInitWriteTarget && defaultCalHref != null) {
            customWriteTarget = defaultCalHref
            hasInitWriteTarget = true
        }
    }

    // Trigger on allHrefs and ensure we cover ALL visibility states.
    LaunchedEffect(backendVisibleHrefs, allHrefs) {
        if (!hasInitializedCustom && allHrefs.isNotEmpty()) {
            if (backendVisibleHrefs.size == allHrefs.size) {
                pendingTabId = "ALL"
            } else if (backendVisibleHrefs.size > 1) {
                customHrefs = backendVisibleHrefs
                pendingTabId = "CUSTOM"
            } else if (backendVisibleHrefs.size == 1) {
                pendingTabId = backendVisibleHrefs.first()
            }
            hasInitializedCustom = true
        }
    }

    // Stable tabs list: All -> Custom -> Rest
    val tabs = remember(enabledCals.map { it.href }, customHrefs, customWriteTarget, allHrefs) {
        val list = mutableListOf<TabInfo>()
        // Apply the global customWriteTarget to the "All" tab as well so it restores properly.
        list.add(TabInfo("ALL", "All", allHrefs, null, customWriteTarget))
        if (customHrefs.isNotEmpty() && customHrefs.size < allHrefs.size) {
            list.add(TabInfo("CUSTOM", "Custom", customHrefs, null, customWriteTarget))
        }
        enabledCals.forEach { cal ->
            list.add(TabInfo(cal.href, cal.name, setOf(cal.href), cal.color?.let { parseHexColor(it) }, cal.href))
        }
        list
    }

    val initialPage = remember(tabs, localDefaultCalHref) {
        val idx = tabs.indexOfFirst { it.id == localDefaultCalHref }
        if (idx >= 0) idx else if (customHrefs.isNotEmpty()) tabs.indexOfFirst { it.id == "CUSTOM" } else 0
    }

    val pagerState = rememberPagerState(initialPage = initialPage, pageCount = { tabs.size })

    var isTabsTemporarilyVisible by remember { mutableStateOf(false) }
    LaunchedEffect(pagerState.isScrollInProgress) {
        if (pagerState.isScrollInProgress) {
            isTabsTemporarilyVisible = true
        } else {
            delay(2500)
            isTabsTemporarilyVisible = false
        }
    }

    val showTabs = enabledCals.size > 1 && (!tabAutoHide || isTabsTemporarilyVisible) && !isImeVisible

    // Local cache for instant swiping: Accumulate over time
    var taskCache by remember { mutableStateOf<Map<String, List<StableTaskSummary>>>(emptyMap()) }
    LaunchedEffect(tasks) {
        val newCache = taskCache.toMutableMap()
        val groupedTasks = tasks.groupBy { it.task.calendarHref }

        // Update populated calendars
        groupedTasks.forEach { (href, hrefTasks) ->
            newCache[href] = hrefTasks
        }

        // Find calendars that were active in the current tab but have 0 tasks now
        val currentTab = tabs.getOrNull(pagerState.currentPage)
        currentTab?.hrefs?.forEach { href ->
            if (!groupedTasks.containsKey(href)) {
                newCache[href] = emptyList() // Clear ghosts
            }
        }
        taskCache = newCache
    }

    var filterTags by rememberSaveable { mutableStateOf<Set<String>>(emptySet()) }
    var filterLocations by rememberSaveable { mutableStateOf<Set<String>>(emptySet()) }
    var matchAllCategories by rememberSaveable { mutableStateOf(true) }
    var expandedGroups by remember { mutableStateOf<Set<String>>(emptySet()) }
    var expandedTags by remember { mutableStateOf<Set<String>>(emptySet()) }
    var expandedLocations by remember { mutableStateOf<Set<String>>(emptySet()) }
    var hasInitializedExpansions by rememberSaveable { mutableStateOf(false) }

    val snackbarHostState = remember { SnackbarHostState() }
    var showUndoSnackbar by remember { mutableStateOf(true) }
    var celebrateCompletions by remember { mutableStateOf(false) }
    // Incremented on each celebrated completion; drives ConfettiOverlay.
    var confettiTrigger by remember { mutableStateOf(0) }

    // Load config-driven UI state in a single pass. getConfig() touches the OS
    // keyring, so keep it off the per-refresh getViewTasks path.
    LaunchedEffect(Unit) {
        try {
            val cfg = withContext(Dispatchers.IO) { api.getConfig() }
            if (!hasInitializedExpansions) {
                expandedTags = cfg.expandedTags.toSet()
                expandedLocations = cfg.expandedLocations.toSet()
                expandedGroups = cfg.expandedDoneGroups.toSet()
                hasInitializedExpansions = true
            }
            showUndoSnackbar = cfg.showUndoSnackbar
            celebrateCompletions = cfg.celebrateCompletions
        } catch (e: Exception) {
            // Ignore
        }
    }

    // Tag aliases only change when the user edits settings, which bumps
    // refreshTick. Cache them so every task refresh doesn't re-read the keyring.
    var tagAliases by remember { mutableStateOf<Map<String, List<String>>>(emptyMap()) }
    LaunchedEffect(refreshTick) {
        try {
            tagAliases = withContext(Dispatchers.IO) { api.getConfig() }.tagAliases
        } catch (e: Exception) {
            // Ignore
        }
    }

    // Location coordinates are stored in the location aliases, so they follow
    // the same refreshTick cadence as tagAliases.
    var locationCoords by remember { mutableStateOf<Map<String, MobileLatLon>>(emptyMap()) }
    LaunchedEffect(refreshTick) {
        try {
            locationCoords = withContext(Dispatchers.IO) { api.getLocationCoords() }
        } catch (e: Exception) {
            // Ignore
        }
    }

    val searchQueryState = rememberSaveable(saver = TextFieldState.Saver) { TextFieldState() }
    val searchQuery = searchQueryState.text.toString()
    var isSearchActive by rememberSaveable { mutableStateOf(false) }
    val searchFocusRequester = remember { FocusRequester() }
    val newTaskFocusRequester = remember { FocusRequester() }

    LaunchedEffect(focusNewTask) {
        if (focusNewTask) {
            // Switch back to the tasks tab in case we were on the journal tab.
            if (sidebarTab == 4) sidebarTab = 0
            isSearchActive = false
            searchQueryState.clearText()
            if (!quickAddCalHref.isNullOrEmpty()) {
                customWriteTarget = quickAddCalHref
                localDefaultCalHref = quickAddCalHref
            }
            try {
                delay(50)
                newTaskFocusRequester.requestFocus()
                keyboardController?.show()
            } catch (_: Exception) {
            }
            onNewTaskFocusComplete()
        }
    }

    // journalTodayHref and presetSearch handlers are defined after updateTaskList()

    var taskToMove by remember { mutableStateOf<StableTaskSummary?>(null) }
    var childLockActive by rememberSaveable { mutableStateOf(false) }
    var yankLockActive by rememberSaveable { mutableStateOf(false) }

    var highlightedUid by remember { mutableStateOf(autoScrollUid) }
    var scrollTrigger by remember { mutableLongStateOf(0L) }

    var highlightTerms by remember { mutableStateOf<List<String>>(emptyList()) }
    LaunchedEffect(searchQuery) {
        try {
            highlightTerms = withContext(Dispatchers.IO) { api.extractHighlightTerms(searchQuery) }
        } catch (e: Exception) {
            highlightTerms = emptyList()
        }
    }
    val highlightRegex = remember(highlightTerms) {
        if (highlightTerms.isNotEmpty()) {
            Regex("(?i)(${highlightTerms.joinToString("|")})")
        } else {
            null
        }
    }
    val highlightColor = if (isDark) Color(0xFFFFFF00) else Color(0xFFFF5500)

    val newTaskText = rememberSaveable(saver = TextFieldState.Saver) { TextFieldState() }
    val newDescriptionText = rememberSaveable(saver = TextFieldState.Saver) { TextFieldState() }
    var isCreateExpanded by rememberSaveable { mutableStateOf(false) }
    var showExportSourceDialog by remember { mutableStateOf(false) }
    var showExportDestDialog by remember { mutableStateOf(false) }
    var sessionTaskUid by remember { mutableStateOf<String?>(null) }
    val sessionInputState = remember { TextFieldState() }
    var exportSourceHref by remember { mutableStateOf<String?>(null) }

    var yankedUid by rememberSaveable { mutableStateOf<String?>(null) }
    val yankedTask = remember(tasks, yankedUid) { tasks.find { it.task.uid == yankedUid } }
    var creatingChildUid by rememberSaveable { mutableStateOf<String?>(null) }
    val creatingChildTask = remember(tasks, creatingChildUid) { tasks.find { it.task.uid == creatingChildUid } }

    val activeListState = remember(pagerState.currentPage, tabs) {
        val key = tabs.getOrNull(pagerState.currentPage)?.id ?: "ALL_TASKS"
        listStates.getOrPut(key) { LazyListState() }
    }

    var showScrollToTop by remember { mutableStateOf(false) }
    var lastScrollPosition by remember { mutableIntStateOf(0) }
    var isProgrammaticScroll by remember { mutableStateOf(false) }
    val scrollToTopIcon = remember { getRandomScrollToTopIcon() }

    val randomIcons = remember {
        listOf(
            NfIcons.DICE_D20, NfIcons.DICE_D6, NfIcons.DICE_MULTIPLE,
            NfIcons.AUTO_FIX, NfIcons.CRYSTAL_BALL, NfIcons.ATOM, NfIcons.CAT,
            NfIcons.CAT_MD, NfIcons.UNICORN, NfIcons.UNICORN_VARIANT, NfIcons.RAINBOW,
            NfIcons.FRUIT_CHERRIES, NfIcons.FRUIT_PINEAPPLE, NfIcons.FRUIT_PEAR, NfIcons.DOG,
            NfIcons.PHOENIX, NfIcons.LINUX, NfIcons.TORTOISE, NfIcons.FACE_SMILE_WINK,
            NfIcons.ROBOT_LOVE_OUTLINE, NfIcons.BOW_ARROW, NfIcons.BULLSEYE_ARROW, NfIcons.COINS,
            NfIcons.COW, NfIcons.DOLPHIN, NfIcons.KIWI_BIRD, NfIcons.DUCK,
            NfIcons.FAE_TREE, NfIcons.FA_TREE, NfIcons.MD_TREE, NfIcons.PLANT,
            NfIcons.WIZARD_HAT, NfIcons.STAR_SHOOTING_OUTLINE, NfIcons.WEATHER_STARS, NfIcons.KOALA,
            NfIcons.SPIDER_THREAD, NfIcons.SQUIRREL, NfIcons.MUSHROOM_OUTLINE, NfIcons.FLOWER,
            NfIcons.BEE_FLOWER, NfIcons.LINUX_FREEBSD, NfIcons.BUG, NfIcons.WEATHER_SUNNY,
            NfIcons.FROG, NfIcons.BINOCULARS, NfIcons.ORANGE, NfIcons.SNOWMAN,
            NfIcons.GNU, NfIcons.RUST, NfIcons.R_BOX, NfIcons.PEPPER_HOT, NfIcons.SIGN_POST
        )
    }
    var currentRandomIcon by remember { mutableStateOf(randomIcons.random()) }

    val locationTabIcon = rememberSaveable {
        val icons = listOf(
            NfIcons.LOCATION, NfIcons.EARTH_ASIA, NfIcons.EARTH_AMERICAS,
            NfIcons.EARTH_AFRICA, NfIcons.EARTH_GENERIC, NfIcons.PLANET,
            NfIcons.GALAXY, NfIcons.ISLAND, NfIcons.COMPASS,
            NfIcons.MOUNTAINS, NfIcons.GLOBE, NfIcons.GLOBEMODEL,
        )
        icons.random()
    }

    val enabledCalendarCount = remember(calendars) { calendars.count { !it.isDisabled } }
    val calColorMap = remember(calendars) {
        calendars.associate { it.href to (it.color?.let { hex -> parseHexColor(hex) } ?: Color.Gray) }
    }

    var hasSetDefaultTab by rememberSaveable { mutableStateOf(false) }

    val onSurfaceColor = MaterialTheme.colorScheme.onSurface
    val activeColor by derivedStateOf {
        val pageOffset = pagerState.currentPageOffsetFraction
        val currentIndex = pagerState.currentPage
        val targetIndex = if (pageOffset < 0) currentIndex - 1 else currentIndex + 1
        val safeTarget = targetIndex.coerceIn(0, tabs.lastIndex)

        val c1 = tabs.getOrNull(currentIndex)?.color ?: onSurfaceColor
        val c2 = tabs.getOrNull(safeTarget)?.color ?: onSurfaceColor
        lerp(c1, c2, abs(pageOffset))
    }

    // --- Functions ---
    // Monotonic generation counter so a slow, stale getViewTasks response can
    // never overwrite a newer one (the source of the intermittent blank list).
    val updateTaskGen = remember { AtomicInteger(0) }
    fun updateTaskList() {
        val gen = updateTaskGen.incrementAndGet()
        // The first poll of the UniFFI future runs the whole Rust body
        // synchronously, so keep it off the main thread.
        scope.launch(Dispatchers.IO) {
            try {
                val options = MobileFilterOptions(
                    filterTags = filterTags.toList(),
                    filterLocations = filterLocations.toList(),
                    searchQuery = searchQuery,
                    expandedGroups = expandedGroups.toList(),
                    matchAllCategories = matchAllCategories,
                    expandedTags = expandedTags.toList(),
                    expandedLocations = expandedLocations.toList(),
                    offset = 0u,
                    limit = 10000u,
                    respectTreeCollapse = false
                )
                val newViewData = api.getViewTasks(options)
                // Only apply the result if no newer fetch has started since.
                if (gen == updateTaskGen.get()) {
                    onUpdateViewData(newViewData, tagAliases)
                }
            } catch (e: Exception) {
                if (e is CancellationException) throw e
            }
        }
    }

    fun checkSyncStatus() {
        scope.launch(Dispatchers.IO) {
            try {
                localHasUnsynced = api.hasUnsyncedChanges()
                // The persisted queue-head error survives process restarts, so it
                // can be shown even when the failure happened in a background worker.
                syncErrorDetail = if (localHasUnsynced) api.lastSyncError() else null
            } catch (e: Exception) {
                if (e is CancellationException) throw e
            }
        }
    }

    fun selectJournalDate(newDate: String) {
        journalDateStr = newDate
        // Try to find the journal page for this date
        journalWikiUid = viewData?.journalPages?.firstOrNull { it.title == newDate }?.uid
        scope.launch(Dispatchers.IO) {
            activeOpCount++
            try {
                api.setJournalDate(newDate)
                updateTaskList()
            } finally {
                checkSyncStatus()
                activeOpCount--
            }
        }
    }

    val onToggleCollapse: (String) -> Unit = { tag ->
        expandedTags = if (expandedTags.contains(tag)) expandedTags - tag else expandedTags + tag
        scope.launch(Dispatchers.IO) {
            api.dispatch(AppIntent.ToggleTagCollapse(tag))
            updateTaskList()
        }
    }

    fun jumpToRandomTask() {
        if (tasks.isEmpty()) return
        currentRandomIcon = randomIcons.random()
        scope.launch {
            val currentTab = tabs.getOrNull(pagerState.currentPage) ?: return@launch
            val validTasks = tasks.filter {
                it.task.calendarHref in currentTab.hrefs && !it.task.isDone && !it.task.isBlocked && !it.task.isFutureStart
            }
            if (validTasks.isEmpty()) return@launch

            val totalWeight = validTasks.sumOf {
                val p = if (it.task.priority.toInt() == 0) defaultPriority else it.task.priority.toInt()
                (10 - p).coerceIn(1, 9)
            }
            var rnd = (0 until totalWeight).random()
            var targetTask = validTasks.last()
            for (t in validTasks) {
                val p = if (t.task.priority.toInt() == 0) defaultPriority else t.task.priority.toInt()
                val w = (10 - p).coerceIn(1, 9)
                if (rnd < w) {
                    targetTask = t
                    break
                }
                rnd -= w
            }
            highlightedUid = targetTask.task.uid
            scrollTrigger++
        }
    }

    LaunchedEffect(journalTodayHref) {
        if (journalTodayHref != null) {
            val today = SimpleDateFormat("yyyy-MM-dd", Locale.US).format(Date())
            sidebarTab = 4
            journalDateStr = today
            journalWikiUid = null
            journalWikiTitle = ""
            if (journalTodayHref.isNotEmpty()) {
                journalSelectedHref = journalTodayHref
            }
            // A deep link navigates to the journal; make sure the drawer is out of the way.
            scope.launch { drawerState.close() }
            scope.launch(Dispatchers.IO) {
                activeOpCount++
                try {
                    api.setJournalDate(today)
                    updateTaskList()
                } finally {
                    checkSyncStatus()
                    activeOpCount--
                }
            }
            onJournalTodayComplete()
        }
    }

    LaunchedEffect(presetSearch) {
        if (presetSearch != null) {
            val (query, calHref) = presetSearch
            if (!calHref.isNullOrEmpty()) {
                customWriteTarget = calHref
                localDefaultCalHref = calHref
            }
            searchQueryState.setTextAndPlaceCursorAtEnd(query)
            isSearchActive = true
            updateTaskList()
            onPresetSearchComplete()
        }
    }

    fun toggleTask(task: MobileTaskSummary) {
        // Only celebrate actual completions, not undoing a done task.
        if (celebrateCompletions && !task.isDone) {
            confettiTrigger++
            hapticFeedback.performHapticFeedback(HapticFeedbackType.Confirm)
        } else {
            hapticFeedback.performHapticFeedback(HapticFeedbackType.LongPress)
        }
        scope.launch {
            activeOpCount++
            try {
                val actionDesc = withContext(Dispatchers.IO) { api.dispatch(AppIntent.ToggleTask(task.uid)) }
                updateTaskList()
                checkSyncStatus()
                onDataChanged()
                lastSyncFailed = false
                triggerBackgroundSync(context, api)

                if (showUndoSnackbar) {
                    val result = snackbarHostState.showSnackbar(
                        message = actionDesc,
                        actionLabel = context.getString(R.string.undo),
                        duration = SnackbarDuration.Short
                    )
                    if (result == SnackbarResult.ActionPerformed) {
                        val desc = withContext(Dispatchers.IO) { api.undo() }
                        updateTaskList()
                        checkSyncStatus()
                        onDataChanged()
                        if (desc != null) {
                            showToast(context, context.getString(R.string.task_action_undone, desc), Toast.LENGTH_SHORT)
                        }
                    }
                }
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                lastSyncFailed = true
            } finally {
                checkSyncStatus()
                activeOpCount--
            }
        }
    }

    val handleRefresh = {
        scope.launch(Dispatchers.IO) {
            isManualSyncing = true
            try {
                api.sync()
                lastSyncFailed = false
                onDataChanged()
                updateTaskList()
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                lastSyncFailed = true
                showToast(context, context.getString(R.string.sync_error, e.message ?: ""), Toast.LENGTH_SHORT)
                // Mirror into the Rust log so the failure also lands in cfait.log
                try {
                    api.logMessage("ERROR", "CfaitManualSync", "Sync failed: ${e.message ?: e.javaClass.simpleName}")
                } catch (_: Exception) {
                }
                api.loadFromCache()
                updateTaskList()
            } finally {
                checkSyncStatus()
                isManualSyncing = false
            }
        }
    }

    fun addTask(txt: String, desc: String) {
        val text = txt.trim()
        val isAliasDef = text.contains(":=")

        if (text.startsWith(":") && !text.contains(" ")) {
            when (text.lowercase()) {
                ":undo" -> {
                    scope.launch(Dispatchers.IO) {
                        activeOpCount++
                        try {
                            val desc = api.undo()
                            updateTaskList()
                            checkSyncStatus()
                            triggerBackgroundSync(context, api)
                            if (desc != null) {
                                showToast(context, context.getString(R.string.task_action_undone, desc), Toast.LENGTH_SHORT)
                            }
                        } finally {
                            activeOpCount--
                        }
                    }
                    newTaskText.clearText()
                    return
                }
                ":redo" -> {
                    scope.launch(Dispatchers.IO) {
                        activeOpCount++
                        try {
                            val desc = api.redo()
                            updateTaskList()
                            checkSyncStatus()
                            triggerBackgroundSync(context, api)
                            if (desc != null) {
                                showToast(context, context.getString(R.string.task_action_redone, desc), Toast.LENGTH_SHORT)
                            }
                        } finally {
                            activeOpCount--
                        }
                    }
                    newTaskText.clearText()
                    return
                }
                ":empty-trash" -> {
                    scope.launch(Dispatchers.IO) {
                        activeOpCount++
                        try {
                            api.emptyTrash()
                            updateTaskList()
                            checkSyncStatus()
                            triggerBackgroundSync(context, api)
                        } finally {
                            activeOpCount--
                        }
                    }
                    newTaskText.clearText()
                    return
                }
                ":delete-all" -> {
                    showDeleteAllDialog = true
                    newTaskText.clearText()
                    return
                }
                else -> {
                    // Keep the text so the user can fix the typo.
                    showToast(context, context.getString(R.string.error_unknown_command, text), Toast.LENGTH_SHORT)
                    return
                }
            }
        }

        if (text.startsWith("#") && !text.contains(" ") && !isAliasDef) {
            val tag = text.removePrefix("#")
            scope.launch(Dispatchers.IO) {
                filterTags = api.resolveSelectionAliases(tag, false).toSet()
                sidebarTab = 1
                newTaskText.clearText()
                updateTaskList()
            }
        } else if ((text.startsWith("@@") || text.startsWith("loc:")) && !text.contains(" ") && !isAliasDef) {
            val loc = if (text.startsWith("@@")) text.removePrefix("@@") else text.removePrefix("loc:")
            scope.launch(Dispatchers.IO) {
                filterLocations = api.resolveSelectionAliases(loc.replace("\"", ""), true).toSet()
                sidebarTab = 2
                newTaskText.clearText()
                updateTaskList()
            }
        } else {
            val currentChildUid = creatingChildUid

            // Task creation does synchronous FFI writes; keep it off the main thread.
            scope.launch(Dispatchers.IO) {
                activeOpCount++
                try {
                    // Ensure the backend knows the correct target immediately,
                    // even if the user typed this while the page was still settling.
                    val activeTab = tabs.getOrNull(pagerState.currentPage)
                    if (activeTab?.isWriteTarget != null && activeTab.isWriteTarget != defaultCalHref) {
                        api.setDefaultCalendar(activeTab.isWriteTarget)
                    }

                    val newUid = api.addTaskWithDescription(text, desc)
                    
                    // Clear inputs ONLY on success to prevent data loss
                    newTaskText.clearText()
                    newDescriptionText.clearText()
                    isCreateExpanded = false
                    if (!childLockActive) {
                        creatingChildUid = null
                    }

                    if (newUid == "ALIAS_UPDATED" || newUid.isEmpty()) {
                        onDataChanged()
                        lastSyncFailed = false
                        updateTaskList()
                        triggerBackgroundSync(context, api)
                        return@launch
                    }

                    if (currentChildUid != null) {
                        api.setParent(newUid, currentChildUid)
                    }
                    highlightedUid = newUid
                    onDataChanged()
                    lastSyncFailed = false
                    
                    // Await the task list update before triggering the scroll to avoid race conditions
                    try {
                        val gen = updateTaskGen.incrementAndGet()
                        val options = MobileFilterOptions(
                            filterTags = filterTags.toList(),
                            filterLocations = filterLocations.toList(),
                            searchQuery = searchQuery,
                            expandedGroups = expandedGroups.toList(),
                            matchAllCategories = matchAllCategories,
                            expandedTags = expandedTags.toList(),
                            expandedLocations = expandedLocations.toList(),
                            offset = 0u,
                            limit = 10000u,
                            respectTreeCollapse = false
                        )
                        val newViewData = api.getViewTasks(options)
                        if (gen == updateTaskGen.get()) {
                            onUpdateViewData(newViewData, tagAliases)
                        }
                    } catch (e: Exception) {
                        if (e !is CancellationException) {
                            // Ignored
                        } else throw e
                    }
                    
                    scrollTrigger++
                    triggerBackgroundSync(context, api)
                } catch (e: Exception) {
                    if (e is CancellationException) throw e
                    lastSyncFailed = true
                    showToast(context, context.getString(R.string.error_general, e.message ?: ""), Toast.LENGTH_LONG)
                } finally {
                    checkSyncStatus()
                    activeOpCount--
                }
            }
        }
    }

    // --- Geolocation State ---
    var pendingGeoTask by rememberSaveable { mutableStateOf<String?>(null) }
    var pendingGeoDesc by rememberSaveable { mutableStateOf<String?>(null) }

    val locationPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) { permissions ->
        val granted = permissions.entries.any { it.value }
        scope.launch {
            val text = pendingGeoTask ?: return@launch
            val desc = pendingGeoDesc ?: ""
            pendingGeoTask = null
            pendingGeoDesc = null

            if (granted) {
                val loc = fetchCurrentLocation(context)
                if (loc != null) {
                    addTask(
                        text.replace(
                            Regex("geo:here", RegexOption.IGNORE_CASE),
                            "geo:${loc.latitude},${loc.longitude}"
                        ), desc
                    )
                } else {
                    showToast(
                        context,
                        context.getString(R.string.could_not_determine_location),
                        Toast.LENGTH_SHORT
                    )
                    addTask(text, desc)
                }
            } else {
                addTask(text, desc)
            }
        }
    }

    fun handleAddTaskWithGeo(text: String, desc: String) {
        if (text.contains("geo:here", ignoreCase = true)) {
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
                        addTask(
                            text.replace(
                                Regex("geo:here", RegexOption.IGNORE_CASE),
                                "geo:${loc.latitude},${loc.longitude}"
                            ), desc
                        )
                    } else {
                        showToast(
                            context,
                            context.getString(R.string.could_not_determine_location),
                            Toast.LENGTH_SHORT
                        )
                        addTask(text, desc)
                    }
                }
            } else {
                pendingGeoTask = text
                pendingGeoDesc = desc
                locationPermissionLauncher.launch(
                    arrayOf(
                        Manifest.permission.ACCESS_FINE_LOCATION,
                        Manifest.permission.ACCESS_COARSE_LOCATION
                    )
                )
            }
        } else {
            addTask(text, desc)
        }
    }

    // --- Location coordinates dialog ---
    var coordsDialogName by remember { mutableStateOf<String?>(null) }
    var coordsDialogHasCoords by remember { mutableStateOf(false) }
    val coordsInputState = remember { TextFieldState() }

    // Set when a permission request is in flight, so the result can continue
    // the action that triggered it (fill the field, or save a typed "here").
    var pendingHereAction by remember { mutableStateOf<((Double, Double) -> Unit)?>(null) }

    val coordsPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) { permissions ->
        val granted = permissions.entries.any { it.value }
        val pending = pendingHereAction
        pendingHereAction = null
        scope.launch {
            val loc = if (granted) fetchCurrentLocation(context) else null
            if (loc != null && pending != null) {
                pending(loc.latitude, loc.longitude)
            } else {
                showToast(
                    context,
                    context.getString(R.string.could_not_determine_location),
                    Toast.LENGTH_SHORT
                )
            }
        }
    }

    // Resolves the current GPS position (asking permission if needed) and
    // hands the coordinates to onResolved. Shared by the "Use current
    // location" button and by typing "here" in the field, mirroring how
    // geo:here resolves in the task input.
    fun withCurrentLocation(onResolved: (Double, Double) -> Unit) {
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
                    onResolved(loc.latitude, loc.longitude)
                } else {
                    showToast(
                        context,
                        context.getString(R.string.could_not_determine_location),
                        Toast.LENGTH_SHORT
                    )
                }
            }
        } else {
            pendingHereAction = onResolved
            coordsPermissionLauncher.launch(
                arrayOf(
                    Manifest.permission.ACCESS_FINE_LOCATION,
                    Manifest.permission.ACCESS_COARSE_LOCATION
                )
            )
        }
    }

    fun fillCoordsWithCurrentLocation() {
        withCurrentLocation { lat, lon ->
            coordsInputState.setTextAndPlaceCursorAtEnd("$lat, $lon")
        }
    }

    fun openCoordsDialog(name: String) {
        scope.launch(Dispatchers.IO) {
            val existing = try {
                api.resolveLocationCoords(name)
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                null
            }
            // TextFieldState edits notify the IME, so they must run on the main thread.
            withContext(Dispatchers.Main) {
                coordsInputState.setTextAndPlaceCursorAtEnd(
                    existing?.let { "${it.lat}, ${it.lon}" } ?: ""
                )
                coordsDialogHasCoords = existing != null
                coordsDialogName = name
            }
        }
    }

    fun persistLocationCoords(name: String, lat: Double, lon: Double) {
        scope.launch(Dispatchers.IO) {
            activeOpCount++
            try {
                api.setLocationCoords(name, MobileLatLon(lat, lon))
                locationCoords = api.getLocationCoords()
                coordsDialogName = null
                showToast(
                    context,
                    context.getString(R.string.location_coords_saved, name),
                    Toast.LENGTH_SHORT
                )
                updateTaskList()
                onDataChanged()
                triggerBackgroundSync(context, api)
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                showToast(context, context.getString(R.string.error_general, e.message ?: ""), Toast.LENGTH_SHORT)
            } finally {
                checkSyncStatus()
                activeOpCount--
            }
        }
    }

    fun saveLocationCoords(name: String) {
        val raw = coordsInputState.text.toString().trim()
        // Typing "here" (like geo:here in the task input) resolves to the
        // current GPS position before saving.
        if (raw.equals("here", ignoreCase = true) || raw.equals("geo:here", ignoreCase = true)) {
            withCurrentLocation { lat, lon -> persistLocationCoords(name, lat, lon) }
            return
        }
        val parts = raw.split(',')
        val lat = parts.getOrNull(0)?.trim()?.toDoubleOrNull()
        val lon = parts.getOrNull(1)?.trim()?.toDoubleOrNull()
        if (parts.size != 2 || lat == null || lon == null
            || lat !in -90.0..90.0 || lon !in -180.0..180.0
        ) {
            showToast(context, context.getString(R.string.location_coords_invalid), Toast.LENGTH_SHORT)
            return
        }
        persistLocationCoords(name, lat, lon)
    }

    fun clearLocationCoords(name: String) {
        scope.launch(Dispatchers.IO) {
            activeOpCount++
            try {
                api.setLocationCoords(name, null)
                locationCoords = api.getLocationCoords()
                coordsDialogName = null
                showToast(
                    context,
                    context.getString(R.string.location_coords_cleared, name),
                    Toast.LENGTH_SHORT
                )
                updateTaskList()
                onDataChanged()
                triggerBackgroundSync(context, api)
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                showToast(context, context.getString(R.string.error_general, e.message ?: ""), Toast.LENGTH_SHORT)
            } finally {
                checkSyncStatus()
                activeOpCount--
            }
        }
    }

    fun onTaskAction(action: String, task: MobileTaskSummary) {
        if (action == "open_locations_gpx") {
            scope.launch {
                try {
                    val uri = withContext(Dispatchers.IO) {
                        val gpxContent = api.exportLocationsGpx(task.uid)
                        val file = File(context.cacheDir, "locations_${task.uid}.gpx")
                        file.writeText(gpxContent)
                        FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
                    }
                    val intent = Intent(Intent.ACTION_VIEW).apply {
                        setDataAndType(uri, "application/gpx+xml")
                        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    }
                    context.startActivity(
                        Intent.createChooser(
                            intent,
                            context.getString(R.string.action_open_locations)
                        )
                    )
                } catch (e: Exception) {
                    showToast(context, context.getString(R.string.error_general, e.message ?: ""), Toast.LENGTH_SHORT)
                }
            }
            return
        }
        if (action == "move") { taskToMove = StableTaskSummary(task); return }
        if (action == "add_session") { sessionTaskUid = task.uid; return }
        if (action == "create_child") {
            creatingChildUid = task.uid
            yankedUid = null
            // For create_child, we need the full task to get categories, locations, etc.
            // We'll set the uid and let the actual creation fetch the full task when needed
            newTaskText.clearText()
            return
        }

        if (action == "delete" || action == "delete_tree") {
            hapticFeedback.performHapticFeedback(HapticFeedbackType.LongPress)
        }

        val currentYankedUid = yankedUid

        // Optimistically clear it if not locked so UI updates instantly
        if (action == "block" || action == "child" || action == "related") {
            if (!yankLockActive) yankedUid = null
        }

        scope.launch {
            activeOpCount++
            try {
                val intent = when(action) {
                    "delete" -> AppIntent.DeleteTask(task.uid)
                    "delete_tree" -> AppIntent.DeleteTaskTree(task.uid)
                    "restore" -> AppIntent.RestoreTaskTree(task.uid)
                    "focus" -> AppIntent.FocusTaskTree(task.uid)
                    "toggle_pin" -> AppIntent.TogglePin(task.uid)
                    "duplicate" -> AppIntent.DuplicateTaskTree(task.uid)
                    "promote" -> AppIntent.RemoveParent(task.uid)
                    "cancel" -> AppIntent.CancelTask(task.uid)
                    "complete_and_shift" -> AppIntent.ToggleTaskShift(task.uid)
                    "complete_tree" -> AppIntent.CompleteTree(task.uid)
                    "playpause" -> if (task.statusString == "InProcess") AppIntent.PauseTask(task.uid) else AppIntent.StartTask(task.uid)
                    "stop" -> AppIntent.StopTask(task.uid)
                    "prio_up" -> AppIntent.ChangePriority(task.uid, 1)
                    "prio_down" -> AppIntent.ChangePriority(task.uid, -1)
                    "yank" -> {
                        yankedUid = task.uid
                        // For yank, we need the full task to get description and smartString
                        // We'll fetch it asynchronously
                        scope.launch {
                            try {
                                val fullTask = withContext(Dispatchers.IO) { api.getTaskByUid(task.uid) }
                                if (fullTask != null) {
                                    val textToCopy = if (fullTask.description.isEmpty()) fullTask.smartString 
                                    else "${fullTask.smartString}\n\n${fullTask.description}"
                                    clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("task_details", textToCopy)))
                                }
                            } catch (e: Exception) {
                                // Ignore
                            }
                        }
                        null
                    }
                    "copy_url" -> {
                        val url = task.firstUrl
                        if (url != null) {
                            clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("task_link", url)))
                        }
                        null
                    }
                    "block" -> if (currentYankedUid != null) AppIntent.AddDependency(task.uid, currentYankedUid) else null
                    "child" -> if (currentYankedUid != null) AppIntent.MakeChild(task.uid, currentYankedUid) else null
                    "related" -> if (currentYankedUid != null) AppIntent.AddRelatedTo(task.uid, currentYankedUid) else null
                    "toggle_collapse" -> {
                        val collapsedState = task.isCollapsed
                        AppIntent.SetTreeCollapse(task.uid, !collapsedState)
                    }
                    else -> null
                }

                if (intent != null) {
                    val actionDesc = withContext(Dispatchers.IO) { api.dispatch(intent) }
                    updateTaskList()
                    onDataChanged()
                    lastSyncFailed = false
                    triggerBackgroundSync(context, api)

                    if (showUndoSnackbar && (action == "delete" || action == "delete_tree" || action == "restore" || action == "cancel" || action == "complete_and_shift" || action == "complete_tree" || action == "duplicate" || action == "promote" || action == "move")) {
                        val result = snackbarHostState.showSnackbar(
                            message = actionDesc,
                            actionLabel = context.getString(R.string.undo),
                            duration = SnackbarDuration.Short
                        )
                        if (result == SnackbarResult.ActionPerformed) {
                            val desc = withContext(Dispatchers.IO) { api.undo() }
                            updateTaskList()
                            checkSyncStatus()
                            onDataChanged()
                            if (desc != null) {
                                showToast(context, context.getString(R.string.task_action_undone, desc), Toast.LENGTH_SHORT)
                            }
                        }
                    }
                }
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                lastSyncFailed = true
            } finally {
                checkSyncStatus()
                activeOpCount--
            }
        }
    }

    val handlePullRefresh = {
        scope.launch(Dispatchers.IO) {
            isPullRefreshing = true
            try {
                api.sync()
                lastSyncFailed = false
                onDataChanged()
                updateTaskList()
            } catch (e: Exception) {
                lastSyncFailed = true
                showToast(context, context.getString(R.string.sync_error, e.message ?: ""), Toast.LENGTH_SHORT)
                api.loadFromCache()
                updateTaskList()
            } finally {
                checkSyncStatus()
                isPullRefreshing = false
            }
        }
    }

    // --- Effects ---

    LaunchedEffect(autoScrollUid) {
        if (autoScrollUid != null) {
            // Switch back to the tasks tab in case we were on the journal tab,
            // otherwise the task list is not visible and the scroll has nowhere to land.
            if (sidebarTab == 4) sidebarTab = 0
            highlightedUid = autoScrollUid
        }
    }

    LaunchedEffect(hasUnsynced) {
        localHasUnsynced = hasUnsynced
        if (hasUnsynced) {
            scope.launch(Dispatchers.IO) {
                try {
                    syncErrorDetail = api.lastSyncError()
                } catch (e: Exception) {
                    if (e is CancellationException) throw e
                }
            }
        } else {
            syncErrorDetail = null
        }
    }

    LaunchedEffect(pendingTabId, tabs) {
        if (pendingTabId != null) {
            val idx = tabs.indexOfFirst { it.id == pendingTabId }
            if (idx >= 0) {
                // Only clear the pendingTabId if the tab ACTUALLY exists (idx >= 0).
                // If it's -1, we leave pendingTabId alone so it retries when tabs re-render.
                if (pagerState.currentPage != idx) {
                    pagerState.scrollToPage(idx)
                }
                pendingTabId = null
            }
        }
    }

    // Eagerly update backend settings ONLY when the swipe settles.
    LaunchedEffect(pagerState.settledPage) {
        if (tabs.isEmpty() || pagerState.isScrollInProgress) return@LaunchedEffect

        // Prevent the default initial UI state (page 0 / "All") from
        // overwriting the user's saved backend configuration during app startup.
        if (!hasInitializedCustom) return@LaunchedEffect

        val settledTab = tabs.getOrNull(pagerState.settledPage) ?: return@LaunchedEffect

        scope.launch(Dispatchers.IO) {
            // Wait a fraction of a second so the Compose gesture subsystem
            // fully releases the horizontal lock. This completely eliminates
            // the delay preventing immediate vertical scrolling.
            delay(250)

            var needsRefresh = false
            enabledCals.forEach { cal ->
                val shouldBeVisible = settledTab.hrefs.contains(cal.href)
                if (cal.isVisible != shouldBeVisible) {
                    api.setCalendarVisibility(cal.href, shouldBeVisible)
                    needsRefresh = true
                }
            }

            if (settledTab.isWriteTarget != null && settledTab.isWriteTarget != defaultCalHref) {
                api.setDefaultCalendar(settledTab.isWriteTarget)
                needsRefresh = true
            }

            if (needsRefresh) {
                updateTaskList()
                onDataChanged() // Let parent know config changed
            }
        }
    }

    LaunchedEffect(pagerState.currentPage) {
        if (pagerState.currentPage != pagerState.targetPage) {
            hapticFeedback.performHapticFeedback(HapticFeedbackType.TextHandleMove)
        }
    }

    LaunchedEffect(calendars) {
        if (!hasSetDefaultTab && calendars.isNotEmpty()) {
            val hasRemote = calendars.any { !it.isLocal }
            if (!hasRemote) sidebarTab = 1
            hasSetDefaultTab = true
        }
    }

    LaunchedEffect(
        searchQuery, filterTags, filterLocations, isLoading,
        calendars, refreshTick, expandedGroups, expandedTags,
        expandedLocations, matchAllCategories
    ) {
        updateTaskList()
    }

    // Re-fetch when leaving the journal so the collection view shows fresh data
    // instead of whatever the journal left the list in.
    var prevSidebarTab by remember { mutableIntStateOf(sidebarTab) }
    LaunchedEffect(sidebarTab) {
        if (prevSidebarTab == 4 && sidebarTab != 4) {
            updateTaskList()
        }
        prevSidebarTab = sidebarTab
    }

    LaunchedEffect(scrollTrigger, autoScrollUid, tasks) {
        if (highlightedUid == null || tasks.isEmpty()) return@LaunchedEffect
        // Only run if an explicit jump or intent was just requested
        if (scrollTrigger == 0L && autoScrollUid == null) return@LaunchedEffect

        // The task may not be in the list yet (e.g. right after creation); bail
        // without consuming the triggers so this effect re-runs when the list updates.
        val targetTask = tasks.find { it.task.uid == highlightedUid } ?: return@LaunchedEffect

        try {
            val currentTab = tabs.getOrNull(pagerState.currentPage)
            val needsTabSwitch = currentTab != null && targetTask.task.uid !in tabVisibleUids(tasks, currentTab)

            // 1. Jump Tab if needed
            if (needsTabSwitch) {
                val tabIndex = tabs.indexOfFirst { it.isWriteTarget == targetTask.task.calendarHref }
                if (tabIndex >= 0) {
                    // This naturally suspends the coroutine until the animation completes
                    pagerState.animateScrollToPage(tabIndex)
                } else {
                    pagerState.animateScrollToPage(0)
                }
            }

            // 2. Find the index in the new tab's list
            val activeTab = tabs.getOrNull(pagerState.currentPage)
            val currentList = if (activeTab != null) {
                val visibleUids = tabVisibleUids(tasks, activeTab)
                tasks.filter { it.task.uid in visibleUids }
            } else tasks

            val index = currentList.indexOfFirst { it.task.uid == highlightedUid }

            // 3. Scroll the list
            if (index >= 0) {
                val key = tabs.getOrNull(pagerState.currentPage)?.id ?: "ALL_TASKS"
                // Ensure the list state exists so we don't miss the scroll on unvisited tabs
                val listState = listStates.getOrPut(key) { LazyListState() }

                if (scrollTrigger > 0) {
                    listState.scrollToItem(index)
                } else if (autoScrollUid != null) {
                    listState.animateScrollToItem(index)
                    delay(2000)
                }
            }
        } finally {
            // 4. Consume the triggers absolutely so it NEVER fights normal swiping
            if (scrollTrigger > 0L) scrollTrigger = 0L
            if (autoScrollUid != null) onAutoScrollComplete()
        }
    }

    LaunchedEffect(activeListState.firstVisibleItemIndex, activeListState.firstVisibleItemScrollOffset) {
        val currentPosition =
            activeListState.firstVisibleItemIndex * 10000 + activeListState.firstVisibleItemScrollOffset
        val isScrollingUp = currentPosition < lastScrollPosition && activeListState.firstVisibleItemIndex > 0
        val isScrollingDown = currentPosition > lastScrollPosition
        lastScrollPosition = currentPosition

        if (activeListState.firstVisibleItemIndex == 0 || isProgrammaticScroll || isScrollingDown) {
            showScrollToTop = false
        } else if (isScrollingUp) {
            showScrollToTop = true
            delay(3000)
            if (showScrollToTop && !isProgrammaticScroll) showScrollToTop = false
        }
    }

    BackHandler(enabled = drawerState.isOpen) { scope.launch { drawerState.close() } }

    BackHandler(
        enabled = isSearchActive || searchQuery.isNotBlank() || yankedUid != null || filterTags.isNotEmpty() || filterLocations.isNotEmpty() || focusedTaskUid != null
    ) {
        when {
            focusedTaskUid != null -> {
                scope.launch(Dispatchers.IO) {
                    activeOpCount++
                    try {
                        api.dispatch(AppIntent.FocusTaskTree(null))
                        updateTaskList()
                    } finally {
                        checkSyncStatus()
                        activeOpCount--
                    }
                }
            }
            isSearchActive -> isSearchActive = false
            yankedUid != null -> {
                yankedUid = null; yankLockActive = false
            }

            searchQuery.isNotBlank() -> {
                searchQueryState.clearText()
                updateTaskList()
            }
            filterTags.isNotEmpty() || filterLocations.isNotEmpty() -> {
                filterTags = emptySet()
                filterLocations = emptySet()
            }
        }
    }

    val remoteCals = remember(calendars) { calendars.filter { !it.isLocal && !it.isDisabled } }
    val localCals = remember(calendars) {
        calendars.filter {
            it.isLocal && !it.isDisabled && it.href != "local://trash"
        }
    }

    if (taskToMove != null) {
        var moveTree by remember(taskToMove) { mutableStateOf(taskToMove?.task?.hasSubtasks ?: false) }
        val targetCals =
            remember(calendars, taskToMove, moveTree) {
                val taskCalHref = taskToMove?.task?.calendarHref ?: return@remember emptyList<MobileCalendar>()
                calendars.filter { (moveTree || it.href != taskCalHref) && !it.isDisabled && it.href != "local://trash" && it.href != "local://recovery" }
            }
        AlertDialog(
            onDismissRequest = { taskToMove = null },
            title = { Text(stringResource(if (moveTree && taskToMove?.task?.hasSubtasks == true) R.string.move_task_tree else R.string.move_task_title)) },
            text = {
                Column {
                    LazyColumn(modifier = Modifier.weight(1f, fill = false)) {
                        items(targetCals) { cal ->
                            ListItem(
                                headlineContent = { Text(cal.name) },
                                leadingContent = { NfIcon(NfIcons.CALENDAR, 16.sp) },
                                modifier = Modifier.clickable {
                                    val uid = (taskToMove?.task)?.uid ?: return@clickable
                                    scope.launch {
                                        try {
                                            val actionDesc = withContext(Dispatchers.IO) {
                                                if (moveTree) {
                                                    api.dispatch(AppIntent.MoveTaskTree(uid, cal.href))
                                                } else {
                                                    api.dispatch(AppIntent.MoveTask(uid, cal.href))
                                                }
                                            }
                                            taskToMove = null
                                            updateTaskList()
                                            onDataChanged()
                                            triggerBackgroundSync(context, api)

                                            if (showUndoSnackbar) {
                                                val result = snackbarHostState.showSnackbar(
                                                    message = actionDesc,
                                                    actionLabel = context.getString(R.string.undo),
                                                    duration = SnackbarDuration.Short
                                                )
                                                if (result == SnackbarResult.ActionPerformed) {
                                                    val desc = withContext(Dispatchers.IO) { api.undo() }
                                                    updateTaskList()
                                                    checkSyncStatus()
                                                    onDataChanged()
                                                    if (desc != null) {
                                                        showToast(context, context.getString(R.string.task_action_undone, desc), Toast.LENGTH_SHORT)
                                                    }
                                                }
                                            }
                                        } catch (e: Exception) {
                                            if (e is CancellationException) throw e
                                            showToast(
                                                context,
                                                context.getString(R.string.move_failed, e.message ?: ""),
                                                Toast.LENGTH_SHORT
                                            )
                                        }
                                    }
                                },
                            )
                        }
                    }
                    if (taskToMove?.task?.hasSubtasks == true) {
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
            confirmButton = { TextButton(onClick = { taskToMove = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }

    if (showExportSourceDialog) {
        AlertDialog(
            onDismissRequest = { showExportSourceDialog = false },
            title = { Text(stringResource(R.string.export_select_source_collection)) },
            text = {
                Column {
                    Text(
                        stringResource(R.string.select_local_collection_to_export),
                        fontSize = 14.sp,
                        modifier = Modifier.padding(bottom = 8.dp)
                    )
                    LazyColumn {
                        items(localCals) { cal ->
                            ListItem(
                                headlineContent = { Text(cal.name) },
                                leadingContent = { NfIcon(NfIcons.CALENDAR, 16.sp) },
                                modifier = Modifier.clickable {
                                    exportSourceHref = cal.href
                                    showExportSourceDialog = false
                                    showExportDestDialog = true
                                },
                            )
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    showExportSourceDialog = false
                }) { Text(stringResource(R.string.cancel)) }
            },
        )
    }

    if (sessionTaskUid != null) {
        AlertDialog(
            onDismissRequest = { sessionTaskUid = null; sessionInputState.clearText() },
            title = { Text(stringResource(R.string.help_metadata_log_time)) },
            text = {
                OutlinedTextField(
                    state = sessionInputState,
                    placeholder = {
                        val example = remember { randomSessionExample() }
                        Text("${stringResource(R.string.eg)} $example", color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.5f))
                    },
                    lineLimits = TextFieldLineLimits.SingleLine,
                    modifier = Modifier.fillMaxWidth()
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    val uid = sessionTaskUid!!
                    val input = sessionInputState.text.toString()
                    sessionTaskUid = null
                    sessionInputState.clearText()
                    scope.launch(Dispatchers.IO) {
                        try {
                            api.addSession(uid, input)
                            updateTaskList()
                            onDataChanged()
                            triggerBackgroundSync(context, api)
                        } catch (e: Exception) {
                            if (e is CancellationException) throw e
                            showToast(context, context.getString(R.string.error_general, e.message ?: ""), Toast.LENGTH_SHORT)
                        }
                    }
                }) { Text(stringResource(R.string.add)) }
            },
            dismissButton = {
                TextButton(onClick = { sessionTaskUid = null; sessionInputState.clearText() }) {
                    Text(stringResource(R.string.cancel))
                }
            }
        )
    }

    if (showDeleteAllDialog) {
        val tasksToDelete = tasks.filter { !it.task.uid.startsWith("virtual-") }
        AlertDialog(
            onDismissRequest = { showDeleteAllDialog = false },
            title = { Text(stringResource(R.string.delete_all_title)) },
            text = {
                Column {
                    val count = tasksToDelete.size
                    Text(
                        resolvePluralMap(
                            stringResource(R.string.delete_all_confirm, count),
                            count
                        )
                    )
                    Spacer(Modifier.height(8.dp))
                    LazyColumn(modifier = Modifier.weight(1f, fill = false)) {
                        items(tasksToDelete.take(10)) { t ->
                            Text("- ${t.task.summary}", maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        if (tasksToDelete.size > 10) {
                            val moreCount = tasksToDelete.size - 10
                            item {
                                Text(
                                    resolvePluralMap(
                                        stringResource(R.string.and_more, moreCount),
                                        moreCount
                                    ),
                                    color = Color.Gray
                                )
                            }
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    showDeleteAllDialog = false
                    val uids = tasksToDelete.map { it.task.uid }
                    scope.launch {
                        try {
                            val actionDesc = withContext(Dispatchers.IO) { api.dispatch(AppIntent.DeleteTasks(uids)) }
                            updateTaskList()
                            onDataChanged()
                            triggerBackgroundSync(context, api)
                            if (showUndoSnackbar) {
                                val result = snackbarHostState.showSnackbar(
                                    message = actionDesc,
                                    actionLabel = context.getString(R.string.undo),
                                    duration = SnackbarDuration.Short
                                )
                                if (result == SnackbarResult.ActionPerformed) {
                                    val desc = withContext(Dispatchers.IO) { api.undo() }
                                    updateTaskList()
                                    checkSyncStatus()
                                    onDataChanged()
                                    if (desc != null) {
                                        showToast(context, context.getString(R.string.task_action_undone, desc), Toast.LENGTH_SHORT)
                                    }
                                }
                            }
                        } catch (e: Exception) {
                            if (e is CancellationException) throw e
                        }
                    }
                }) { Text(stringResource(R.string.delete), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = {
                TextButton(onClick = { showDeleteAllDialog = false }) { Text(stringResource(R.string.cancel)) }
            }
        )
    }

    if (showSyncErrorDialog) {
        val err = syncErrorDetail
        AlertDialog(
            onDismissRequest = { showSyncErrorDialog = false },
            title = { Text(stringResource(R.string.sync_error_details_title)) },
            text = {
                Column {
                    if (err != null) {
                        Text(err.summary, fontWeight = FontWeight.Bold)
                        Spacer(Modifier.height(4.dp))
                        Text(err.message)
                        Spacer(Modifier.height(4.dp))
                        Text(
                            stringResource(R.string.sync_error_attempts, err.attempts.toInt()),
                            color = Color.Gray,
                            fontSize = 13.sp
                        )
                    } else {
                        Text(stringResource(R.string.sync_error_no_details))
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    showSyncErrorDialog = false
                    handleRefresh()
                }) { Text(stringResource(R.string.sync_now)) }
            },
            dismissButton = {
                TextButton(onClick = { showSyncErrorDialog = false }) { Text(stringResource(R.string.dismiss)) }
            }
        )
    }

    if (coordsDialogName != null) {
        val name = coordsDialogName!!
        AlertDialog(
            onDismissRequest = { coordsDialogName = null },
            title = { Text(stringResource(R.string.location_coords_title, name)) },
            text = {
                Column {
                    OutlinedTextField(
                        state = coordsInputState,
                        placeholder = { Text(stringResource(R.string.location_coords_hint)) },
                        lineLimits = TextFieldLineLimits.SingleLine,
                        modifier = Modifier.fillMaxWidth()
                    )
                    TextButton(onClick = { fillCoordsWithCurrentLocation() }) {
                        Text(stringResource(R.string.location_coords_use_current))
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { saveLocationCoords(name) }) {
                    Text(stringResource(R.string.location_coords_set))
                }
            },
            dismissButton = {
                Row {
                    if (coordsDialogHasCoords) {
                        TextButton(onClick = { clearLocationCoords(name) }) {
                            Text(stringResource(R.string.location_coords_clear))
                        }
                    }
                    TextButton(onClick = { coordsDialogName = null }) {
                        Text(stringResource(R.string.cancel))
                    }
                }
            }
        )
    }

    if (showExportDestDialog) {
        AlertDialog(
            onDismissRequest = { showExportDestDialog = false; exportSourceHref = null },
            title = { Text(stringResource(R.string.export_select_destination_collection)) },
            text = {
                Column {
                    exportSourceHref?.let { sourceHref ->
                        val sourceName =
                            localCals.find { it.href == sourceHref }?.name ?: stringResource(R.string.local_label)
                        Text(
                            stringResource(R.string.exporting_from, sourceName),
                            fontSize = 12.sp,
                            modifier = Modifier.padding(bottom = 8.dp)
                        )
                    }
                    Text(
                        stringResource(R.string.select_destination_collection),
                        fontSize = 14.sp,
                        modifier = Modifier.padding(bottom = 8.dp)
                    )
                    LazyColumn {
                        items(remoteCals) { cal ->
                            ListItem(
                                headlineContent = { Text(cal.name) },
                                leadingContent = { NfIcon(NfIcons.CALENDAR, 16.sp) },
                                modifier = Modifier.clickable {
                                    exportSourceHref?.let { sourceHref -> onMigrateLocal(sourceHref, cal.href) }
                                    showExportDestDialog = false
                                    exportSourceHref = null
                                },
                            )
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { showExportDestDialog = false; exportSourceHref = null }) {
                    Text(
                        stringResource(R.string.cancel)
                    )
                }
            },
        )
    }

    // Modal Drawer wrapper covers the entire screen, giving gesture priority edge detection.
    ModalNavigationDrawer(
        drawerState = drawerState,
        drawerContent = {
            ModalDrawerSheet {
                Column(modifier = Modifier.fillMaxHeight().width(300.dp)) {
                    val availableTabs = mutableListOf<Int>()
                    if (showCalendarsTab) availableTabs.add(0)
                    if (showTagsTab) availableTabs.add(1)
                    if (showLocationsTab) availableTabs.add(2)
                    if (showGoalsTab) availableTabs.add(3)
                    if (showJournalTab) availableTabs.add(4)

                    val currentTabIndex = availableTabs.indexOf(sidebarTab).coerceAtLeast(0)

                    PrimaryTabRow(selectedTabIndex = currentTabIndex) {
                        availableTabs.forEach { tabId ->
                            val icon = when (tabId) {
                                0 -> NfIcons.CALENDARS_VIEW
                                1 -> NfIcons.TAGS_VIEW
                                2 -> locationTabIcon
                                3 -> goalIcon
                                4 -> NfIcons.JOURNAL
                                else -> NfIcons.CALENDARS_VIEW
                            }
                            Tab(
                                selected = sidebarTab == tabId,
                                onClick = { sidebarTab = tabId },
                                icon = {
                                    NfIcon(
                                        icon,
                                        contentDescription = stringResource(
                                            when (tabId) {
                                                0 -> R.string.calendars
                                                1 -> R.string.tags
                                                2 -> R.string.locations
                                                3 -> R.string.goals
                                                4 -> R.string.journal
                                                else -> R.string.calendars
                                            }
                                        )
                                    )
                                }
                            )
                        }
                    }

                    if (sidebarTab == 1) {
                        val isAllTagsSelected = filterTags.isEmpty()
                        val iconStr = if (isAllTagsSelected) NfIcons.TAG else NfIcons.TAG_OUTLINE

                        Row(
                            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Row(
                                modifier = Modifier.weight(1f).background(
                                    if (isAllTagsSelected) MaterialTheme.colorScheme.onSurface.copy(alpha = 0.15f) else Color.Transparent,
                                    RoundedCornerShape(4.dp)
                                ).clickable { filterTags = emptySet(); scope.launch { drawerState.close() } }
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                NfIcon(iconStr, size = 14.sp)
                                Spacer(Modifier.width(12.dp))
                                Text(stringResource(R.string.all_tasks), fontSize = 14.sp)
                            }
                            Spacer(Modifier.width(8.dp))
                            Surface(
                                color = if (matchAllCategories) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.secondaryContainer,
                                shape = RoundedCornerShape(4.dp),
                                modifier = Modifier.clickable { matchAllCategories = !matchAllCategories }
                            ) {
                                Text(
                                    text = if (matchAllCategories) stringResource(R.string.match_and) else stringResource(
                                        R.string.match_or
                                    ),
                                    fontSize = 12.sp, fontWeight = FontWeight.Bold,
                                    color = if (matchAllCategories) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.onSecondaryContainer,
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)
                                )
                            }
                        }
                        HorizontalDivider()
                    } else if (sidebarTab == 2) {
                        val isAllLocsSelected = filterLocations.isEmpty()
                        val iconStr = if (isAllLocsSelected) NfIcons.MAP else NfIcons.MAP_MARKER_MULTIPLE

                        CompactTagRow(
                            name = stringResource(R.string.locations), count = null,
                            color = MaterialTheme.colorScheme.onSurface, isSelected = isAllLocsSelected,
                            icon = iconStr, onClick = { filterLocations = emptySet() },
                            onFocus = { filterLocations = emptySet(); scope.launch { drawerState.close() } },
                            isTag = false
                        )
                        HorizontalDivider()
                    }

                    LazyColumn(modifier = Modifier.weight(1f), contentPadding = PaddingValues(bottom = 24.dp)) {
                        if (sidebarTab == 0) {
                            item {
                                TextButton(
                                    onClick = {
                                        scope.launch(Dispatchers.IO) {
                                            // Show all, but keep Trash hidden unless it is the default (matches the GUI and CLI)
                                            api.toggleAllCalendars(true)
                                            onDataChanged()
                                            updateTaskList()
                                            pendingTabId = "ALL"
                                        }
                                        scope.launch { drawerState.close() }
                                    },
                                    modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp),
                                ) { Text(stringResource(R.string.show_all_collections)) }
                                HorizontalDivider()
                            }
                            items(enabledCals) { cal ->
                                val calColor = cal.color?.let { parseHexColor(it) } ?: Color.Gray
                                val isDefault = cal.href == defaultCalHref
                                val iconChar =
                                    if (isDefault) NfIcons.WRITE_TARGET else if (cal.isVisible) NfIcons.VISIBLE else NfIcons.HIDDEN
                                val iconColor = if (isDefault || cal.isVisible) calColor else Color.Gray
                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    // Set visibility + Save custom combination
                                    IconButton(
                                        onClick = {
                                            scope.launch(Dispatchers.IO) {
                                                val currentTab = tabs.getOrNull(pagerState.currentPage)
                                                val isIsolated =
                                                    currentTab != null && currentTab.id != "ALL" && currentTab.id != "CUSTOM"
                                                val isTogglingOn = !cal.isVisible

                                                if (isIsolated && isTogglingOn && currentTab.id != cal.href) {
                                                    // User is focused on one collection and enables another -> create a custom view
                                                    val isolatedHref = currentTab.id
                                                    val newCustomHrefs = setOf(isolatedHref, cal.href)
                                                    customHrefs = newCustomHrefs

                                                    // Sync backend visibility to this new custom set
                                                    enabledCals.forEach { c ->
                                                        val shouldBeVisible = newCustomHrefs.contains(c.href)
                                                        if (c.isVisible != shouldBeVisible) {
                                                            api.setCalendarVisibility(c.href, shouldBeVisible)
                                                        }
                                                    }
                                                    pendingTabId = "CUSTOM"

                                                } else {
                                                    // Standard behavior: curating the custom view
                                                    api.setCalendarVisibility(cal.href, !cal.isVisible)

                                                    // Manually calculate the new visible set to update the Custom tab state
                                                    val currentVisibleHrefs = backendVisibleHrefs.toMutableSet()
                                                    if (isTogglingOn) {
                                                        currentVisibleHrefs.add(cal.href)
                                                    } else {
                                                        currentVisibleHrefs.remove(cal.href)
                                                    }

                                                    if (currentVisibleHrefs.size > 1 && currentVisibleHrefs.size < allHrefs.size) {
                                                        customHrefs = currentVisibleHrefs
                                                    } else {
                                                        customHrefs = emptySet()
                                                    }

                                                    // Auto-switch tab to match the new visibility state
                                                    if (currentVisibleHrefs.size == allHrefs.size) {
                                                        pendingTabId = "ALL"
                                                    } else if (currentVisibleHrefs.size > 1) {
                                                        pendingTabId = "CUSTOM"
                                                    } else if (currentVisibleHrefs.size == 1) {
                                                        pendingTabId = currentVisibleHrefs.first()
                                                    } else if (currentVisibleHrefs.isEmpty()) {
                                                        pendingTabId = "ALL"
                                                    }
                                                }
                                                onDataChanged()
                                                updateTaskList()
                                            }
                                        },
                                        enabled = !isDefault
                                    ) { NfIcon(iconChar, color = iconColor, contentDescription = stringResource(if (cal.isVisible) R.string.hide else R.string.show)) }

                                    // Set write target ONLY (do not close menu, do not jump tab)
                                    TextButton(
                                        onClick = {
                                            scope.launch(Dispatchers.IO) {
                                                val currentTab = tabs.getOrNull(pagerState.currentPage)
                                                val isIsolated =
                                                    currentTab != null && currentTab.id != "ALL" && currentTab.id != "CUSTOM"

                                                api.setDefaultCalendar(cal.href)
                                                localDefaultCalHref = cal.href
                                                customWriteTarget = cal.href

                                                if (isIsolated && currentTab.id != cal.href) {
                                                    // We are on a single collection, and selected a DIFFERENT one as write target.
                                                    // Overwrite custom selection with exactly these two.
                                                    val isolatedHref = currentTab.id
                                                    customHrefs = setOf(isolatedHref, cal.href)

                                                    // Ensure only these two are visible globally
                                                    enabledCals.forEach { c ->
                                                        val shouldBeVisible = (c.href == isolatedHref || c.href == cal.href)
                                                        if (c.isVisible != shouldBeVisible) {
                                                            api.setCalendarVisibility(c.href, shouldBeVisible)
                                                        }
                                                    }

                                                    // Jump to custom tab
                                                    pendingTabId = "CUSTOM"
                                                } else {
                                                    // Standard behavior (Already on ALL, CUSTOM, or clicking the focused collection)
                                                    if (!cal.isVisible) {
                                                        api.setCalendarVisibility(cal.href, true)
                                                        val currentVisible = backendVisibleHrefs.toMutableSet()
                                                        currentVisible.add(cal.href)

                                                        if (currentVisible.size > 1 && currentVisible.size < allHrefs.size) {
                                                            customHrefs = currentVisible
                                                        } else {
                                                            customHrefs = emptySet()
                                                        }

                                                        if (currentVisible.size == allHrefs.size) {
                                                            pendingTabId = "ALL"
                                                        } else if (currentVisible.size > 1) {
                                                            pendingTabId = "CUSTOM"
                                                        } else if (currentVisible.size == 1) {
                                                            pendingTabId = currentVisible.first()
                                                        }
                                                    }
                                                    if (customHrefs.isNotEmpty() && cal.href !in customHrefs) {
                                                        customHrefs = customHrefs + cal.href
                                                    }
                                                }
                                                onDataChanged()
                                                updateTaskList()
                                            }
                                        },
                                        modifier = Modifier.weight(1f),
                                        colors = ButtonDefaults.textButtonColors(contentColor = if (isDefault) calColor else MaterialTheme.colorScheme.onSurface)
                                    ) {
                                        Text(cal.name, modifier = Modifier.fillMaxWidth(), textAlign = TextAlign.Start)
                                    }

                                    // Jump to tab (isolate + close menu)
                                    IconButton(onClick = {
                                        scope.launch(Dispatchers.IO) {
                                            api.isolateCalendar(cal.href)
                                            onDataChanged()
                                            pendingTabId = cal.href
                                        }
                                        scope.launch { drawerState.close() }
                                    }) { NfIcon(NfIcons.ARROW_RIGHT, size = 18.sp, contentDescription = stringResource(R.string.go_to_collection, cal.name)) }
                                }
                            }
                        } else if (sidebarTab == 1) {
                            if (tags.isEmpty()) {
                                item {
                                    Box(modifier = Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) {
                                        Text(stringResource(R.string.no_tags_found), fontSize = 13.sp, color = Color.Gray, textAlign = TextAlign.Center)
                                    }
                                }
                            }
                            items(tags) { tag ->
                                val isUncat = tag.isUncategorized
                                val rawDisplay = tag.displayName
                                val displayTag = if (rawDisplay.contains("=")) rawDisplay else "#$rawDisplay"
                                val displayName = if (isUncat) stringResource(R.string.uncategorized) else displayTag
                                val targetKey = if (isUncat) ":::uncategorized:::" else tag.name
                                val isSelected = filterTags.contains(targetKey)
                                val color = if (isUncat) Color.Gray else getTagColor(tag.name, isDark)
                                val iconStr = if (isSelected) NfIcons.TAG_CHECK else NfIcons.TAG_OUTLINE

                                CompactTagRow(
                                    name = displayName, count = tag.count.toInt(),
                                    color = color, isSelected = isSelected,
                                    icon = iconStr,
                                    onClick = {
                                        filterTags = if (isSelected) filterTags - targetKey else filterTags + targetKey
                                    },
                                    onFocus = { filterTags = setOf(targetKey); scope.launch { drawerState.close() } },
                                    depth = tag.depth.toInt(),
                                    hasChildren = tag.hasChildren,
                                    isExpanded = tag.isExpanded,
                                    onToggleCollapse = {
                                        expandedTags = if (expandedTags.contains(tag.name)) expandedTags - tag.name else expandedTags + tag.name
                                        scope.launch(Dispatchers.IO) {
                                            api.dispatch(AppIntent.ToggleTagCollapse(tag.name))
                                        }
                                    }
                                )
                            }
                        } else if (sidebarTab == 2) {
                            if (locations.isEmpty()) {
                                item {
                                    Box(modifier = Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) {
                                        Text(stringResource(R.string.no_locations), fontSize = 13.sp, color = Color.Gray, textAlign = TextAlign.Center)
                                    }
                                }
                            }
                            items(locations) { loc ->
                                val isSelected = filterLocations.contains(loc.name)
                                val iconStr = if (isSelected) NfIcons.CHECK_CIRCLE else NfIcons.MAP_PIN
                                val itemColor = if (isSelected) Color(0xFFFFB300) else Color.Gray
                                val hasCoords = locationCoords.containsKey(loc.name)

                                CompactTagRow(
                                    name = loc.name, count = loc.count.toInt(),
                                    color = itemColor, isSelected = isSelected,
                                    onClick = {
                                        filterLocations =
                                            if (isSelected) filterLocations - loc.name else filterLocations + loc.name
                                    },
                                    icon = iconStr,
                                    onFocus = {
                                        filterLocations = setOf(loc.name); scope.launch { drawerState.close() }
                                    },
                                    depth = loc.depth.toInt(),
                                    hasChildren = loc.hasChildren,
                                    isExpanded = loc.isExpanded,
                                    onToggleCollapse = {
                                        expandedLocations = if (expandedLocations.contains(loc.name)) expandedLocations - loc.name else expandedLocations + loc.name
                                        scope.launch(Dispatchers.IO) {
                                            api.dispatch(AppIntent.ToggleLocationCollapse(loc.name))
                                        }
                                    },
                                    isTag = false,
                                    onLongClick = { openCoordsDialog(loc.name) },
                                    trailingContent = {
                                        IconButton(
                                            onClick = { openCoordsDialog(loc.name) },
                                            modifier = Modifier.size(24.dp)
                                        ) {
                                            NfIcon(
                                                NfIcons.MAP_LOCATION_DOT, 14.sp,
                                                if (hasCoords) MaterialTheme.colorScheme.primary else Color.Gray,
                                                contentDescription = stringResource(R.string.location_coords_set)
                                            )
                                        }
                                    }
                                )
                            }
                        } else if (sidebarTab == 3) {
                            if (viewGoals.isEmpty()) {
                                item {
                                    Box(modifier = Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) {
                                        Text(stringResource(R.string.goals_empty), fontSize = 13.sp, color = Color.Gray, textAlign = TextAlign.Center)
                                    }
                                }
                            } else {
                                items(sortedGoals) { goal ->
                                    val progText = stringResource(R.string.goal_progress, goal.progressStr, goal.targetStr)
                                    val isTag = goal.key.startsWith("#")
                                    val isTask = goal.key.startsWith("task:")
                                    val displayTitle = if (isTask) {
                                        goal.periodStr // Rust populates this with "Summary - period"
                                    } else {
                                        "${goal.key} (${goal.periodStr})"
                                    }

                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .clickable {
                                                if (isTag) {
                                                    scope.launch(Dispatchers.IO) {
                                                        filterTags = api.resolveSelectionAliases(goal.key.removePrefix("#"), false).toSet()
                                                    }
                                                    scope.launch { drawerState.close() }
                                                } else if (goal.key.startsWith("@@")) {
                                                    scope.launch(Dispatchers.IO) {
                                                        filterLocations = api.resolveSelectionAliases(goal.key.removePrefix("@@"), true).toSet()
                                                    }
                                                    scope.launch { drawerState.close() }
                                                } else if (isTask) {
                                                    scope.launch {
                                                        drawerState.close()
                                                        onTaskClick(goal.key.removePrefix("task:"))
                                                    }
                                                }
                                            }
                                            .padding(horizontal = 12.dp, vertical = 8.dp),
                                        verticalAlignment = Alignment.CenterVertically
                                    ) {
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(displayTitle, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                                            Spacer(Modifier.height(4.dp))
                                            Box(modifier = Modifier.fillMaxWidth().height(6.dp).background(Color.DarkGray, RoundedCornerShape(3.dp))) {
                                                Box(modifier = Modifier.fillMaxWidth(goal.pct).fillMaxHeight().background(if (goal.pct >= 1f) Color(0xFF4CAF50) else MaterialTheme.colorScheme.primary, RoundedCornerShape(3.dp)))
                                            }
                                            Spacer(Modifier.height(4.dp))
                                            Row(verticalAlignment = Alignment.CenterVertically) {
                                                Text(progText, fontSize = 12.sp, color = Color.Gray)
                                                Spacer(Modifier.weight(1f))
                                                HeatmapRow(goal.history)
                                            }
                                        }
                                        if (!isTask) {
                                            Spacer(Modifier.width(12.dp))
                                            IconButton(onClick = {
                                                scope.launch(Dispatchers.IO) {
                                                    try {
                                                        val cfg = api.getConfig()
                                                        val newGoals = cfg.goals.toMutableMap()
                                                        newGoals.remove(goal.key)
                                                        api.saveConfig(cfg.copy(goals = newGoals))
                                                        onDataChanged()
                                                    } catch (e: Exception) {
                                                        if (e is CancellationException) throw e
                                                    }
                                                }
                                            }) {
                                                NfIcon(NfIcons.CROSS, 14.sp, MaterialTheme.colorScheme.error, contentDescription = stringResource(R.string.delete))
                                            }
                                        }
                                    }
                                    HorizontalDivider()
                                }
                            }
                        } else if (sidebarTab == 4 && viewData != null) {
                            item {
                                val ctxData = viewData.journalContext
                                // This item recomposes whenever the task list refreshes, so keep the
                                // Calendar work out of the hot path.
                                val calData = remember(ctxData.date, firstDayOfWeek) {
                                    val parsedDate = try {
                                        SimpleDateFormat("yyyy-MM-dd", Locale.US).parse(ctxData.date) ?: Date()
                                    } catch (e: Exception) { Date() }
                                    val cal = Calendar.getInstance()
                                    cal.time = parsedDate

                                    val currentYear = cal.get(Calendar.YEAR)
                                    val currentMonth = cal.get(Calendar.MONTH)
                                    val currentDay = cal.get(Calendar.DAY_OF_MONTH)

                                    cal.set(Calendar.DAY_OF_MONTH, 1)
                                    val firstDayOfWeekInt = cal.get(Calendar.DAY_OF_WEEK) // 1=Sun, 2=Mon

                                    // Week-start index in Mon=0..Sun=6 convention.
                                    val weekStartIndex = when (firstDayOfWeek) {
                                        MobileFirstDayOfWeek.MONDAY -> 0
                                        MobileFirstDayOfWeek.SATURDAY -> 5
                                        MobileFirstDayOfWeek.SUNDAY -> 6
                                    }
                                    // Day-of-week index of the month's first day, Mon=0..Sun=6.
                                    val firstDayIndex = (firstDayOfWeekInt + 5) % 7
                                    val startOffset = (firstDayIndex - weekStartIndex + 7) % 7

                                    val daysInMonth = cal.getActualMaximum(Calendar.DAY_OF_MONTH)

                                    val todayCal = Calendar.getInstance()
                                    val isCurrentMonthYear = todayCal.get(Calendar.YEAR) == currentYear && todayCal.get(Calendar.MONTH) == currentMonth
                                    val todayDay = if (isCurrentMonthYear) todayCal.get(Calendar.DAY_OF_MONTH) else -1

                                    val monthStr = SimpleDateFormat("MMMM yyyy", Locale.getDefault()).format(parsedDate)

                                    JournalCalendarData(parsedDate, currentDay, startOffset, daysInMonth, weekStartIndex, todayDay, monthStr)
                                }
                                val sdf = remember { SimpleDateFormat("yyyy-MM-dd", Locale.US) }

                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(8.dp),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    IconButton(onClick = {
                                        val c = Calendar.getInstance()
                                        c.time = calData.parsedDate
                                        c.add(Calendar.MONTH, -1)
                                        selectJournalDate(sdf.format(c.time))
                                    }) { NfIcon(NfIcons.ARROW_LEFT, contentDescription = stringResource(R.string.previous_month)) }

                                    Text(calData.monthStr, fontWeight = FontWeight.Bold, fontSize = 16.sp)

                                    IconButton(onClick = {
                                        val c = Calendar.getInstance()
                                        c.time = calData.parsedDate
                                        c.add(Calendar.MONTH, 1)
                                        selectJournalDate(sdf.format(c.time))
                                    }) { NfIcon(NfIcons.ARROW_RIGHT, contentDescription = stringResource(R.string.next_month)) }
                                }

                                val weekDaysMondayFirst = listOf(
                                    stringResource(R.string.cal_weekday_mo),
                                    stringResource(R.string.cal_weekday_tu),
                                    stringResource(R.string.cal_weekday_we),
                                    stringResource(R.string.cal_weekday_th),
                                    stringResource(R.string.cal_weekday_fr),
                                    stringResource(R.string.cal_weekday_sa),
                                    stringResource(R.string.cal_weekday_su)
                                )
                                val weekDays = weekDaysMondayFirst.drop(calData.weekStartIndex) + weekDaysMondayFirst.take(calData.weekStartIndex)
                                Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), horizontalArrangement = Arrangement.SpaceEvenly) {
                                    weekDays.forEach {
                                        Text(it, fontSize = 12.sp, color = Color.Gray, modifier = Modifier.weight(1f), textAlign = TextAlign.Center)
                                    }
                                }
                                Spacer(Modifier.height(4.dp))

                                val totalCells = calData.startOffset + calData.daysInMonth
                                val numRows = (totalCells + 6) / 7

                                Column(Modifier.fillMaxWidth().padding(horizontal = 8.dp)) {
                                    for (r in 0 until numRows) {
                                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                                            for (c in 0 until 7) {
                                                val cellIdx = r * 7 + c
                                                if (cellIdx < calData.startOffset || cellIdx >= totalCells) {
                                                    Spacer(Modifier.weight(1f))
                                                } else {
                                                    val day = cellIdx - calData.startOffset + 1
                                                    val isSelected = day == calData.currentDay
                                                    val isToday = day == calData.todayDay
                                                    val dayData = ctxData.journalDaysInMonth.find { it.day == day.toUInt() }
                                                    val hasEntry = dayData != null

                                                    val bgColor = if (isSelected) MaterialTheme.colorScheme.primary else Color.Transparent
                                                    val contentColor = if (isSelected) MaterialTheme.colorScheme.onPrimary 
                                                                       else if (hasEntry) {
                                                                           if (dayData.colors.size == 1) parseHexColor(dayData.colors[0])
                                                                           else Color(0xFFE91E63)
                                                                       }
                                                                       else if (isToday) MaterialTheme.colorScheme.primary 
                                                                       else MaterialTheme.colorScheme.onSurface

                                                    val fontWeight = if (isSelected || isToday || hasEntry) FontWeight.Bold else FontWeight.Normal

                                                    Box(
                                                        modifier = Modifier
                                                            .weight(1f)
                                                            .aspectRatio(1f)
                                                            .padding(2.dp)
                                                            .clip(CircleShape)
                                                            .background(bgColor)
                                                            .clickable {
                                                                val clickedCal = Calendar.getInstance()
                                                                clickedCal.time = calData.parsedDate
                                                                clickedCal.set(Calendar.DAY_OF_MONTH, day)
                                                                selectJournalDate(sdf.format(clickedCal.time))
                                                                // Picked a specific day to view; get out of its way.
                                                                scope.launch { drawerState.close() }
                                                            },
                                                        contentAlignment = Alignment.Center
                                                    ) {
                                                        Text(day.toString(), color = contentColor, fontWeight = fontWeight, fontSize = 14.sp)
                                                        if (isToday && !isSelected) {
                                                            Box(Modifier.fillMaxSize().border(1.dp, MaterialTheme.colorScheme.primary, CircleShape))
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }

                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(8.dp),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    Button(
                                        onClick = {
                                            val c = Calendar.getInstance()
                                            c.time = calData.parsedDate
                                            c.add(Calendar.DAY_OF_MONTH, -1)
                                            selectJournalDate(sdf.format(c.time))
                                            scope.launch { drawerState.close() }
                                        },
                                        colors = ButtonDefaults.buttonColors(containerColor = Color.Transparent, contentColor = MaterialTheme.colorScheme.onSurface),
                                        contentPadding = PaddingValues(0.dp)
                                    ) { Text("< ${stringResource(R.string.journal_yesterday)}", fontSize = 12.sp) }

                                    Button(
                                        onClick = {
                                            selectJournalDate(sdf.format(Date()))
                                            scope.launch { drawerState.close() }
                                        },
                                        colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.primaryContainer, contentColor = MaterialTheme.colorScheme.onPrimaryContainer),
                                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp)
                                    ) { Text(stringResource(R.string.journal_today), fontSize = 12.sp) }

                                    Button(
                                        onClick = {
                                            val c = Calendar.getInstance()
                                            c.time = calData.parsedDate
                                            c.add(Calendar.DAY_OF_MONTH, 1)
                                            selectJournalDate(sdf.format(c.time))
                                            scope.launch { drawerState.close() }
                                        },
                                        colors = ButtonDefaults.buttonColors(containerColor = Color.Transparent, contentColor = MaterialTheme.colorScheme.onSurface),
                                        contentPadding = PaddingValues(0.dp)
                                    ) { Text("${stringResource(R.string.journal_tomorrow)} >", fontSize = 12.sp) }
                                }

                                HorizontalDivider(Modifier.padding(vertical = 8.dp))

                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    modifier = Modifier.fillMaxWidth().padding(8.dp)
                                ) {
                                    Text(stringResource(R.string.wiki_index), fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
                                    IconButton(onClick = {
                                        scope.launch(Dispatchers.IO) {
                                            val fallbackHref = tabs.getOrNull(pagerState.currentPage)?.isWriteTarget ?: defaultCalHref ?: "local://default"
                                            val href = journalSelectedHref ?: fallbackHref
                                            val uid = api.createWikiPage("", href, null)
                                            journalWikiUid = uid
                                            journalWikiTitle = ""
                                            // Collapse the sidebar so the user can start
                                            // typing in the new page immediately.
                                            newPageFocusToken++
                                            withContext(Dispatchers.Main) { drawerState.close() }
                                            // Refresh so the new page appears in the
                                            // sidebar list right away.
                                            updateTaskList()
                                            triggerBackgroundSync(context, api)
                                        }
                                    }) {
                                        NfIcon(NfIcons.NEW_FILE, contentDescription = stringResource(R.string.journal_new_page))
                                    }
                                }
                            }

                            items(viewData.journalPages) { page ->
                                val indent = (page.depth.toInt() * 12).dp
                                val isTask = page.isTask
                
                                val iconChar = if (isTask) {
                                    if (page.hasChildren) {
                                        if (page.isExpanded) NfIcons.ARROW_EXPAND_DOWN else NfIcons.ARROW_EXPAND_UP
                                    } else {
                                        NfIcons.JOURNAL
                                    }
                                } else {
                                    if (page.isExpanded) NfIcons.ARROW_EXPAND_DOWN else NfIcons.ARROW_EXPAND_UP
                                }
                
                                val color = if (isTask) {
                                    calendars.find { it.href == page.calendarHref }?.color?.let { parseHexColor(it) } ?: Color.Gray
                                } else {
                                    Color.Gray
                                }
                
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable {
                                            if (isTask) {
                                                journalWikiUid = page.uid
                                                journalWikiTitle = page.title
                                                // Opened a page from the sidebar; get out of its way.
                                                scope.launch { drawerState.close() }
                                            } else if (!page.isContext) {
                                                // Section headers ("Pages", "Timeline", ...) toggle via
                                                // expanded-tags; context rows are not collapsible (like the TUI).
                                                onToggleCollapse(page.uid)
                                            }
                                        }
                                        .padding(start = 8.dp + indent, end = 8.dp, top = 8.dp, bottom = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    if (isTask && page.hasChildren) {
                                        IconButton(
                                            onClick = {
                                                scope.launch(Dispatchers.IO) {
                                                    api.dispatch(AppIntent.ToggleTreeCollapse(page.uid))
                                                    onDataChanged()
                                                }
                                            },
                                            modifier = Modifier.size(24.dp).padding(0.dp)
                                        ) {
                                            NfIcon(iconChar, 14.sp, color, contentDescription = stringResource(if (page.isExpanded) R.string.collapse else R.string.expand))
                                        }
                                    } else {
                                        NfIcon(iconChar, 14.sp, color)
                                    }
                                    Spacer(Modifier.width(8.dp))
                                    Text(page.title, fontSize = 14.sp, fontWeight = if (page.uid == journalWikiUid) FontWeight.Bold else FontWeight.Normal)
                                }
                            }
                        }
                        item {
                            Box(
                                modifier = Modifier.fillMaxWidth().heightIn(min = 150.dp).padding(vertical = 32.dp),
                                contentAlignment = Alignment.Center
                            ) {
                                Image(
                                    painter = painterResource(id = R.drawable.ic_launcher_foreground),
                                    contentDescription = "Cfait Logo",
                                    modifier = Modifier.size(120.dp),
                                    contentScale = ContentScale.Fit
                                )
                            }
                        }
                    }
                }
            }
        },
    ) {
        // Wrap everything in a Box to overlay the Edge Detector
        Box(Modifier.fillMaxSize()) {

            val tabsContent: @Composable () -> Unit = {
                AnimatedVisibility(
                    visible = showTabs && tabs.isNotEmpty(),
                    enter = expandVertically(),
                    exit = shrinkVertically()
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(40.dp)
                            .background(MaterialTheme.colorScheme.surface),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        // The leftmost sticky section (All and/or Custom)
                        Row(modifier = Modifier.wrapContentWidth(), verticalAlignment = Alignment.CenterVertically) {
                            val allTabIdx = tabs.indexOfFirst { it.id == "ALL" }
                            if (allTabIdx >= 0) {
                                val isAllSelected = pagerState.currentPage == allTabIdx
                                IconButton(
                                    onClick = { scope.launch { pagerState.animateScrollToPage(allTabIdx) } }
                                ) {
                                    NfIcon(
                                        NfIcons.DATABASE,
                                        size = 18.sp,
                                        color = if (isAllSelected) MaterialTheme.colorScheme.primary else Color.Gray,
                                        contentDescription = stringResource(R.string.all_tasks)
                                    )
                                }
                            }

                            val customTabIdx = tabs.indexOfFirst { it.id == "CUSTOM" }
                            if (customTabIdx >= 0) {
                                val isCustomSelected = pagerState.currentPage == customTabIdx
                                IconButton(
                                    onClick = { scope.launch { pagerState.animateScrollToPage(customTabIdx) } }
                                ) {
                                    NfIcon(
                                        NfIcons.DATABASE_EYE_OUTLINE,
                                        size = 18.sp,
                                        color = if (isCustomSelected) MaterialTheme.colorScheme.primary else Color.Gray,
                                        contentDescription = stringResource(R.string.custom_view)
                                    )
                                }
                            }
                        }

                        // Divider
                        Box(
                            modifier = Modifier.width(1.dp).fillMaxHeight(0.6f)
                                .background(Color.Gray.copy(alpha = 0.3f))
                        )

                        // Scrollable individual calendars
                        val firstScrollableIdx = tabs.indexOfFirst { it.id != "CUSTOM" && it.id != "ALL" }
                        if (firstScrollableIdx >= 0) {
                            PrimaryScrollableTabRow(
                                selectedTabIndex = if (pagerState.currentPage >= firstScrollableIdx) pagerState.currentPage - firstScrollableIdx else 0,
                                edgePadding = 0.dp,
                                containerColor = Color.Transparent,
                                modifier = Modifier.weight(1f),
                                divider = {},
                                indicator = {
                                    val scrollableCount = tabs.size - firstScrollableIdx
                                    val indicatorIndex = (pagerState.currentPage - firstScrollableIdx).coerceIn(
                                        0,
                                        scrollableCount - 1
                                    )
                                    TabRowDefaults.PrimaryIndicator(
                                        modifier = Modifier.tabIndicatorOffset(indicatorIndex),
                                        color = tabs.getOrNull(pagerState.currentPage)?.color ?: activeColor
                                    )
                                }
                            ) {
                                tabs.drop(firstScrollableIdx).forEachIndexed { index, tab ->
                                    val actualPage = index + firstScrollableIdx
                                    val targetColor = tab.color ?: MaterialTheme.colorScheme.onSurface

                                    Tab(
                                        selected = pagerState.currentPage == actualPage,
                                        onClick = { scope.launch { pagerState.animateScrollToPage(actualPage) } },
                                        modifier = Modifier.padding(horizontal = 0.dp),
                                        text = {
                                            Text(
                                                text = tab.name,
                                                color = if (pagerState.currentPage == actualPage) targetColor else Color.Gray,
                                                fontWeight = if (pagerState.currentPage == actualPage) FontWeight.Bold else FontWeight.Normal,
                                                fontSize = 14.sp
                                            )
                                        }
                                    )
                                }
                            }
                        }
                    }
                }
            }

            val headerTitle: @Composable () -> Unit = {
                val currentTab = tabs.getOrNull(pagerState.currentPage)
                val isCustom = currentTab?.id == "CUSTOM"
                val isAll = currentTab?.id == "ALL"

                val writeCalHref = currentTab?.isWriteTarget ?: localDefaultCalHref
                val activeCalHref = if (sidebarTab == 4) {
                    journalSelectedHref ?: writeCalHref ?: "local://default"
                } else {
                    writeCalHref
                }
                
                val displayCal = calendars.find { it.href == activeCalHref } ?: calendars.firstOrNull()

                val headerName = displayCal?.name ?: stringResource(R.string.local_label)
                val headerColor = displayCal?.color?.let { parseHexColor(it) } ?: MaterialTheme.colorScheme.onSurface

                val displayName = when {
                    sidebarTab == 4 -> headerName
                    isAll -> "$headerName etc."
                    isCustom -> headerName // Dots appended below
                    else -> currentTab?.name ?: headerName
                }

                val activeCount = remember(tasks, currentTab) {
                    if (currentTab != null) {
                        tasks.count { !it.task.isDone && it.task.calendarHref in currentTab.hrefs }
                    } else 0
                }
                val countText = if (tasks.isNotEmpty() && activeCount > 0) "($activeCount)" else ""

                val textMeasurer = rememberTextMeasurer()
                val density = LocalDensity.current

                BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
                    val maxWidth = constraints.maxWidth.toFloat()

                    val textStyle = LocalTextStyle.current.copy(fontSize = 18.sp)
                    val smallTextStyle = LocalTextStyle.current.copy(
                        fontSize = 13.sp,
                        color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.5f)
                    )

                    val nameResult =
                        textMeasurer.measure(text = displayName, style = textStyle.copy(color = headerColor))
                    val countResult = textMeasurer.measure(
                        text = if (countText.isNotEmpty()) " $countText" else "",
                        style = smallTextStyle
                    )
                    val plusResult = textMeasurer.measure(text = "+", style = smallTextStyle)
                    val dotsResult = textMeasurer.measure(text = "...", style = smallTextStyle)

                    val iconSizePx = with(density) { 28.dp.toPx() }
                    val spacerAfterIconPx = with(density) { 8.dp.toPx() }
                    val safetyMarginPx = with(density) { 16.dp.toPx() }

                    val availableForPlus =
                        maxWidth - iconSizePx - spacerAfterIconPx - nameResult.size.width - countResult.size.width - safetyMarginPx
                    val maxVisiblePlus = if (availableForPlus > 0 && plusResult.size.width > 0) {
                        (availableForPlus / plusResult.size.width).toInt()
                    } else 0

                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.clickable {
                            scope.launch {
                                val currentTabId = tabs.getOrNull(pagerState.currentPage)?.id
                                val targetWriteHref = displayCal?.href ?: localDefaultCalHref
                                val writeCalIdx = tabs.indexOfFirst { it.id == targetWriteHref }

                                if (currentTabId == targetWriteHref) {
                                    // Already isolated. Toggle back to Custom or All.
                                    val customIdx = tabs.indexOfFirst { it.id == "CUSTOM" }
                                    val allIdx = tabs.indexOfFirst { it.id == "ALL" }
                                    if (customIdx >= 0) {
                                        pagerState.animateScrollToPage(customIdx)
                                    } else if (allIdx >= 0) {
                                        pagerState.animateScrollToPage(allIdx)
                                    }
                                } else if (writeCalIdx >= 0) {
                                    // On All/Custom. Jump to isolated collection.
                                    pagerState.animateScrollToPage(writeCalIdx)
                                }
                            }
                        }
                    ) {
                        Image(
                            painter = painterResource(id = R.drawable.ic_launcher_foreground),
                            contentDescription = null,
                            modifier = Modifier.size(28.dp)
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(text = displayName, maxLines = 1, overflow = TextOverflow.Ellipsis, color = headerColor)

                        // Render the colored +++ for Custom tab
                        if (isCustom && sidebarTab != 4) {
                            val otherVisible =
                                calendars.filter { it.href in currentTab.hrefs && it.href != writeCalHref }
                            if (otherVisible.isNotEmpty()) {
                                if (otherVisible.size <= maxVisiblePlus) {
                                    otherVisible.forEach { cal ->
                                        val c = cal.color?.let { parseHexColor(it) } ?: Color.Gray
                                        Text(text = "+", color = c, fontSize = 13.sp)
                                    }
                                } else {
                                    val spaceWithDots = availableForPlus - dotsResult.size.width
                                    val fitWithDots = if (spaceWithDots > 0 && plusResult.size.width > 0) {
                                        (spaceWithDots / plusResult.size.width).toInt()
                                    } else 0
                                    val visibleCount = fitWithDots.coerceAtLeast(0)

                                    otherVisible.take(visibleCount).forEach { cal ->
                                        val c = cal.color?.let { parseHexColor(it) } ?: Color.Gray
                                        Text(text = "+", color = c, fontSize = 13.sp)
                                    }
                                    ColoredOverflowDots()
                                }
                            }
                        }

                        if (countText.isNotEmpty()) {
                            Text(
                                text = " $countText",
                                fontSize = 13.sp,
                                color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.5f),
                                maxLines = 1
                            )
                        }
                    }
                }
            }

            val actionBarContent: @Composable () -> Unit = {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy((-12).dp)
                ) {
                    IconButton(onClick = {
                        if (sidebarTab == 4) sidebarTab = 0
                        jumpToRandomTask()
                    }) { NfIcon(currentRandomIcon, 20.sp, contentDescription = stringResource(R.string.jump_to_random_task)) }
                    if (showQuickFilter) {
                        val isActive = searchQuery.contains(quickFilterTerm)
                        val qfColor =
                            if (isActive) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface
                        IconButton(onClick = {
                            if (sidebarTab == 4) sidebarTab = 0
                            if (isActive) {
                                searchQueryState.setTextAndPlaceCursorAtEnd(searchQuery.replace(quickFilterTerm, "").trim())
                            } else {
                                searchQueryState.setTextAndPlaceCursorAtEnd(
                                    if (searchQuery.isEmpty()) quickFilterTerm else "$quickFilterTerm $searchQuery"
                                )
                            }
                            isSearchActive = true
                            keyboardController?.hide()
                            updateTaskList()
                        }) {
                            NfIcon(parseIcon(quickFilterIcon), 18.sp, color = qfColor, contentDescription = stringResource(R.string.toggle_quick_filter, quickFilterTerm))
                        }
                    }
                    IconButton(onClick = {
                        if (sidebarTab == 4) sidebarTab = 0
                        isSearchActive = !isSearchActive
                        if (!isSearchActive) {
                            searchQueryState.clearText()
                            keyboardController?.hide()
                            updateTaskList()
                        }
                    }) {
                        val searchIconColor = when {
                            isSearchActive -> MaterialTheme.colorScheme.onSurface
                            searchQuery.isNotBlank() && tasks.isEmpty() -> Color(0xFFE53935) // Red
                            searchQuery.isNotBlank() -> Color(0xFF43A047) // Green
                            else -> MaterialTheme.colorScheme.onSurface
                        }
                        NfIcon(
                            if (isSearchActive) NfIcons.SEARCH_STOP else NfIcons.SEARCH,
                            18.sp,
                            color = searchIconColor,
                            contentDescription = stringResource(if (isSearchActive) R.string.close_search else R.string.search)
                        )
                    }

                    if (isLoading || isManualSyncing || activeOpCount > 0 || isPullRefreshing) {
                        Box(modifier = Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(24.dp),
                                strokeWidth = 2.dp
                            )
                        }
                    } else {
                        // Same semantics as the desktop GUI: spinner while syncing,
                        // amber SYNC_OFF when changes are merely queued, red SYNC_ALERT
                        // only on an actual sync failure, plain REFRESH when synced.
                        val (icon, iconColor) = when {
                            lastSyncFailed || syncErrorDetail != null -> Pair(NfIcons.SYNC_ALERT, Color(0xFFEB0000))
                            localHasUnsynced -> Pair(NfIcons.SYNC_OFF, Color(0xFFFFB300))
                            else -> Pair(NfIcons.REFRESH, MaterialTheme.colorScheme.onSurface)
                        }
                        // Tap to sync; long-press to see why the last sync failed
                        // (persisted in journal.json, so it survives restarts).
                        Box(
                            modifier = Modifier
                                .size(48.dp)
                                .combinedClickable(
                                    onClick = { handleRefresh() },
                                    onLongClick = {
                                        scope.launch(Dispatchers.IO) {
                                            syncErrorDetail = api.lastSyncError()
                                            showSyncErrorDialog = true
                                        }
                                    }
                                ),
                            contentAlignment = Alignment.Center
                        ) {
                            NfIcon(
                                icon,
                                18.sp,
                                color = iconColor,
                                contentDescription = stringResource(if (lastSyncFailed || syncErrorDetail != null) R.string.sync_failed_retry else R.string.sync)
                            )
                        }
                    }
                    IconButton(onClick = onSettings) {
                        Image(
                            painter = painterResource(id = R.drawable.gnome_settings_help_icons),
                            contentDescription = stringResource(R.string.settings),
                            modifier = Modifier.size(24.dp)
                        )
                    }
                }
            }

            val topBarContent: @Composable () -> Unit = {
                Column {
                    TopAppBar(
                        title = {
                            if (focusedTaskUid != null) {
                                val focusedTask = tasks.find { it.task.uid == focusedTaskUid }
                                val titleText = focusedTask?.task?.summary ?: stringResource(R.string.focus_hide_others)
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    NfIcon(NfIcons.FOCUS_FIELD, 20.sp, MaterialTheme.colorScheme.primary)
                                    Spacer(Modifier.width(8.dp))
                                    Text(titleText, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                }
                            } else {
                                headerTitle()
                            }
                        },
                        navigationIcon = {
                            if (focusedTaskUid != null) {
                                IconButton(onClick = { scope.launch(Dispatchers.IO) { api.dispatch(AppIntent.FocusTaskTree(null)); updateTaskList() } }) {
                                    NfIcon(NfIcons.BACK, 20.sp, contentDescription = stringResource(R.string.exit_focus))
                                }
                            } else {
                                IconButton(onClick = { scope.launch { drawerState.open() } }) {
                                    NfIcon(
                                        NfIcons.MENU,
                                        20.sp,
                                        contentDescription = stringResource(R.string.open_menu)
                                    )
                                }
                            }
                        },
                        actions = {
                            actionBarContent()
                        },
                        windowInsets = if (actionBarPosition == "bottom") WindowInsets(0, 0, 0, 0) else TopAppBarDefaults.windowInsets,
                    )
                    if (isSearchActive) {
                        LaunchedEffect(isSearchActive) {
                            // A tiny delay ensures the TextField is fully laid out in the Compose tree
                            delay(50)
                            try {
                                searchFocusRequester.requestFocus()
                                keyboardController?.show()
                            } catch (e: Exception) {
                            }
                        }
                        TextField(
                            state = searchQueryState,
                            placeholder = { Text(stringResource(R.string.search_placeholder), fontSize = 14.sp) },
                            lineLimits = TextFieldLineLimits.SingleLine,
                            textStyle = LocalTextStyle.current.copy(fontSize = 14.sp),
                            outputTransformation = remember(isDark) {
                                SmartSyntaxTransformation(
                                    api,
                                    isDark,
                                    true
                                ).asOutputTransformation()
                            },
                            colors = TextFieldDefaults.colors(
                                focusedContainerColor = MaterialTheme.colorScheme.surfaceVariant,
                                unfocusedContainerColor = MaterialTheme.colorScheme.surfaceVariant,
                                focusedIndicatorColor = Color.Transparent,
                                unfocusedIndicatorColor = Color.Transparent
                            ),
                            shape = RoundedCornerShape(8.dp),
                            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp)
                                .focusRequester(searchFocusRequester),
                        )
                    }
                }
            }

            Scaffold(
                topBar = {
                    Column {
                        if (actionBarPosition != "bottom") topBarContent()
                        if (tabPosition == "top") tabsContent()
                    }
                },
                bottomBar = {
                    Column {
                        SnackbarHost(
                            hostState = snackbarHostState,
                            snackbar = { snackbarData ->
                                Snackbar(
                                    snackbarData = snackbarData,
                                    containerColor = MaterialTheme.colorScheme.inverseSurface.copy(alpha = 0.85f),
                                    contentColor = MaterialTheme.colorScheme.inverseOnSurface,
                                    actionColor = MaterialTheme.colorScheme.inversePrimary,
                                    shape = RoundedCornerShape(4.dp),
                                    modifier = Modifier.border(1.dp, MaterialTheme.colorScheme.outline.copy(alpha = 0.5f), RoundedCornerShape(4.dp))
                                )
                            }
                        )
                        if (actionBarPosition == "bottom") {
                            topBarContent()
                        }
                        if (tabPosition == "bottom") {
                            tabsContent()
                        }
                        if (sidebarTab != 4) {
                            if (creatingChildTask != null) {
                            Surface(
                                color = MaterialTheme.colorScheme.tertiaryContainer,
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Row(modifier = Modifier.padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
                                    NfIcon(NfIcons.CHILD, 16.sp, MaterialTheme.colorScheme.onTertiaryContainer)
                                    Spacer(Modifier.width(8.dp))
                                    Text(
                                        stringResource(R.string.new_child_of, creatingChildTask.task.summary),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onTertiaryContainer,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f)
                                    )
                                    IconButton(
                                        onClick = { childLockActive = !childLockActive },
                                        modifier = Modifier.size(24.dp)
                                    ) {
                                        NfIcon(
                                            NfIcons.PLUS_LOCK,
                                            16.sp,
                                            if (childLockActive) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onTertiaryContainer.copy(
                                                alpha = 0.5f
                                            ),
                                            contentDescription = stringResource(if (childLockActive) R.string.unlock else R.string.lock)
                                        )
                                    }
                                    Spacer(Modifier.width(4.dp))
                                    IconButton(
                                        onClick = { creatingChildUid = null; childLockActive = false },
                                        modifier = Modifier.size(24.dp)
                                    ) { NfIcon(NfIcons.CROSS, 16.sp, MaterialTheme.colorScheme.onTertiaryContainer, contentDescription = stringResource(R.string.clear)) }
                                }
                            }
                        } else if (yankedTask != null) {
                            Surface(
                                color = MaterialTheme.colorScheme.secondaryContainer,
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Row(modifier = Modifier.padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
                                    NfIcon(NfIcons.LINK, 16.sp, MaterialTheme.colorScheme.onSecondaryContainer)
                                    Spacer(Modifier.width(8.dp))
                                    Text(
                                        stringResource(R.string.yanked_label) + " " + yankedTask.task.summary,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSecondaryContainer,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f)
                                    )
                                    IconButton(
                                        onClick = { yankLockActive = !yankLockActive },
                                        modifier = Modifier.size(24.dp)
                                    ) {
                                        NfIcon(
                                            NfIcons.LINK_LOCK,
                                            16.sp,
                                            if (yankLockActive) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSecondaryContainer.copy(
                                                alpha = 0.5f
                                            ),
                                            contentDescription = stringResource(if (yankLockActive) R.string.unlock else R.string.lock)
                                        )
                                    }
                                    Spacer(Modifier.width(4.dp))
                                    IconButton(
                                        onClick = { yankedUid = null; yankLockActive = false },
                                        modifier = Modifier.size(24.dp)
                                    ) { NfIcon(NfIcons.CROSS, 16.sp, MaterialTheme.colorScheme.onSecondaryContainer, contentDescription = stringResource(R.string.clear)) }
                                }
                            }
                        }
                        Surface(tonalElevation = 3.dp) {
                            Column(Modifier.padding(16.dp).navigationBarsPadding().imePadding()) {

                                AnimatedVisibility(visible = isCreateExpanded) {
                                    Column {
                                        OutlinedTextField(
                                            state = newDescriptionText,
                                            inputTransformation = InputTransformation.listAutoIndent(api),
                                            placeholder = {
                                                Text(
                                                    stringResource(R.string.notes_create_subtasks_placeholder),
                                                    fontSize = 14.sp
                                                )
                                            },
                                            modifier = Modifier.fillMaxWidth().heightIn(min = 120.dp, max = 250.dp),
                                            textStyle = TextStyle(fontSize = 14.sp),
                                            outputTransformation = remember(isDark) { MarkdownTransformation(isDark, api).asOutputTransformation() },
                                        )
                                        CursorContextBanner(api, newDescriptionText, creatingChildUid, onNavigate = onTaskClick)
                                        Spacer(Modifier.height(8.dp))
                                    }
                                }

                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Column(modifier = Modifier.weight(1f)) {
                                        OutlinedTextField(
                                            state = newTaskText,
                                            placeholder = { Text("${stringResource(R.string.example_buy_cat_food)} !1 @tomorrow") },
                                            modifier = Modifier.fillMaxWidth().focusRequester(newTaskFocusRequester),
                                            lineLimits = TextFieldLineLimits.SingleLine,
                                            outputTransformation = remember(isDark) {
                                                SmartSyntaxTransformation(
                                                    api,
                                                    isDark
                                                ).asOutputTransformation()
                                            },
                                            keyboardOptions = KeyboardOptions.Default.copy(imeAction = ImeAction.Send),
                                            onKeyboardAction = { _ ->
                                                if (newTaskText.text.toString().isNotBlank()) handleAddTaskWithGeo(
                                                    newTaskText.text.toString(), newDescriptionText.text.toString()
                                                )
                                            },
                                        )
                                        CursorContextBanner(api, newTaskText, creatingChildUid, onNavigate = onTaskClick)
                                    }

                                    AnimatedVisibility(visible = isCreateExpanded) {
                                        val canSave = newTaskText.text.toString().isNotBlank()
                                        Row {
                                            Spacer(Modifier.width(8.dp))
                                            IconButton(
                                                onClick = {
                                                    if (canSave) {
                                                        handleAddTaskWithGeo(newTaskText.text.toString(), newDescriptionText.text.toString())
                                                    }
                                                },
                                                enabled = canSave,
                                                modifier = Modifier.size(48.dp)
                                            ) {
                                                NfIcon(
                                                    NfIcons.SAVE_AS,
                                                    22.sp,
                                                    if (canSave) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.5f),
                                                    contentDescription = stringResource(R.string.add)
                                                )
                                            }
                                        }
                                    }

                                    Spacer(Modifier.width(8.dp))

                                    IconButton(
                                        onClick = { isCreateExpanded = !isCreateExpanded },
                                        modifier = Modifier.size(48.dp)
                                    ) {
                                        NfIcon(
                                            if (isCreateExpanded) NfIcons.ARROW_DOWN else NfIcons.DETAILED_TRIANGLE,
                                            20.sp,
                                            MaterialTheme.colorScheme.primary,
                                            contentDescription = stringResource(if (isCreateExpanded) R.string.show_less else R.string.show_more)
                                        )
                                    }
                                }
                            }
                        }
                        }
                    }
                }
            ) { padding ->
                Box(
                    Modifier
                        .padding(padding)
                        .fillMaxSize()
                        .pointerInput(Unit) {
                            val edgeWidthPx = 40.dp.toPx()
                            val touchSlop = viewConfiguration.touchSlop

                            awaitEachGesture {
                                val down = awaitFirstDown(requireUnconsumed = false)

                                // Only intercept if drawer is closed and touch is on the left edge
                                if (!drawerState.isClosed || down.position.x > edgeWidthPx) {
                                    return@awaitEachGesture
                                }

                                var dragX = 0f
                                var dragY = 0f

                                while (true) {
                                    val event = awaitPointerEvent(PointerEventPass.Initial)
                                    val change = event.changes.firstOrNull()

                                    if (change == null || !change.pressed) break

                                    dragX += (change.position.x - change.previousPosition.x)
                                    dragY += (change.position.y - change.previousPosition.y)

                                    // Check if we broke the minimum distance to be considered a deliberate swipe
                                    if (abs(dragX) > touchSlop || abs(dragY) > touchSlop) {
                                        // If it's horizontal and moving right
                                        if (dragX > touchSlop && abs(dragX) > abs(dragY)) {
                                            scope.launch { drawerState.open() }
                                            change.consume()

                                            // Keep consuming events until finger is lifted so the Pager is completely blinded to this gesture
                                            while (true) {
                                                val nextEvent = awaitPointerEvent(PointerEventPass.Initial)
                                                val nextChange = nextEvent.changes.firstOrNull()
                                                if (nextChange == null || !nextChange.pressed) break
                                                nextChange.consume()
                                            }
                                        }
                                        // Break out and let the Pager take over if it was a left swipe or a vertical scroll
                                        break
                                    }
                                }
                            }
                        }
                ) {
                    Column(Modifier.fillMaxSize()) {

                        // Export button only visible if currently on the local tab
                        val targetTabForExport = tabs.getOrNull(pagerState.targetPage)
                        val activeIsLocal = targetTabForExport?.id?.startsWith("local://") == true &&
                                targetTabForExport.id != "local://trash"

                        if (activeIsLocal && remoteCals.isNotEmpty()) {
                            FilledTonalButton(
                                onClick = { showExportSourceDialog = true },
                                modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
                                colors = ButtonDefaults.filledTonalButtonColors(
                                    containerColor = MaterialTheme.colorScheme.tertiaryContainer,
                                    contentColor = MaterialTheme.colorScheme.onTertiaryContainer
                                ),
                                contentPadding = PaddingValues(vertical = 8.dp),
                            ) {
                                NfIcon(NfIcons.EXPORT, 16.sp, MaterialTheme.colorScheme.onTertiaryContainer)
                                Spacer(Modifier.width(8.dp))
                                Text(stringResource(R.string.export_local_tasks_to_server))
                            }
                        }

                        PullToRefreshBox(
                            isRefreshing = isPullRefreshing,
                            onRefresh = { handlePullRefresh() },
                            modifier = Modifier.weight(1f),
                        ) {
                            if (sidebarTab == 4) {
                                val currentTab = tabs.getOrNull(pagerState.currentPage)
                                val fallbackHref = currentTab?.isWriteTarget ?: defaultCalHref ?: "local://default"
                                val activeHref = journalSelectedHref ?: fallbackHref
                                
                                JournalMainView(
                                    api = api,
                                    href = activeHref,
                                    calendars = calendars,
                                    onCollectionSelect = { selectedHref ->
                                        journalSelectedHref = selectedHref
                                    },
                                    viewData = viewData,
                                    journalDateStr = journalDateStr,
                                    journalWikiUid = journalWikiUid,
                                    journalWikiTitle = journalWikiTitle,
                                    focusTitleToken = newPageFocusToken,
                                    onDateChange = { d -> selectJournalDate(d) },
                                    onOpenWikiPage = { newUid, newTitle ->
                                        journalWikiUid = newUid
                                        journalWikiTitle = newTitle
                                        // A freshly created subpage: focus its title for immediate typing.
                                        newPageFocusToken++
                                    },
                                    onCloseWikiPage = {
                                        journalWikiUid = null
                                        journalWikiTitle = ""
                                    },
                                    onTaskClick = onTaskClick,
                                    onDataChanged = {
                                        updateTaskList()
                                        // Refresh the today-note home-screen widget after
                                        // a journal save (the editor debounces saves by
                                        // 1s, so this is not per keystroke).
                                        scope.launch { updateAllTodayNoteWidgets(context) }
                                        triggerBackgroundSync(context, api)
                                    },
                                    onToggleCollapse = onToggleCollapse
                                )
                            } else {
                                HorizontalPager(
                                    state = pagerState,
                                    modifier = Modifier.fillMaxSize(),
                                    key = { page -> tabs.getOrNull(page)?.id ?: "ALL_TASKS_$page" }
                                ) { page ->
                                    val currentTab = tabs.getOrNull(page)
                                    val pageKey = currentTab?.id ?: "ALL_TASKS"
                                    val pageListState = listStates.getOrPut(pageKey) { LazyListState() }

                                    // Instantaneous list resolution via highly-optimized cache merging
                                val pageTasks = remember(tasks, taskCache, currentTab) {
                                    if (currentTab == null) return@remember emptyList()

                                    val visibleUids = tabVisibleUids(tasks, currentTab)
                                    val liveTasks = ArrayList<StableTaskSummary>()
                                    val presentHrefs = HashSet<String>()

                                    // 1. Single-pass filter: O(N) time, zero intermediate list allocations
                                    for (task in tasks) {
                                        if (visibleUids.contains(task.task.uid)) {
                                            liveTasks.add(task)
                                            presentHrefs.add(task.task.calendarHref)
                                        }
                                    }

                                    // 2. Fast-path: If all requested calendars are in the live list, return immediately.
                                    // This preserves the Rust backend's perfect interleaved sorting 99% of the time.
                                    if (currentTab.hrefs.all { presentHrefs.contains(it) }) {
                                        liveTasks
                                    } else {
                                        // 3. Slow-path: User just swiped, backend hasn't fetched the new calendar yet (~50ms window).
                                        // We append the cached tasks to the bottom to prevent a blank screen.
                                        val result = ArrayList<StableTaskSummary>(liveTasks.size + 50)
                                        result.addAll(liveTasks)
                                        
                                        val seenUids = HashSet<String>()
                                        for (t in liveTasks) {
                                            seenUids.add(t.task.uid)
                                        }

                                        val missingHrefs = currentTab.hrefs - presentHrefs
                                        for (href in missingHrefs) {
                                            taskCache[href]?.let { cached -> 
                                                for (t in cached) {
                                                    if (seenUids.add(t.task.uid)) {
                                                        result.add(t)
                                                    }
                                                }
                                            }
                                        }
                                        result
                                    }
                                }

                                LazyColumn(
                                    state = pageListState,
                                    contentPadding = PaddingValues(bottom = 80.dp),
                                    modifier = Modifier.fillMaxSize(),
                                ) {
                                    items(pageTasks, key = { it.task.uid }) { stableTask ->
                                        if (!stableTask.task.uid.startsWith("virtual-")) {
                                            val calColor = calColorMap[stableTask.task.calendarHref] ?: Color.Gray
                                            TaskRow(
                                                task = stableTask,
                                                calColor = calColor,
                                                onToggle = { toggleTask(stableTask.task) },
                                                onAction = { act -> onTaskAction(act, stableTask.task) },
                                                onClick = onTaskClick,
                                                onWikiLink = { target, contextUid ->
                                                    scope.launch(Dispatchers.IO) {
                                                        try {
                                                            val targetUid = api.openWikiLink(target, contextUid, null)
                                                            onTaskClick(targetUid)
                                                        } catch (e: Exception) {
                                                            // Ignore
                                                        }
                                                    }
                                                },
                                                yankedUid = yankedUid,
                                                enabledCalendarCount = enabledCalendarCount,
                                                isHighlighted = stableTask.task.uid == highlightedUid,
                                                isCollapsed = stableTask.task.isCollapsed,
                                                onToggleCollapse = {
                                                    onTaskAction("toggle_collapse", stableTask.task)
                                                },
                                                highlightRegex = highlightRegex,
                                                highlightColor = highlightColor,
                                                strikethroughCompleted = strikethroughCompleted,
                                                showInlineDescriptions = showInlineDescriptions,
                                                dimFutureTasks = dimFutureTasks
                                            )
                                        } else {
                                            // Extract payload from uid: "virtual-expand-{payload}" or "virtual-collapse-{payload}"
                                            val parts = stableTask.task.uid.split("-", limit = 3)
                                            val key = if (parts.size >= 3) parts[2] else stableTask.task.uid
                                            VirtualTaskRow(task = stableTask.task) {
                                                expandedGroups =
                                                    if (expandedGroups.contains(key)) expandedGroups - key else expandedGroups + key
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                    if (showScrollToTop) {
                        FloatingActionButton(
                            onClick = {
                                isProgrammaticScroll = true
                                showScrollToTop = false
                                scope.launch { activeListState.animateScrollToItem(0); isProgrammaticScroll = false }
                            },
                            modifier = Modifier.align(Alignment.BottomEnd).navigationBarsPadding()
                                .offset(x = (-45).dp, y = 40.dp),
                            containerColor = Color.Transparent,
                        ) { NfIcon(scrollToTopIcon, 28.sp, color = Color(0xf2660000), contentDescription = stringResource(R.string.scroll_to_top)) }
                    }
                }
            }

            ConfettiOverlay(confettiTrigger)
        }
    }
}
