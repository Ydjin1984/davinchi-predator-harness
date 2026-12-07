//! Windows integration layer: clipboard, window inventory, screenshots, shell
//! launch, notifications and UI Automation. Every mutating action is gated by
//! the Permission Manager before it reaches this module.

mod uia;
pub use uia::*;

use crate::error::{HarnessError, Result};
use serde_json::{json, Value};
use std::path::Path;

pub fn is_windows() -> bool {
    cfg!(windows)
}

#[cfg(windows)]
pub fn clipboard_read() -> Result<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    unsafe {
        OpenClipboard(None).map_err(|e| HarnessError::Tool(format!("OpenClipboard: {e}")))?;
        let result = (|| -> Result<String> {
            let handle = GetClipboardData(13 /* CF_UNICODETEXT */)
                .map_err(|e| HarnessError::Tool(format!("GetClipboardData: {e}")))?;
            if handle.is_invalid() {
                return Ok(String::new());
            }
            let hglobal = HGLOBAL(handle.0);
            // Never scan past the allocation: another process can publish a
            // CF_UNICODETEXT block without a NUL terminator.
            let max_units = (GlobalSize(hglobal) as usize) / std::mem::size_of::<u16>();
            let ptr = GlobalLock(hglobal);
            if ptr.is_null() {
                return Err(HarnessError::Tool("clipboard GlobalLock failed".into()));
            }
            let mut len = 0usize;
            let wide = ptr as *const u16;
            while len < max_units && *wide.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(wide, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Ok(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

#[cfg(windows)]
pub fn clipboard_write(text: &str) -> Result<()> {
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * 2;
    unsafe {
        OpenClipboard(None).map_err(|e| HarnessError::Tool(format!("OpenClipboard: {e}")))?;
        let result = (|| -> Result<()> {
            EmptyClipboard().map_err(|e| HarnessError::Tool(format!("EmptyClipboard: {e}")))?;
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes)
                .map_err(|e| HarnessError::Tool(format!("GlobalAlloc: {e}")))?;
            let ptr = GlobalLock(h);
            if ptr.is_null() {
                return Err(HarnessError::Tool("clipboard GlobalLock failed".into()));
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, ptr as *mut u8, bytes);
            let _ = GlobalUnlock(h);
            SetClipboardData(13, Some(HANDLE(h.0)))
                .map_err(|e| HarnessError::Tool(format!("SetClipboardData: {e}")))?;
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}

#[cfg(not(windows))]
pub fn clipboard_read() -> Result<String> {
    Err(HarnessError::Tool("clipboard is only available on Windows".into()))
}
#[cfg(not(windows))]
pub fn clipboard_write(_text: &str) -> Result<()> {
    Err(HarnessError::Tool("clipboard is only available on Windows".into()))
}

#[cfg(windows)]
pub fn list_windows() -> Result<Vec<Value>> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };
    struct Ctx {
        out: Vec<Value>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return BOOL(1);
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let n = GetWindowTextW(hwnd, &mut buf);
        if n <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&buf[..n as usize]);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        ctx.out.push(json!({
            "hwnd": format!("{:x}", hwnd.0 as usize),
            "title": title,
            "pid": pid,
        }));
        BOOL(1)
    }
    let mut ctx = Ctx { out: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut _ as isize));
    }
    Ok(ctx.out)
}

#[cfg(not(windows))]
pub fn list_windows() -> Result<Vec<Value>> {
    Ok(Vec::new())
}

#[cfg(windows)]
pub fn foreground_window() -> Result<Value> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW};
    unsafe {
        let hwnd = GetForegroundWindow();
        let len = GetWindowTextLengthW(hwnd);
        let mut buf = vec![0u16; (len.max(0) + 1) as usize];
        let n = GetWindowTextW(hwnd, &mut buf);
        Ok(json!({"hwnd": format!("{:x}", hwnd.0 as usize), "title": String::from_utf16_lossy(&buf[..n.max(0) as usize])}))
    }
}

#[cfg(not(windows))]
pub fn foreground_window() -> Result<Value> {
    Ok(json!({}))
}

