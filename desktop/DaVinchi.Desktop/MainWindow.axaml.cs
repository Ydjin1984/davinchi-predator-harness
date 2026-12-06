using Avalonia;
using Avalonia.Controls;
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
    private readonly Dictionary<string, TextBlock> _toolCards = new();
    private readonly List<JsonElement> _tasks = new();
    private readonly List<JsonElement> _memories = new();
    private readonly List<JsonElement> _mcpServers = new();
    private readonly List<JsonElement> _providers = new();
    private string _language = "ru";
    private bool _streaming;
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
    private readonly List<string> _transcript = new();

    private static readonly JsonSerializerOptions DisplayJson = new()
    {
        WriteIndented = true,
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
    };

    public MainWindow()
    {
        var logDir = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "davinchi", "DaVinchiDictator", "data", "logs");
        DebugLog.Init(logDir);
        DebugLog.Write("INFO", "MainWindow constructing");
        InitializeComponent();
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
        ConnectionText.Text = "runtime online";
        HealthDot.Fill = Brush.Parse("#34D399");
        SidebarStatus.Text = "runtime: online";
        try
        {
            await LoadAgentsAsync();
            await LoadSessionsAsync();
            await LoadTasksAsync();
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

    private async Task StreamEventsAsync()
    {
        if (_api == null) return;
        try
        {
            await foreach (var ev in _api.StreamAsync("/api/events", _cts.Token))
            {
                await Dispatcher.UIThread.InvokeAsync(() => HandleEvent(ev));
            }
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            await Dispatcher.UIThread.InvokeAsync(() => SetStatus("Поток событий остановлен: " + ex.Message));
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
                if (data.TryGetProperty("content", out var c) && c.ValueKind == JsonValueKind.String)
                    SetAssistantText(c.GetString() ?? "");
                break;
            case "tool.started":
                AddToolCard(S(data, "call_id"), S(data, "tool"), data.TryGetProperty("arguments", out var a) ? a.ToString() : "", false);
                break;
            case "tool.finished":
                UpdateToolCard(S(data, "call_id"), S(data, "output"), data.TryGetProperty("is_error", out var ie) && ie.ValueKind == JsonValueKind.True, data.TryGetProperty("latency_ms", out var lm) ? lm.GetInt64() : 0);
                break;
            case "task.plan":
                RenderPlan(data.TryGetProperty("plan", out var pl) ? pl : default);
                break;
            case "task.usage":
                UpdateUsage(data);
                break;
            case "context.usage":
                if (data.TryGetProperty("report", out var rep)) UpdateContext(rep);
                break;
            case "approval.requested":
                _approvalId = S(data, "approval_id");
                ApprovalText.Text = $"Инструмент: {S(data, "tool")}\n{S(data, "reason")}\nАргументы: {Shorten(data.TryGetProperty("arguments", out var ar) ? ar.ToString() : "", 500)}";
                ApprovalPanel.IsVisible = true;
                break;
            case "task.status":
                SetTaskStatus(S(data, "status"));
                break;
            case "task.completed":
                SetTaskStatus("COMPLETED");
                SetAssistantText(S(data, "result"));
                FinishStreaming();
                _ = LoadTasksAsync();
                _ = LoadSessionsAsync();
                _ = RefreshStateAsync();
                break;
            case "task.failed":
                SetTaskStatus("FAILED");
                AddSystemBubble("Ошибка: " + S(data, "error"));
                FinishStreaming();
                break;
            case "task.blocked":
                SetTaskStatus("BLOCKED");
                AddSystemBubble("Задача заблокирована: " + S(data, "reason"));
                FinishStreaming();
                break;
            case "task.cancelled":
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
                var item = new ListBoxItem
                {
                    Tag = S(s, "id"),
                    Content = new StackPanel
                    {
                        Spacing = 2,
                        Children =
                        {
                            new TextBlock { Text = S(s, "title", "Без названия"), FontSize = 12, FontWeight = FontWeight.SemiBold, TextTrimming = TextTrimming.CharacterEllipsis },
                            new TextBlock { Text = Shorten(S(s, "updated_at", "").Replace("T", " "), 19), FontSize = 10, Foreground = Brush.Parse("#8D97AA") }
                        }
                    }
                };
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

    private async void OnSessionSelected(object? sender, SelectionChangedEventArgs e)
    {
        if (_suppressSessionSelection) return;
        if (SessionsList.SelectedItem is not ListBoxItem item || item.Tag is not string id) return;
        if (_streaming) return;
        await OpenSessionAsync(id);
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
        SendButton.IsEnabled = true;
        StopButton.IsEnabled = false;
        var detail = await _api.GetAsync($"/api/sessions/{id}");
        if (detail.TryGetProperty("session", out var session))
        {
            ChatTitle.Text = S(session, "title", "Диалог");
            var agentId = S(session, "agent_id", "orchestrator");
            SelectComboByTag(AgentCombo, agentId);
            UpdateModelBadge();
        }
        MessagesPanel.Children.Clear();
        _transcript.Clear();
        _assistantText = null;
        _assistantBubble = null;
        ResetConversationMetrics();
        TaskGoalText.Text = "Нет активной задачи";
        SetTaskStatus("IDLE");
        PlanList.Children.Clear();
        ToolLog.Children.Clear();
        _toolCards.Clear();
        ApprovalPanel.IsVisible = false;
        _approvalId = null;
        if (detail.TryGetProperty("messages", out var messages) && messages.ValueKind == JsonValueKind.Array)
        {
            foreach (var m in messages.EnumerateArray())
            {
                var role = S(m, "role");
                var content = S(m, "content");
                if (role == "tool")
                    AddToolResultBubble(S(m, "name", "tool"), content);
                else
                    AddMessageBubble(role, content);
            }
        }
        ScrollToEnd();
    }

    private async void OnSendClick(object? sender, RoutedEventArgs e) => await SendAsync();
    private async void OnInputKeyDown(object? sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter && e.KeyModifiers.HasFlag(KeyModifiers.Control))
        {
            e.Handled = true;
            await SendAsync();
        }
    }

    private async Task SendAsync()
    {
        if (_api == null || _streaming) return;
        var text = InputBox.Text?.Trim();
        if (string.IsNullOrEmpty(text)) return;
        InputBox.Text = "";
        DebugLog.Write("INFO", $"Send: agent={SelectedAgentId()} chars={text.Length} session={_sessionId ?? "-"}");
        try
        {
            if (_sessionId == null)
            {
                var created = await _api.PostAsync("/api/sessions", new { title = text.Length > 60 ? text[..60] : text, agent_id = SelectedAgentId() });
                var newId = S(created, "id");
                if (string.IsNullOrWhiteSpace(newId))
                    throw new InvalidOperationException("runtime не вернул идентификатор сессии");
                _sessionId = newId;
                _draftChat = false;
                ChatTitle.Text = text.Length > 60 ? text[..60] : text;
                await LoadSessionsAsync();
            }
            AddMessageBubble("user", text);
            StartAssistantBubble();
            _approvalId = null;
            ApprovalPanel.IsVisible = false;
            PlanList.Children.Clear();
            ToolLog.Children.Clear();
            _toolCards.Clear();
            SetTaskStatus("PLANNING");
            _streaming = true;
            SendButton.IsEnabled = false;
            StopButton.IsEnabled = true;
            ComposerHint.Text = "Агент выполняется…";
            var resp = await _api.PostAsync("/api/chat", new { session_id = _sessionId, agent_id = SelectedAgentId(), message = text });
            if (resp.TryGetProperty("task", out var task))
            {
                _taskId = S(task, "id");
                DebugLog.Write("INFO", $"Task started: {_taskId} session={_sessionId}");
                TaskGoalText.Text = S(task, "goal", text);
                TopTaskText.Text = "task " + _taskId[..8];
                UpdateTaskHeader(task);
            }
            await RefreshStateAsync();
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "Send failed", ex);
            SetStatus("Не удалось отправить: " + ex.Message);
            AddSystemBubble("Ошибка отправки: " + ex.Message);
            FinishStreaming();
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
        _assistantRaw = "";
        _assistantText = null;
        _assistantBubble = null;

        _suppressSessionSelection = true;
        try { SessionsList.SelectedItem = null; }
        finally { _suppressSessionSelection = false; }

        MessagesPanel.Children.Clear();
        ChatTitle.Text = "Новый диалог";
        ChatSubtitle.Text = "Агентный runtime · планирование · инструменты · проверка";
        PlanList.Children.Clear();
        ToolLog.Children.Clear();
        _toolCards.Clear();
        TaskGoalText.Text = "Нет активной задачи";
        SetTaskStatus("IDLE");
        ApprovalPanel.IsVisible = false;
        SendButton.IsEnabled = true;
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
    }

    private void StartAssistantBubble()
    {
        _assistantRaw = "";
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
        if (_assistantText == null) StartAssistantBubble();
        _assistantRaw += delta;
        _assistantText!.Text = (_assistantText.Text ?? "") + delta;
        ScrollToEnd();
    }

    private void SetAssistantText(string text)
    {
        if (string.IsNullOrEmpty(text)) return;
        if (_assistantBubble == null) StartAssistantBubble();
        _assistantRaw = text;
        var stack = new StackPanel { Spacing = 6 };
        stack.Children.Add(MessageHeader("DAVINCHI PREDATOR · AGENT", "#E11D2E", () => _assistantRaw));
        stack.Children.Add(MarkdownRenderer.Build(text));
        _assistantBubble!.Child = stack;
        AttachCopyMenu(_assistantBubble, () => _assistantRaw);
        ScrollToEnd();
    }

    private void AddMessageBubble(string role, string text)
    {
        var isUser = role == "user";
        var title = isUser ? "ВЫ" : role == "assistant" ? "DAVINCHI PREDATOR · AGENT" : role.ToUpperInvariant();
        var stack = new StackPanel { Spacing = 6 };
        stack.Children.Add(MessageHeader(title, isUser ? "#60A5FA" : "#E11D2E", () => text));
        if (role == "assistant")
            stack.Children.Add(MarkdownRenderer.Build(text));
        else
            stack.Children.Add(new SelectableTextBlock { Text = text, TextWrapping = TextWrapping.Wrap, FontSize = 13, LineHeight = 20 });
        var border = new Border { Classes = { "message" }, Child = stack, HorizontalAlignment = isUser ? HorizontalAlignment.Right : HorizontalAlignment.Stretch, MaxWidth = isUser ? 820 : double.PositiveInfinity };
        if (isUser) border.Classes.Add("user");
        AttachCopyMenu(border, () => text);
        MessagesPanel.Children.Add(border);
        _transcript.Add($"{title}:\n{text}");
        ScrollToEnd();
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

    private void AttachCopyMenu(Control target, Func<string> text)
    {
        var item = new MenuItem { Header = "Копировать сообщение" };
        item.Click += (_, _) => CopyToClipboard(text());
        target.ContextMenu = new ContextMenu { ItemsSource = new[] { item } };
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

    private void AddToolResultBubble(string name, string text)
    {
        var card = new Border
        {
            Classes = { "toolcard" },
            Child = new StackPanel
            {
                Spacing = 4,
                Children =
                {
                    new TextBlock { Text = "TOOL · " + name, FontSize = 10, FontWeight = FontWeight.SemiBold, Foreground = Brush.Parse("#60A5FA") },
                    new SelectableTextBlock { Text = Shorten(text, 3000), TextWrapping = TextWrapping.Wrap, FontSize = 11, Foreground = Brush.Parse("#AEB8C8") }
                }
            }
        };
        MessagesPanel.Children.Add(card);
    }

    private void AddToolCard(string callId, string tool, string args, bool isError)
    {
        var body = new SelectableTextBlock { Text = "выполняется…", TextWrapping = TextWrapping.Wrap, FontSize = 11, Foreground = Brush.Parse("#8D97AA") };
        var card = new Border
        {
            Classes = { "toolcard" },
            Child = new StackPanel
            {
                Spacing = 4,
                Children =
                {
                    new TextBlock { Text = "TOOL · " + tool + (isError ? " · ERROR" : ""), FontSize = 10, FontWeight = FontWeight.SemiBold, Foreground = isError ? Brush.Parse("#F87171") : Brush.Parse("#60A5FA") },
                    new TextBlock { Text = Shorten(args, 240), FontSize = 10, Foreground = Brush.Parse("#667085"), TextWrapping = TextWrapping.Wrap },
                    body
                }
            }
        };
        ToolLog.Children.Add(card);
        if (!string.IsNullOrEmpty(callId)) _toolCards[callId] = body;
        ScrollTaskPanel();
    }

    private void UpdateToolCard(string callId, string output, bool isError, long latency)
    {
        if (string.IsNullOrEmpty(callId) || !_toolCards.TryGetValue(callId, out var tb)) return;
        tb.Text = Shorten(output, 2400) + (latency > 0 ? $"\n({latency} ms)" : "");
        tb.Foreground = isError ? Brush.Parse("#F87171") : Brush.Parse("#A7F3D0");
    }

    private void FinishStreaming()
    {
        _streaming = false;
        SendButton.IsEnabled = true;
        StopButton.IsEnabled = false;
        if (!string.IsNullOrWhiteSpace(_assistantRaw))
            _transcript.Add("DAVINCHI PREDATOR · AGENT:\n" + _assistantRaw);
        UpdateWorkspaceHint();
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
        TaskGoalText.Text = S(task, "goal", TaskGoalText.Text ?? "");
        var status = S(task, "status");
        if (!string.IsNullOrEmpty(status)
            && !(status == "CREATED"
                 && (_taskStatus == "PLANNING" || _taskStatus == "RUNNING" || _taskStatus == "VERIFYING")))
            SetTaskStatus(status);
        if (task.TryGetProperty("plan", out var plan)) RenderPlan(plan);
        if (task.TryGetProperty("input_tokens", out var it) && task.TryGetProperty("output_tokens", out var ot))
            MetricTotals.Text = $"{it.GetInt64()} / {ot.GetInt64()}";
    }

    private void RenderPlan(JsonElement plan)
    {
        PlanList.Children.Clear();
        if (plan.ValueKind != JsonValueKind.Array) return;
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
            PlanList.Children.Add(new TextBlock
            {
                Text = $"{icon}  {S(step, "title")}",
                FontSize = 12,
                Foreground = Brush.Parse(color),
                TextWrapping = TextWrapping.Wrap
            });
        }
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
        BodyGrid.ColumnDefinitions[0].Width = new GridLength(_sidebarCollapsed ? 0 : 252);
        SidebarPanel.IsVisible = !_sidebarCollapsed;
        LogoToggle.Opacity = _sidebarCollapsed ? 0.65 : 1;
        SetStatus(_sidebarCollapsed
            ? "Панель сессий свёрнута. Нажмите «D», чтобы вернуть."
            : "Панель сессий развёрнута.");
    }

    private void ShowChat()
    {
        _sectionCts?.Cancel();
        ChatPanel.IsVisible = true;
        SectionPanel.IsVisible = false;
        SetNavActive(NavChat);
    }

    private void ShowSection(string key)
    {
        DebugLog.Write("INFO", "Show section: " + key);
        ChatPanel.IsVisible = false;
        SectionPanel.IsVisible = true;
        var index = key switch
        {
            "tasks" => 0, "memory" => 1, "mcp" => 2, "tools" => 3, "agents" => 4,
            "providers" => 5, "voice" => 6, "monitor" => 7, "log" => 8, "settings" => 9, _ => 0
        };
        var changed = SectionTabs.SelectedIndex != index;
        SectionTabs.SelectedIndex = index;
        SetNavActive(key switch
        {
            "tasks" => NavTasks, "memory" => NavMemory, "mcp" => NavMcp, "tools" => NavTools,
            "agents" => NavAgents, "providers" => NavProviders, "voice" => NavVoice,
            "monitor" => NavMonitor, "log" => NavLog, "settings" => NavSettings, _ => NavChat
        });
        // SelectionChanged loads the section. Load explicitly only when the
        // index did not change (clicking the already selected tab).
        if (!changed) _ = OnSectionShownAsync(index);
    }

    private void SetNavActive(Button active)
    {
        foreach (var b in new[] { NavChat, NavTasks, NavMemory, NavMcp, NavTools, NavAgents, NavProviders, NavVoice, NavMonitor, NavLog, NavSettings })
            b.Classes.Remove("active");
        active.Classes.Add("active");
    }

    private void OnNavClick(object? sender, RoutedEventArgs e)
    {
        if (sender is not Button b || b.Tag is not string key) return;
        if (key == "chat") { ShowChat(); return; }
        ShowSection(key);
    }

    private async void OnSectionTabChanged(object? sender, SelectionChangedEventArgs e)
    {
        if (SectionPanel is null || SectionTabs is null || SectionTitle is null) return;
        // SelectionChanged is a routed event. Without this guard, selecting an
        // item inside TaskList/MemoryList/etc. bubbles up to SectionTabs and
        // re-enters this handler recursively (observed as a 4 GB hang).
        if (!ReferenceEquals(e.Source, SectionTabs)) return;
        if (!SectionPanel.IsVisible) return;
        await OnSectionShownAsync(SectionTabs.SelectedIndex);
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

    private void OnOpenTaskClick(object? sender, RoutedEventArgs e)
    {
        if (_taskId != null) ShowSection("tasks");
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

    private async void OnOpenTaskClickDetail(object? sender, RoutedEventArgs e) { await Task.CompletedTask; }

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
        if (root.TryGetProperty("servers", out var servers) && servers.ValueKind == JsonValueKind.Array)
        {
            foreach (var s in servers.EnumerateArray())
            {
                _mcpServers.Add(s.Clone());
                McpList.Items.Add(new ListBoxItem
                {
                    Tag = S(s, "id"),
                    Content = new StackPanel
                    {
                        Spacing = 2,
                        Children =
                        {
                            new TextBlock { Text = S(s, "name") + "  ·  " + S(s, "transport"), FontSize = 12, FontWeight = FontWeight.SemiBold },
                            new TextBlock { Text = S(s, "command", S(s, "url")), FontSize = 10, Foreground = Brush.Parse("#8D97AA") }
                        }
                    }
                });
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
        McpHint.Text = $"серверов: {_mcpServers.Count}";
    }

    private async void OnMcpAddClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null) return;
        var name = McpNameBox.Text?.Trim();
        if (string.IsNullOrEmpty(name)) { SetStatus("Укажите id MCP-сервера."); return; }
        var transport = (McpTransportCombo.SelectedItem as ComboBoxItem)?.Content?.ToString() ?? "stdio";
        var commandLine = McpCommandBox.Text?.Trim() ?? "";
        var parts = commandLine.Split(' ', StringSplitOptions.RemoveEmptyEntries);
        try
        {
            await _api.PostAsync("/api/mcp", new
            {
                id = name, name, transport,
                command = parts.Length > 0 ? parts[0] : null,
                args = parts.Length > 1 ? parts.Skip(1).ToArray() : Array.Empty<string>(),
                url = string.IsNullOrWhiteSpace(McpUrlBox.Text) ? null : McpUrlBox.Text,
                headers = new Dictionary<string, string>()
            });
            await LoadMcpAsync();
            SetStatus("MCP-сервер добавлен.");
        }
        catch (Exception ex) { SetStatus("MCP: " + ex.Message); }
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

    private void OnAgentSelected(object? sender, SelectionChangedEventArgs e) => UpdateModelBadge();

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

    private async void OnSettingsSaveClick(object? sender, RoutedEventArgs e)
    {
        if (_api == null) return;
        try
        {
            var saved = await _api.PutAsync("/api/config/general", new
            {
                workspace_root = SettingsWorkspaceBox.Text,
                language = (SettingsLanguageCombo.SelectedItem as ComboBoxItem)?.Tag?.ToString() ?? "ru",
                full_fs_access = FullFsAccessCheck.IsChecked == true
            });
            _workspace = S(saved, "workspace_root", SettingsWorkspaceBox.Text ?? "");
            _fullFsAccess = FullFsAccessCheck.IsChecked == true;
            UpdateWorkspaceHint();
            SetStatus("Настройки сохранены. Новая рабочая папка действует сразу.");
        }
        catch (Exception ex) { SetStatus(ex.Message); }
    }

    private void OnOpenDataClick(object? sender, RoutedEventArgs e)
    {
        try { Process.Start(new ProcessStartInfo("explorer.exe", Path.GetDirectoryName(_backend.ConfigPath)!) { UseShellExecute = true }); }
        catch (Exception ex) { SetStatus(ex.Message); }
    }

    private void OnApprovalClick(object? sender, RoutedEventArgs e) { }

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
        if (_api == null || _approvalId == null) return;
        try
        {
            DebugLog.Write("INFO", $"Approval resolve id={_approvalId} approved={approved}");
            await _api.PostAsync($"/api/approvals/{_approvalId}", new { approved, remember = false });
            ApprovalPanel.IsVisible = false;
            _approvalId = null;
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
        NavChat.Content = en ? "◈  Chat" : "◈  Чат";
        NavTasks.Content = en ? "▤  Tasks" : "▤  Задачи";
        NavMemory.Content = en ? "◉  Memory" : "◉  Память";
        NavMcp.Content = en ? "⬡  MCP servers" : "⬡  MCP-серверы";
        NavTools.Content = en ? "⌘  Tools" : "⌘  Инструменты";
        NavAgents.Content = en ? "◫  Agents" : "◫  Агенты";
        NavProviders.Content = en ? "◎  LLM providers" : "◎  LLM-провайдеры";
        NavVoice.Content = en ? "◍  Voice" : "◍  Голос";
        NavMonitor.Content = en ? "▥  Monitor" : "▥  Мониторинг";
        NavLog.Content = en ? "≣  Log" : "≣  Журнал";
        NavSettings.Content = en ? "⚙  Settings" : "⚙  Настройки";
        NewChatTopButton.Content = en ? "+ New chat" : "+ Новый чат";
        SendButton.Content = en ? "Send ↵" : "Отправить ↵";
        StopButton.Content = en ? "■ Stop" : "■ Стоп";
        if (ChatTitle.Text == "Новый диалог" || ChatTitle.Text == "New chat") ChatTitle.Text = en ? "New chat" : "Новый диалог";
        ChatSubtitle.Text = en ? "Agent runtime · planning · tools · verification" : "Агентный runtime · планирование · инструменты · проверка";
        SetStatus(en ? "Language switched. Runtime messages remain as configured." : "Язык переключён.");
    }

    private void SetStatus(string text) => StatusText.Text = text;
    private void ScrollToEnd() => MessagesScroll.ScrollToEnd();
    private void ScrollTaskPanel() { }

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
