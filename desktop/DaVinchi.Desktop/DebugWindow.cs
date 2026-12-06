using Avalonia;
using Avalonia.Controls;
using Avalonia.Input.Platform;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;
using DaVinchi.Desktop.Services;
using System;
using System.Diagnostics;
using System.Linq;
using System.Text.Json;
using System.Threading.Tasks;

namespace DaVinchi.Desktop;

/// <summary>
/// Live diagnostic window: backend log tail, UI log, and a switch that puts the
/// Rust runtime into debug mode through the loopback API.
/// </summary>
public sealed class DebugWindow : Window
{
    private readonly ApiClient _api;
    private readonly TextBox _log;
    private readonly TextBlock _status;
    private readonly CheckBox _verbose;
    private readonly DispatcherTimer _timer;
    private bool _suppress;
    private bool _busy;
    private string _backendLogDir = "";

    public DebugWindow(ApiClient api)
    {
        _api = api;
        Title = "DaVinchi Debug — журнал и подробный режим";
        Width = 1180;
        Height = 760;
        MinWidth = 760;
        MinHeight = 480;
        WindowStartupLocation = WindowStartupLocation.CenterOwner;
        ShowInTaskbar = false;

        _verbose = new CheckBox
        {
            Content = "Подробный режим (backend debug + события UI)",
            FontSize = 12,
            IsChecked = DebugLog.Verbose,
        };
        _verbose.IsCheckedChanged += OnVerboseChanged;

        _status = new TextBlock
        {
            Text = "Загрузка…",
            FontSize = 11,
            Foreground = Brush.Parse("#8D97AA"),
            TextWrapping = TextWrapping.Wrap,
            VerticalAlignment = VerticalAlignment.Center,
        };

        var header = new StackPanel { Spacing = 6, Margin = new Thickness(12, 10, 12, 6) };
        header.Children.Add(_verbose);
        header.Children.Add(_status);
        header.Children.Add(new TextBlock
        {
            Text = "Логи содержат служебные данные и могут содержать фрагменты задач. Секреты маскируются, но не передавайте журнал третьим лицам без проверки.",
            FontSize = 10,
            Foreground = Brush.Parse("#F5C48B"),
            TextWrapping = TextWrapping.Wrap,
        });

        _log = new TextBox
        {
            IsReadOnly = true,
            AcceptsReturn = true,
            TextWrapping = TextWrapping.NoWrap,
            FontFamily = new FontFamily("Cascadia Mono, Consolas"),
            FontSize = 11,
            Margin = new Thickness(12, 0, 12, 0),
            VerticalContentAlignment = VerticalAlignment.Top,
        };
        ScrollViewer.SetVerticalScrollBarVisibility(_log, Avalonia.Controls.Primitives.ScrollBarVisibility.Auto);
        ScrollViewer.SetHorizontalScrollBarVisibility(_log, Avalonia.Controls.Primitives.ScrollBarVisibility.Auto);

        var refresh = new Button { Content = "Обновить" };
        var copy = new Button { Content = "Копировать" };
        var folder = new Button { Content = "Открыть папку логов" };
        var clear = new Button { Content = "Очистить UI-лог" };
        refresh.Click += (_, _) => _ = RefreshAsync();
        copy.Click += async (_, _) =>
        {
            var clipboard = TopLevel.GetTopLevel(this)?.Clipboard;
            if (clipboard != null)
                await clipboard.SetTextAsync(_log.Text ?? "");
        };
        folder.Click += (_, _) => OpenLogFolder();
        clear.Click += (_, _) =>
        {
            DebugLog.Clear();
            _log.Text = "";
        };
        var footer = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 8,
            Margin = new Thickness(12, 8, 12, 12),
        };
        footer.Children.Add(refresh);
        footer.Children.Add(copy);
        footer.Children.Add(folder);
        footer.Children.Add(clear);

