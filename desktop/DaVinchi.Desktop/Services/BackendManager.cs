using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net.Http;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;

namespace DaVinchi.Desktop.Services;

/// <summary>
/// Starts the Rust runtime (davinci.exe serve) when it is not already running and
/// reads the loopback URL/token from the shared config file.
/// </summary>
public sealed class BackendManager
{
    public string BaseUrl { get; private set; } = "http://127.0.0.1:8477";
    public string Token { get; private set; } = "";
    public string ConfigPath { get; private set; } = "";
    public string Workspace { get; private set; } = "";
    public bool StartedByUs { get; private set; }
    public string LastError { get; private set; } = "";

    private Process? _process;

    public static string DefaultConfigPath()
    {
        var local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        var direct = Path.Combine(local, "davinchi", "DaVinchiDictator", "config.json");
        var data = Path.Combine(local, "davinchi", "DaVinchiDictator", "data", "config.json");
        if (File.Exists(direct)) return direct;
        return data;
    }

    public async Task<bool> EnsureAsync(CancellationToken ct = default)
    {
        ConfigPath = DefaultConfigPath();
        DebugLog.Write("INFO", $"Backend ensure: config={ConfigPath}");
        if (!File.Exists(ConfigPath))
        {
            var alt = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "davinchi", "DaVinchiDictator", "config.json");
            if (File.Exists(alt)) ConfigPath = alt;
        }
        if (File.Exists(ConfigPath) && LoadConfig())
        {
            if (await HealthyAsync(ct)) return true;
        }

        if (!await StartBackendAsync(ct))
            return false;

        for (var i = 0; i < 80; i++)
        {
            await Task.Delay(250, ct);
            if (File.Exists(ConfigPath) && LoadConfig() && await HealthyAsync(ct))
                return true;
        }
        LastError = "Runtime did not become healthy. Check logs.";
        DebugLog.Write("ERROR", LastError);
        return false;
    }

    private bool LoadConfig()
    {
        try
        {
            using var doc = JsonDocument.Parse(File.ReadAllText(ConfigPath));
            var root = doc.RootElement;
            if (root.TryGetProperty("api", out var api))
            {
                var host = api.TryGetProperty("host", out var h) ? h.GetString() : "127.0.0.1";
                var port = api.TryGetProperty("port", out var p) ? p.GetInt32() : 8477;
                var token = api.TryGetProperty("token", out var t) ? t.GetString() : "";
                BaseUrl = $"http://{host}:{port}";
                Token = token ?? "";
            }
            if (root.TryGetProperty("workspace_root", out var w))
                Workspace = w.GetString() ?? "";
            return !string.IsNullOrEmpty(Token);
        }
        catch
        {
            return false;
        }
    }

    private async Task<bool> HealthyAsync(CancellationToken ct)
    {
        try
        {
            using var http = new HttpClient { Timeout = TimeSpan.FromSeconds(2) };
            var resp = await http.GetAsync(BaseUrl + "/api/health", ct);
            return resp.IsSuccessStatusCode;
        }
        catch { return false; }
    }

    private Task<bool> StartBackendAsync(CancellationToken ct)
    {
        var exe = FindBackendExe();
        if (exe == null)
        {
            LastError = "davinci.exe not found. Build the Rust runtime first (cargo build --release).";
            DebugLog.Write("ERROR", LastError);
            return Task.FromResult(false);
        }
        try
        {
            var psi = new ProcessStartInfo
            {
                FileName = exe,
                Arguments = "serve",
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                WorkingDirectory = Path.GetDirectoryName(exe) ?? Environment.CurrentDirectory,
            };
            _process = Process.Start(psi);
            StartedByUs = _process != null;
            DebugLog.Write("INFO", $"Backend started: pid={_process?.Id} exe={exe}");
            if (_process != null)
            {
                _process.OutputDataReceived += (_, e) => { if (e.Data != null) DebugLog.Write("BACKEND", e.Data); };
                _process.ErrorDataReceived += (_, e) => { if (e.Data != null) DebugLog.Write("BACKEND!", e.Data); };
                _process.BeginOutputReadLine();
                _process.BeginErrorReadLine();
            }
            return Task.FromResult(_process != null);
        }
        catch (Exception e)
        {
            LastError = e.Message;
            DebugLog.Write("ERROR", "Backend start failed", e);
            return Task.FromResult(false);
        }
    }

    private static string? FindBackendExe()
    {
        var env = Environment.GetEnvironmentVariable("DAVINCI_BIN");
        if (!string.IsNullOrEmpty(env) && File.Exists(env)) return env;
        var candidates = new List<string>();
        var exeName = OperatingSystem.IsWindows() ? "davinci.exe" : "davinci";
        var baseDir = AppContext.BaseDirectory;
        candidates.Add(Path.Combine(baseDir, exeName));
        var dir = new DirectoryInfo(baseDir);
        for (var i = 0; i < 8 && dir != null; i++)
        {
            candidates.Add(Path.Combine(dir.FullName, "target", "release", exeName));
            candidates.Add(Path.Combine(dir.FullName, "target", "debug", exeName));
            dir = dir.Parent;
        }
        if (OperatingSystem.IsWindows())
            candidates.Add(@"E:\Dictator\DaVinchi-Dictator\target\release\davinci.exe");
        return candidates.FirstOrDefault(File.Exists);
    }

    public void StopIfStarted()
    {
        if (StartedByUs && _process is { HasExited: false })
        {
            try
            {
                _process.Kill(true);
                DebugLog.Write("INFO", "Backend stopped by GUI");
            }
            catch (Exception e) { DebugLog.Write("WARN", "Backend stop failed", e); }
        }
    }
}
