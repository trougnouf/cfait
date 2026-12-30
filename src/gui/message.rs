// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/gui/message.rs
// Messages for the GUI's Elm architecture.

use crate::client::RustyClient;
use crate::config::{AppTheme, Config, LogLevel};
use crate::gui::state::{ResizeDirection, SidebarMode};
use crate::model::{CalendarListEntry, Task as TodoTask};
use crate::system::{AlarmMessage, SystemEvent};
use iced::widget::text_editor;
use std::sync::Arc;
use tokio::sync::mpsc;

pub type LoadedResult = Result<
    (
        RustyClient,
        Vec<CalendarListEntry>,
        Vec<TodoTask>,
        Option<String>,
        Option<String>,
        Vec<(String, Vec<TodoTask>)>,
    ),
    String,
>;

pub type LocalLoadedResult = Result<(Vec<CalendarListEntry>, Vec<(String, Vec<TodoTask>)>), String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericField {
    SortDays,
    UrgentDays,
    UrgentPrio,
    DefaultPriority,
    StartGrace,
    TrashRetention,
    DefaultDurationGoal,
    MaxDoneRoots,
    MaxDoneSubtasks,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringField {
    SnoozeShort,
    SnoozeLong,
    AutoRefresh,
    QuickFilterTerm,
    QuickFilterIcon,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoolField {
    HideCompleted,
    HideFullyCompletedTags,
    HideAliasesInSidebar,
    SortStandardByPriority,
    SortTiebreakRecent,
    AutoReminders,
    CreateEventsForTasks,
    DeleteEventsOnCompletion,
    SessionsCountAsCompletions,
    ShowPriorityNumbers,
    ShowInlineDescriptions,
    SyncSettings,
    BlurWhenUnfocused,
    ShowQuickFilter,
    ShowCalendarsTab,
    ShowTagsTab,
    ShowLocationsTab,
    ShowGoalsTab,
    ShowJournalTab,
    ShowTaskGoalsInSidebar,
    SortCollectionsBySize,
    StrikethroughCompleted,
    DimFutureTasks,
    CelebrateCompletions,
    ObInsecure,
}

#[derive(Debug, Clone)]
pub enum Message {
    // --- Settings & Onboarding ---
    ObUrlChanged(String),
    ObLocalUrlChanged(String),
    ToggleObLocalUrl,
    ObUserChanged(String),
    ObPassChanged(String),
    ToggleObPasswordVisibility,
    ObAuthModeChanged(crate::config::AuthMode),
    ObOidcIssuerChanged(String),
    ObOidcClientIdChanged(String),
    OidcSignIn,
    OidcSignOut,
    OidcSignInResult(Result<crate::client::oidc::OidcTokenBundle, String>),
    SetTlsClientCertPath(String),
    SetTlsClientKeyPath(String),
    ToggleCalendarVisibility(String, bool),
    ToggleCalendarDisabled(String, bool),
    ObDefaultCalChanged(String),
    ObSubmit,
    OpenSettings,
    CancelSettings,
    ObSubmitOffline,

    // --- Input & Editing ---
    InputChanged(text_editor::Action),
    StartCreateWithDescription,
    DescriptionChanged(text_editor::Action),
    DescriptionIndent(bool),
    SearchChanged(text_editor::Action),
    ApplySearch(usize),
    ClearSearch,
    SetSearchTerm(String),
    SubmitTask,
    SaveTaskKeepEditing,
    SaveAndSwitchEditor,
    ToggleTask(usize),
    ToggleTaskShift(String),
    ShiftSpaceSelected,
    CompleteTree(String),
    DeleteTask(usize),
    EditTaskStart(usize),
    EditTaskTree(String),
    CancelEdit,
    ChangePriority(usize, i8),
    CancelTask(usize),
    EndRecurrence(String),
    StartTask(String),
    PauseTask(String),
    StopTask(String),

    // --- Keyboard Shortcuts (Stateless / Context-Aware) ---
    SelectNext,
    SelectPrev,
    SelectNextPage,
    SelectPrevPage,
    SelectFirst,
    SelectLast,
    ArrowRight,
    ArrowLeft,
    SidebarInteractSpace,
    SidebarInteractEnter,
    SelectJournalDate(chrono::NaiveDate),
    SelectJournalCollection(String),
    JournalContentChanged(text_editor::Action),
    JournalIndent(bool),
    FocusJournalEditor,
    SaveJournal(usize),
    DeleteSelected,
    ToggleSelected,
    EditSelected,
    EditSelectedDescription,
    PromoteSelected,
    DemoteSelected,
    YankSelected,
    EscapePressed,
    EscCaptured,
    KeyboardLinkChild,
    KeyboardCreateChild,
    KeyboardEditTree,
    StartAddSession(String),
    StartEditSession(String, usize),
    SessionInputChanged(iced::widget::text_editor::Action),
    SubmitSession,
    CancelAddSession,
    DeleteSession(String, usize),
    ToggleShowAllSessions(String),
    KeyboardAddSession,
    KeyboardToggleSessions,
    ClearAllFilters,
    KeyboardAddDependency,
    KeyboardAddRelation,
    KeyboardToggleTreeCollapse,
    KeyboardDuplicateTask,
    KeyboardDeleteTaskTree,
    KeyboardOpenLocations,
    KeyboardOpenUrl,
    KeyboardToggleDetails,
    Undo,
    Redo,
    ApplySuggestion(std::ops::Range<usize>, String),
    ApplySuggestionAt(std::ops::Range<usize>, usize),
    TabPressed(bool),
    EnterPressed,
    DuplicateTask(String),
    DeleteTaskTree(String),
    RestoreTask(String),
    ToggleActiveSelected,
    StopSelected,
    CancelSelected,
    ChangePrioritySelected(i8),
    ToggleHideCompletedToggle,
    CategoryMatchModeToggle,
    ToggleSortStandardByPriorityToggle,
    FocusInput,
    FocusSearch,
    Refresh,

    ZoomIn,
    ZoomOut,
    ZoomReset,
    ToggleQuickFilter,
    ToggleSidebar,
    ToggleEditorMaximize,

    // --- View & Filter ---
    OpenWikiLink(String, Option<String>),
    ToggleChildLock,
    ToggleYankLock,
    SetMinDuration(Option<u32>),
    SetMaxDuration(Option<u32>),
    ToggleIncludeUnsetDuration(bool),
    ToggleDetails(String),
    SidebarModeChanged(SidebarMode),
    SelectCalendar(String),
    IsolateCalendar(String),
    CategoryToggled(String),
    LocationToggled(String),
    OpenLocationCoords(String),
    LocationCoordsInput(String),
    SubmitLocationCoords,
    ClearLocationCoords,
    CancelLocationCoords,
    OpenCurrentLocation(String),
    CurrentLocationInput(String),
    SubmitCurrentLocation,
    ClearCurrentLocation,
    CancelCurrentLocation,
    ClearAllTags,
    ClearAllLocations,
    CategoryMatchModeChanged(bool),
    SetPausedSortBehavior(crate::config::PausedSortBehavior),
    SetSortPreset(crate::config::SortPreset),
    SetDateFormat(crate::config::DateFormat),
    SetCalendarSystem(crate::config::CalendarSystem),
    CycleFocus(bool),
    OpenHelp(crate::help::HelpTab),
    CloseHelp,
    SwitchHelpTab(bool),
    ToggleDoneGroup(String),
    ToggleTreeCollapse(String),
    SetTreeCollapse(String, bool),
    ToggleTagCollapse(String),
    ToggleLocationCollapse(String),

    // --- Navigation & Actions ---
    CopyToClipboard(String),
    CopyVersionToClipboard(String),
    VersionHoverExited,
    TogglePin(String),
    YankTask(String),
    StartCreateChild(String),
    AddDependency(String),
    AddRelatedTo(String),
    MakeChild(String),
    RemoveParent(String),
    RemoveDependency(String, String),
    RemoveRelatedTo(String, String),
    AliasKeyInput(String),
    AliasValueInput(String),
    AddAlias,
    EditAlias(String, String),
    CancelEditAlias,
    RemoveAlias(String),
    GoalKeyInput(String),
    GoalTargetInput(String),
    GoalTypeChanged(crate::config::GoalType),
    GoalAmountChanged(String),
    GoalUnitChanged(crate::config::IntervalUnit),
    AddGoal,
    EditGoal(String, crate::config::Goal),
    CancelEditGoal,
    RemoveGoal(String),
    StartMoveTask(String),
    CancelMoveTask,
    MoveTask(String, String),
    ToggleMoveTree(bool),
    MoveSelected,
    MigrateLocalTo(String, String),
    JumpToTag(String),
    JumpToLocation(String),
    JumpToTask(String),
    JumpToRandomTask,
    FocusSelected,
    ClearFocus,
    SnapToSelected {
        focus: bool,
    },
    TagHovered(Option<String>),
    FocusTag(String),
    FocusLocation(String),
    OpenUrl(String),
    CopyTaskUrl(String),
    OpenCoordinates(String),
    OpenLocations(String),
    TaskClick(usize, String),

    // --- System & Network Events ---
    ConfigLoaded(Result<Box<Config>, String>),
    ConfigUpdated(Box<Config>),
    /// A watched data/cache file changed on disk (another cfait instance wrote it).
    ExternalChangeDetected,
    /// Result of the disk reload triggered by `ExternalChangeDetected`.
    ExternalReloaded(
        Box<Config>,
        Vec<CalendarListEntry>,
        Vec<(String, Vec<TodoTask>)>,
    ),
    ThemeChanged(AppTheme),
    Loaded(LoadedResult),
    LocalLoaded(LocalLoadedResult),
    TasksRefreshed(Result<(String, Vec<TodoTask>), String>),
    RefreshedAll(Result<Vec<(String, Vec<TodoTask>)>, String>),
    /// Result of the alarm actor's just-in-time pre-fire fetch. Applied
    /// silently (no error banner, no loading state) so a background check
    /// never interrupts the UI.
    AlarmSyncFetched(Result<Vec<(String, Vec<TodoTask>)>, String>),
    MigrationComplete(Result<usize, String>),
    /// Result of the `:empty-trash` command (items purged, or the error).
    EmptyTrashResult(Result<usize, String>),
    FontLoaded(Result<(), String>),
    DismissError,
    DismissInfo(usize),
    ToggleAllCalendars(bool),
    Tick,
    SpinnerTick,
    ConfettiTick,
    InitBackgroundWorker(mpsc::Sender<crate::gui::async_ops::WorkerCommand>),
    BackgroundSyncComplete(Vec<TodoTask>),
    BackgroundSyncFailed(String),
    JournalSaved,

    // --- Window Management ---
    WindowDragged,
    MinimizeWindow,
    CloseWindow,
    WindowResized(iced::Size),
    WindowMaximized(bool),
    WindowFocused(bool),
    ApplyWindowResize(usize),
    ResizeStart(ResizeDirection),

    // --- Settings Input Fields ---
    SetLanguage(String),
    SetFirstDayOfWeek(crate::config::FirstDayOfWeek),
    JournalDateInputChanged(String),
    JournalDateInputSubmit,

    // --- Alarms & Reminders ---
    InitAlarmActor(mpsc::Sender<SystemEvent>),
    AlarmSignalReceived(Arc<AlarmMessage>),
    CompleteTaskFromAlarm(String, String),
    CancelTaskFromAlarm(String, String),
    SnoozeAlarm(String, String, u32),
    DismissAlarm(String, String),
    SnoozeCustomInput(String),
    SnoozeCustomSubmit(String, String),
    SetDefaultReminderTime(String),

    OpenJournalPage(String),
    CreateJournalPage,
    CreateJournalSubPage(String),
    JournalTitleInputChanged(String),
    ApplyJournalTitle(usize),
    ToggleArchivePage(String),

    // --- Context Menu ---
    OpenContextMenu(String, bool),
    CloseContextMenu,
    TogglePinnedAction(crate::config::TaskAction, bool),
    SetLogLevel(LogLevel),

    // --- Advanced Settings ---
    ToggleAdvancedSettings(bool),

    SetNumericField(NumericField, String),
    SetStringField(StringField, String),
    ToggleField(BoolField, bool),
    DeleteAllCalendarEvents,
    BackfillEventsComplete(Result<usize, String>),

    // --- Local Calendar & ICS ---
    ExportLocalIcs(String),
    ExportSaved(Result<std::path::PathBuf, String>),
    ImportLocalIcs(String),
    ImportCompleted(Result<String, String>),
    IcsFileLoaded(Result<(String, String), String>),
    IcsImportDialogCalendarSelected(String),
    IcsImportDialogCancel,
    IcsImportDialogConfirm,
    ConfirmDeleteAllDialog,
    CancelDeleteAll,
    ExecuteDeleteAll,
    AddLocalCalendar,
    DeleteLocalCalendar(String),
    LocalCalendarNameChanged(String, String),
    AddRemoteCalendar,
    RemoteCalendarNameChanged(String, String),
    SubmitRemoteCalendar(String),
    MoveCalendar(String, i8),
    RemoteCalendarUpdated(String, Result<(), String>),
    RemoteCalendarCreated(String, Result<String, String>),
    OpenColorPicker(String, iced::Color),
    CancelColorPicker,
    SubmitColorPicker(iced::Color),
}

impl Message {
    /// Messages that can arrive on their own, without any user interaction:
    /// timers, async load/sync results, file-watcher events, alarms and window
    /// events. An open context menu must stay open across these — while a
    /// refresh is in flight, for example, `SpinnerTick` fires every 150 ms.
    pub fn is_background(&self) -> bool {
        matches!(
            self,
            Message::Refresh
                | Message::ConfigLoaded(_)
                | Message::ConfigUpdated(_)
                | Message::ExternalChangeDetected
                | Message::ExternalReloaded(..)
                | Message::ThemeChanged(_)
                | Message::Loaded(_)
                | Message::LocalLoaded(_)
                | Message::TasksRefreshed(_)
                | Message::RefreshedAll(_)
                | Message::AlarmSyncFetched(_)
                | Message::MigrationComplete(_)
                | Message::EmptyTrashResult(_)
                | Message::FontLoaded(_)
                | Message::Tick
                | Message::SpinnerTick
                | Message::ConfettiTick
                | Message::InitBackgroundWorker(_)
                | Message::BackgroundSyncComplete(_)
                | Message::BackgroundSyncFailed(_)
                | Message::JournalSaved
                | Message::WindowDragged
                | Message::MinimizeWindow
                | Message::CloseWindow
                | Message::WindowResized(_)
                | Message::WindowMaximized(_)
                | Message::WindowFocused(_)
                | Message::ApplyWindowResize(_)
                | Message::ResizeStart(_)
                | Message::InitAlarmActor(_)
                | Message::AlarmSignalReceived(_)
                | Message::BackfillEventsComplete(_)
                | Message::ExportSaved(_)
                | Message::ImportCompleted(_)
                | Message::IcsFileLoaded(_)
                | Message::SnapToSelected { .. }
        )
    }
}