pub async fn screenshot(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let p = path.to_string_lossy().replace('\'', "''");
    let script = format!(
        r#"Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$b = [System.Windows.Forms.SystemInformation]::VirtualScreen
$bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
$bmp.Save('{p}', [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose(); $bmp.Dispose()
Write-Output 'ok'
"#
    );
    let out = run_powershell(&script, 30).await?;
    if !out.to_lowercase().contains("ok") {
        return Err(HarnessError::Tool(format!("screenshot failed: {out}")));
    }
    Ok(())
}

pub async fn ui_tree(max_depth: u32) -> Result<Value> {
    let script = format!(
        r#"Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$root = [System.Windows.Automation.AutomationElement]::FocusedElement
if ($null -eq $root) {{ $root = [System.Windows.Automation.AutomationElement]::RootElement }}
function Walk($el, $d) {{
  if ($d -gt {max_depth}) {{ return }}
  $name = $el.Current.Name
  $type = $el.Current.ControlType.ProgrammaticName
  $auto = $el.Current.AutomationId
  $rect = $el.Current.BoundingRectangle
  $obj = [ordered]@{{ name=$name; type=$type; automation_id=$auto; x=[int]$rect.X; y=[int]$rect.Y; w=[int]$rect.Width; h=[int]$rect.Height; children=@() }}
  $walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
  $child = $walker.GetFirstChild($el)
  $count = 0
  while ($null -ne $child -and $count -lt 50) {{
    $obj.children += Walk $child ($d + 1)
    $child = $walker.GetNextSibling($child)
    $count++
  }}
  return $obj
}}
Walk $root 0 | ConvertTo-Json -Depth 12 -Compress
"#
    );
    let out = run_powershell(&script, 30).await?;
    let v: Value = serde_json::from_str(out.trim())
        .map_err(|e| HarnessError::Tool(format!("UI Automation JSON: {e}: {}", truncate(&out, 300))))?;
    Ok(v)
}

/// PowerShell single-quoted literal. Inside single quotes PowerShell expands
/// nothing; the only escape is doubling the quote. JSON double quotes are NOT
/// safe here because `$(...)` is evaluated inside them.
fn ps_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub async fn open_app(target: &str, args: Option<&str>) -> Result<()> {
    let script = format!(
        "Start-Process -FilePath {} -ArgumentList {}",
        ps_literal(target),
        ps_literal(args.unwrap_or(""))
    );
    let _ = run_powershell(&script, 20).await?;
    Ok(())
}

pub async fn notify(title: &str, message: &str) -> Result<()> {
    let title_json = ps_literal(title);
    let msg_json = ps_literal(message);
    // Best-effort Windows toast via the built-in WinRT notification API.
    let script = format!(
        r#"$ErrorActionPreference='Stop'
try {{
  [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime] | Out-Null
  $t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02)
  $texts = $t.GetElementsByTagName('text')
  $texts.Item(0).AppendChild($t.CreateTextNode({title_json})) | Out-Null
  $texts.Item(1).AppendChild($t.CreateTextNode({msg_json})) | Out-Null
  $toast = [Windows.UI.Notifications.ToastNotification]::new($t)
  [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('DaVinchi Predator Harness').Show($toast)
  'ok'
}} catch {{ Write-Output ('toast-unavailable: ' + $_.Exception.Message) }}
"#
    );
    let out = run_powershell(&script, 15).await.unwrap_or_default();
    if !out.to_lowercase().contains("ok") {
        tracing::info!(title, message, "toast unavailable; notification emitted as event");
    }
    Ok(())
}

pub async fn memory_status() -> Value {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // dwLength must be set before the call; GlobalMemoryStatusEx rejects 0.
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        unsafe {
            if GlobalMemoryStatusEx(&mut status).is_ok() {
                return json!({
                    "total_mb": status.ullTotalPhys / 1024 / 1024,
                    "available_mb": status.ullAvailPhys / 1024 / 1024,
                    "load_percent": status.dwMemoryLoad,
                });
            }
        }
    }
    json!({})
}

pub async fn gpu_status() -> Value {
    // nvidia-smi can hang on a reset/stuck driver; /api/state polls this on
    // every request, so bound it instead of blocking the GUI.
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        tokio::process::Command::new("nvidia-smi")
            .args(["--query-gpu=index,name,memory.total,memory.used,utilization.gpu", "--format=csv,noheader,nounits"])
            .output(),
    )
    .await
    .unwrap_or_else(|_| Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "nvidia-smi timed out")));
    match output {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            let rows: Vec<Value> = text
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|line| {
                    let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
                    json!({
                        "index": parts.first().and_then(|s| s.parse::<u32>().ok()),
                        "name": parts.get(1),
                        "memory_total_mb": parts.get(2).and_then(|s| s.parse::<u64>().ok()),
                        "memory_used_mb": parts.get(3).and_then(|s| s.parse::<u64>().ok()),
                        "utilization": parts.get(4).and_then(|s| s.parse::<u64>().ok()),
                    })
                })
                .collect();
            json!({"available": true, "gpus": rows})
        }
        _ => json!({"available": false, "gpus": []}),
    }
}

pub(crate) async fn run_powershell(script: &str, timeout_secs: u64) -> Result<String> {
    // Keep Windows PowerShell output UTF-8 for Russian window titles and UI
    // Automation names, and suppress CLIXML progress on stderr.
    let wrapped = format!(
        "$ProgressPreference='SilentlyContinue'; $null = chcp 65001; [Console]::OutputEncoding=[System.Text.Encoding]::UTF8; $OutputEncoding=[System.Text.Encoding]::UTF8; {}",
        script
    );
    let encoded = base64_wide(&wrapped);
    let mut child = tokio::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-OutputFormat", "Text", "-EncodedCommand", &encoded])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let pid = child.id();
    let out = tokio::time::timeout(std::time::Duration::from_secs(timeout_secs), child.wait_with_output()).await;
    match out {
        Ok(Ok(o)) => {
            let stdout = String::from_utf8_lossy(&o.stdout)
                .trim_start_matches('\u{feff}')
                .to_string();
            if !o.status.success() && stdout.trim().is_empty() {
                return Err(HarnessError::Tool(format!(
                    "PowerShell failed ({}): {}",
                    o.status,
                    String::from_utf8_lossy(&o.stderr)
                )));
            }
            Ok(stdout)
        }
        Ok(Err(e)) => Err(HarnessError::Tool(e.to_string())),
        Err(_) => {
            if let Some(pid) = pid {
                let _ = tokio::process::Command::new("taskkill").args(["/F", "/T", "/PID", &pid.to_string()]).output().await;
            }
            Err(HarnessError::Tool("PowerShell timed out".into()))
        }
    }
}

fn base64_wide(s: &str) -> String {
    use base64::Engine;
    let utf16: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    base64::engine::general_purpose::STANDARD.encode(utf16)
}

pub(crate) fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.into()
    } else {
        s.chars().take(max).collect::<String>() + "…"
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_wide_roundtrip_shape() {
        let b = super::base64_wide("test");
        assert!(!b.is_empty());
    }
}
