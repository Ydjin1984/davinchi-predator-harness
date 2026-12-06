using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Text.RegularExpressions;

namespace DaVinchi.Desktop.Services;

/// <summary>
/// Small thread-safe UI log used by the Debug window and by API/backend
/// diagnostics. Secrets are redacted before they reach the ring buffer or disk.
/// </summary>
public static class DebugLog
{
    private static readonly object Gate = new();
    private static readonly List<string> Ring = new();
    private static readonly Regex KeyValueSecret = new(
        @"(?i)(x-davinci-token|authorization|api[_-]?key|password|secret|token)\s*[:=]\s*[^\s,;]+",
        RegexOptions.Compiled);
    private static readonly Regex Bearer = new(
        @"Bearer\s+[A-Za-z0-9._\-]+",
        RegexOptions.Compiled);
    private static readonly Regex SkKey = new(
        @"sk-[A-Za-z0-9_\-]{12,}",
        RegexOptions.Compiled);
    private static string? _filePath;

    public static string LogDir { get; private set; } = "";
    public static string FilePath => _filePath ?? "";
    public static bool Verbose { get; set; }

    public static void Init(string logDir)
    {
        try
        {
            LogDir = logDir;
            Directory.CreateDirectory(logDir);
            _filePath = Path.Combine(logDir, "ui.log");
            RotateIfNeeded();
            Write("INFO", $"UI log initialized: {_filePath}");
        }
        catch
        {
            // Logging must never prevent the application from starting.
            _filePath = null;
        }
    }

    public static void Write(string level, string message, Exception? exception = null)
    {
        var line = $"{DateTime.Now:yyyy-MM-dd HH:mm:ss.fff} [{level}] {Redact(message)}";
        if (exception != null)
            line += Environment.NewLine + Redact(exception.ToString());

        lock (Gate)
        {
            Ring.Add(line);
            if (Ring.Count > 3000)
                Ring.RemoveRange(0, Ring.Count - 3000);
            if (_filePath == null)
                return;
            try
            {
                RotateIfNeeded();
                File.AppendAllText(_filePath, line + Environment.NewLine, Encoding.UTF8);
            }
            catch
            {
                // Disk logging is best effort.
            }
        }
    }

    public static string Snapshot(int maxLines = 2000)
    {
        lock (Gate)
        {
            var start = Math.Max(0, Ring.Count - maxLines);
            return string.Join(Environment.NewLine, Ring.GetRange(start, Ring.Count - start));
        }
    }

    public static void Clear()
    {
        lock (Gate)
        {
            Ring.Clear();
            if (_filePath == null) return;
            try { File.WriteAllText(_filePath, ""); } catch { }
        }
    }

    public static string Redact(string text)
    {
        if (string.IsNullOrEmpty(text)) return text;
        text = KeyValueSecret.Replace(text, "$1=[REDACTED]");
        text = Bearer.Replace(text, "Bearer [REDACTED]");
        text = SkKey.Replace(text, "[REDACTED]");
        return text;
    }

    private static void RotateIfNeeded()
    {
        if (_filePath == null || !File.Exists(_filePath)) return;
        var info = new FileInfo(_filePath);
        if (info.Length < 5 * 1024 * 1024) return;
        var previous = _filePath + ".1";
        try
        {
            if (File.Exists(previous)) File.Delete(previous);
            File.Move(_filePath, previous);
        }
        catch { }
    }
}
