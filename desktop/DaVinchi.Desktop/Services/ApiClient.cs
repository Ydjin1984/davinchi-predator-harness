using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;

namespace DaVinchi.Desktop.Services;

public sealed class SseEvent
{
    public string Kind { get; init; } = "message";
    public JsonElement Data { get; init; }
}

public sealed class ApiClient : IDisposable
{
    private readonly HttpClient _http;
    public string BaseUrl { get; }
    public string Token { get; }

    public ApiClient(string baseUrl, string token)
    {
        BaseUrl = baseUrl.TrimEnd('/');
        Token = token;
        _http = new HttpClient { Timeout = TimeSpan.FromSeconds(120) };
        _http.DefaultRequestHeaders.Add("x-davinci-token", token);
    }

    private HttpRequestMessage Request(HttpMethod method, string path, object? body = null)
    {
        var req = new HttpRequestMessage(method, BaseUrl + path);
        req.Headers.Add("x-davinci-token", Token);
        if (body != null)
            req.Content = new StringContent(JsonSerializer.Serialize(body), Encoding.UTF8, "application/json");
        return req;
    }

    private async Task<HttpResponseMessage> SendAsync(HttpMethod method, string path, object? body, CancellationToken ct)
    {
        var started = Stopwatch.StartNew();
        try
        {
            var resp = await _http.SendAsync(Request(method, path, body), ct);
            DebugLog.Write("INFO", $"{method.Method} {path} -> {(int)resp.StatusCode} ({started.ElapsedMilliseconds} ms)");
            return resp;
        }
        catch (Exception ex)
        {
            DebugLog.Write("ERROR", $"{method.Method} {path} failed after {started.ElapsedMilliseconds} ms", ex);
            throw;
        }
    }

    public async Task<JsonElement> GetAsync(string path, CancellationToken ct = default)
    {
        using var resp = await SendAsync(HttpMethod.Get, path, null, ct);
        var text = await resp.Content.ReadAsStringAsync(ct);
        if (!resp.IsSuccessStatusCode)
            throw new ApiException((int)resp.StatusCode, text);
        using var doc = JsonDocument.Parse(text);
        return doc.RootElement.Clone();
    }

    public async Task<JsonElement> PostAsync(string path, object? body = null, CancellationToken ct = default)
    {
        using var resp = await SendAsync(HttpMethod.Post, path, body, ct);
        var text = await resp.Content.ReadAsStringAsync(ct);
        if (!resp.IsSuccessStatusCode)
            throw new ApiException((int)resp.StatusCode, text);
        if (string.IsNullOrWhiteSpace(text)) return default;
        using var doc = JsonDocument.Parse(text);
        return doc.RootElement.Clone();
    }

    /// <summary>Multipart upload of local files; the runtime stores them inside the workspace.</summary>
    public async Task<JsonElement> UploadFilesAsync(string path, IReadOnlyList<string> files, CancellationToken ct = default)
    {
        using var form = new MultipartFormDataContent();
        foreach (var file in files)
        {
            var bytes = await File.ReadAllBytesAsync(file, ct);
            var part = new ByteArrayContent(bytes);
            part.Headers.ContentType = new MediaTypeHeaderValue(GuessMime(file));
            form.Add(part, "file", Path.GetFileName(file));
        }
        using var req = new HttpRequestMessage(HttpMethod.Post, BaseUrl + path) { Content = form };
        req.Headers.Add("x-davinci-token", Token);
        using var resp = await _http.SendAsync(req, ct);
        var text = await resp.Content.ReadAsStringAsync(ct);
        if (!resp.IsSuccessStatusCode)
            throw new ApiException((int)resp.StatusCode, text);
        using var doc = JsonDocument.Parse(text);
        return doc.RootElement.Clone();
    }

    public static string GuessMime(string path)
    {
        return Path.GetExtension(path).ToLowerInvariant() switch
        {
            ".png" => "image/png",
            ".jpg" or ".jpeg" => "image/jpeg",
            ".gif" => "image/gif",
            ".webp" => "image/webp",
            ".bmp" => "image/bmp",
            ".svg" => "image/svg+xml",
            ".pdf" => "application/pdf",
            ".txt" or ".log" => "text/plain",
            ".md" => "text/markdown",
            ".json" => "application/json",
            ".csv" => "text/csv",
            ".xml" => "application/xml",
            ".zip" => "application/zip",
            ".mp3" => "audio/mpeg",
            ".wav" => "audio/wav",
            ".mp4" => "video/mp4",
            ".docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ".xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ".pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            _ => "application/octet-stream",
        };
    }

    public async Task<JsonElement> PutAsync(string path, object? body = null, CancellationToken ct = default)
    {
        using var resp = await SendAsync(HttpMethod.Put, path, body, ct);
        var text = await resp.Content.ReadAsStringAsync(ct);
        if (!resp.IsSuccessStatusCode)
            throw new ApiException((int)resp.StatusCode, text);
        if (string.IsNullOrWhiteSpace(text)) return default;
        using var doc = JsonDocument.Parse(text);
        return doc.RootElement.Clone();
    }

    public async Task DeleteAsync(string path, CancellationToken ct = default)
    {
        using var resp = await SendAsync(HttpMethod.Delete, path, null, ct);
        if (!resp.IsSuccessStatusCode)
        {
            var text = await resp.Content.ReadAsStringAsync(ct);
            throw new ApiException((int)resp.StatusCode, text);
        }
    }

    public async IAsyncEnumerable<SseEvent> StreamAsync(string path, [System.Runtime.CompilerServices.EnumeratorCancellation] CancellationToken ct = default)
    {
        DebugLog.Write("INFO", $"SSE {path} connecting");
        var req = Request(HttpMethod.Get, path);
        req.Headers.Accept.ParseAdd("text/event-stream");
        using var resp = await _http.SendAsync(req, HttpCompletionOption.ResponseHeadersRead, ct);
        if (!resp.IsSuccessStatusCode)
            throw new ApiException((int)resp.StatusCode, await resp.Content.ReadAsStringAsync(ct));
        await using var stream = await resp.Content.ReadAsStreamAsync(ct);
        using var reader = new StreamReader(stream);
        string? kind = null;
        var data = new StringBuilder();
        while (!ct.IsCancellationRequested)
        {
            var line = await reader.ReadLineAsync(ct);
            if (line == null) yield break;
            if (line.Length == 0)
            {
                if (data.Length > 0)
                {
                    JsonElement element = default;
                    try
                    {
                        using var doc = JsonDocument.Parse(data.ToString());
                        element = doc.RootElement.Clone();
                    }
                    catch { }
                    yield return new SseEvent { Kind = kind ?? "message", Data = element };
                }
                kind = null;
                data.Clear();
                continue;
            }
            if (line.StartsWith("event:")) kind = line[6..].Trim();
            else if (line.StartsWith("data:")) data.AppendLine(line[5..].TrimStart());
        }
    }

    public void Dispose() => _http.Dispose();
}

public sealed class ApiException : Exception
{
    public int Status { get; }
    public ApiException(int status, string body) : base($"HTTP {status}: {body}") => Status = status;
}
