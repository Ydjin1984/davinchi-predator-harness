using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using Avalonia.Threading;
using DaVinchi.Desktop.Services;
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Threading;
using System.Threading.Tasks;

namespace DaVinchi.Desktop;

public partial class MainWindow : Window
{
    private readonly BackendManager _backend = new();
    private ApiClient? _api;
    private readonly CancellationTokenSource _cts = new();
    private string? _sessionId;
    private string? _taskId;
    // A new chat is a draft until the first message creates a real session.
    // While it is a draft, refreshes must never auto-select an older session.
    private bool _draftChat;
    private bool _sessionsLoadedOnce;
    private bool _suppressSessionSelection;
    private long _contextBudget;
    private string _taskStatus = "IDLE";
    private string? _approvalId;
    private SelectableTextBlock? _assistantText;
    private Border? _assistantBubble;
    private readonly List<JsonElement> _tasks = new();
    private readonly List<JsonElement> _memories = new();
    private readonly List<JsonElement> _mcpServers = new();
    private readonly List<JsonElement> _providers = new();
    private string _language = "ru";
    private bool _streaming;
    private bool _sending;
    private bool _assistantCommitted;
    private TrayIcon? _tray;
    private DispatcherTimer? _hotkeyTimer;
    private bool _pttActive;
    private bool _exiting;
    private CancellationTokenSource? _sectionCts;
    private int _sectionLoadVersion;
    private bool _suppressAutoApproveToggle;
    private DebugWindow? _debugWindow;
    private string _assistantRaw = "";
    private string _workspace = "";
    private bool _fullFsAccess;
    private bool _suppressFullFsToggle;
    private bool _sidebarCollapsed;
    // Session delete buttons waiting for the second click.
    private readonly Dictionary<Button, DispatcherTimer> _deleteConfirm = new();
    private readonly List<string> _transcript = new();

    // Sections: a single settings menu replaces the old button grid in the
    // sidebar and the horizontal tab strip in the centre.
    private readonly Dictionary<string, (string Title, string Subtitle, int Index)> _sections = new();
    private readonly Dictionary<string, MenuItem> _sectionMenus = new();
    private readonly Dictionary<string, string> _sectionGlyphs = new();
    private string _activeSection = "chat";

    // Task queue of the selected session, shown under the session list.
    private readonly List<JsonElement> _allTasks = new();
    private readonly Dictionary<string, Border> _taskMarkers = new();
    private DispatcherTimer? _queueTimer;

    // Chat stream: follow new output only while the user is at the bottom.
    private bool _stickToBottom = true;
    private string _lastShownAssistant = "";
    private readonly HashSet<string> _seenMessageIds = new();
    private Border? _planCard;
    private StackPanel? _planStack;

    // Action feed: one card per tool call plus short notes for task boundaries.
    private readonly List<ActionCard> _actions = new();
    private readonly Dictionary<string, ActionCard> _actionCards = new();
    // Used skills in use order: the newest one is shown first and highlighted.
    private readonly List<string> _usedSkills = new();
    private readonly List<string> _availableSkills = new();
    private bool _replayingActions;
    private (long Input, long Output) _lastUsage;
    private long _lastContextTotal;

    // Streaming deltas are coalesced into a short timer tick. Updating a long
    // SelectableTextBlock on every token saturates the UI thread and starves
    // painting, so tool cards used to appear only when generation stopped.
    private readonly StringBuilder _deltaBuffer = new();
    private DispatcherTimer? _deltaTimer;
    private DispatcherTimer? _actionTicker;
    private readonly List<ChatAttachment> _pendingAttachments = new();
    private const string AttachOpen = "<attachments>";
    private const string AttachClose = "</attachments>";

    private static readonly JsonSerializerOptions DisplayJson = new()
    {
        WriteIndented = true,
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
    };

    private sealed class ChatAttachment
    {
        public string Name = "";
        public string Mime = "application/octet-stream";
        public long Size;
        public string Path = "";
        public bool Temporary;
    }

    private sealed class ActionCard
    {
        public string CallId = "";
        public string Tool = "";
        public string Args = "";
        public string Output = "";
        public bool IsError;
        public bool Finished;
        public long LatencyMs;
        public long InTokens;
        public long OutTokens;
        public long ArgTokens;
        public long ResultTokens;
        public long ContextTotal;
        public bool Live;
        public DateTime StartedAt = DateTime.UtcNow;
        public bool Expanded;
        public Border Root = null!;
        public TextBlock Header = null!;
        public TextBlock Duration = null!;
        public TextBlock Summary = null!;
        public TextBlock Meta = null!;
        public TextBlock Preview = null!;
        public Border Body = null!;
        public TextBlock ArgsTitle = null!;
        public SelectableTextBlock ArgsText = null!;
        public TextBlock ResultTitle = null!;
        public SelectableTextBlock ResultText = null!;
        // Approval is answered on the card itself, next to the call it blocks.
        public string ApprovalId = "";
        public TextBlock ApprovalText = null!;
        public StackPanel ApprovalRow = null!;
        public bool Waiting;
        // A stored request of a finished task: shown as history, not as a prompt.
        public bool Archived;
    }