        var grid = new Grid
        {
            RowDefinitions = new RowDefinitions("Auto,*,Auto"),
        };
        Grid.SetRow(header, 0);
        Grid.SetRow(_log, 1);
        Grid.SetRow(footer, 2);
        grid.Children.Add(header);
        grid.Children.Add(_log);
        grid.Children.Add(footer);
        Content = grid;

        _timer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1) };
        _timer.Tick += async (_, _) => await RefreshAsync();
        Opened += (_, _) =>
        {
            _timer.Start();
            DebugLog.Write("INFO", "Debug window opened");
            _ = RefreshAsync();
        };
        Closed += (_, _) =>
        {
            _timer.Stop();
            DebugLog.Write("INFO", "Debug window closed");
        };
    }

    private async void OnVerboseChanged(object? sender, Avalonia.Interactivity.RoutedEventArgs e)
    {
        if (_suppress) return;
        var want = _verbose.IsChecked == true;
        try
        {
            var result = await _api.PostAsync("/api/debug", new { enabled = want });
            DebugLog.Verbose = want;
            DebugLog.Write("INFO", want ? "Debug mode enabled" : "Debug mode disabled");
            _status.Text = want
                ? "Подробный режим включён: backend пишет debug/trace, UI логирует payload событий."
                : "Подробный режим выключен: backend пишет info, UI — только метаданные.";
            await RefreshAsync();
        }
        catch (Exception ex)
        {
            _suppress = true;
            _verbose.IsChecked = !want;
            _suppress = false;
            _status.Text = "Не удалось переключить режим: " + ex.Message;
            DebugLog.Write("ERROR", "Debug toggle failed", ex);
        }
    }

    private async Task RefreshAsync()
    {
        if (_busy || !IsVisible) return;
        _busy = true;
        try
        {
            var status = await _api.GetAsync("/api/debug");
            var logs = await _api.GetAsync("/api/logs?lines=500");

            var enabled = status.TryGetProperty("enabled", out var e) && e.ValueKind == JsonValueKind.True;
            var level = S(status, "level");
            _backendLogDir = S(status, "log_dir");
            var backendFile = S(logs, "file");

            _suppress = true;
            _verbose.IsChecked = enabled;
            _suppress = false;
            DebugLog.Verbose = enabled;

            var backendLines = logs.TryGetProperty("lines", out var arr) && arr.ValueKind == JsonValueKind.Array
                ? string.Join(Environment.NewLine, arr.EnumerateArray().Select(x => x.GetString() ?? ""))
                : "";
            var ui = DebugLog.Snapshot(1200);
            _status.Text = $"backend: {level} | файл: {backendFile} | UI: {DebugLog.FilePath}";
            _log.Text =
                $"=== UI LOG ({DebugLog.FilePath}) ==={Environment.NewLine}{ui}{Environment.NewLine}{Environment.NewLine}" +
                $"=== BACKEND LOG ({backendFile}) ==={Environment.NewLine}{backendLines}";
            _log.CaretIndex = _log.Text?.Length ?? 0;
        }
        catch (Exception ex)
        {
            _status.Text = "Журнал недоступен: " + ex.Message;
            DebugLog.Write("WARN", "Debug refresh failed", ex);
        }
        finally
        {
            _busy = false;
        }
    }

    private void OpenLogFolder()
    {
        try
        {
            var dir = string.IsNullOrWhiteSpace(_backendLogDir) ? DebugLog.LogDir : _backendLogDir;
            Process.Start(new ProcessStartInfo("explorer.exe", $"\"{dir}\"") { UseShellExecute = true });
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", "Cannot open log folder", ex);
        }
    }

    private static string S(JsonElement e, string prop)
    {
        return e.ValueKind == JsonValueKind.Object && e.TryGetProperty(prop, out var v) && v.ValueKind == JsonValueKind.String
            ? v.GetString() ?? ""
            : "";
    }
}