    public MainWindow()
    {
        var logDir = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "davinchi", "DaVinchiDictator", "data", "logs");
        DebugLog.Init(logDir);
        DebugLog.Write("INFO", "MainWindow constructing");
        InitializeComponent();
        InitSections();
        _queueTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(500) };
        _queueTimer.Tick += async (_, _) =>
        {
            _queueTimer!.Stop();
            await LoadTaskQueueAsync();
        };
        _deltaTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(60) };
        _deltaTimer.Tick += (_, _) => FlushAssistantDelta();
        _actionTicker = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(500) };
        _actionTicker.Tick += (_, _) => UpdateRunningDurations();
        _actionTicker.Start();
        DragDrop.SetAllowDrop(ChatPanel, true);
        ChatPanel.AddHandler(DragDrop.DragOverEvent, OnComposerDragOver);
        ChatPanel.AddHandler(DragDrop.DropEvent, OnComposerDrop);
        DragDrop.SetAllowDrop(InputBox, true);
        InputBox.AddHandler(DragDrop.DragOverEvent, OnComposerDragOver);
        InputBox.AddHandler(DragDrop.DropEvent, OnComposerDrop);
        // TextBox handles Ctrl+V itself, so the tunnel handler must run first:
        // it attaches clipboard files/images and pastes text manually otherwise.
        InputBox.AddHandler(InputElement.KeyDownEvent, OnInputPasteKeyDown, RoutingStrategies.Tunnel);
        Icon = new WindowIcon(Avalonia.Platform.AssetLoader.Open(new Uri("avares://DaVinchi.Desktop/Assets/app.ico")));
        var assembly = typeof(MainWindow).Assembly;
        var version = assembly.GetName().Version?.ToString(3) ?? "0.1.0";
        var buildTime = string.IsNullOrEmpty(assembly.Location) || !File.Exists(assembly.Location)
            ? default
            : File.GetLastWriteTime(assembly.Location);
        var buildLabel = buildTime == default ? "build unknown" : $"build {buildTime:yyyy-MM-dd HH:mm}";
        BuildInfoText.Text = $"v{version} · {buildLabel} · Rust core · Avalonia UI";
        AutoApproveCheck.IsCheckedChanged += OnAutoApproveChanged;
        FullFsAccessCheck.IsCheckedChanged += OnFullFsAccessChanged;
        ModeCombo.SelectionChanged += OnModeChanged;
        Loaded += OnLoaded;
        Closing += OnClosing;
        AgentCombo.SelectionChanged += (_, _) => UpdateModelBadge();
        InitializeTray();
        InitializePushToTalk();
    }

    private void InitializeTray()
    {
        try
        {
            using var stream = Avalonia.Platform.AssetLoader.Open(new Uri("avares://DaVinchi.Desktop/Assets/app.ico"));
            _tray = new TrayIcon
            {
                Icon = new WindowIcon(stream),
                ToolTipText = "DaVinchi Predator Harness",
                IsVisible = true,
            };
            var menu = new NativeMenu();
            var open = new NativeMenuItem("Открыть DaVinchi Predator Harness");
            open.Click += (_, _) => ShowMainWindow();
            var quit = new NativeMenuItem("Выход");
            quit.Click += (_, _) => ExitApplication();
            menu.Add(open);
            menu.Add(new NativeMenuItemSeparator());
            menu.Add(quit);
            _tray.Menu = menu;
            _tray.Clicked += (_, _) => ShowMainWindow();
            TrayIcon.SetIcons(Application.Current!, new TrayIcons { _tray });
        }
        catch (Exception ex)
        {
            Debug.WriteLine("tray init failed: " + ex);
        }
    }

    private void ShowMainWindow()
    {
        Show();
        WindowState = WindowState.Normal;
        Activate();
    }

    private void ExitApplication()
    {
        _exiting = true;
        _cts.Cancel();
        _backend.StopIfStarted();
        Close();
    }

    private void OnClosing(object? sender, WindowClosingEventArgs e)
    {
        if (_exiting) return;
        if (_tray == null)
        {
            _exiting = true;
            _cts.Cancel();
            _backend.StopIfStarted();
            return;
        }
        e.Cancel = true;
        Hide();
        _tray.ToolTipText = "DaVinchi Predator Harness работает в фоне. " + TopTaskText.Text;
    }

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern short GetAsyncKeyState(int vKey);

    private void InitializePushToTalk()
    {
        if (!OperatingSystem.IsWindows()) return;
        _hotkeyTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(70) };
        _hotkeyTimer.Tick += async (_, _) =>
        {
            if (_api == null) return;
            var ctrl = (GetAsyncKeyState(0x11) & 0x8000) != 0;
            var alt = (GetAsyncKeyState(0x12) & 0x8000) != 0;
            var space = (GetAsyncKeyState(0x20) & 0x8000) != 0;
            var pressed = ctrl && alt && space;
            if (pressed && !_pttActive)
            {
                _pttActive = true;
                try { await _api.PostAsync("/api/voice/start", new { }); VoiceStatusText.Text = "● PTT: запись…"; VoiceStatusText.Foreground = Brush.Parse("#F87171"); }
                catch (Exception ex) { SetStatus("PTT: " + ex.Message); }
            }
            else if (!pressed && _pttActive)
            {
                _pttActive = false;
                try
                {
                    VoiceStatusText.Text = "Распознавание…";
                    var r = await _api.PostAsync("/api/voice/stop", new { });
                    var text = S(r, "text");
                    VoiceTranscript.Text = text;
                    VoiceStatusText.Text = "Готово";
                    if (!string.IsNullOrWhiteSpace(text)) { InputBox.Text = text; ShowMainWindow(); }
                }
                catch (Exception ex) { VoiceStatusText.Text = "PTT: " + ex.Message; }
            }
        };
        _hotkeyTimer.Start();
    }

    private async void OnLoaded(object? sender, RoutedEventArgs e)
    {
        DebugLog.Write("INFO", "OnLoaded: starting runtime");
        SetStatus("Запуск runtime…");
        var ok = await _backend.EnsureAsync(_cts.Token);
        if (!ok)
        {
            DebugLog.Write("ERROR", "Runtime start failed: " + _backend.LastError);
            SetStatus(_backend.LastError);
            ConnectionText.Text = "runtime недоступен";
            HealthDot.Fill = Brush.Parse("#E11D2E");
            return;
        }
        _api = new ApiClient(_backend.BaseUrl, _backend.Token);
        SettingsApiText.Text = $"API: {_backend.BaseUrl} (loopback)";
        SettingsConfigText.Text = $"Конфигурация: {_backend.ConfigPath}";
        SettingsWorkspaceBox.Text = _backend.Workspace;
        SetConnection(true);
        try
        {
            await LoadAgentsAsync();
            await LoadSessionsAsync();
            await LoadTasksAsync();
            await LoadSkillsAsync();
            await LoadMcpSummaryAsync();
            await RefreshStateAsync();
            await LoadConfigAsync(_cts.Token);
            await LoadLogAsync();
            _ = StreamEventsAsync();
            SetStatus("Готово. Опишите задачу агенту.");
            DebugLog.Write("INFO", $"GUI ready: api={_backend.BaseUrl} workspace={_backend.Workspace}");
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "GUI initialization failed", ex);
            SetStatus("Ошибка инициализации: " + ex.Message);
        }
    }

    private void SetConnection(bool online)
    {
        ConnectionText.Text = online ? "runtime online" : "runtime offline";
        HealthDot.Fill = Brush.Parse(online ? "#34D399" : "#E11D2E");
        SidebarStatus.Text = online ? "runtime: online" : "runtime: offline";
    }

    private async Task StreamEventsAsync()
    {
        if (_api == null) return;
        var failures = 0;
        while (!_cts.IsCancellationRequested)
        {
            try
            {
                await Dispatcher.UIThread.InvokeAsync(() => SetConnection(true));
                await foreach (var ev in _api.StreamAsync("/api/events", _cts.Token))
                {
                    failures = 0;
                    await Dispatcher.UIThread.InvokeAsync(() => HandleEvent(ev));
                }
                if (_cts.IsCancellationRequested) break;
                // The server closed the stream. Without a retry the window
                // stays in "streaming" forever with a disabled send button.
                await Dispatcher.UIThread.InvokeAsync(() =>
                {
                    if (_streaming) FinishStreaming();
                    SetConnection(false);
                    SetStatus("Соединение с runtime потеряно. Переподключение…");
                });
            }
            catch (OperationCanceledException) { break; }
            catch (Exception ex)
            {
                await Dispatcher.UIThread.InvokeAsync(() =>
                {
                    SetConnection(false);
                    SetStatus("Поток событий: " + ex.Message);
                });
            }
            try
            {
                var delay = TimeSpan.FromSeconds(Math.Min(5, 1 + failures++));
                await Task.Delay(delay, _cts.Token);
            }
            catch (OperationCanceledException) { break; }
        }
    }

    private void HandleEvent(SseEvent ev)
    {
        var envelope = ev.Data;
        var data = envelope.ValueKind == JsonValueKind.Object && envelope.TryGetProperty("data", out var inner) ? inner : envelope;
        var taskId = envelope.ValueKind == JsonValueKind.Object && envelope.TryGetProperty("task_id", out var t) && t.ValueKind == JsonValueKind.String ? t.GetString() : null;
        var sessionId = envelope.ValueKind == JsonValueKind.Object && envelope.TryGetProperty("session_id", out var s) && s.ValueKind == JsonValueKind.String ? s.GetString() : null;
        if (ev.Kind is not ("message.delta" or "task.usage" or "context.usage"))
            AddLogLine($"{DateTime.Now:HH:mm:ss}  {ev.Kind}  {Shorten(data.ToString(), 220)}");
        if (DebugLog.Verbose)
            DebugLog.Write("EVENT", $"{ev.Kind} task={taskId ?? "-"} {Shorten(data.ToString(), 1200)}");

        // Ignore events that do not belong to the conversation on screen. The
        // old filter accepted everything while _taskId was null, so a task that
        // finished after "New chat" repopulated the fresh chat and reopened the
        // previous session.
        if (taskId != null)
        {
            if (_taskId == null && !_streaming) return;
            if (_taskId != null && taskId != _taskId) return;
            if (_sessionId != null && sessionId != null && sessionId != _sessionId) return;
        }

        switch (ev.Kind)
        {
            case "message.delta":
                if (data.TryGetProperty("kind", out var k) && k.GetString() == "text")
                    AppendAssistant(S(data, "delta"));
                break;
            case "message.completed":
                // A reconnected runtime may replay the same message; the id
                // keeps the block from being drawn twice.
                var messageId = S(data, "message_id");
                if (!string.IsNullOrEmpty(messageId) && !_seenMessageIds.Add(messageId)) break;
                if (data.TryGetProperty("content", out var c) && c.ValueKind == JsonValueKind.String)
                    SetAssistantText(c.GetString() ?? "");
                break;
            case "tool.started":
                AddActionFromEvent(data);
                break;
            case "tool.finished":
                FinishActionFromEvent(data);
                break;
            case "tool.result":
                ResultActionFromEvent(data);
                break;
            case "task.plan":
                RenderPlan(data.TryGetProperty("plan", out var pl) ? pl : default);
                break;
            case "task.usage":
                UpdateUsage(data);
                _lastUsage = ((long)Num(data, "input_tokens"), (long)Num(data, "output_tokens"));
                break;
            case "context.usage":
                if (data.TryGetProperty("report", out var rep))
                {
                    UpdateContext(rep);
                    _lastContextTotal = (long)Num(rep, "total_tokens");
                }
                break;
            case "task.warning":
                var warning = S(data, "kind") switch
                {
                    "deadline_extended" => "дедлайн задачи продлён",
                    "long_task" => $"долгая задача: итерация {Num(data, "iteration"):N0}",
                    "verification_unconfirmed" => "проверка не подтвердила результат — принят лучший вариант",
                    "compaction" => "контекст сжат, работа продолжается",
                    var other => other
                };
                AddActionNote($"{DateTime.Now:HH:mm:ss}  ⚠ {warning}", "#F5C48B");
                break;
            case "task.steering":
                AddActionNote($"{DateTime.Now:HH:mm:ss}  ↗ агент получил вмешательство", "#60A5FA");
                break;
            case "context.compacted":
                AddActionNote(
                    $"{DateTime.Now:HH:mm:ss}  ⇩ контекст сжат · было {Num(data, "tokens_before"):N0} ток., отброшено {Num(data, "dropped_messages"):N0} сообщ.",
                    "#7C8AA0");
                break;
            case "task.created":
                AddTaskMarker(taskId ?? "", SplitAttachments(S(data, "goal")).Body);
                AddActionNote($"{DateTime.Now:HH:mm:ss}  ▶ задача запущена", "#7C8AA0");
                DebounceQueueRefresh();
                break;
            case "approval.requested":
                ShowApprovalCard(data, DateTime.Now.ToString("HH:mm:ss"));
                _approvalId = S(data, "approval_id");
                ApprovalText.Text = $"Инструмент: {S(data, "tool")}\n{S(data, "reason")}\nАргументы: {Shorten(data.TryGetProperty("arguments", out var ar) ? ar.ToString() : "", 500)}";
                ApprovalPanel.IsVisible = true;
                DebounceQueueRefresh();
                break;
            case "approval.resolved":
                var resolvedId = S(data, "approval_id");
                if (!string.IsNullOrEmpty(resolvedId))
                    ResolveApprovalCardFromHistory(resolvedId, IsTrue(data, "approved"));
                else
                    foreach (var waiting in _actions.Where(c => c.Waiting))
                    {
                        waiting.Waiting = false;
                        waiting.ApprovalRow.IsVisible = false;
                        RefreshActionVisuals(waiting);
                    }
                if (_approvalId == resolvedId) { ApprovalPanel.IsVisible = false; _approvalId = null; }
                break;
            case "task.status":
                SetTaskStatus(S(data, "status"));
                DebounceQueueRefresh();
                break;
            case "task.completed":
                AddActionNote($"{DateTime.Now:HH:mm:ss}  ✓ задача завершена", "#34D399");
                SetTaskStatus("COMPLETED");
                // The last message.completed already rendered this answer; adding
                // it again would duplicate the final block.
                var resultText = S(data, "result");
                if (!string.IsNullOrWhiteSpace(resultText)
                    && !string.Equals(resultText.Trim(), _lastShownAssistant.Trim(), StringComparison.Ordinal))
                    SetAssistantText(resultText);
                FinishStreaming();
                _ = LoadTasksAsync();
                _ = LoadSessionsAsync();
                _ = RefreshStateAsync();
                DebounceQueueRefresh();
                break;
            case "task.failed":
                AddActionNote($"{DateTime.Now:HH:mm:ss}  ✕ ошибка: {Shorten(S(data, "error"), 160)}", "#F87171");
                SetTaskStatus("FAILED");
                AddSystemBubble("Ошибка: " + S(data, "error"));
                FinishStreaming();
                break;
            case "task.blocked":
                AddActionNote($"{DateTime.Now:HH:mm:ss}  ⛔ {Shorten(S(data, "reason"), 160)}", "#F59E0B");
                SetTaskStatus("BLOCKED");
                AddSystemBubble("Задача заблокирована: " + S(data, "reason"));
                FinishStreaming();
                break;
            case "task.cancelled":
                AddActionNote($"{DateTime.Now:HH:mm:ss}  ■ задача остановлена", "#F59E0B");
                SetTaskStatus("CANCELLED");
                AddSystemBubble("Задача остановлена пользователем.");
                FinishStreaming();
                break;
            case "task.recovered":
                AddSystemBubble("Задача восстановлена после перезапуска и поставлена на паузу.");
                break;
            case "system.notify":
                AddLogLine($"NOTIFY: {S(data, "title")} — {S(data, "message")}");
                break;
        }
    }

    // ---------------- sessions and chat ----------------

    private async Task LoadSessionsAsync(CancellationToken ct = default)
    {
        if (_api == null) return;
        var arr = await _api.GetAsync("/api/sessions", ct);
        ct.ThrowIfCancellationRequested();
        string? autoOpen = null;
        _suppressSessionSelection = true;
        try
        {
            SessionsList.Items.Clear();
            if (arr.ValueKind != JsonValueKind.Array) return;
            foreach (var s in arr.EnumerateArray())
            {
                var sessionId = S(s, "id");
                var sessionTitle = S(s, "title", "Без названия");
                var text = new StackPanel
                {
                    Spacing = 2,
                    Children =
                    {
                        new TextBlock { Text = sessionTitle, FontSize = 12, FontWeight = FontWeight.SemiBold, TextTrimming = TextTrimming.CharacterEllipsis },
                        new TextBlock { Text = Shorten(S(s, "updated_at", "").Replace("T", " "), 19), FontSize = 10, Foreground = Brush.Parse("#8D97AA") }
                    }
                };
                var delete = new Button
                {
                    Content = "✕",
                    Width = 22,
                    Height = 22,
                    Padding = new Thickness(0),
                    FontSize = 11,
                    Background = Brushes.Transparent,
                    BorderThickness = new Thickness(0),
                    Foreground = Brush.Parse("#7F8EA3"),
                    VerticalAlignment = VerticalAlignment.Top,
                    HorizontalContentAlignment = HorizontalAlignment.Center,
                };
                ToolTip.SetTip(delete, "Удалить сессию");
                delete.Click += async (_, e) =>
                {
                    e.Handled = true;
                    if (_deleteConfirm.TryGetValue(delete, out var timer))
                    {
                        // Second click within the window: the user really means it.
                        timer.Stop();
                        _deleteConfirm.Remove(delete);
                        await DeleteSessionAsync(sessionId, sessionTitle);
                        return;
                    }
                    // First click arms the button: no modal dialog, one more
                    // click confirms, and the arm expires on its own.
                    delete.Content = "!";
                    delete.Foreground = Brush.Parse("#F87171");
                    ToolTip.SetTip(delete, "Нажмите ещё раз, чтобы удалить сессию");
                    var armed = new DispatcherTimer { Interval = TimeSpan.FromSeconds(4) };
                    armed.Tick += (_, _) =>
                    {
                        armed.Stop();
                        _deleteConfirm.Remove(delete);
                        delete.Content = "✕";
                        delete.Foreground = Brush.Parse("#7F8EA3");
                        ToolTip.SetTip(delete, "Удалить сессию");
                    };
                    _deleteConfirm[delete] = armed;
                    armed.Start();
                    SetStatus($"Нажмите «!» ещё раз, чтобы удалить «{Shorten(sessionTitle, 60)}».");
                };
                var row = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto") };
                row.Children.Add(text);
                Grid.SetColumn(delete, 1);
                row.Children.Add(delete);
                var item = new ListBoxItem { Tag = sessionId, Content = row };
                SessionsList.Items.Add(item);
            }

            // Never hijack a fresh chat. The old code auto-selected the first
            // session whenever _sessionId was null, so any refresh (or a task
            // finishing in the background) reopened the previous conversation
            // and made every "new chat" continue the same session.
            ListBoxItem? target = null;
            if (_draftChat)
            {
                SessionsList.SelectedItem = null;
            }
            else if (_sessionId != null)
            {
                target = SessionsList.Items.OfType<ListBoxItem>().FirstOrDefault(i => i.Tag is string id && id == _sessionId);
            }
            else if (!_sessionsLoadedOnce)
            {
                target = SessionsList.Items.OfType<ListBoxItem>().FirstOrDefault();
                if (target?.Tag is string firstId) autoOpen = firstId;
            }
            if (target != null) SessionsList.SelectedItem = target;
            _sessionsLoadedOnce = true;
        }
        finally
        {
            _suppressSessionSelection = false;
        }
        if (autoOpen != null)
            await OpenSessionAsync(autoOpen);
    }

    /// <summary>
    /// Deletes one session after a confirmation: messages, tasks and
    /// attachments go with it, so this is never a silent action.
    /// </summary>
    private async Task DeleteSessionAsync(string id, string title)
    {
        DebugLog.Write("INFO", $"Delete session requested: {id}");
        if (_api == null) return;
        try
        {
            await _api.DeleteAsync($"/api/sessions/{id}");
            if (_sessionId == id)
            {
                _sessionId = null;
                _taskId = null;
                _draftChat = true;
                MessagesPanel.Children.Clear();
                ChatTitle.Text = "Новый диалог";
                BranchHint.IsVisible = false;
                BranchHint.Text = "";
                ClearToolState();
                SetTaskStatus("IDLE");
            }
            await LoadSessionsAsync();
            SetStatus("Сессия удалена.");
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "delete session failed", ex);
            SetStatus("Удаление сессии: " + ex.Message);
        }
    }

    private async void OnSessionSelected(object? sender, SelectionChangedEventArgs e)
    {
        if (_suppressSessionSelection) return;
        if (SessionsList.SelectedItem is not ListBoxItem item || item.Tag is not string id) return;
        // Switching away from a running task is allowed: the stream of the old
        // task is detached and its history is reloaded when it is reopened.
        try
        {
            await OpenSessionAsync(id);
            // Picking a session always lands on its chat, even when a settings
            // section is open at that moment.
            ShowChat();
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "Open session failed", ex);
            SetStatus("Не удалось открыть сессию: " + ex.Message);
        }
    }

    private async Task OpenSessionAsync(string id)
    {
        if (_api == null) return;
        _draftChat = false;
        _sessionId = id;
        // Detach from the task of the conversation we are leaving so its late
        // events cannot repaint the task panel of the newly opened session.
        _taskId = null;
        _streaming = false;
        UpdateSendButton();
        StopButton.IsEnabled = false;
        var detail = await _api.GetAsync($"/api/sessions/{id}");
        if (detail.TryGetProperty("session", out var session))
        {
            ChatTitle.Text = S(session, "title", "Диалог");
            var agentId = S(session, "agent_id", "orchestrator");
            SelectComboByTag(AgentCombo, agentId);
            UpdateModelBadge();
            var head = S(session, "head_message_id");
            BranchHint.IsVisible = !string.IsNullOrEmpty(head);
            BranchHint.Text = string.IsNullOrEmpty(head) ? "" : "⟂ ветка от выбранного сообщения";
        }
        MessagesPanel.Children.Clear();
        _transcript.Clear();
        _deltaBuffer.Clear();
        _deltaTimer?.Stop();
        _assistantRaw = "";
        _assistantText = null;
        _assistantBubble = null;
        ClearPendingAttachments();
        ResetConversationMetrics();
        SetTaskStatus("IDLE");
        ClearToolState();
        ApprovalPanel.IsVisible = false;
        _approvalId = null;
        _seenMessageIds.Clear();
        // Tasks first: the timeline reattaches a still-running task of this
        // session. Then messages and tool events are merged into one ordered
        // timeline, so a reopened session shows actions where they happened.
        await LoadTaskQueueAsync();
        await LoadSessionTimelineAsync(id);
        ScrollToEnd(force: true);
    }

    private async void OnSendClick(object? sender, RoutedEventArgs e) => await SendAsync();
    private async void OnInputPasteKeyDown(object? sender, KeyEventArgs e)
    {
        if (e.Key != Key.V || !e.KeyModifiers.HasFlag(KeyModifiers.Control)) return;
        try
        {
            e.Handled = true;
            if (await TryAttachClipboardAsync()) return;
            var clipboard = TopLevel.GetTopLevel(this)?.Clipboard;
            var text = clipboard == null ? null : await clipboard.TryGetTextAsync();
            if (string.IsNullOrEmpty(text)) return;
            var start = Math.Min(InputBox.SelectionStart, InputBox.SelectionEnd);
            var length = Math.Abs(InputBox.SelectionEnd - InputBox.SelectionStart);
            var current = InputBox.Text ?? "";
            if (start < 0 || start > current.Length) start = current.Length;
            if (start + length > current.Length) length = 0;
            InputBox.Text = current.Remove(start, length).Insert(start, text);
            InputBox.CaretIndex = start + text.Length;
        }
        catch (Exception ex)
        {
            // Clipboard access is owned by another process and can fail at any
            // time; an exception here must not take the window down.
            DebugLog.Write("ERROR", "Paste failed", ex);
            SetStatus("Вставка: " + ex.Message);
        }
    }

    private async void OnInputKeyDown(object? sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter && e.KeyModifiers.HasFlag(KeyModifiers.Control))
        {
            e.Handled = true;
            await SendAsync();
        }
    }

    /// <summary>
    /// While a task runs the same button/field steer it: the message is queued
    /// and delivered before the agent's next turn.
    /// </summary>
    private async Task SteerAsync()
    {
        if (_api == null || _taskId == null) return;
        var text = InputBox.Text?.Trim() ?? "";
        if (string.IsNullOrEmpty(text)) return;
        try
        {
            var result = await _api.PostAsync($"/api/tasks/{_taskId}/steer", new { message = text });
            InputBox.Text = "";
            var pending = (long)Num(result, "pending");
            AddActionNote($"{DateTime.Now:HH:mm:ss}  ↗ вмешательство отправлено (в очереди: {pending})", "#60A5FA");
            SetStatus("Агент получит сообщение после текущего шага.");
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "Steer failed", ex);
            SetStatus("Вмешательство: " + ex.Message);
        }
    }

    private void UpdateSendButton()
    {
        SendButton.IsEnabled = !_sending;
        SendButton.Content = _streaming ? "Вмешаться ↗" : "Отправить ↵";
    }

    private async Task SendAsync()
    {
        if (_api == null || _sending) return;
        if (_streaming)
        {
            await SteerAsync();
            return;
        }
        var text = InputBox.Text?.Trim() ?? "";
        var pending = _pendingAttachments.ToList();
        if (string.IsNullOrEmpty(text) && pending.Count == 0) return;
        // Guard the whole preparation phase: session creation and the upload
        // await before _streaming flips, so a second click used to create a
        // second session and re-upload the same files.
        _sending = true;
        UpdateSendButton();
        InputBox.Text = "";
        DebugLog.Write("INFO", $"Send: agent={SelectedAgentId()} chars={text.Length} files={pending.Count} session={_sessionId ?? "-"}");
        try
        {
            if (_sessionId == null)
            {
                var titleSource = !string.IsNullOrWhiteSpace(text) ? text : pending[0].Name;
                var title = titleSource.Length > 60 ? titleSource[..60] : titleSource;
                var created = await _api.PostAsync("/api/sessions", new { title, agent_id = SelectedAgentId() });
                var newId = S(created, "id");
                if (string.IsNullOrWhiteSpace(newId))
                    throw new InvalidOperationException("runtime не вернул идентификатор сессии");
                _sessionId = newId;
                _draftChat = false;
                ChatTitle.Text = title;
                await LoadSessionsAsync();
            }

            var sentAttachments = new List<ChatAttachment>();
            var messageForAgent = text;
            if (pending.Count > 0)
            {
                SetStatus("Загрузка вложений…");
                var uploaded = await _api.UploadFilesAsync(
                    $"/api/sessions/{_sessionId}/attachments",
                    pending.Select(p => p.Path).ToList());
                if (uploaded.TryGetProperty("attachments", out var arr) && arr.ValueKind == JsonValueKind.Array)
                {
                    foreach (var item in arr.EnumerateArray())
                    {
                        sentAttachments.Add(new ChatAttachment
                        {
                            Name = S(item, "name", "file"),
                            Mime = S(item, "mime", "application/octet-stream"),
                            Size = (long)Num(item, "size"),
                            Path = S(item, "path")
                        });
                    }
                }
                if (sentAttachments.Count == 0)
                    throw new InvalidOperationException("runtime не сохранил вложения");
                messageForAgent = text + "\n\n" + BuildAttachmentBlock(sentAttachments);
                DebugLog.Write("INFO", $"Attachments uploaded: {sentAttachments.Count}");
            }

            AddMessageBubble("user", text, sentAttachments);
            StartAssistantBubble();
            _approvalId = null;
            ApprovalPanel.IsVisible = false;
            ResetPlanCard();
            SetTaskStatus("PLANNING");
            _streaming = true;
            UpdateSendButton();
            StopButton.IsEnabled = true;
            ComposerHint.Text = pending.Count > 0 ? "Агент выполняется · вложения загружены" : "Агент выполняется…";
            var mode = (ModeCombo.SelectedItem as ComboBoxItem)?.Tag?.ToString() ?? "deep";
            var resp = await _api.PostAsync("/api/chat", new { session_id = _sessionId, agent_id = SelectedAgentId(), message = messageForAgent, mode });
            if (resp.TryGetProperty("task", out var task))
            {
                _taskId = S(task, "id");
                DebugLog.Write("INFO", $"Task started: {_taskId} session={_sessionId}");
                TopTaskText.Text = "task " + _taskId[..8];
                UpdateTaskHeader(task);
            }
            ClearPendingAttachments();
            await RefreshStateAsync();
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "Send failed", ex);
            SetStatus("Не удалось отправить: " + ex.Message);
            AddSystemBubble("Ошибка отправки: " + ex.Message);
            // The text box was cleared before the upload; give the user their
            // draft back instead of losing it on a failed attachment upload.
            if (string.IsNullOrEmpty(InputBox.Text) && !string.IsNullOrEmpty(text))
                InputBox.Text = text;
            FinishStreaming();
        }
        finally
        {
            _sending = false;
            UpdateSendButton();
        }
    }

    private string SelectedAgentId()
    {
        if (AgentCombo.SelectedItem is ComboBoxItem c && c.Tag is string id) return id;
        return "orchestrator";
    }

    private async void OnNewChatClick(object? sender, RoutedEventArgs e) => await StartNewChatAsync();

    private async Task StartNewChatAsync()
    {
        // A running task belongs to the conversation the user is leaving. Stop it
        // first, otherwise its deltas and its completion event would leak into
        // the fresh chat and re-open the previous session.
        if (_streaming && _taskId != null && _api != null)
        {
            try
            {
                await _api.PostAsync($"/api/tasks/{_taskId}/cancel", new { });
                DebugLog.Write("INFO", $"New chat: cancelled running task {_taskId}");
            }
            catch (Exception ex)
            {
                DebugLog.Write("ERROR", "New chat: cancel failed", ex);
            }
        }

        _streaming = false;
        _sessionId = null;
        _taskId = null;
        _draftChat = true;
        _approvalId = null;
        _transcript.Clear();
        _deltaBuffer.Clear();
        _deltaTimer?.Stop();
        _assistantRaw = "";
        _assistantText = null;
        _assistantBubble = null;
        ClearPendingAttachments();

        _suppressSessionSelection = true;
        try { SessionsList.SelectedItem = null; }
        finally { _suppressSessionSelection = false; }

        MessagesPanel.Children.Clear();
        ChatTitle.Text = "Новый диалог";
        ChatSubtitle.Text = "Агентный runtime · планирование · инструменты · проверка";
        BranchHint.IsVisible = false;
        BranchHint.Text = "";
        ClearToolState();
        ResetPlanCard();
        RenderTaskQueue();
        SetTaskStatus("IDLE");
        ApprovalPanel.IsVisible = false;
        UpdateSendButton();
        StopButton.IsEnabled = false;
        PauseButton.IsEnabled = false;
        ResumeButton.IsEnabled = false;
        ResetConversationMetrics();
        UpdateWorkspaceHint();
        SetStatus("Новый чат. Контекст пуст.");
        InputBox.Focus();
        ShowChat();
    }

    /// <summary>
    /// Clear per-conversation telemetry so a new chat never shows the previous
    /// session's context usage, TTFT or token counters.
    /// </summary>
    private void ResetConversationMetrics()
    {
        ContextBar.Value = 0;
        if (_contextBudget > 0)
        {
            ContextText.Text = $"0 / {_contextBudget:N0}";
            ContextRemainingText.Text = $"осталось {_contextBudget:N0} (100%)";
        }
        else
        {
            ContextText.Text = "0 / —";
            ContextRemainingText.Text = "контекст пуст";
        }
        ContextDetail.Text = "system — · history — · tools —";
        MetricTtft.Text = "—";
        MetricPromptTps.Text = "—";
        MetricGenTps.Text = "—";
        MetricInput.Text = "—";
        MetricOutput.Text = "—";
        MetricTotals.Text = "—";
        _lastUsage = (0, 0);
        _lastContextTotal = 0;
    }

    /// <summary>
    /// Ends the current assistant text block so later text appears after the
    /// tool card that is being inserted right now, not above it.
    /// </summary>
    private void CommitAssistantBlock()
    {
        if (_assistantBubble == null && _assistantText == null && _assistantRaw.Length == 0) return;
        FlushAssistantDelta();
        if (!string.IsNullOrWhiteSpace(_assistantRaw))
            _transcript.Add("DAVINCHI PREDATOR · AGENT:\n" + _assistantRaw);
        else if (_assistantBubble != null)
            // The placeholder bubble opened before the first token stays empty
            // when the model answers only with a tool call.
            MessagesPanel.Children.Remove(_assistantBubble);
        _lastShownAssistant = _assistantRaw;
        _assistantBubble = null;
        _assistantText = null;
        _assistantRaw = "";
        _assistantCommitted = true;
    }

    private void StartAssistantBubble()
    {
        _assistantRaw = "";
        _assistantCommitted = false;
        _assistantText = new SelectableTextBlock { Text = "", TextWrapping = TextWrapping.Wrap, FontSize = 13, LineHeight = 20 };
        var stack = new StackPanel { Spacing = 6 };
        stack.Children.Add(MessageHeader("DAVINCHI PREDATOR · AGENT", "#E11D2E", () => _assistantRaw));
        stack.Children.Add(_assistantText);
        _assistantBubble = new Border { Classes = { "message" }, Child = stack };
        AttachCopyMenu(_assistantBubble, () => _assistantRaw);
        MessagesPanel.Children.Add(_assistantBubble);
        ScrollToEnd();
    }

    private void AppendAssistant(string delta)
    {
        if (string.IsNullOrEmpty(delta)) return;
        _deltaBuffer.Append(delta);
        if (_assistantText == null) StartAssistantBubble();
        if (_deltaTimer is { IsEnabled: false }) _deltaTimer.Start();
    }

    private void FlushAssistantDelta()
    {
        if (_deltaBuffer.Length == 0)
        {
            _deltaTimer?.Stop();
            return;
        }
        var chunk = _deltaBuffer.ToString();
        _deltaBuffer.Clear();
        if (_assistantText == null) StartAssistantBubble();
        _assistantRaw += chunk;
        _assistantText!.Text = (_assistantText.Text ?? "") + chunk;
        ScrollToEnd();
    }

    private void SetAssistantText(string text)
    {
        _deltaBuffer.Clear();
        _deltaTimer?.Stop();
        if (string.IsNullOrEmpty(text)) return;
        if (_assistantBubble == null) StartAssistantBubble();
        _assistantRaw = text;
        var stack = new StackPanel { Spacing = 6 };
        stack.Children.Add(MessageHeader("DAVINCHI PREDATOR · AGENT", "#E11D2E", () => _assistantRaw));
        stack.Children.Add(MarkdownRenderer.Build(text));
        // Keep a live block at the end of the bubble. message.completed arrives
        // on every agent iteration; without this the next deltas would be
        // written into a TextBlock that is no longer in the visual tree and the
        // streamed text would silently disappear until the following iteration.
        _assistantText = new SelectableTextBlock
        {
            Text = "",
            TextWrapping = TextWrapping.Wrap,
            FontSize = 13,
            LineHeight = 20,
        };
        stack.Children.Add(_assistantText);
        _assistantBubble!.Child = stack;
        AttachCopyMenu(_assistantBubble, () => _assistantRaw);
        ScrollToEnd();
    }

    private void AddMessageBubble(string role, string text, IReadOnlyList<ChatAttachment>? attachments = null, string? messageId = null)
    {
        var isUser = role == "user";
        var body = text;
        var files = attachments != null ? attachments.ToList() : new List<ChatAttachment>();
        if (attachments == null && isUser) (body, files) = SplitAttachments(text);

        var title = isUser ? "ВЫ" : role == "assistant" ? "DAVINCHI PREDATOR · AGENT" : role.ToUpperInvariant();
        var stack = new StackPanel { Spacing = 6 };
        stack.Children.Add(MessageHeader(title, isUser ? "#60A5FA" : "#E11D2E", () => body));
        if (!string.IsNullOrWhiteSpace(body))
        {
            if (role == "assistant")
                stack.Children.Add(MarkdownRenderer.Build(body));
            else
                stack.Children.Add(new SelectableTextBlock { Text = body, TextWrapping = TextWrapping.Wrap, FontSize = 13, LineHeight = 20 });
        }
        if (files.Count > 0)
            stack.Children.Add(BuildAttachmentChips(files));

        var border = new Border { Classes = { "message" }, Child = stack, HorizontalAlignment = isUser ? HorizontalAlignment.Right : HorizontalAlignment.Stretch, MaxWidth = isUser ? 820 : double.PositiveInfinity };
        if (isUser) border.Classes.Add("user");
        var copyText = body + (files.Count > 0 ? "\n[вложения: " + string.Join(", ", files.Select(f => f.Name)) + "]" : "");
        AttachCopyMenu(border, () => copyText, messageId);
        MessagesPanel.Children.Add(border);
        _transcript.Add($"{title}:\n{copyText}");
        ScrollToEnd();
    }

    private static (string Body, List<ChatAttachment> Files) SplitAttachments(string content)
    {
        var files = new List<ChatAttachment>();
        var start = content.IndexOf(AttachOpen, StringComparison.Ordinal);
        if (start < 0) return (content, files);
        var end = content.IndexOf(AttachClose, start, StringComparison.Ordinal);
        if (end < 0) return (content, files);
        var inner = content.Substring(start + AttachOpen.Length, end - start - AttachOpen.Length);
        var arrStart = inner.IndexOf('[');
        var arrEnd = inner.LastIndexOf(']');
        if (arrStart >= 0 && arrEnd > arrStart)
        {
            try
            {
                using var doc = JsonDocument.Parse(inner[arrStart..(arrEnd + 1)]);
                foreach (var e in doc.RootElement.EnumerateArray())
                {
                    files.Add(new ChatAttachment
                    {
                        Name = S(e, "name", "file"),
                        Mime = S(e, "mime", "application/octet-stream"),
                        Size = (long)Num(e, "size"),
                        Path = S(e, "path")
                    });
                }
            }
            catch { }
        }
        var body = (content[..start] + content[(end + AttachClose.Length)..]).Trim();
        return (body, files);
    }

    private static string BuildAttachmentBlock(IReadOnlyList<ChatAttachment> files)
    {
        var payload = JsonSerializer.Serialize(files.Select(f => new
        {
            name = f.Name,
            mime = f.Mime,
            size = f.Size,
            path = f.Path
        }));
        return $"{AttachOpen}\nПользователь приложил файлы. Открой их инструментами по путям ниже.\n{payload}\n{AttachClose}";
    }

    private static string AttachmentGlyph(ChatAttachment file)
    {
        if (file.Mime.StartsWith("image/", StringComparison.OrdinalIgnoreCase)) return "🖼";
        if (file.Mime.StartsWith("audio/", StringComparison.OrdinalIgnoreCase)) return "🎵";
        if (file.Mime.StartsWith("video/", StringComparison.OrdinalIgnoreCase)) return "🎬";
        var ext = System.IO.Path.GetExtension(file.Name).ToLowerInvariant();
        return ext switch
        {
            ".pdf" => "📕",
            ".zip" or ".7z" or ".rar" => "📦",
            ".doc" or ".docx" or ".txt" or ".md" => "📄",
            ".xls" or ".xlsx" or ".csv" => "📊",
            ".ppt" or ".pptx" => "📽",
            ".json" or ".xml" or ".cs" or ".rs" or ".py" or ".js" or ".ps1" => "⚙",
            _ => "📄"
        };
    }

    private static string FormatSize(long bytes)
    {
        if (bytes <= 0) return "";
        if (bytes >= 1024 * 1024) return $"{bytes / 1048576.0:0.0} МБ";
        if (bytes >= 1024) return $"{bytes / 1024.0:0} КБ";
        return $"{bytes} Б";
    }

    private Control BuildAttachmentChip(ChatAttachment file, Action? remove)
    {
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto,Auto") };
        grid.Children.Add(new TextBlock
        {
            Text = AttachmentGlyph(file),
            FontSize = 12,
            Margin = new Thickness(0, 0, 5, 0),
            VerticalAlignment = VerticalAlignment.Center
        });
        var title = new TextBlock
        {
            Text = Shorten(file.Name, 34),
            FontSize = 10,
            VerticalAlignment = VerticalAlignment.Center,
            TextTrimming = TextTrimming.CharacterEllipsis,
            MaxWidth = 220
        };
        Grid.SetColumn(title, 1);
        grid.Children.Add(title);
        var size = new TextBlock
        {
            Text = FormatSize(file.Size),
            FontSize = 9,
            Foreground = Brush.Parse("#667085"),
            VerticalAlignment = VerticalAlignment.Center,
            Margin = new Thickness(6, 0, 0, 0)
        };
        Grid.SetColumn(size, 2);
        grid.Children.Add(size);
        if (remove != null)
        {
            var button = new Button
            {
                Content = "✕",
                Classes = { "ghost" },
                Width = 18,
                Height = 18,
                Padding = new Thickness(0),
                FontSize = 9,
                Margin = new Thickness(4, 0, 0, 0),
                Background = Brushes.Transparent,
                BorderThickness = new Thickness(0)
            };
            button.Click += (_, _) => remove();
            Grid.SetColumn(button, 3);
            grid.Children.Add(button);
        }
        var chip = new Border { Classes = { "chip" }, Child = grid, Margin = new Thickness(0, 0, 6, 4) };
        ToolTip.SetTip(chip, file.Path);
        return chip;
    }

    private Control BuildAttachmentChips(IReadOnlyList<ChatAttachment> files)
    {
        var panel = new WrapPanel { Margin = new Thickness(0, 2, 0, 0) };
        foreach (var file in files)
            panel.Children.Add(BuildAttachmentChip(file, null));
        return panel;
    }

    private void RenderAttachmentTray()
    {
        AttachmentTray.Children.Clear();
        AttachmentTray.IsVisible = _pendingAttachments.Count > 0;
        foreach (var file in _pendingAttachments.ToList())
        {
            var item = file;
            AttachmentTray.Children.Add(BuildAttachmentChip(item, () =>
            {
                _pendingAttachments.Remove(item);
                if (item.Temporary) { try { File.Delete(item.Path); } catch { } }
                RenderAttachmentTray();
            }));
        }
    }

    private int AddAttachmentPaths(IEnumerable<string?> paths)
    {
        var added = 0;
        foreach (var raw in paths)
        {
            if (string.IsNullOrWhiteSpace(raw)) continue;
            if (_pendingAttachments.Count >= 10)
            {
                SetStatus("Можно прикрепить не больше 10 файлов.");
                break;
            }
            var path = raw!;
            if (_pendingAttachments.Any(a => string.Equals(a.Path, path, StringComparison.OrdinalIgnoreCase))) continue;
            try
            {
                var info = new FileInfo(path);
                if (!info.Exists) continue;
                if (info.Length > 64L * 1024 * 1024)
                {
                    SetStatus($"Файл {info.Name} больше 64 МБ.");
                    continue;
                }
                _pendingAttachments.Add(new ChatAttachment
                {
                    Name = info.Name,
                    Path = info.FullName,
                    Size = info.Length,
                    Mime = ApiClient.GuessMime(info.Name)
                });
                added++;
            }
            catch (Exception ex) { SetStatus("Не удалось прикрепить файл: " + ex.Message); }
        }
        RenderAttachmentTray();
        if (added > 0) SetStatus($"Вложений в очереди: {_pendingAttachments.Count}.");
        return added;
    }

    private void ClearPendingAttachments()
    {
        foreach (var file in _pendingAttachments.Where(f => f.Temporary))
        {
            try { File.Delete(file.Path); } catch { }
        }
        _pendingAttachments.Clear();
        RenderAttachmentTray();
    }

    private async void OnAttachClick(object? sender, RoutedEventArgs e)
    {
        DebugLog.Write("INFO", "Attach picker: opening");
        try
        {
            var top = TopLevel.GetTopLevel(this);
            if (top == null) { DebugLog.Write("ERROR", "Attach picker: no TopLevel"); return; }
            var files = await top.StorageProvider.OpenFilePickerAsync(new FilePickerOpenOptions
            {
                Title = "Прикрепить файлы",
                AllowMultiple = true
            });
            DebugLog.Write("INFO", $"Attach picker: {files.Count} files selected");
            AddAttachmentPaths(files.Select(f => f.TryGetLocalPath()));
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "Attach picker failed", ex);
            SetStatus("Не удалось выбрать файл: " + ex.Message);
        }
    }

    private void OnComposerDragOver(object? sender, DragEventArgs e)
    {
        e.DragEffects = e.DataTransfer.Contains(DataFormat.File) ? DragDropEffects.Copy : DragDropEffects.None;
        e.Handled = true;
    }

    private void OnComposerDrop(object? sender, DragEventArgs e)
    {
        try
        {
            var files = e.DataTransfer.TryGetFiles();
            if (files == null || files.Length == 0) return;
            AddAttachmentPaths(files.Select(f => f.TryGetLocalPath()));
            SetStatus("Файлы прикреплены.");
        }
        catch (Exception ex) { SetStatus("Не удалось принять файл: " + ex.Message); }
        e.Handled = true;
    }

    private async Task<bool> TryAttachClipboardAsync()
    {
        var clipboard = TopLevel.GetTopLevel(this)?.Clipboard;
        if (clipboard == null) return false;

        try
        {
            var files = await clipboard.TryGetFilesAsync();
            if (files != null && files.Any())
            {
                var paths = files.Select(f => f.TryGetLocalPath()).Where(p => !string.IsNullOrWhiteSpace(p)).ToList();
                if (paths.Count > 0 && AddAttachmentPaths(paths) > 0)
                    return true;
            }
        }
        catch { }

        try
        {
            var bitmap = await clipboard.TryGetBitmapAsync();
            if (bitmap != null)
            {
                var temp = System.IO.Path.Combine(System.IO.Path.GetTempPath(), $"davinci-paste-{Guid.NewGuid():N}.png");
                bitmap.Save(temp);
                // Mark only the entry we just created. Touching the last item in
                // the list would mark a user's file as temporary and delete it.
                if (AddAttachmentPaths(new[] { temp }) > 0)
                {
                    var pasted = _pendingAttachments.LastOrDefault(a => a.Path == temp);
                    if (pasted != null)
                    {
                        pasted.Temporary = true;
                        pasted.Name = "clipboard.png";
                    }
                    RenderAttachmentTray();
                    return true;
                }
                try { File.Delete(temp); } catch { }
                return false;
            }
        }
        catch { }
        return false;
    }

    private void AddSystemBubble(string text)
    {
        var border = new Border
        {
            Background = Brush.Parse("#17120F"),
            BorderBrush = Brush.Parse("#4A3520"),
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8),
            Padding = new Thickness(12, 8),
            Margin = new Thickness(0, 0, 0, 8),
            Child = new SelectableTextBlock { Text = text, TextWrapping = TextWrapping.Wrap, FontSize = 12, Foreground = Brush.Parse("#F5C48B") }
        };
        MessagesPanel.Children.Add(border);
        ScrollToEnd();
    }

    private Control MessageHeader(string title, string color, Func<string> text)
    {
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto") };
        grid.Children.Add(new TextBlock
        {
            Text = title,
            FontSize = 10,
            FontWeight = FontWeight.SemiBold,
            Foreground = Brush.Parse(color),
            VerticalAlignment = VerticalAlignment.Center,
        });
        var copy = new Button
        {
            Content = "⧉ Копировать",
            FontSize = 10,
            Padding = new Thickness(6, 0),
            MinHeight = 18,
            Background = Brushes.Transparent,
            BorderThickness = new Thickness(0),
            Foreground = Brush.Parse("#667085"),
            VerticalAlignment = VerticalAlignment.Center,
        };
        ToolTip.SetTip(copy, "Копировать это сообщение");
        copy.Click += (_, _) => CopyToClipboard(text());
        Grid.SetColumn(copy, 1);
        grid.Children.Add(copy);
        return grid;
    }

    private void AttachCopyMenu(Control target, Func<string> text, string? messageId = null)
    {
        var items = new List<MenuItem>();
        var copy = new MenuItem { Header = "Копировать сообщение" };
        copy.Click += (_, _) => CopyToClipboard(text());
        items.Add(copy);
        if (!string.IsNullOrEmpty(messageId))
        {
            var fork = new MenuItem { Header = "Ответвить отсюда" };
            fork.Click += async (_, _) => await ForkFromMessageAsync(messageId!);
            items.Add(fork);
            var continueHere = new MenuItem { Header = "Продолжить с этого сообщения" };
            continueHere.Click += async (_, _) => await ContinueFromMessageAsync(messageId!);
            items.Add(continueHere);
        }
        target.ContextMenu = new ContextMenu { ItemsSource = items };
    }

    /// <summary>
    /// Moves the branch tip: new messages continue from the chosen message,
    /// while the old branch stays stored and can be reached again.
    /// </summary>
    private async Task ContinueFromMessageAsync(string messageId)
    {
        if (_api == null || string.IsNullOrEmpty(_sessionId)) return;
        try
        {
            await _api.PostAsync($"/api/sessions/{_sessionId}/head", new { message_id = messageId });
            await OpenSessionAsync(_sessionId);
            ShowChat();
            SetStatus("Ветка переключена: новые сообщения продолжатся с этого места. Старая ветка сохранена.");
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "switch branch failed", ex);
            SetStatus("Ветка: " + ex.Message);
        }
    }

    /// <summary>Creates a separate session with the branch that ends at this message.</summary>
    private async Task ForkFromMessageAsync(string messageId)
    {
        if (_api == null || string.IsNullOrEmpty(_sessionId)) return;
        try
        {
            var title = (ChatTitle.Text ?? "Диалог") + " · ветка";
            var result = await _api.PostAsync($"/api/sessions/{_sessionId}/fork", new { message_id = messageId, title, summarize_tail = true });
            var session = result.TryGetProperty("session", out var s) ? s : default;
            var id = S(session, "id");
            if (string.IsNullOrWhiteSpace(id))
            {
                SetStatus("Ветка не создана: runtime не вернул сессию.");
                return;
            }
            await LoadSessionsAsync();
            await OpenSessionAsync(id);
            ShowChat();
            SetStatus("Создана ветка от сообщения. Оригинал сохранён.");
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "fork failed", ex);
            SetStatus("Ветка: " + ex.Message);
        }
    }

    private async void CopyToClipboard(string text)
    {
        if (string.IsNullOrEmpty(text)) return;
        try
        {
            var clipboard = TopLevel.GetTopLevel(this)?.Clipboard;
            if (clipboard == null)
            {
                SetStatus("Буфер обмена недоступен.");
                return;
            }
            await clipboard.SetTextAsync(text);
            SetStatus("Скопировано в буфер обмена.");
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "clipboard copy failed", ex);
            SetStatus("Копирование: " + ex.Message);
        }
    }

    private void OnCopyChatClick(object? sender, RoutedEventArgs e)
    {
        if (_transcript.Count == 0)
        {
            SetStatus("Диалог пуст — копировать нечего.");
            return;
        }
        CopyToClipboard(string.Join("\n\n", _transcript));
    }

    // ---------------- action feed ----------------

    private static long EstimateTokensLocal(string? text)
    {
        if (string.IsNullOrEmpty(text)) return 0;
        long cyrillic = 0, other = 0, words = 0;
        var inWord = false;
        foreach (var ch in text)
        {
            if (char.IsLetter(ch))
            {
                if (!inWord) { words++; inWord = true; }
                if (ch >= '\u0400' && ch <= '\u04FF') cyrillic++; else other++;
            }
            else inWord = false;
        }
        var chars = cyrillic / 2.7 + other / 4.0;
        var wordPart = words * 1.35;
        return (long)Math.Ceiling((chars + wordPart) / 2.0) + 4;
    }

    private static string ActionDuration(long ms)
    {
        if (ms <= 0) return "—";
        return ms < 1000 ? $"{ms} ms" : $"{ms / 1000.0:0.0} s";
    }

    private static string ActionSummary(string tool, string argsJson)
    {
        if (string.IsNullOrWhiteSpace(argsJson)) return "";
        var trimmed = argsJson.Trim();
        if (trimmed is "{}" or "[]" or "null") return "";
        try
        {
            using var doc = JsonDocument.Parse(argsJson);
            var a = doc.RootElement;
            if (a.ValueKind != JsonValueKind.Object) return Shorten(argsJson, 220);

            string? Pick(params string[] keys)
            {
                foreach (var key in keys)
                {
                    var value = S(a, key);
                    if (!string.IsNullOrWhiteSpace(value)) return value;
                }
                return null;
            }

            var text = tool switch
            {
                "shell_run" => "PS> " + (Pick("command", "script") ?? ""),
                "fs_read" or "fs_write" or "fs_list" or "fs_delete" or "fs_move" or "fs_exists" => Pick("path", "source", "target") ?? "",
                "http_request" => (Pick("method") ?? "GET") + " " + (Pick("url") ?? ""),
                "ui_click" or "ui_find" or "ui_read" or "ui_type" or "ui_wait" or "window_activate" or "window_close"
                    => Pick("name", "contains", "automation_id", "text", "title") ?? "",
                "skill_read" => "скилл: " + (Pick("name") ?? ""),
                "mcp_upsert" => "MCP: " + (Pick("name", "id") ?? ""),
                "plan_update" => "обновление плана",
                _ => ""
            };
            if (string.IsNullOrWhiteSpace(text)) text = Shorten(argsJson, 220);
            return text.Trim();
        }
        catch
        {
            return Shorten(argsJson, 220);
        }
    }

    private static string PrettyJson(string? raw)
    {
        if (string.IsNullOrWhiteSpace(raw)) return "—";
        try
        {
            using var doc = JsonDocument.Parse(raw);
            return JsonSerializer.Serialize(doc.RootElement, DisplayJson);
        }
        catch
        {
            return raw;
        }
    }

    private void AddActionNote(string text, string color = "#8D97AA")
    {
        var note = new TextBlock
        {
            Text = text,
            FontSize = 9,
            Foreground = Brush.Parse(color),
            TextWrapping = TextWrapping.Wrap,
            Margin = new Thickness(4, 0, 4, 8)
        };
        CommitAssistantBlock();
        MessagesPanel.Children.Add(note);
        if (!_replayingActions) ScrollToEnd();
    }

    private ActionCard AddActionCard(string callId, string tool, string argsJson, long argTokens)
    {
        var card = new ActionCard
        {
            CallId = callId,
            Tool = string.IsNullOrWhiteSpace(tool) ? "tool" : tool,
            Args = argsJson ?? "",
            ArgTokens = argTokens,
            InTokens = _lastUsage.Input,
            OutTokens = _lastUsage.Output,
            ContextTotal = _lastContextTotal,
            Live = !_replayingActions,
            StartedAt = DateTime.UtcNow
        };

        card.Header = new TextBlock
        {
            FontSize = 11,
            FontWeight = FontWeight.SemiBold,
            Foreground = Brush.Parse("#60A5FA"),
            TextTrimming = TextTrimming.CharacterEllipsis,
            VerticalAlignment = VerticalAlignment.Center
        };
        card.Duration = new TextBlock
        {
            FontSize = 9,
            Foreground = Brush.Parse("#667085"),
            Margin = new Thickness(6, 0, 0, 0),
            VerticalAlignment = VerticalAlignment.Center
        };
        var headerGrid = new Grid
        {
            ColumnDefinitions = new ColumnDefinitions("*,Auto"),
            Cursor = new Cursor(StandardCursorType.Hand)
        };
        Grid.SetColumn(card.Duration, 1);
        headerGrid.Children.Add(card.Header);
        headerGrid.Children.Add(card.Duration);
        headerGrid.PointerPressed += (_, _) => SetActionExpanded(card, !card.Expanded);
        ToolTip.SetTip(headerGrid, "Нажмите, чтобы развернуть аргументы и результат");

        card.Summary = new TextBlock
        {
            FontSize = 10,
            Foreground = Brush.Parse("#9AA7B8"),
            TextWrapping = TextWrapping.Wrap,
            MaxHeight = 54,
            TextTrimming = TextTrimming.CharacterEllipsis,
            Margin = new Thickness(0, 3, 0, 0)
        };
        card.Meta = new TextBlock
        {
            FontSize = 9,
            Foreground = Brush.Parse("#667085"),
            TextWrapping = TextWrapping.Wrap,
            Margin = new Thickness(0, 3, 0, 0)
        };
        card.Preview = new TextBlock
        {
            FontSize = 9,
            Foreground = Brush.Parse("#7F8EA3"),
            TextWrapping = TextWrapping.Wrap,
            MaxHeight = 40,
            TextTrimming = TextTrimming.CharacterEllipsis,
            Margin = new Thickness(0, 3, 0, 0),
            IsVisible = false
        };
        card.ArgsTitle = new TextBlock { Text = "АРГУМЕНТЫ", FontSize = 9, Foreground = Brush.Parse("#667085"), Margin = new Thickness(0, 4, 0, 2) };
        card.ArgsText = new SelectableTextBlock
        {
            Text = "—",
            FontFamily = new FontFamily("Consolas"),
            FontSize = 10,
            Foreground = Brush.Parse("#AEB8C8"),
            TextWrapping = TextWrapping.Wrap
        };
        card.ResultTitle = new TextBlock { Text = "РЕЗУЛЬТАТ", FontSize = 9, Foreground = Brush.Parse("#667085"), Margin = new Thickness(0, 8, 0, 2), IsVisible = false };
        card.ResultText = new SelectableTextBlock
        {
            Text = "",
            FontFamily = new FontFamily("Consolas"),
            FontSize = 10,
            Foreground = Brush.Parse("#A7F3D0"),
            TextWrapping = TextWrapping.Wrap
        };
        var bodyStack = new StackPanel { Spacing = 0 };
        bodyStack.Children.Add(card.ArgsTitle);
        bodyStack.Children.Add(card.ArgsText);
        bodyStack.Children.Add(card.ResultTitle);
        bodyStack.Children.Add(card.ResultText);
        card.Body = new Border
        {
            IsVisible = false,
            Margin = new Thickness(0, 6, 0, 0),
            Child = new ScrollViewer
            {
                MaxHeight = 300,
                VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                Content = bodyStack
            }
        };

        card.ApprovalText = new TextBlock
        {
            FontSize = 10,
            Foreground = Brush.Parse("#F5C48B"),
            TextWrapping = TextWrapping.Wrap,
            Margin = new Thickness(0, 6, 0, 4),
            IsVisible = false
        };
        card.ApprovalRow = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 8,
            Margin = new Thickness(0, 0, 0, 4),
            IsVisible = false
        };
        var allowButton = new Button { Content = "Разрешить", FontSize = 10, Padding = new Thickness(10, 4) };
        allowButton.Classes.Add("accent");
        var denyButton = new Button { Content = "Отклонить", FontSize = 10, Padding = new Thickness(10, 4) };
        allowButton.Click += async (_, _) => await ResolveApprovalByIdAsync(card.ApprovalId, true);
        denyButton.Click += async (_, _) => await ResolveApprovalByIdAsync(card.ApprovalId, false);
        card.ApprovalRow.Children.Add(allowButton);
        card.ApprovalRow.Children.Add(denyButton);

        var stack = new StackPanel { Spacing = 0 };
        stack.Children.Add(headerGrid);
        stack.Children.Add(card.Summary);
        stack.Children.Add(card.Meta);
        stack.Children.Add(card.Preview);
        stack.Children.Add(card.ApprovalText);
        stack.Children.Add(card.ApprovalRow);
        stack.Children.Add(card.Body);

        card.Root = new Border { Classes = { "action" }, Child = stack };
        CommitAssistantBlock();
        MessagesPanel.Children.Add(card.Root);
        _actions.Add(card);
        if (!string.IsNullOrEmpty(callId)) _actionCards[callId] = card;

        card.Summary.Text = ActionSummary(card.Tool, card.Args);
        card.Summary.IsVisible = !string.IsNullOrWhiteSpace(card.Summary.Text);
        card.ArgsText.Text = Shorten(PrettyJson(card.Args), 6000);
        RefreshActionVisuals(card);
        SetActionExpanded(card, false);
        if (tool == "skill_read") NoteSkillFromArgs(card.Args);
        if (!_replayingActions) ScrollToEnd();
        return card;
    }

    private void AddActionFromEvent(JsonElement data)
    {
        var callId = S(data, "call_id");
        var tool = S(data, "tool", "tool");
        var argsJson = data.ValueKind == JsonValueKind.Object && data.TryGetProperty("arguments", out var a)
            ? a.GetRawText()
            : "";
        var argTokens = (long)Num(data, "arguments_tokens");
        if (argTokens <= 0) argTokens = EstimateTokensLocal(argsJson);

        // An approved call is announced by approval.requested first: that card
        // already exists, so the same call must update it instead of adding a
        // second card for one tool call.
        if (!string.IsNullOrEmpty(callId) && _actionCards.TryGetValue(callId, out var existing))
        {
            existing.Waiting = false;
            existing.Finished = false;
            existing.ApprovalRow.IsVisible = false;
            if (!string.IsNullOrWhiteSpace(existing.ApprovalText.Text))
                existing.ApprovalText.Text = "Разрешено пользователем. Выполняется…";
            if (string.IsNullOrWhiteSpace(existing.Args) && !string.IsNullOrWhiteSpace(argsJson))
            {
                existing.Args = argsJson;
                existing.ArgsText.Text = Shorten(PrettyJson(argsJson), 6000);
                existing.Summary.Text = ActionSummary(tool, argsJson);
                existing.Summary.IsVisible = !string.IsNullOrWhiteSpace(existing.Summary.Text);
            }
            RefreshActionVisuals(existing);
            if (!_replayingActions) ScrollToEnd();
            return;
        }
        AddActionCard(callId, tool, argsJson, argTokens);
    }

    private void FinishActionFromEvent(JsonElement data)
    {
        var callId = S(data, "call_id");
        if (string.IsNullOrEmpty(callId)) return;
        if (!_actionCards.TryGetValue(callId, out var card))
            card = AddActionCard(callId, S(data, "tool", "tool"), "", 0);
        card.Output = S(data, "output");
        card.ResultTokens = (long)Num(data, "result_tokens");
        if (card.ResultTokens <= 0) card.ResultTokens = EstimateTokensLocal(card.Output);
        card.LatencyMs = (long)Num(data, "latency_ms");
        card.IsError = data.ValueKind == JsonValueKind.Object
                       && data.TryGetProperty("is_error", out var e)
                       && e.ValueKind == JsonValueKind.True;
        card.Finished = true;
        card.ResultText.Text = Shorten(card.Output, 6000);
        card.ResultTitle.IsVisible = !string.IsNullOrWhiteSpace(card.Output);
        card.Preview.Text = ActionResultPreview(card.Output);
        card.Waiting = false;
        card.ApprovalRow.IsVisible = false;
        RefreshActionVisuals(card);
        SetActionExpanded(card, card.Expanded);
        if (!_replayingActions) ScrollToEnd();
    }

    private void ResultActionFromEvent(JsonElement data)
    {
        var callId = S(data, "call_id");
        if (string.IsNullOrEmpty(callId)) return;
        if (!_actionCards.TryGetValue(callId, out var card))
            card = AddActionCard(callId, S(data, "tool", "tool"), "", 0);
        var content = S(data, "content");
        if (content.Length > card.Output.Length) card.Output = content;
        card.IsError = data.ValueKind == JsonValueKind.Object
                       && data.TryGetProperty("is_error", out var e)
                       && e.ValueKind == JsonValueKind.True;
        card.Finished = true;
        card.ResultTokens = Math.Max(card.ResultTokens, EstimateTokensLocal(card.Output));
        card.ResultText.Text = Shorten(card.Output, 6000);
        card.ResultTitle.IsVisible = !string.IsNullOrWhiteSpace(card.Output);
        card.Preview.Text = ActionResultPreview(card.Output);
        card.Waiting = false;
        card.ApprovalRow.IsVisible = false;
        RefreshActionVisuals(card);
        SetActionExpanded(card, card.Expanded);
        if (!_replayingActions) ScrollToEnd();
    }

    private static string ActionResultPreview(string? output)
    {
        if (string.IsNullOrWhiteSpace(output)) return "";
        var lines = output
            .Replace("\r", "")
            .Split('\n')
            .Select(l => l.Trim())
            .Where(l => l.Length > 0 && !l.StartsWith("<untrusted_tool_result", StringComparison.Ordinal))
            .ToArray();
        return Shorten(string.Join(" · ", lines), 220);
    }

    private void RefreshActionVisuals(ActionCard card)
    {
        card.Root.Classes.Remove("running");
        card.Root.Classes.Remove("ok");
        card.Root.Classes.Remove("error");
        card.Root.Classes.Remove("waiting");
        if (card.Waiting || (card.Archived && !card.Finished)) card.Root.Classes.Add("waiting");
        else if (!card.Finished) card.Root.Classes.Add("running");
        else if (card.IsError) card.Root.Classes.Add("error");
        else card.Root.Classes.Add("ok");

        var glyph = card.Waiting ? "⏸" : card.Archived && !card.Finished ? "⏸" : !card.Finished ? "⏳" : card.IsError ? "✕" : "✓";
        card.Header.Text = glyph + "  " + card.Tool;
        card.Header.Foreground = card.Waiting
            ? Brush.Parse("#F5C48B")
            : card.Archived && !card.Finished
                ? Brush.Parse("#8D97AA")
            : !card.Finished
                ? Brush.Parse("#60A5FA")
                : card.IsError ? Brush.Parse("#F87171") : Brush.Parse("#34D399");
        card.Duration.Text = card.Finished ? ActionDuration(card.LatencyMs) : "0.0 s";

        var parts = new List<string>();
        if (card.InTokens > 0 || card.OutTokens > 0)
            parts.Add($"↑{card.InTokens:N0} ↓{card.OutTokens:N0}");
        if (card.ContextTotal > 0) parts.Add($"ctx {card.ContextTotal:N0}");
        if (card.ResultTokens > 0) parts.Add($"рез {card.ResultTokens:N0}");
        if (card.ArgTokens > 0) parts.Add($"арг {card.ArgTokens:N0}");
        // The runtime truncates long tool output and marks the cut with an
        // ellipsis; the card must say that the text is not complete.
        if (card.Output.Length >= 1900 && card.Output.EndsWith("…", StringComparison.Ordinal))
            parts.Add("вывод обрезан");
        var pending = card.Waiting || (card.Archived && !card.Finished);
        card.Meta.Text = card.Waiting
            ? "ждёт подтверждения пользователя"
            : card.Archived && !card.Finished
                ? "подтверждение запрошено (история)"
                : parts.Count > 0 ? string.Join("  ·  ", parts) : (card.Finished ? "без токенов" : "выполняется…");
        if (pending) card.Duration.Text = "";
    }

    private void SetActionExpanded(ActionCard card, bool expanded)
    {
        card.Expanded = expanded;
        card.Body.IsVisible = expanded;
        card.Preview.IsVisible = !expanded && !string.IsNullOrWhiteSpace(card.Preview.Text);
    }

    private void UpdateRunningDurations()
    {
        foreach (var card in _actions)
        {
            if (card.Finished || !card.Live) continue;
            card.Duration.Text = $"{(DateTime.UtcNow - card.StartedAt).TotalSeconds:0.0} s";
        }
    }

    /// <summary>Drop per-conversation tool state; the chat itself is cleared by the caller.</summary>
    private void ClearToolState()
    {
        _actions.Clear();
        _actionCards.Clear();
        _taskMarkers.Clear();
        _planCard = null;
        _planStack = null;
        _usedSkills.Clear();
        _lastUsage = (0, 0);
        _lastContextTotal = 0;
        RenderSkillChips();
    }

    private void NoteSkillFromArgs(string argsJson)
    {
        try
        {
            using var doc = JsonDocument.Parse(argsJson);
            var name = S(doc.RootElement, "name");
            if (!string.IsNullOrWhiteSpace(name)) MarkSkillUsed(name);
        }
        catch { }
    }

    /// <summary>Moves a skill to the top of the panel and marks it as in use.</summary>
    private void MarkSkillUsed(string name)
    {
        name = name.Trim();
        if (string.IsNullOrEmpty(name)) return;
        _usedSkills.RemoveAll(s => string.Equals(s, name, StringComparison.OrdinalIgnoreCase));
        _usedSkills.Insert(0, name);
        RenderSkillChips();
    }

    private void RenderSkillChips()
    {
        SkillChips.Children.Clear();
        const int limit = 60;

        // Used skills first, newest on top, green and checked; then the rest of
        // the catalogue up to a readable limit.
        foreach (var name in _usedSkills)
        {
            var chip = new Border { Classes = { "chip", "used" }, Margin = new Thickness(0, 0, 4, 4) };
            chip.Child = new TextBlock
            {
                Text = "✓ " + name,
                FontSize = 10,
                FontWeight = FontWeight.SemiBold,
                Foreground = Brush.Parse("#6EE7B7")
            };
            ToolTip.SetTip(chip, "Используется в этом диалоге");
            SkillChips.Children.Add(chip);
        }

        var shown = _usedSkills.Count;
        foreach (var name in _availableSkills)
        {
            if (shown >= limit) break;
            if (_usedSkills.Contains(name, StringComparer.OrdinalIgnoreCase)) continue;
            var chip = new Border { Classes = { "chip" }, Margin = new Thickness(0, 0, 4, 4) };
            chip.Child = new TextBlock { Text = name, FontSize = 10, Foreground = Brush.Parse("#8D97AA") };
            SkillChips.Children.Add(chip);
            shown++;
        }

        var hidden = _availableSkills.Count + _usedSkills.Count - shown;
        if (hidden > 0)
        {
            var more = new Border { Classes = { "chip" } };
            more.Child = new TextBlock { Text = $"+{hidden} ещё", FontSize = 10, Foreground = Brush.Parse("#667085") };
            SkillChips.Children.Add(more);
        }
        if (shown == 0 && hidden <= 0)
            SkillChips.Children.Add(new TextBlock { Text = "нет данных", FontSize = 10, Classes = { "muted" } });

        SkillSummaryText.Text = _availableSkills.Count > 0
            ? $"{_usedSkills.Count} из {_availableSkills.Count}"
            : $"{_usedSkills.Count}";
    }

    private async Task LoadSkillsAsync()
    {
        if (_api == null) return;
        try
        {
            var doc = await _api.GetAsync("/api/skills");
            _availableSkills.Clear();
            if (doc.TryGetProperty("skills", out var arr) && arr.ValueKind == JsonValueKind.Array)
                foreach (var s in arr.EnumerateArray())
                {
                    var name = S(s, "name");
                    if (!string.IsNullOrWhiteSpace(name)) _availableSkills.Add(name);
                }
        }
        catch (Exception ex) { DebugLog.Write("ERROR", "Load skills failed", ex); }
        RenderSkillChips();
    }

    private async Task LoadMcpSummaryAsync()
    {
        if (_api == null) return;
        try
        {
            var doc = await _api.GetAsync("/api/mcp");
            var connected = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            if (doc.TryGetProperty("connected", out var c) && c.ValueKind == JsonValueKind.Array)
                foreach (var item in c.EnumerateArray())
                    if (item.ValueKind == JsonValueKind.String) connected.Add(item.GetString() ?? "");
            var servers = new List<(string Name, string Id, string Transport)>();
            if (doc.TryGetProperty("servers", out var sarr) && sarr.ValueKind == JsonValueKind.Array)
                foreach (var s in sarr.EnumerateArray())
                    servers.Add((S(s, "name", S(s, "id")), S(s, "id"), S(s, "transport")));

            McpSummaryText.Text = servers.Count == 0 ? "нет серверов" : $"{connected.Count} из {servers.Count}";
            McpSummaryList.Children.Clear();
            if (servers.Count == 0)
            {
                McpSummaryList.Children.Add(new TextBlock { Text = "Не подключено", FontSize = 10, Classes = { "muted" } });
                return;
            }
            foreach (var server in servers.Take(8))
            {
                var on = connected.Contains(server.Id);
                var row = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*,Auto") };
                row.Children.Add(new TextBlock
                {
                    Text = on ? "●" : "○",
                    FontSize = 10,
                    Foreground = on ? Brush.Parse("#34D399") : Brush.Parse("#667085"),
                    Margin = new Thickness(0, 0, 6, 0)
                });
                var name = new TextBlock
                {
                    Text = Shorten(string.IsNullOrWhiteSpace(server.Name) ? server.Id : server.Name, 26),
                    FontSize = 10,
                    Foreground = on ? Brush.Parse("#D6DEEA") : Brush.Parse("#8D97AA"),
                    TextTrimming = TextTrimming.CharacterEllipsis
                };
                Grid.SetColumn(name, 1);
                row.Children.Add(name);
                var transport = new TextBlock
                {
                    Text = server.Transport,
                    FontSize = 9,
                    Foreground = Brush.Parse("#667085"),
                    Margin = new Thickness(6, 0, 0, 0)
                };
                Grid.SetColumn(transport, 2);
                row.Children.Add(transport);
                McpSummaryList.Children.Add(row);
            }
            if (servers.Count > 8)
                McpSummaryList.Children.Add(new TextBlock { Text = $"+{servers.Count - 8} ещё", FontSize = 9, Classes = { "muted" } });
        }
        catch (Exception ex) { DebugLog.Write("ERROR", "Load MCP summary failed", ex); }
    }

    /// <summary>
    /// Rebuilds one ordered timeline for a session: chat messages, tool calls
    /// and task events merged by their runtime timestamps. Older sessions that
    /// stored only messages degrade to the message list they always had.
    /// </summary>
    private async Task LoadSessionTimelineAsync(string id)
    {
        if (_api == null) return;
        try
        {
            var sessionTask = _api.GetAsync($"/api/sessions/{id}");
            var eventsTask = _api.GetAsync($"/api/sessions/{id}/events?limit=4000");
            await Task.WhenAll(sessionTask, eventsTask);
            var session = sessionTask.Result;
            var eventsDoc = eventsTask.Result;

            var items = new List<(DateTimeOffset At, int Order, string Kind, string TaskId, JsonElement Data)>();
            var order = 0;
            if (session.TryGetProperty("messages", out var messages) && messages.ValueKind == JsonValueKind.Array)
                foreach (var m in messages.EnumerateArray())
                {
                    var role = S(m, "role");
                    if (role == "tool") continue;
                    items.Add((ParseTimestamp(S(m, "created_at")), order++, "message", S(m, "task_id"), m));
                }
            if (eventsDoc.TryGetProperty("events", out var events) && events.ValueKind == JsonValueKind.Array)
                foreach (var ev in events.EnumerateArray())
                {
                    var kind = S(ev, "kind");
                    if (kind is "message.delta" or "message.completed" or "task.usage" or "context.usage"
                        or "task.iteration" or "task.recovered" or "system.notify")
                        continue;
                    var data = ev.ValueKind == JsonValueKind.Object && ev.TryGetProperty("data", out var d) ? d : default;
                    items.Add((ParseTimestamp(S(ev, "created_at")), order++, kind, S(ev, "task_id"), data));
                }

            items.Sort((a, b) =>
            {
                var cmp = a.At.CompareTo(b.At);
                return cmp != 0 ? cmp : a.Order.CompareTo(b.Order);
            });

            _replayingActions = true;
            _planCard = null;
            _planStack = null;
            // Only a task that still waits for approval gets live buttons; a
            // stored request from a finished task is history, not a prompt.
            var waitingTasks = new HashSet<string>(_allTasks
                .Where(t => S(t, "status") == "WAITING_APPROVAL")
                .Select(t => S(t, "id")));
            foreach (var item in items)
            {
                var at = item.At.ToLocalTime().ToString("HH:mm:ss");
                switch (item.Kind)
                {
                    case "message":
                        AddMessageBubble(S(item.Data, "role"), S(item.Data, "content"), null, S(item.Data, "id"));
                        break;
                    case "tool.started":
                        AddActionFromEvent(item.Data);
                        break;
                    case "tool.finished":
                        FinishActionFromEvent(item.Data);
                        break;
                    case "tool.result":
                        ResultActionFromEvent(item.Data);
                        break;
                    case "task.plan":
                        if (item.Data.ValueKind == JsonValueKind.Object && item.Data.TryGetProperty("plan", out var plan))
                            RenderPlan(plan);
                        break;
                    case "task.created":
                        var restoredGoal = SplitAttachments(S(item.Data, "goal", "Задача")).Body;
                        AddTaskMarker(item.TaskId, restoredGoal);
                        AddActionNote($"{at}  ▶ задача запущена", "#7C8AA0");
                        break;
                    case "task.completed":
                        AddActionNote($"{at}  ✓ задача завершена", "#34D399");
                        break;
                    case "task.failed":
                        AddActionNote($"{at}  ✕ ошибка: {Shorten(S(item.Data, "error"), 160)}", "#F87171");
                        break;
                    case "task.blocked":
                        AddActionNote($"{at}  ⛔ {Shorten(S(item.Data, "reason"), 160)}", "#F59E0B");
                        break;
                    case "task.cancelled":
                        AddActionNote($"{at}  ■ задача остановлена", "#F59E0B");
                        break;
                    case "approval.requested":
                        ShowApprovalCard(item.Data, at, waitingTasks.Contains(item.TaskId));
                        break;
                    case "approval.resolved":
                        ResolveApprovalCardFromHistory(S(item.Data, "approval_id"), IsTrue(item.Data, "approved"));
                        break;
                }
            }

            // Reattach a task that is still running in this session, so live
            // events keep flowing into the reopened chat.
            var active = _allTasks.FirstOrDefault(t =>
                S(t, "session_id") == id &&
                S(t, "status") is "CREATED" or "PLANNING" or "RUNNING" or "VERIFYING" or "WAITING_APPROVAL");
            if (!active.Equals(default(JsonElement)))
            {
                _taskId = S(active, "id");
                _streaming = S(active, "status") is not "WAITING_APPROVAL";
                UpdateSendButton();
                StopButton.IsEnabled = true;
                UpdateTaskHeader(active);
                TopTaskText.Text = "task " + _taskId[..Math.Min(8, _taskId.Length)];
            }
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "Load session timeline failed", ex);
        }
        finally
        {
            _replayingActions = false;
            RenderTaskQueue();
        }
    }

    private static DateTimeOffset ParseTimestamp(string iso) =>
        DateTimeOffset.TryParse(iso, out var dt) ? dt : DateTimeOffset.MinValue;

    /// <summary>A task marker in the chat gives the queue row a scroll target.</summary>
    private void AddTaskMarker(string taskId, string goal)
    {
        if (string.IsNullOrEmpty(taskId) || _taskMarkers.ContainsKey(taskId)) return;
        var marker = new Border
        {
            Background = Brush.Parse("#0F141B"),
            BorderBrush = Brush.Parse("#223044"),
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8),
            Padding = new Thickness(10, 7),
            Margin = new Thickness(0, 0, 0, 8),
            Child = new StackPanel
            {
                Spacing = 2,
                Children =
                {
                    new TextBlock
                    {
                        Text = "ЗАДАЧА · " + Shorten(string.IsNullOrWhiteSpace(goal) ? "без описания" : goal, 180),
                        FontSize = 11,
                        FontWeight = FontWeight.SemiBold,
                        TextWrapping = TextWrapping.Wrap,
                        Foreground = Brush.Parse("#C8D0DC")
                    },
                    new TextBlock { Text = "id " + Shorten(taskId, 12), FontSize = 9, Foreground = Brush.Parse("#667085") }
                }
            }
        };
        CommitAssistantBlock();
        MessagesPanel.Children.Add(marker);
        _taskMarkers[taskId] = marker;
    }

    /// <summary>Approval is requested before tool.started: create or reuse the call card.</summary>
    private void ShowApprovalCard(JsonElement data, string at, bool interactive = true)
    {
        var callId = S(data, "call_id");
        var tool = S(data, "tool", "tool");
        var reason = S(data, "reason");
        if (string.IsNullOrEmpty(callId) || !_actionCards.TryGetValue(callId, out var card))
        {
            var args = data.ValueKind == JsonValueKind.Object && data.TryGetProperty("arguments", out var a)
                ? a.GetRawText()
                : "";
            card = AddActionCard(callId, tool, args, EstimateTokensLocal(args));
        }
        card.ApprovalId = S(data, "approval_id");
        card.Waiting = interactive;
        card.Archived = !interactive;
        card.ApprovalText.Text = (string.IsNullOrWhiteSpace(reason)
            ? "Требуется подтверждение: " + tool
            : "Требуется подтверждение: " + reason) + (interactive ? "" : " (история)");
        card.ApprovalText.IsVisible = true;
        card.ApprovalRow.IsVisible = interactive;
        RefreshActionVisuals(card);
        AddActionNote($"{at}  ⏸ подтверждение: {tool}", "#F59E0B");
    }

    /// <summary>
    /// A stored approval that was already answered must not look like it is
    /// still waiting: the card loses its buttons when the history says so.
    /// </summary>
    private void ResolveApprovalCardFromHistory(string approvalId, bool approved)
    {
        if (string.IsNullOrEmpty(approvalId)) return;
        foreach (var card in _actions.Where(c => c.ApprovalId == approvalId))
        {
            card.Waiting = false;
            card.ApprovalRow.IsVisible = false;
            card.ApprovalText.IsVisible = true;
            card.ApprovalText.Text = approved ? "Разрешено пользователем." : "Отклонено пользователем.";
            RefreshActionVisuals(card);
        }
    }

    private static bool IsTrue(JsonElement e, string prop) =>
        e.ValueKind == JsonValueKind.Object && e.TryGetProperty(prop, out var v) && v.ValueKind == JsonValueKind.True;

    private static string TimeLabel(string iso)
    {
        if (string.IsNullOrWhiteSpace(iso)) return "";
        return DateTimeOffset.TryParse(iso, out var dt) ? dt.ToLocalTime().ToString("HH:mm:ss") : "";
    }

    private void FinishStreaming()
    {
        FlushAssistantDelta();
        _deltaTimer?.Stop();
        var wasStreaming = _streaming;
        _streaming = false;
        UpdateSendButton();
        StopButton.IsEnabled = false;
        // task.status(COMPLETED) and task.completed both land here; commit the
        // answer to the copy transcript only once per turn.
        if (!_assistantCommitted && !string.IsNullOrWhiteSpace(_assistantRaw))
        {
            _transcript.Add("DAVINCHI PREDATOR · AGENT:\n" + _assistantRaw);
            _assistantCommitted = true;
        }
        UpdateWorkspaceHint();
        if (wasStreaming) SetStatus("Готово.");
    }

    private void SetTaskStatus(string status)
    {
        _taskStatus = status;
        TaskStatusText.Text = StatusLabel(status);
        TaskStatusText.Foreground = status switch
        {
            "COMPLETED" => Brush.Parse("#34D399"),
            "RUNNING" or "PLANNING" or "VERIFYING" => Brush.Parse("#60A5FA"),
            "WAITING_APPROVAL" => Brush.Parse("#F59E0B"),
            "BLOCKED" or "FAILED" or "CANCELLED" => Brush.Parse("#F87171"),
            _ => Brush.Parse("#8D97AA")
        };
        TopTaskText.Text = status == "IDLE" ? "" : "статус: " + StatusLabel(status);
        AgentStateText.Text = $"{AgentLabel(SelectedAgentId(), "Оркестратор")}: {StatusLabel(status).ToLowerInvariant()}";
        var running = status is "RUNNING" or "PLANNING" or "VERIFYING";
        PauseButton.IsEnabled = running;
        ResumeButton.IsEnabled = status == "PAUSED";
        StopButton.IsEnabled = running || status is "PAUSED" or "WAITING_APPROVAL";
        if (status is "COMPLETED" or "FAILED" or "BLOCKED" or "CANCELLED")
        {
            ApprovalPanel.IsVisible = false;
            _approvalId = null;
            FinishStreaming();
        }
    }

    private void UpdateTaskHeader(JsonElement task)
    {
        var status = S(task, "status");
        if (!string.IsNullOrEmpty(status)
            && !(status == "CREATED"
                 && (_taskStatus == "PLANNING" || _taskStatus == "RUNNING" || _taskStatus == "VERIFYING")))
            SetTaskStatus(status);
        if (task.TryGetProperty("plan", out var plan)) RenderPlan(plan);
        if (task.TryGetProperty("input_tokens", out var it) && task.TryGetProperty("output_tokens", out var ot))
            MetricTotals.Text = $"{it.GetInt64()} / {ot.GetInt64()}";
    }

    /// <summary>
    /// The plan is part of the conversation: one card that is updated in place
    /// instead of a sidebar block that disappears with the action feed.
    /// </summary>
    private void RenderPlan(JsonElement plan)
    {
        if (plan.ValueKind != JsonValueKind.Array || plan.GetArrayLength() == 0)
        {
            ResetPlanCard();
            return;
        }
        if (_planCard == null || _planStack == null)
        {
            _planStack = new StackPanel { Spacing = 3 };
            var inner = new StackPanel { Spacing = 4 };
            inner.Children.Add(new TextBlock { Text = "ПЛАН", FontSize = 9, Foreground = Brush.Parse("#8D97AA") });
            inner.Children.Add(_planStack);
            _planCard = new Border { Classes = { "toolcard" }, Child = inner };
            CommitAssistantBlock();
            MessagesPanel.Children.Add(_planCard);
        }
        _planStack.Children.Clear();
        foreach (var step in plan.EnumerateArray())
        {
            var status = S(step, "status");
            var icon = status switch
            {
                "completed" => "✓",
                "in_progress" => "◐",
                "failed" => "✕",
                "skipped" => "–",
                _ => "○"
            };
            var color = status switch
            {
                "completed" => "#34D399",
                "in_progress" => "#60A5FA",
                "failed" => "#F87171",
                _ => "#667085"
            };
            _planStack.Children.Add(new TextBlock
            {
                Text = $"{icon}  {S(step, "title")}",
                FontSize = 12,
                Foreground = Brush.Parse(color),
                TextWrapping = TextWrapping.Wrap
            });
        }
        if (!_replayingActions) ScrollToEnd();
    }

    private void ResetPlanCard()
    {
        if (_planCard != null) MessagesPanel.Children.Remove(_planCard);
        _planCard = null;
        _planStack = null;
    }

    private void UpdateUsage(JsonElement data)
    {
        var ttftMs = Num(data, "ttft_ms");
        var latencyMs = Num(data, "latency_ms");
        var input = Num(data, "input_tokens");
        var output = Num(data, "output_tokens");
        var promptTps = Num(data, "prompt_tps");
        var genTps = Num(data, "generation_tps");
        if (genTps <= 0) genTps = Num(data, "tokens_per_sec");
        if (promptTps <= 0 && input > 0 && ttftMs > 0) promptTps = input * 1000.0 / ttftMs;
        if (genTps <= 0 && output > 0 && latencyMs > ttftMs)
            genTps = output * 1000.0 / Math.Max(1, latencyMs - ttftMs);

        if (ttftMs > 0) MetricTtft.Text = $"{ttftMs:0} ms";
        if (promptTps > 0) MetricPromptTps.Text = $"{promptTps:0.0}";
        if (genTps > 0) MetricGenTps.Text = $"{genTps:0.0}";
        if (data.TryGetProperty("input_tokens", out var inputEl) && inputEl.ValueKind == JsonValueKind.Number)
            MetricInput.Text = $"{inputEl.GetInt64():N0}";
        if (data.TryGetProperty("output_tokens", out var outputEl) && outputEl.ValueKind == JsonValueKind.Number)
            MetricOutput.Text = $"{outputEl.GetInt64():N0}";
        if (data.TryGetProperty("total_input", out var ti) && data.TryGetProperty("total_output", out var to))
            MetricTotals.Text = $"{ti.GetInt64():N0} / {to.GetInt64():N0}";
    }

    private void UpdateContext(JsonElement report)
    {
        if (!report.TryGetProperty("total_tokens", out var totalEl)
            || !report.TryGetProperty("budget", out var budgetEl)
            || totalEl.ValueKind != JsonValueKind.Number
            || budgetEl.ValueKind != JsonValueKind.Number)
            return;

        var total = totalEl.GetInt64();
        var budget = Math.Max(1, budgetEl.GetInt64());
        _contextBudget = budget;
        var left = Math.Max(0, budget - total);
        var usedPct = Math.Clamp(total * 100.0 / budget, 0, 100);
        var leftPct = Math.Clamp(left * 100.0 / budget, 0, 100);
        ContextBar.Value = usedPct;
        ContextText.Text = $"{total:N0} / {budget:N0}";
        ContextRemainingText.Text = $"осталось {left:N0} ({leftPct:0}%)";

        var system = Num(report, "system_tokens");
        var history = Num(report, "history_tokens");
        var tools = Num(report, "tool_tokens");
        var compacted = report.TryGetProperty("compacted", out var c) && c.ValueKind == JsonValueKind.True;
        var dropped = Num(report, "dropped_messages");
        ContextDetail.Text = $"system {system:N0} · history {history:N0} · tools {tools:N0}" +
                             (compacted ? $" · сжато, отброшено {dropped:N0}" : "");
    }

    private void OnStopClick(object? sender, RoutedEventArgs e) => _ = StopTaskAsync();
    private async Task StopTaskAsync()
    {
        if (_api == null || _taskId == null) return;
        if (_taskStatus is "COMPLETED" or "FAILED" or "BLOCKED" or "CANCELLED" or "IDLE") return;
        try
        {
            DebugLog.Write("INFO", $"Stop task: {_taskId} status={_taskStatus}");
            await _api.PostAsync($"/api/tasks/{_taskId}/cancel", new { });
            SetStatus("Запрошена остановка задачи.");
        }
        catch (Exception ex) { DebugLog.Write("ERROR", "Stop failed", ex); SetStatus("Остановка: " + ex.Message); }
    }

    private void OnPauseClick(object? sender, RoutedEventArgs e) => _ = PauseAsync();
    private async Task PauseAsync()
    {
        if (_api == null || _taskId == null) return;
        if (_taskStatus is not ("RUNNING" or "PLANNING" or "VERIFYING"))
        {
            SetStatus("Пауза доступна только для выполняющейся задачи.");
            return;
        }
        try
        {
            DebugLog.Write("INFO", $"Pause task: {_taskId} status={_taskStatus}");
            await _api.PostAsync($"/api/tasks/{_taskId}/pause", new { });
            SetStatus("Задача поставлена на паузу.");
        }
        catch (Exception ex) { DebugLog.Write("ERROR", "Pause failed", ex); SetStatus("Пауза: " + ex.Message); }
    }

    private void OnResumeClick(object? sender, RoutedEventArgs e) => _ = ResumeAsync();
    private async Task ResumeAsync()
    {
        if (_api == null || _taskId == null) return;
        if (_taskStatus != "PAUSED")
        {
            SetStatus("Продолжить можно только приостановленную задачу.");
            return;
        }
        try
        {
            DebugLog.Write("INFO", $"Resume task: {_taskId} status={_taskStatus}");
            await _api.PostAsync($"/api/tasks/{_taskId}/resume", new { });
            SetStatus("Задача продолжена.");
            SetTaskStatus("RUNNING");
        }
        catch (Exception ex) { DebugLog.Write("ERROR", "Resume failed", ex); SetStatus("Продолжение: " + ex.Message); }
    }

    private void OnLogoToggleClick(object? sender, PointerPressedEventArgs e)
    {
        e.Handled = true;
        _sidebarCollapsed = !_sidebarCollapsed;
        BodyGrid.ColumnDefinitions[0].Width = new GridLength(_sidebarCollapsed ? 0 : 340);
        SidebarPanel.IsVisible = !_sidebarCollapsed;
        LogoToggle.Opacity = _sidebarCollapsed ? 0.65 : 1;
        SetStatus(_sidebarCollapsed
            ? "Панель сессий свёрнута. Нажмите «D», чтобы вернуть."
            : "Панель сессий развёрнута.");
    }

    private void InitSections()
    {
        void Add(string key, string glyph, string title, string subtitle, int index, MenuItem menu)
        {
            _sections[key] = (title, subtitle, index);
            _sectionGlyphs[key] = glyph;
            _sectionMenus[key] = menu;
        }

        // The chat is the working screen; every other entry swaps the centre
        // pane of the same window. There is exactly one navigation surface.
        Add("chat", "◈", "Чат", "Диалог выбранной сессии", -1, MenuChat);
        Add("tasks", "▤", "Задачи", "Состояние, план, отмена и продолжение задач", 0, MenuTasks);
        Add("memory", "◉", "Память", "FTS + семантический поиск, доверие и происхождение", 1, MenuMemory);
        Add("mcp", "⬡", "MCP", "STDIO, Streamable HTTP и SSE", 2, MenuMcp);
        Add("tools", "⌘", "Инструменты", "Схемы, политика разрешений и источники", 3, MenuTools);
        Add("agents", "◫", "Агенты", "Профили, модели и лимиты", 4, MenuAgents);
        Add("providers", "◎", "LLM", "OpenAI-compatible, Anthropic, Ollama, llama.cpp", 5, MenuProviders);
        Add("voice", "◍", "Голос", "Запись, VAD и распознавание Whisper", 6, MenuVoice);
        Add("monitor", "▥", "Мониторинг", "RAM, VRAM, CPU/GPU, TTFT и tokens/sec", 7, MenuMonitor);
        Add("log", "≣", "Журнал", "События runtime и аудит действий", 8, MenuLog);
        Add("settings", "⚙", "Настройки", "Workspace, язык и подключение", 9, MenuSettings);
        RefreshSectionMenus();
    }

    /// <summary>Section panels live in one centred host; settings is a ScrollViewer.</summary>
    private Control? SectionPanelFor(string key) => key switch
    {
        "tasks" => SectionTasks, "memory" => SectionMemory, "mcp" => SectionMcp,
        "tools" => SectionTools, "agents" => SectionAgents, "providers" => SectionProviders,
        "voice" => SectionVoice, "monitor" => SectionMonitor, "log" => SectionLog,
        "settings" => SectionSettings, _ => null
    };

    private void ShowChat()
    {
        _sectionCts?.Cancel();
        ChatPanel.IsVisible = true;
        SectionPanel.IsVisible = false;
        SetSectionActive("chat");
        InputBox.Focus();
    }

    private void ShowSection(string key)
    {
        var panel = SectionPanelFor(key);
        if (panel == null || !_sections.TryGetValue(key, out var section))
        {
            ShowChat();
            return;
        }
        DebugLog.Write("INFO", "Show section: " + key);
        ChatPanel.IsVisible = false;
        SectionPanel.IsVisible = true;
        foreach (var s in _sections.Keys)
        {
            var p = SectionPanelFor(s);
            if (p != null) p.IsVisible = false;
        }
        panel.IsVisible = true;
        SectionTitle.Text = section.Title;
        SectionSubtitle.Text = section.Subtitle;
        SetSectionActive(key);
        _ = OnSectionShownAsync(section.Index);
    }

    private void SetSectionActive(string key)
    {
        _activeSection = key;
        RefreshSectionMenus();
    }

    /// <summary>Rebuild menu headers so the open section is visibly marked.</summary>
    private void RefreshSectionMenus()
    {
        var en = _language == "en";
        foreach (var (key, item) in _sectionMenus)
        {
            if (!_sections.TryGetValue(key, out var section)) continue;
            var title = en && SectionTitlesEn.TryGetValue(key, out var t) ? t : section.Title;
            var glyph = _sectionGlyphs.TryGetValue(key, out var g) ? g : "•";
            var active = key == _activeSection;
            item.Header = (active ? "●  " : "      ") + glyph + "  " + title;
            item.FontWeight = active ? FontWeight.SemiBold : FontWeight.Normal;
            item.Foreground = active ? Brush.Parse("#E9ECF2") : Brush.Parse("#B9C2D0");
        }
    }

    private static readonly Dictionary<string, string> SectionTitlesEn = new()
    {
        ["chat"] = "Chat", ["tasks"] = "Tasks", ["memory"] = "Memory", ["mcp"] = "MCP",
        ["tools"] = "Tools", ["agents"] = "Agents", ["providers"] = "LLM", ["voice"] = "Voice",
        ["monitor"] = "Monitor", ["log"] = "Log", ["settings"] = "Settings",
    };

    private void OnSectionsMenuOpening(object? sender, EventArgs e) => RefreshSectionMenus();

    private void OnSectionsMenuItemClick(object? sender, RoutedEventArgs e)
    {
        if (sender is not MenuItem item || item.Tag is not string key) return;
        if (key == "chat") { ShowChat(); return; }
        ShowSection(key);
    }

    private async Task OnSectionShownAsync(int index)
    {
        SectionTitle.Text = index switch
        {
            0 => "Активные задачи", 1 => "Долговременная память", 2 => "MCP-серверы",
            3 => "Инструменты", 4 => "Агенты", 5 => "LLM-провайдеры", 6 => "Голосовое управление",
            7 => "Системный мониторинг", 8 => "Журнал событий", 9 => "Настройки", _ => "Раздел"
        };
        SectionSubtitle.Text = index switch
        {
            0 => "Состояние, план, отмена и продолжение задач",
            1 => "FTS + семантический поиск, доверие и происхождение",
            2 => "STDIO, Streamable HTTP и SSE",
            3 => "Схемы, политика разрешений и источники",
            4 => "Профили, модели и лимиты",
            5 => "OpenAI-compatible, Anthropic, Ollama, llama.cpp",
            6 => "Запись, VAD и распознавание Whisper",
            7 => "RAM, VRAM, CPU/GPU, TTFT и tokens/sec",
            8 => "События runtime и аудит действий",
            9 => "Workspace, язык и подключение",
            _ => ""
        };
        _sectionCts?.Cancel();
        var cts = new CancellationTokenSource();
        _sectionCts = cts;
        var version = ++_sectionLoadVersion;
        try
        {
            switch (index)
            {
                case 0: await LoadTasksAsync(cts.Token); break;
                case 1: await LoadMemoryAsync(cts.Token); break;
                case 2: await LoadMcpAsync(cts.Token); break;
                case 3: await LoadToolsAsync(cts.Token); break;
                case 4: await LoadAgentsAsync(cts.Token); break;
                case 5: await LoadProvidersAsync(cts.Token); break;
                case 6: await LoadVoiceStatusAsync(cts.Token); break;
                case 7: await RefreshStateAsync(cts.Token); break;
                case 8: await LoadLogAsync(cts.Token); break;
                case 9: await LoadConfigAsync(cts.Token); break;
            }
        }
        catch (OperationCanceledException) { }
        catch (Exception ex) { if (!cts.IsCancellationRequested) SetStatus(ex.Message); }
        finally
        {
            if (version == _sectionLoadVersion) _sectionCts = null;
            cts.Dispose();
        }
    }

    private async void OnOpenTaskClick(object? sender, RoutedEventArgs e)
    {
        // "Открыть" must do something visible: jump to the chat of the
        // selected task instead of reloading the section we are already in.
        var id = (TaskList.SelectedItem as ListBoxItem)?.Tag as string ?? _taskId;
        if (_api == null || string.IsNullOrEmpty(id)) return;
        try
        {
            var detail = await _api.GetAsync($"/api/tasks/{id}");
            if (!detail.TryGetProperty("task", out var task)) return;
            var sid = S(task, "session_id");
            if (string.IsNullOrEmpty(sid)) return;
            await OpenSessionAsync(sid);
            ShowChat();
            SetStatus("Открыт диалог задачи " + Shorten(id, 8) + ".");
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "Open task failed", ex);
            SetStatus("Открыть задачу: " + ex.Message);
        }
    }

    // ---------------- task queue (left column) ----------------

    /// <summary>
    /// The queue is the task list of the selected session, in orchestrator
    /// order. It is the same source the full Tasks screen uses.
    /// </summary>
    private async Task LoadTaskQueueAsync()
    {
        if (_api == null) return;
        try
        {
            var arr = await _api.GetAsync("/api/tasks");
            _allTasks.Clear();
            if (arr.ValueKind == JsonValueKind.Array)
                foreach (var t in arr.EnumerateArray()) _allTasks.Add(t.Clone());
            RenderTaskQueue();
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "Load task queue failed", ex);
        }
    }

    private void DebounceQueueRefresh()
    {
        if (_queueTimer == null) { _ = LoadTaskQueueAsync(); return; }
        _queueTimer.Stop();
        _queueTimer.Start();
    }

    private void RenderTaskQueue()
    {
        if (TaskQueuePanel == null) return;
        TaskQueuePanel.Children.Clear();
        var sid = _sessionId;
        var tasks = _allTasks
            .Where(t => !string.IsNullOrEmpty(sid) && S(t, "session_id") == sid)
            .OrderBy(t => S(t, "created_at"), StringComparer.Ordinal)
            .ToList();

        TaskQueueEmpty.IsVisible = string.IsNullOrEmpty(sid) || tasks.Count == 0;
        TaskQueueCount.Text = tasks.Count == 0 ? "" : tasks.Count.ToString();

        for (var i = 0; i < tasks.Count; i++)
        {
            var task = tasks[i];
            var id = S(task, "id");
            var status = S(task, "status");
            var goal = SplitAttachments(S(task, "goal")).Body;
            var active = id == _taskId;
            var color = status switch
            {
                "COMPLETED" => "#34D399",
                "RUNNING" or "PLANNING" or "VERIFYING" => "#60A5FA",
                "WAITING_APPROVAL" or "PAUSED" => "#F5C48B",
                "FAILED" or "BLOCKED" or "CANCELLED" => "#F87171",
                _ => "#8D97AA"
            };
            var glyph = status switch
            {
                "COMPLETED" => "✓",
                "RUNNING" => "▶",
                "PLANNING" or "VERIFYING" => "◐",
                "WAITING_APPROVAL" => "⏸",
                "PAUSED" => "‖",
                "FAILED" => "✕",
                "BLOCKED" => "⛔",
                "CANCELLED" => "■",
                _ => "○"
            };
            var row = new Grid { ColumnDefinitions = new ColumnDefinitions("22,*") };
            row.Children.Add(new TextBlock
            {
                Text = (i + 1) + ".",
                FontSize = 10,
                Foreground = Brush.Parse("#667085"),
                VerticalAlignment = VerticalAlignment.Top,
                Margin = new Thickness(0, 1, 0, 0)
            });
            var body = new StackPanel
            {
                Spacing = 1,
                Children =
                {
                    new TextBlock
                    {
                        Text = Shorten(string.IsNullOrWhiteSpace(goal) ? "Задача" : goal, 120),
                        FontSize = 11,
                        TextWrapping = TextWrapping.Wrap,
                        MaxHeight = 32,
                        TextTrimming = TextTrimming.CharacterEllipsis,
                        Foreground = Brush.Parse(active ? "#E9ECF2" : "#C8D0DC")
                    },
                    new TextBlock
                    {
                        Text = glyph + "  " + StatusLabel(status).ToLowerInvariant(),
                        FontSize = 9,
                        Foreground = Brush.Parse(color)
                    }
                }
            };
            Grid.SetColumn(body, 1);
            row.Children.Add(body);
            var item = new Border { Classes = { "qitem" }, Child = row, Tag = id };
            if (active) item.Classes.Add("active");
            ToolTip.SetTip(item, "Открыть эту задачу в чате");
            item.PointerPressed += (_, _) => OnTaskQueueItemPressed(id);
            TaskQueuePanel.Children.Add(item);
        }
    }

    private void OnTaskQueueItemPressed(string taskId)
    {
        ShowChat();
        if (_taskMarkers.TryGetValue(taskId, out var marker) && marker.Parent != null)
        {
            marker.BringIntoView();
            SetStatus("Задача " + Shorten(taskId, 8));
            return;
        }
        // No events were stored for this task: fall back to its record.
        ShowSection("tasks");
        var match = TaskList.Items.OfType<ListBoxItem>().FirstOrDefault(i => i.Tag as string == taskId);
        if (match != null) TaskList.SelectedItem = match;
        _ = ShowTaskRecordAsync(taskId);
    }

    private async Task ShowTaskRecordAsync(string taskId)
    {
        if (_api == null) return;
        try
        {
            var detail = await _api.GetAsync($"/api/tasks/{taskId}");
            if (detail.TryGetProperty("task", out var task))
            {
                TaskDetailText.Text = JsonSerializer.Serialize(task, DisplayJson);
                TaskListHint.Text = "Задача " + Shorten(taskId, 8) + " · " + StatusLabel(S(task, "status"));
            }
        }
        catch (Exception ex) { DebugLog.Write("ERROR", "Show task record failed", ex); }
    }

    // ---------------- tasks ----------------

    private async Task LoadTasksAsync(CancellationToken ct = default)
    {
        if (_api == null) return;
        var arr = await _api.GetAsync("/api/tasks", ct);
        ct.ThrowIfCancellationRequested();
        _tasks.Clear();
        TaskList.Items.Clear();
        if (arr.ValueKind != JsonValueKind.Array) return;
        foreach (var t in arr.EnumerateArray())
        {
            _tasks.Add(t.Clone());
            TaskList.Items.Add(new ListBoxItem
            {
                Tag = S(t, "id"),
                Content = new StackPanel
                {
                    Spacing = 3,
                    Children =
                    {
                        new TextBlock { Text = S(t, "goal"), FontSize = 12, TextWrapping = TextWrapping.Wrap, MaxHeight = 40, TextTrimming = TextTrimming.CharacterEllipsis },
                        new TextBlock { Text = StatusLabel(S(t, "status")) + " · " + AgentLabel(S(t, "agent_id"), S(t, "agent_id")), FontSize = 10, Foreground = Brush.Parse("#8D97AA") }
                    }
                }
            });
        }
        if (TaskList.Items.Count > 0 && TaskList.SelectedIndex < 0)
            TaskList.SelectedIndex = 0;
        TaskListHint.Text = $"{_tasks.Count} задач";
    }

    private async void OnTaskSelected(object? sender, SelectionChangedEventArgs e)
    {
        if (TaskList.SelectedItem is not ListBoxItem item || item.Tag is not string id || _api == null) return;
        try
        {
            var detail = await _api.GetAsync($"/api/tasks/{id}");
            if (detail.TryGetProperty("task", out var task))
            {
                TaskDetailText.Text = JsonSerializer.Serialize(task, DisplayJson);
                TaskListHint.Text = $"{_tasks.Count} задач · выбрана: {StatusLabel(S(task, "status"))}";
                // The task list is also a history browser: selecting an old task
                // must not overwrite the live execution panel of the current one.
                if (id == _taskId) UpdateTaskHeader(task);
            }
        }
        catch (Exception ex) { TaskDetailText.Text = ex.Message; }
    }



    private void OnCancelTaskClick(object? sender, RoutedEventArgs e) => _ = StopSelectedTaskAsync("/cancel");
    private void OnPauseTaskClick(object? sender, RoutedEventArgs e) => _ = StopSelectedTaskAsync("/pause");
    private void OnResumeTaskClick(object? sender, RoutedEventArgs e) => _ = StopSelectedTaskAsync("/resume");

    private async Task StopSelectedTaskAsync(string action)
    {
        if (_api == null || TaskList.SelectedItem is not ListBoxItem item || item.Tag is not string id) return;
        try
        {
            await _api.PostAsync($"/api/tasks/{id}{action}", new { });
            SetStatus($"{action}: {id[..8]}");
            await LoadTasksAsync();
        }
        catch (Exception ex) { SetStatus(ex.Message); }
    }

    // ---------------- memory ----------------

    private async Task LoadMemoryAsync(CancellationToken ct = default)
    {
        if (_api == null) return;
        var arr = await _api.GetAsync("/api/memory", ct);
        ct.ThrowIfCancellationRequested();
        _memories.Clear();
        MemoryList.Items.Clear();
        if (arr.ValueKind != JsonValueKind.Array) return;
        var records = arr.EnumerateArray().ToList();
        var shown = records.Take(200).ToList();
        foreach (var m in shown)
        {
            _memories.Add(m.Clone());
            MemoryList.Items.Add(new ListBoxItem
            {
                Tag = S(m, "id"),
                Content = new StackPanel
                {
                    Spacing = 3,
                    Children =
                    {
                        new TextBlock { Text = $"[{S(m, "kind")} · {S(m, "trust")}] {Shorten(S(m, "text"), 400)}", FontSize = 12, TextWrapping = TextWrapping.Wrap },
                        new TextBlock { Text = "source: " + S(m, "source") + " · " + S(m, "updated_at"), FontSize = 10, Foreground = Brush.Parse("#8D97AA") }
                    }
                }
            });
        }
        MemoryHint.Text = records.Count > shown.Count
            ? $"показано {shown.Count} из {records.Count} записей"
            : $"{records.Count} записей";
    }

    private async void OnMemoryRefreshClick(object? sender, RoutedEventArgs e) { try { await LoadMemoryAsync(); } catch (Exception ex) { SetStatus(ex.Message); } }
    private async void OnMemorySearchClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null) return;
        try
        {
            var arr = await _api.PostAsync("/api/memory/search", new { query = MemorySearchBox.Text ?? "", limit = 20 });
            MemoryList.Items.Clear();
            _memories.Clear();
            foreach (var m in arr.EnumerateArray())
            {
                _memories.Add(m.Clone());
                MemoryList.Items.Add(new ListBoxItem { Tag = S(m, "id"), Content = $"[{S(m, "score")}] {S(m, "text")}" });
            }
        }
        catch (Exception ex) { SetStatus(ex.Message); }
    }

    private async void OnMemoryAddClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null || string.IsNullOrWhiteSpace(MemoryTextBox.Text)) return;
        try
        {
            var kind = (MemoryKindBox.SelectedItem as ComboBoxItem)?.Content?.ToString() ?? "fact";
            await _api.PostAsync("/api/memory", new { kind, text = MemoryTextBox.Text, source = "gui" });
            MemoryTextBox.Text = "";
            await LoadMemoryAsync();
        }
        catch (Exception ex) { SetStatus("Память: " + ex.Message); }
    }

    private async void OnMemoryDeleteClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null || MemoryList.SelectedItem is not ListBoxItem item || item.Tag is not string id) return;
        try { await _api.DeleteAsync($"/api/memory/{id}"); await LoadMemoryAsync(); }
        catch (Exception ex) { SetStatus(ex.Message); }
    }

    private async void OnMemoryTrustClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null || MemoryList.SelectedItem is not ListBoxItem item || item.Tag is not string id) return;
        try { await _api.PostAsync($"/api/memory/{id}/trust", new { trust = "trusted" }); await LoadMemoryAsync(); }
        catch (Exception ex) { SetStatus(ex.Message); }
    }

    private async void OnMemoryMergeClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null) return;
        try { var r = await _api.PostAsync("/api/memory/merge", new { }); SetStatus("Удалено дубликатов: " + S(r, "removed")); await LoadMemoryAsync(); }
        catch (Exception ex) { SetStatus(ex.Message); }
    }

    // ---------------- MCP ----------------

    private async Task LoadMcpAsync(CancellationToken ct = default)
    {
        if (_api == null) return;
        var root = await _api.GetAsync("/api/mcp", ct);
        ct.ThrowIfCancellationRequested();
        _mcpServers.Clear();
        McpList.Items.Clear();
        McpToolsList.Items.Clear();

        // Per-server runtime state: a configured server is not the same as a
        // connected one, and the reason a connection failed must be visible.
        var statuses = new Dictionary<string, (string State, string Error, int Tools)>(StringComparer.OrdinalIgnoreCase);
        if (root.TryGetProperty("status", out var st) && st.ValueKind == JsonValueKind.Array)
        {
            foreach (var s in st.EnumerateArray())
            {
                var sid = S(s, "id");
                var count = s.TryGetProperty("tools", out var tn) && tn.TryGetInt32(out var tv) ? tv : 0;
                statuses[sid] = (S(s, "state"), S(s, "error"), count);
            }
        }
        var connectedCount = 0;
        if (root.TryGetProperty("connected", out var conn) && conn.ValueKind == JsonValueKind.Array)
            connectedCount = conn.GetArrayLength();

        if (root.TryGetProperty("servers", out var servers) && servers.ValueKind == JsonValueKind.Array)
        {
            foreach (var s in servers.EnumerateArray())
            {
                _mcpServers.Add(s.Clone());
                var id = S(s, "id");
                statuses.TryGetValue(id, out var status);
                var state = string.IsNullOrEmpty(status.State) ? "disconnected" : status.State;
                var color = state switch
                {
                    "connected" => "#3FB950",
                    "error" => "#F85149",
                    "connecting" => "#D29922",
                    _ => "#8D97AA",
                };
                var label = state switch
                {
                    "connected" => $"подключён · инструментов: {status.Tools}",
                    "error" => "ошибка подключения",
                    "connecting" => "подключение…",
                    "disconnected" => "не подключён",
                    _ => state,
                };
                var panel = new StackPanel { Spacing = 2 };
                panel.Children.Add(new TextBlock { Text = S(s, "name") + "  ·  " + S(s, "transport"), FontSize = 12, FontWeight = FontWeight.SemiBold });
                panel.Children.Add(new TextBlock { Text = S(s, "command", S(s, "url")), FontSize = 10, Foreground = Brush.Parse("#8D97AA") });
                panel.Children.Add(new TextBlock { Text = label, FontSize = 10, Foreground = Brush.Parse(color) });
                if (!string.IsNullOrWhiteSpace(status.Error))
                    panel.Children.Add(new TextBlock { Text = status.Error, FontSize = 10, Foreground = Brush.Parse("#F85149"), TextWrapping = TextWrapping.Wrap });
                McpList.Items.Add(new ListBoxItem { Tag = id, Content = panel });
            }
        }
        if (root.TryGetProperty("tools", out var tools) && tools.ValueKind == JsonValueKind.Array)
        {
            foreach (var t in tools.EnumerateArray())
            {
                var title = S(t, "exposed_name", S(t, "name"));
                var desc = S(t, "description");
                McpToolsList.Items.Add(new ListBoxItem { Content = new StackPanel { Spacing = 2, Children = { new TextBlock { Text = title, FontSize = 11, FontWeight = FontWeight.SemiBold }, new TextBlock { Text = desc, FontSize = 10, Foreground = Brush.Parse("#8D97AA"), TextWrapping = TextWrapping.Wrap } } } });
            }
        }
        McpHint.Text = $"серверов: {_mcpServers.Count} · подключено: {connectedCount}";
        await LoadMcpSummaryAsync();
    }

    private async void OnMcpAddClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null) return;
        var name = McpNameBox.Text?.Trim();
        if (string.IsNullOrEmpty(name)) { SetStatus("Укажите id MCP-сервера."); return; }
        var transport = (McpTransportCombo.SelectedItem as ComboBoxItem)?.Content?.ToString() ?? "stdio";
        var command = McpCommandBox.Text?.Trim() ?? "";
        var args = new List<string>();
        var argsText = McpArgsBox.Text?.Trim() ?? "";
        if (argsText.Length > 0) args.AddRange(SplitCommandLine(argsText));
        if (!string.IsNullOrEmpty(command))
        {
            // Users may paste a whole command line into the command box; split
            // it so "npx -y pkg" still produces command + args.
            var parts = SplitCommandLine(command);
            if (parts.Count > 1)
            {
                command = parts[0];
                args.InsertRange(0, parts.Skip(1));
            }
        }
        try
        {
            await _api.PostAsync("/api/mcp", new
            {
                id = name, name, transport,
                command = string.IsNullOrWhiteSpace(command) ? null : command,
                args = args.ToArray(),
                url = string.IsNullOrWhiteSpace(McpUrlBox.Text) ? null : McpUrlBox.Text.Trim(),
                headers = new Dictionary<string, string>(),
                env = ParseEnv(McpEnvBox.Text),
            });
            await LoadMcpAsync();
            SetStatus("MCP-сервер добавлен.");
        }
        catch (Exception ex) { SetStatus("MCP: " + ex.Message); await LoadMcpAsync(); }
    }

    private async void OnMcpContext7Click(object? sender, RoutedEventArgs e)
    {
        if (_api == null) return;
        McpNameBox.Text = "context7";
        McpTransportCombo.SelectedIndex = 1;
        McpCommandBox.Text = "";
        McpArgsBox.Text = "";
        McpUrlBox.Text = "https://mcp.context7.com/mcp";
        McpEnvBox.Text = "";
        try
        {
            await _api.PostAsync("/api/mcp", new
            {
                id = "context7",
                name = "Context7 Documentation",
                transport = "http",
                command = (string?)null,
                args = Array.Empty<string>(),
                url = "https://mcp.context7.com/mcp",
                headers = new Dictionary<string, string>(),
                env = new Dictionary<string, string>(),
            });
            await LoadMcpAsync();
            SetStatus("Context7 подключён.");
        }
        catch (Exception ex) { SetStatus("Context7: " + ex.Message); await LoadMcpAsync(); }
    }

    private static List<string> SplitCommandLine(string text)
    {
        var result = new List<string>();
        var current = "";
        var quote = '\0';
        foreach (var ch in text)
        {
            if (quote != '\0')
            {
                if (ch == quote) quote = '\0';
                else current += ch;
            }
            else if (ch == '"' || ch == '\'')
            {
                quote = ch;
            }
            else if (char.IsWhiteSpace(ch))
            {
                if (current.Length > 0) { result.Add(current); current = ""; }
            }
            else current += ch;
        }
        if (current.Length > 0) result.Add(current);
        return result;
    }

    private static Dictionary<string, string> ParseEnv(string? text)
    {
        var env = new Dictionary<string, string>();
        if (string.IsNullOrWhiteSpace(text)) return env;
        foreach (var chunk in text.Split(';', StringSplitOptions.RemoveEmptyEntries))
        {
            var idx = chunk.IndexOf('=');
            if (idx <= 0) continue;
            var key = chunk[..idx].Trim();
            var value = chunk[(idx + 1)..].Trim();
            if (key.Length > 0) env[key] = value;
        }
        return env;
    }

    private string? SelectedMcpId() => (McpList.SelectedItem as ListBoxItem)?.Tag as string;

    private async void OnMcpConnectClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null || SelectedMcpId() is not string id) return;
        try { await _api.PostAsync($"/api/mcp/{id}/connect", new { }); await LoadMcpAsync(); }
        catch (Exception ex) { SetStatus("MCP connect: " + ex.Message); }
    }

    private async void OnMcpRestartClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null || SelectedMcpId() is not string id) return;
        try { await _api.PostAsync($"/api/mcp/{id}/restart", new { }); await LoadMcpAsync(); }
        catch (Exception ex) { SetStatus("MCP restart: " + ex.Message); }
    }

    private async void OnMcpDisconnectClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null || SelectedMcpId() is not string id) return;
        try { await _api.PostAsync($"/api/mcp/{id}/disconnect", new { }); await LoadMcpAsync(); }
        catch (Exception ex) { SetStatus(ex.Message); }
    }

    private async void OnMcpDeleteClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null || SelectedMcpId() is not string id) return;
        try { await _api.DeleteAsync($"/api/mcp/{id}"); await LoadMcpAsync(); }
        catch (Exception ex) { SetStatus(ex.Message); }
    }

    // ---------------- tools, agents ----------------

    private async Task LoadToolsAsync(CancellationToken ct = default)
    {
        if (_api == null) return;
        var arr = await _api.GetAsync("/api/tools", ct);
        ct.ThrowIfCancellationRequested();
        ToolList.Items.Clear();
        if (arr.ValueKind != JsonValueKind.Array) return;
        foreach (var t in arr.EnumerateArray())
        {
            ToolList.Items.Add(new ListBoxItem
            {
                Content = new StackPanel
                {
                    Spacing = 3,
                    Children =
                    {
                        new TextBlock { Text = S(t, "name") + "   [" + S(t, "permission") + "]", FontSize = 12, FontWeight = FontWeight.SemiBold },
                        new TextBlock { Text = S(t, "description"), FontSize = 10, Foreground = Brush.Parse("#8D97AA"), TextWrapping = TextWrapping.Wrap }
                    }
                }
            });
        }
    }

    private async Task LoadAgentsAsync(CancellationToken ct = default)
    {
        if (_api == null) return;
        var arr = await _api.GetAsync("/api/agents", ct);
        ct.ThrowIfCancellationRequested();
        AgentList.Items.Clear();
        AgentCombo.Items.Clear();
        if (arr.ValueKind != JsonValueKind.Array) return;
        foreach (var a in arr.EnumerateArray())
        {
            var id = S(a, "id");
            var agentName = AgentLabel(id, S(a, "name"));
            AgentList.Items.Add(new ListBoxItem
            {
                Content = new StackPanel
                {
                    Spacing = 3,
                    Children =
                    {
                        new TextBlock { Text = $"{agentName}  ({RoleLabel(S(a, "role"))})", FontSize = 12, FontWeight = FontWeight.SemiBold },
                        new TextBlock { Text = $"модель: {S(a, "model")}  ·  провайдер: {S(a, "provider_id")}  ·  активных: {S(a, "active_tasks")}", FontSize = 10, Foreground = Brush.Parse("#8D97AA") }
                    }
                }
            });
            AgentCombo.Items.Add(new ComboBoxItem { Content = agentName, Tag = id });
        }
        SelectComboByTag(AgentCombo, "orchestrator");
        UpdateModelBadge();
    }



    private void UpdateModelBadge()
    {
        if (AgentCombo.SelectedItem is ComboBoxItem c && c.Tag is string id)
            ModelBadge.Text = AgentLabel(id, id);
    }

    // ---------------- providers ----------------

    private async Task LoadProvidersAsync(CancellationToken ct = default)
    {
        if (_api == null) return;
        var arr = await _api.GetAsync("/api/providers", ct);
        ct.ThrowIfCancellationRequested();
        _providers.Clear();
        ProviderList.Items.Clear();
        foreach (var p in arr.EnumerateArray())
        {
            _providers.Add(p.Clone());
            ProviderList.Items.Add(new ListBoxItem
            {
                Tag = S(p, "id"),
                Content = new StackPanel
                {
                    Spacing = 2,
                    Children =
                    {
                        new TextBlock { Text = S(p, "name") + "  ·  " + S(p, "kind"), FontSize = 12, FontWeight = FontWeight.SemiBold },
                        new TextBlock { Text = S(p, "model") + "  ·  " + S(p, "base_url"), FontSize = 10, Foreground = Brush.Parse("#8D97AA"), TextWrapping = TextWrapping.Wrap }
                    }
                }
            });
        }
        if (ProviderList.Items.Count > 0) ProviderList.SelectedIndex = 0;
    }

    private void OnProviderSelected(object? sender, SelectionChangedEventArgs e)
    {
        if (ProviderList.SelectedItem is not ListBoxItem item || item.Tag is not string id) return;
        var p = _providers.FirstOrDefault(x => S(x, "id") == id);
        if (p.ValueKind != JsonValueKind.Object) return;
        ProviderBaseUrlBox.Text = S(p, "base_url");
        ProviderModelBox.Text = S(p, "model");
        ProviderContextBox.Text = S(p, "context_window");
        ProviderKeyBox.Text = "";
    }

    private async void OnProviderSaveClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null || ProviderList.SelectedItem is not ListBoxItem item || item.Tag is not string id) return;
        try
        {
            // /api/providers returns a short list DTO, while PUT expects the full
            // ProviderConfig (temperature, top_p, retries, ...). Merge into the
            // full config instead of sending the truncated list object.
            var full = await _api.GetAsync("/api/config");
            if (!full.TryGetProperty("providers", out var providers)
                || providers.ValueKind != JsonValueKind.Array)
                throw new InvalidOperationException("В конфиге нет списка провайдеров.");

            JsonElement selected = default;
            foreach (var provider in providers.EnumerateArray())
            {
                if (S(provider, "id") == id) { selected = provider; break; }
            }
            if (selected.ValueKind != JsonValueKind.Object)
                throw new InvalidOperationException($"Провайдер {id} не найден в конфиге.");

            var node = JsonNode.Parse(selected.GetRawText())?.AsObject()
                       ?? throw new InvalidOperationException("Не удалось прочитать конфиг провайдера.");
            node["base_url"] = ProviderBaseUrlBox.Text ?? "";
            node["model"] = ProviderModelBox.Text ?? "";
            if (int.TryParse(ProviderContextBox.Text, out var cw)) node["context_window"] = cw;

            await _api.PutAsync($"/api/providers/{id}", node);
            if (!string.IsNullOrWhiteSpace(ProviderKeyBox.Text))
                await _api.PostAsync($"/api/providers/{id}/secret", new { value = ProviderKeyBox.Text });
            ProviderHint.Text = "Сохранено. Провайдер перезагружен.";
            DebugLog.Write("INFO", $"Provider saved: {id}");
            await LoadProvidersAsync();
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "Provider save failed", ex);
            ProviderHint.Text = ex.Message;
        }
    }

    private async void OnProviderTestClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null || ProviderList.SelectedItem is not ListBoxItem item || item.Tag is not string id) return;
        try
        {
            var r = await _api.PostAsync($"/api/providers/{id}/test", new { });
            var models = r.TryGetProperty("models", out var m) && m.ValueKind == JsonValueKind.Array ? m.GetArrayLength() : 0;
            ProviderHint.Text = $"Соединение OK. Моделей: {models}.";
        }
        catch (Exception ex) { ProviderHint.Text = "Ошибка: " + ex.Message; }
    }

    // ---------------- voice ----------------

    private async Task LoadVoiceStatusAsync(CancellationToken ct = default)
    {
        if (_api == null) return;
        var s = await _api.GetAsync("/api/voice/status", ct);
        ct.ThrowIfCancellationRequested();
        var recording = s.TryGetProperty("recording", out var r) && r.ValueKind == JsonValueKind.True;
        VoiceStatusText.Text = recording ? "● Идёт запись…" : "Запись не запущена";
        VoiceStatusText.Foreground = recording ? Brush.Parse("#F87171") : Brush.Parse("#8D97AA");
        if (s.TryGetProperty("config", out var cfg))
        {
            if (string.IsNullOrEmpty(WhisperUrlBox.Text)) WhisperUrlBox.Text = S(cfg, "whisper_server_url");
        }
    }

    private async void OnVoiceStartClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null) return;
        try { await _api.PostAsync("/api/voice/start", new { }); VoiceStatusText.Text = "● Идёт запись…"; VoiceStatusText.Foreground = Brush.Parse("#F87171"); }
        catch (Exception ex) { VoiceStatusText.Text = ex.Message; }
    }

    private async void OnVoiceStopClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null) return;
        try
        {
            VoiceStatusText.Text = "Распознавание…";
            var r = await _api.PostAsync("/api/voice/stop", new { });
            var text = S(r, "text");
            VoiceTranscript.Text = text;
            VoiceStatusText.Text = "Готово";
            if (!string.IsNullOrWhiteSpace(text)) { InputBox.Text = text; ShowChat(); }
        }
        catch (Exception ex) { VoiceStatusText.Text = "Ошибка: " + ex.Message; }
    }

    private async void OnVoiceSpeakClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null) return;
        try { await _api.PostAsync("/api/voice/speak", new { text = string.IsNullOrWhiteSpace(VoiceTranscript.Text) ? "Голосовой движок готов" : VoiceTranscript.Text }); }
        catch (Exception ex) { VoiceStatusText.Text = ex.Message; }
    }

    private async void OnVoiceSaveClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null) return;
        try
        {
            await _api.PutAsync("/api/config/voice", new
            {
                whisper_server_url = WhisperUrlBox.Text,
                language = (VoiceLangCombo.SelectedItem as ComboBoxItem)?.Content?.ToString() ?? "auto"
            });
            VoiceStatusText.Text = "Настройки голоса сохранены.";
        }
        catch (Exception ex) { VoiceStatusText.Text = ex.Message; }
    }

    // ---------------- monitor, log, settings ----------------

    private async Task RefreshStateAsync(CancellationToken ct = default)
    {
        if (_api == null) return;
        var state = await _api.GetAsync("/api/state", ct);
        ct.ThrowIfCancellationRequested();
        var system = await _api.GetAsync("/api/system", ct);
        ct.ThrowIfCancellationRequested();
        MonitorText.Text = "STATE\n" + JsonSerializer.Serialize(state, DisplayJson) +
                           "\n\nSYSTEM\n" + JsonSerializer.Serialize(system, DisplayJson);
        MonitorUpdated.Text = "обновлено " + DateTime.Now.ToString("HH:mm:ss");
        if (state.TryGetProperty("counts", out var counts))
        {
            if (counts.TryGetProperty("active_tasks", out var at)) TopTaskText.Text = "активных задач: " + at.GetInt64();
        }
        if (state.TryGetProperty("gpu", out var gpu) && gpu.TryGetProperty("gpus", out var gpus) && gpus.ValueKind == JsonValueKind.Array)
        {
            var list = gpus.EnumerateArray().Select(g => $"{S(g, "name")} {S(g, "memory_used_mb")}/{S(g, "memory_total_mb")} MB").ToList();
            SidebarStatus.Text = "runtime: online\n" + string.Join("\n", list);
        }
    }

    private async void OnMonitorRefreshClick(object? sender, RoutedEventArgs e) { try { await RefreshStateAsync(); } catch (Exception ex) { MonitorText.Text = ex.Message; } }

    private void AddLogLine(string line)
    {
        LogList.Items.Insert(0, line);
        while (LogList.Items.Count > 400) LogList.Items.RemoveAt(LogList.Items.Count - 1);
    }

    private async Task LoadLogAsync(CancellationToken ct = default)
    {
        if (_api == null) return;
        var arr = await _api.GetAsync("/api/audit", ct);
        ct.ThrowIfCancellationRequested();
        LogList.Items.Clear();
        if (arr.ValueKind == JsonValueKind.Array)
        {
            foreach (var a in arr.EnumerateArray())
                LogList.Items.Add($"{S(a, "at")}  {S(a, "actor")}  {S(a, "action")}  {S(a, "outcome")}");
        }
        LogHint.Text = DateTime.Now.ToString("HH:mm:ss");
    }

    private void OnLogRefreshClick(object? sender, RoutedEventArgs e) => _ = LoadLogAsync();
    private void OnLogClearClick(object? sender, RoutedEventArgs e) => LogList.Items.Clear();

    private async Task LoadConfigAsync(CancellationToken ct = default)
    {
        if (_api == null) return;
        var cfg = await _api.GetAsync("/api/config", ct);
        ct.ThrowIfCancellationRequested();
        _workspace = S(cfg, "workspace_root", _backend.Workspace);
        SettingsWorkspaceBox.Text = _workspace;
        SettingsApiText.Text = $"API: {_backend.BaseUrl} (loopback)";
        SettingsConfigText.Text = $"Конфигурация: {_backend.ConfigPath}";
        if (cfg.TryGetProperty("context_files", out var ctxFiles)
            && ctxFiles.ValueKind is JsonValueKind.True or JsonValueKind.False)
        {
            ContextFilesCheck.IsChecked = ctxFiles.GetBoolean();
        }
        if (cfg.TryGetProperty("ui", out var uiCfg)
            && uiCfg.TryGetProperty("agent_mode", out var agentMode)
            && agentMode.ValueKind == JsonValueKind.String)
        {
            ModeCombo.SelectedIndex = agentMode.GetString() == "fast" ? 1 : 0;
        }
        if (cfg.TryGetProperty("permissions", out var permissions))
        {
            if (permissions.TryGetProperty("auto_approve_tools", out var auto)
                && auto.ValueKind is JsonValueKind.True or JsonValueKind.False)
            {
                SetAutoApproveCheck(auto.GetBoolean());
            }
            _fullFsAccess = permissions.TryGetProperty("full_fs_access", out var full)
                && full.ValueKind == JsonValueKind.True;
            _suppressFullFsToggle = true;
            FullFsAccessCheck.IsChecked = _fullFsAccess;
            _suppressFullFsToggle = false;
        }
        UpdateWorkspaceHint();
    }

    /// <summary>The chosen task mode is remembered for the next chat.</summary>
    private async void OnModeChanged(object? sender, SelectionChangedEventArgs e)
    {
        if (_api == null) return;
        var mode = (ModeCombo.SelectedItem as ComboBoxItem)?.Tag?.ToString() ?? "deep";
        try
        {
            await _api.PutAsync("/api/config/general", new { agent_mode = mode });
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "save agent mode failed", ex);
        }
    }

    private async void OnSettingsSaveClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null) return;
        try
        {
            var saved = await _api.PutAsync("/api/config/general", new
            {
                workspace_root = SettingsWorkspaceBox.Text,
                language = (SettingsLanguageCombo.SelectedItem as ComboBoxItem)?.Tag?.ToString() ?? "ru",
                full_fs_access = FullFsAccessCheck.IsChecked == true,
                context_files = ContextFilesCheck.IsChecked == true
            });
            _workspace = S(saved, "workspace_root", SettingsWorkspaceBox.Text ?? "");
            _fullFsAccess = FullFsAccessCheck.IsChecked == true;
            UpdateWorkspaceHint();
            SetStatus("Настройки сохранены. Новая рабочая папка действует сразу.");
        }
        catch (Exception ex) { SetStatus(ex.Message); }
    }

    private async void OnCompactClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null || string.IsNullOrEmpty(_sessionId))
        {
            SetStatus("Откройте сессию, чтобы сжать её контекст.");
            return;
        }
        try
        {
            var result = await _api.PostAsync($"/api/sessions/{_sessionId}/compact", new { });
            var ok = result.TryGetProperty("compaction", out var c) && c.ValueKind == JsonValueKind.Object;
            SetStatus(ok ? "Контекст сессии сжат в сводку." : "Сжимать нечего: история ещё короткая.");
        }
        catch (Exception ex) { SetStatus("Сжатие: " + ex.Message); }
    }

    private void OnOpenDataClick(object? sender, RoutedEventArgs e)
    {
        try { Process.Start(new ProcessStartInfo("explorer.exe", Path.GetDirectoryName(_backend.ConfigPath)!) { UseShellExecute = true }); }
        catch (Exception ex) { SetStatus(ex.Message); }
    }



    private void SetAutoApproveCheck(bool value)
    {
        _suppressAutoApproveToggle = true;
        AutoApproveCheck.IsChecked = value;
        _suppressAutoApproveToggle = false;
    }

    private async void OnAutoApproveChanged(object? sender, RoutedEventArgs e)
    {
        if (_suppressAutoApproveToggle || _api == null) return;
        var want = AutoApproveCheck.IsChecked == true;
        if (want && !await ConfirmAutoApproveAsync())
        {
            SetAutoApproveCheck(false);
            return;
        }
        try
        {
            DebugLog.Write("INFO", $"Auto-approve requested: {want}");
            var result = await _api.PostAsync("/api/permissions/auto-approve", new { enabled = want });
            var resolved = result.ValueKind == JsonValueKind.Object && result.TryGetProperty("resolved_pending", out var rp) && rp.ValueKind == JsonValueKind.Number
                ? rp.GetInt64()
                : 0;
            if (want)
            {
                ApprovalPanel.IsVisible = false;
                _approvalId = null;
                _fullFsAccess = true;
                _suppressFullFsToggle = true;
                FullFsAccessCheck.IsChecked = true;
                _suppressFullFsToggle = false;
                UpdateWorkspaceHint();
                SetStatus(resolved > 0
                    ? $"Авто-подтверждение и доступ ко всему диску включены. Уже разрешено запросов: {resolved}."
                    : "Авто-подтверждение и доступ ко всему диску включены: агент работает без остановок.");
            }
            else
            {
                SetStatus("Авто-подтверждение выключено: опасные действия снова требуют подтверждения.");
            }
        }
        catch (Exception ex)
        {
            SetAutoApproveCheck(!want);
            SetStatus("Авто-подтверждение: " + ex.Message);
        }
    }

    private Task<bool> ConfirmAutoApproveAsync() => ConfirmAsync(
        "Разрешить все действия?",
        "Агент будет выполнять команды, записывать файлы и вызывать системные действия без отдельных подтверждений. Одновременно он получит доступ ко всей файловой системе, а не только к рабочей папке.",
        "Жёсткие запреты сохраняются: отключённые инструменты, deny-list команд и сетевой allowlist. Включайте это только для доверенных задач.",
        "Да, разрешить всё");

    private async Task<bool> ConfirmAsync(string title, string body, string warning, string acceptLabel)
    {
        var dialog = new Window
        {
            Title = title,
            Width = 560,
            Height = 300,
            CanResize = false,
            ShowInTaskbar = false,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
        };
        var accepted = false;
        var panel = new StackPanel { Margin = new Thickness(22), Spacing = 12 };
        panel.Children.Add(new TextBlock
        {
            Text = body,
            TextWrapping = TextWrapping.Wrap,
            FontSize = 13,
            FontWeight = FontWeight.SemiBold,
        });
        panel.Children.Add(new TextBlock
        {
            Text = warning,
            TextWrapping = TextWrapping.Wrap,
            FontSize = 12,
            Foreground = Brush.Parse("#F5C48B"),
        });
        var buttons = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 8,
            HorizontalAlignment = HorizontalAlignment.Right,
        };
        var cancel = new Button { Content = "Отмена" };
        var allow = new Button { Content = acceptLabel, Classes = { "accent" } };
        cancel.Click += (_, _) => dialog.Close();
        allow.Click += (_, _) => { accepted = true; dialog.Close(); };
        buttons.Children.Add(cancel);
        buttons.Children.Add(allow);
        panel.Children.Add(buttons);
        dialog.Content = panel;
        await dialog.ShowDialog(this);
        return accepted;
    }

    private async void OnPickWorkspaceClick(object? sender, RoutedEventArgs e) => await PickWorkspaceAsync(false);
    private async void OnBrowseWorkspaceClick(object? sender, RoutedEventArgs e) => await PickWorkspaceAsync(true);

    private async Task PickWorkspaceAsync(bool applyToSettings)
    {
        if (_api == null) return;
        try
        {
            var folders = await StorageProvider.OpenFolderPickerAsync(new FolderPickerOpenOptions
            {
                Title = "Выберите рабочую папку",
                AllowMultiple = false,
            });
            var path = folders.Count > 0 ? folders[0].TryGetLocalPath() : null;
            if (string.IsNullOrWhiteSpace(path)) return;
            await ApplyWorkspaceAsync(path, applyToSettings);
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "workspace picker failed", ex);
            SetStatus("Выбор папки: " + ex.Message);
        }
    }

    private async Task ApplyWorkspaceAsync(string path, bool applyToSettings)
    {
        if (_api == null) return;
        var saved = await _api.PutAsync("/api/config/general", new { workspace_root = path });
        _workspace = S(saved, "workspace_root", path);
        if (applyToSettings) SettingsWorkspaceBox.Text = _workspace;
        UpdateWorkspaceHint();
        SetStatus("Рабочая папка: " + _workspace);
        DebugLog.Write("INFO", $"Workspace changed to {_workspace}");
    }

    private async void OnFullFsAccessChanged(object? sender, RoutedEventArgs e)
    {
        if (_suppressFullFsToggle || _api == null) return;
        var want = FullFsAccessCheck.IsChecked == true;
        if (want && !await ConfirmAsync(
                "Открыть весь диск для агента?",
                "Агент сможет читать и записывать файлы в любом каталоге: другие проекты, драйверы, инструменты, системные папки.",
                "Это снимает ограничение рабочей папкой. Жёсткие запреты (deny-list команд, отключённые инструменты, сетевой allowlist) продолжают действовать. Включайте только на доверенной машине.",
                "Да, открыть весь диск"))
        {
            _suppressFullFsToggle = true;
            FullFsAccessCheck.IsChecked = false;
            _suppressFullFsToggle = false;
            return;
        }
        try
        {
            await _api.PutAsync("/api/config/general", new { full_fs_access = want });
            _fullFsAccess = want;
            UpdateWorkspaceHint();
            SetStatus(want
                ? "Доступ ко всей файловой системе включён."
                : "Доступ снова ограничен рабочей папкой.");
            DebugLog.Write("INFO", $"Full FS access: {want}");
        }
        catch (Exception ex)
        {
            _suppressFullFsToggle = true;
            FullFsAccessCheck.IsChecked = !want;
            _suppressFullFsToggle = false;
            SetStatus("Доступ к диску: " + ex.Message);
        }
    }

    private void UpdateWorkspaceHint()
    {
        var ws = string.IsNullOrWhiteSpace(_workspace) ? _backend.Workspace : _workspace;
        if (_fullFsAccess)
        {
            WorkspaceHint.Text = "доступ: вся файловая система";
            WorkspaceHint.Foreground = Brush.Parse("#F5C48B");
            ComposerHint.Text = "Доступ ко всей файловой системе. Жёсткие запреты команд и сети действуют.";
        }
        else
        {
            WorkspaceHint.Text = "workspace: " + Shorten(ws, 64);
            WorkspaceHint.Foreground = Brush.Parse("#8D97AA");
            ComposerHint.Text = "Рабочая папка: " + Shorten(ws, 90) + " · действия вне неё запрещены.";
        }
    }

    private async void OnApproveClick(object? sender, RoutedEventArgs e) => await ResolveApprovalAsync(true);
    private async void OnDenyClick(object? sender, RoutedEventArgs e) => await ResolveApprovalAsync(false);

    private async Task ResolveApprovalAsync(bool approved)
    {
        if (_approvalId == null) return;
        await ResolveApprovalByIdAsync(_approvalId, approved);
    }

    /// <summary>
    /// One approval path for both the side panel and the card buttons: the
    /// same runtime call, the same state update on every card that waits.
    /// </summary>
    private async Task ResolveApprovalByIdAsync(string approvalId, bool approved)
    {
        if (_api == null || string.IsNullOrEmpty(approvalId)) return;
        try
        {
            DebugLog.Write("INFO", $"Approval resolve id={approvalId} approved={approved}");
            await _api.PostAsync($"/api/approvals/{approvalId}", new { approved, remember = false });
            foreach (var card in _actions.Where(c => c.ApprovalId == approvalId || c.Waiting))
            {
                card.Waiting = false;
                card.ApprovalRow.IsVisible = false;
                card.ApprovalText.Text = approved ? "Разрешено пользователем." : "Отклонено пользователем.";
                RefreshActionVisuals(card);
            }
            if (_approvalId == approvalId)
            {
                ApprovalPanel.IsVisible = false;
                _approvalId = null;
            }
            SetStatus(approved ? "Действие разрешено." : "Действие отклонено.");
        }
        catch (Exception ex) { SetStatus(ex.Message); }
    }

    // ---------------- helpers ----------------

    private void OnDebugClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null)
        {
            SetStatus("Debug: runtime ещё не подключён");
            return;
        }
        if (_debugWindow is { IsVisible: true })
        {
            _debugWindow.Activate();
            return;
        }
        DebugLog.Write("INFO", "Opening Debug window");
        _debugWindow = new DebugWindow(_api);
        _debugWindow.Closed += (_, _) => _debugWindow = null;
        _debugWindow.Show(this);
    }

    private void OnRefreshClick(object? sender, RoutedEventArgs e) => _ = RefreshAllAsync();
    private async Task RefreshAllAsync()
    {
        try
        {
            await LoadSessionsAsync();
            await LoadTasksAsync();
            await LoadSkillsAsync();
            await LoadMcpSummaryAsync();
            await RefreshStateAsync();
            await LoadLogAsync();
            SetStatus("Обновлено.");
        }
        catch (Exception ex) { SetStatus(ex.Message); }
    }

    private void OnLanguageClick(object? sender, RoutedEventArgs e)
    {
        _language = _language == "ru" ? "en" : "ru";
        ApplyLanguage();
    }

    private void ApplyLanguage()
    {
        var en = _language == "en";
        LangButton.Content = en ? "RU" : "EN";
        RefreshSectionMenus();
        NewChatTopButton.Content = en ? "+ New chat" : "+ Новый чат";
        SendButton.Content = en ? "Send ↵" : "Отправить ↵";
        StopButton.Content = en ? "■ Stop" : "■ Стоп";
        if (ChatTitle.Text == "Новый диалог" || ChatTitle.Text == "New chat") ChatTitle.Text = en ? "New chat" : "Новый диалог";
        ChatSubtitle.Text = en ? "Agent runtime · planning · tools · verification" : "Агентный runtime · планирование · инструменты · проверка";
        SetStatus(en ? "Language switched. Runtime messages remain as configured." : "Язык переключён.");
    }

    private void SetStatus(string text) => StatusText.Text = text;

    /// <summary>Follow live output only while the reader is at the bottom.</summary>
    private void ScrollToEnd(bool force = false)
    {
        if (!force && !_stickToBottom) return;
        Dispatcher.UIThread.Post(() => MessagesScroll.ScrollToEnd(), DispatcherPriority.Background);
    }

    private void OnMessagesScrollChanged(object? sender, ScrollChangedEventArgs e)
    {
        var sv = MessagesScroll;
        if (sv == null) return;
        var distance = sv.Extent.Height - sv.Viewport.Height - sv.Offset.Y;
        var atBottom = distance <= 64;
        _stickToBottom = atBottom;
        JumpToLatestButton.IsVisible = !atBottom && sv.Extent.Height > sv.Viewport.Height + 8;
    }

    private void OnJumpToLatestClick(object? sender, RoutedEventArgs e)
    {
        _stickToBottom = true;
        JumpToLatestButton.IsVisible = false;
        Dispatcher.UIThread.Post(() => MessagesScroll.ScrollToEnd(), DispatcherPriority.Background);
    }

    private static string StatusLabel(string status) => status switch
    {
        "COMPLETED" => "ЗАВЕРШЕНА",
        "CREATED" => "СОЗДАНА",
        "RUNNING" => "ВЫПОЛНЯЕТСЯ",
        "PLANNING" => "ПЛАНИРОВАНИЕ",
        "VERIFYING" => "ПРОВЕРКА",
        "PAUSED" => "ПАУЗА",
        "WAITING_APPROVAL" => "ЖДЁТ ПОДТВЕРЖДЕНИЯ",
        "FAILED" => "ОШИБКА",
        "BLOCKED" => "ЗАБЛОКИРОВАНА",
        "CANCELLED" => "ОТМЕНЕНА",
        "IDLE" => "ОЖИДАНИЕ",
        _ => status
    };

    private static string AgentLabel(string id, string fallback) => id switch
    {
        "orchestrator" => "Оркестратор",
        "planner" => "Планировщик",
        "developer" => "Разработчик",
        "researcher" => "Исследователь",
        "reviewer" => "Проверяющий",
        "memory" => "Агент памяти",
        "worker" => "Исполнитель",
        _ => fallback
    };

    private static string RoleLabel(string role) => role switch
    {
        "orchestrator" => "оркестратор",
        "planner" => "планировщик",
        "developer" => "разработчик",
        "researcher" => "исследователь",
        "reviewer" => "проверяющий",
        "memory" => "память",
        "worker" => "исполнитель",
        _ => role
    };

    private static double Num(JsonElement e, string prop)
    {
        return e.ValueKind == JsonValueKind.Object
            && e.TryGetProperty(prop, out var v)
            && v.ValueKind == JsonValueKind.Number
            ? v.GetDouble()
            : 0;
    }

    private static string S(JsonElement e, string prop, string fallback = "")
    {
        if (e.ValueKind == JsonValueKind.Object && e.TryGetProperty(prop, out var v))
        {
            return v.ValueKind switch
            {
                JsonValueKind.String => v.GetString() ?? fallback,
                JsonValueKind.Number => v.ToString(),
                JsonValueKind.True => "true",
                JsonValueKind.False => "false",
                _ => v.ToString()
            };
        }
        return fallback;
    }

    private static string Shorten(string? s, int max)
    {
        if (string.IsNullOrEmpty(s)) return "";
        return s.Length <= max ? s : s[..max] + "…";
    }

    private static void SelectComboByTag(ComboBox combo, string tag)
    {
        foreach (var item in combo.Items)
        {
            if (item is ComboBoxItem c && c.Tag is string t && t == tag)
            {
                combo.SelectedItem = c;
                return;
            }
        }
    }
}
