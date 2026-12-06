//! UI Automation actions for real window-level computer use: find elements,
//! read their text, invoke/toggle/select them, type into fields and send keys.
//! Everything is driven by the accessibility tree, not by screenshots.

use crate::error::{HarnessError, Result};
use base64::Engine;
use serde_json::Value;


const UIA_PRELUDE: &str = r#"
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$ErrorActionPreference = 'Stop'
$P = [System.Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('__PARAMS__')) | ConvertFrom-Json

Add-Type @"
using System;
using System.Runtime.InteropServices;
public class UiaNative {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, IntPtr e);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  public static void Click(int x, int y) {
    SetCursorPos(x, y);
    mouse_event(0x0002, 0, 0, 0, IntPtr.Zero);
    mouse_event(0x0004, 0, 0, 0, IntPtr.Zero);
  }
}
"@

function Resolve-Window {
  param($hwnd, $title)
  $root = [System.Windows.Automation.AutomationElement]::RootElement
  if ($hwnd) {
    return [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]::new([Convert]::ToInt64([string]$hwnd, 16)))
  }
  if ($title) {
    $cond = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, [string]$title)
    $w = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $cond)
    if ($w) { return $w }
    $all = $root.FindAll([System.Windows.Automation.TreeScope]::Children, [System.Windows.Automation.Condition]::TrueCondition)
    foreach ($x in $all) {
      $n = $x.Current.Name
      if ($n -and $n.ToLower().Contains(([string]$title).ToLower())) { return $x }
    }
  }
  $f = [System.Windows.Automation.AutomationElement]::FocusedElement
  if ($f) { return $f }
  return $root
}

function Get-ControlType($name) {
  if (-not $name) { return $null }
  $map = @{
    'button'=[System.Windows.Automation.ControlType]::Button; 'edit'=[System.Windows.Automation.ControlType]::Edit;
    'text'=[System.Windows.Automation.ControlType]::Text; 'window'=[System.Windows.Automation.ControlType]::Window;
    'pane'=[System.Windows.Automation.ControlType]::Pane; 'menuitem'=[System.Windows.Automation.ControlType]::MenuItem;
    'menu'=[System.Windows.Automation.ControlType]::Menu; 'menubar'=[System.Windows.Automation.ControlType]::MenuBar;
    'checkbox'=[System.Windows.Automation.ControlType]::CheckBox; 'radiobutton'=[System.Windows.Automation.ControlType]::RadioButton;
    'combobox'=[System.Windows.Automation.ControlType]::ComboBox; 'list'=[System.Windows.Automation.ControlType]::List;
    'listitem'=[System.Windows.Automation.ControlType]::ListItem; 'tab'=[System.Windows.Automation.ControlType]::Tab;
    'tabitem'=[System.Windows.Automation.ControlType]::TabItem; 'document'=[System.Windows.Automation.ControlType]::Document;
    'hyperlink'=[System.Windows.Automation.ControlType]::Hyperlink; 'image'=[System.Windows.Automation.ControlType]::Image;
    'toolbar'=[System.Windows.Automation.ControlType]::ToolBar; 'tree'=[System.Windows.Automation.ControlType]::Tree;
    'treeitem'=[System.Windows.Automation.ControlType]::TreeItem; 'datagrid'=[System.Windows.Automation.ControlType]::DataGrid;
    'slider'=[System.Windows.Automation.ControlType]::Slider; 'progressbar'=[System.Windows.Automation.ControlType]::ProgressBar;
    'scrollbar'=[System.Windows.Automation.ControlType]::ScrollBar; 'statusbar'=[System.Windows.Automation.ControlType]::StatusBar;
    'tooltip'=[System.Windows.Automation.ControlType]::ToolTip; 'spinner'=[System.Windows.Automation.ControlType]::Spinner;
    'titlebar'=[System.Windows.Automation.ControlType]::TitleBar; 'header'=[System.Windows.Automation.ControlType]::Header;
    'headeritem'=[System.Windows.Automation.ControlType]::HeaderItem; 'group'=[System.Windows.Automation.ControlType]::Group;
    'custom'=[System.Windows.Automation.ControlType]::Custom
  }
  return $map[[string]$name.ToLower()]
}

function Find-Elements($win) {
  $conds = New-Object System.Collections.ArrayList
  if ($P.name -and -not $P.contains) {
    [void]$conds.Add((New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, [string]$P.name)))
  }
  if ($P.automation_id) {
    [void]$conds.Add((New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::AutomationIdProperty, [string]$P.automation_id)))
  }
  $ct = Get-ControlType $P.control_type
  if ($ct) {
    [void]$conds.Add((New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty, $ct)))
  }
  if ($P.class_name) {
    [void]$conds.Add((New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ClassNameProperty, [string]$P.class_name)))
  }
  $cond = [System.Windows.Automation.Condition]::TrueCondition
  if ($conds.Count -eq 1) { $cond = $conds[0] }
  elseif ($conds.Count -gt 1) { $cond = [System.Windows.Automation.AndCondition]::new([System.Windows.Automation.Condition[]]$conds.ToArray()) }
  $limit = 20
  if ($P.limit) { $limit = [int]$P.limit }
  $res = New-Object System.Collections.ArrayList
  $found = $win.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
  foreach ($el in $found) {
    if ($P.name -and $P.contains) {
      $n = $el.Current.Name
      if (-not $n -or -not $n.ToLower().Contains(([string]$P.name).ToLower())) { continue }
    }
    [void]$res.Add($el)
    if ($res.Count -ge $limit) { break }
  }
  return $res
}

function ToInt($v) {
  $d = [double]$v
  if ([double]::IsInfinity($d) -or [double]::IsNaN($d)) { return 0 }
  return [int]$d
}

function Describe($el) {
  $r = $el.Current.BoundingRectangle
  $pats = New-Object System.Collections.ArrayList
  $pairs = @(
    @('invoke', [System.Windows.Automation.InvokePattern]::Pattern),
    @('value', [System.Windows.Automation.ValuePattern]::Pattern),
    @('toggle', [System.Windows.Automation.TogglePattern]::Pattern),
    @('select', [System.Windows.Automation.SelectionItemPattern]::Pattern),
    @('expand', [System.Windows.Automation.ExpandCollapsePattern]::Pattern),
    @('text', [System.Windows.Automation.TextPattern]::Pattern),
    @('scroll', [System.Windows.Automation.ScrollItemPattern]::Pattern)
  )
  foreach ($p in $pairs) {
    $obj = $null
    if ($el.TryGetCurrentPattern($p[1], [ref]$obj)) { [void]$pats.Add($p[0]) }
  }
  return [ordered]@{
    name = $el.Current.Name
    type = ($el.Current.ControlType.ProgrammaticName -replace 'ControlType.', '')
    automation_id = $el.Current.AutomationId
    class = $el.Current.ClassName
    enabled = $el.Current.IsEnabled
    x = (ToInt $r.X); y = (ToInt $r.Y); w = (ToInt $r.Width); h = (ToInt $r.Height)
    patterns = @($pats)
  }
}

function Pick-Element($win) {
  $items = Find-Elements $win
  if (@($items).Count -eq 0) { throw 'element not found' }
  return $items[0]
}
"#;

async fn run_uia(action: &str, params: Value, timeout_secs: u64) -> Result<Value> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(&params)?);
    let script = format!(
        "{}\n{}\n{}\n",
        UIA_PRELUDE.replace("__PARAMS__", &encoded),
        action,
        "if ($null -ne $script:result) { $script:result | ConvertTo-Json -Depth 8 -Compress }"
    );
    let out = super::run_powershell(&script, timeout_secs).await?;
    let trimmed = out.trim();
    if trimmed.is_empty() {
        return Err(HarnessError::Tool("UI Automation returned no output".into()));
    }
    let value: Value = serde_json::from_str(trimmed).map_err(|e| {
        HarnessError::Tool(format!("UI Automation JSON: {e}: {}", super::truncate(trimmed, 300)))
    })?;
    if value.get("ok").and_then(Value::as_bool) == Some(false) {
        let err = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("UI Automation error");
        return Err(HarnessError::Tool(err.to_string()));
    }
    Ok(value)
}

/// Find accessibility elements inside one window.
pub async fn ui_find(params: Value) -> Result<Value> {
    let action = r#"
try {
  $win = Resolve-Window $P.window $P.title
  $items = Find-Elements $win
  $out = @()
  foreach ($el in $items) { $out += Describe $el }
  $script:result = [ordered]@{ ok = $true; window = $win.Current.Name; count = @($out).Count; items = @($out) }
} catch { $script:result = [ordered]@{ ok = $false; error = $_.Exception.Message } }
"#;
    run_uia(action, params, 30).await
}

/// Read visible text from the first matching element.
pub async fn ui_read(params: Value) -> Result<Value> {
    let action = r#"
try {
  $win = Resolve-Window $P.window $P.title
  $el = Pick-Element $win
  $text = [string]$el.Current.Name
  $obj = $null
  if ($el.TryGetCurrentPattern([System.Windows.Automation.TextPattern]::Pattern, [ref]$obj)) {
    $text = $obj.DocumentRange.GetText(4000)
  } elseif ($el.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$obj)) {
    $text = [string]$obj.Current.Value
  }
  $script:result = [ordered]@{ ok = $true; text = [string]$text; element = (Describe $el) }
} catch { $script:result = [ordered]@{ ok = $false; error = $_.Exception.Message } }
"#;
    run_uia(action, params, 30).await
}

/// Invoke, toggle, select, expand, collapse or focus the first matching element.
pub async fn ui_click(params: Value) -> Result<Value> {
    let action = r#"
try {
  $win = Resolve-Window $P.window $P.title
  $el = Pick-Element $win
  $act = [string]$P.action
  switch ($act) {
    'invoke'   { $el.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke() }
    'toggle'   { $el.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle() }
    'select'   { $el.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select() }
    'expand'   { $el.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand() }
    'collapse' { $el.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Collapse() }
    'focus'    { $el.SetFocus() }
    default {
      $inv = $null
      if ($el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$inv)) {
        $inv.Invoke()
      } else {
        $r = $el.Current.BoundingRectangle
        if ($r.Width -le 0 -or $r.Height -le 0) { throw 'element has no clickable area' }
        [UiaNative]::Click([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2))
      }
    }
  }
  $script:result = [ordered]@{ ok = $true; action = $act; element = (Describe $el) }
} catch { $script:result = [ordered]@{ ok = $false; error = $_.Exception.Message } }
"#;
    run_uia(action, params, 30).await
}

/// Put text into the first matching element (ValuePattern, then SendKeys).
pub async fn ui_type(params: Value) -> Result<Value> {
    let action = r#"
try {
  $win = Resolve-Window $P.window $P.title
  $el = Pick-Element $win
  $el.SetFocus()
  Start-Sleep -Milliseconds 80
  $method = 'sendkeys'
  $vp = $null
  if ($el.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$vp)) {
    if (-not $vp.Current.IsReadOnly) { $vp.SetValue([string]$P.text); $method = 'value' }
  }
  if ($method -eq 'sendkeys') {
    Add-Type -AssemblyName System.Windows.Forms
    [System.Windows.Forms.SendKeys]::SendWait([string]$P.text_sendkeys)
  }
  $script:result = [ordered]@{ ok = $true; method = $method; element = (Describe $el) }
} catch { $script:result = [ordered]@{ ok = $false; error = $_.Exception.Message } }
"#;
    run_uia(action, params, 30).await
}

/// Send a SendKeys chord to the active (or named) window.
pub async fn ui_keys(params: Value) -> Result<Value> {
    let action = r#"
try {
  $title = [string]$P.title
  if ($P.window) {
    $h = [IntPtr]::new([Convert]::ToInt64([string]$P.window, 16))
    [UiaNative]::ShowWindow($h, 9) | Out-Null
    [UiaNative]::SetForegroundWindow($h) | Out-Null
  } elseif ($title) {
    $proc = Get-Process | Where-Object { $_.MainWindowTitle -and $_.MainWindowTitle.ToLower().Contains($title.ToLower()) } | Select-Object -First 1
    if ($proc) {
      [UiaNative]::ShowWindow($proc.MainWindowHandle, 9) | Out-Null
      [UiaNative]::SetForegroundWindow($proc.MainWindowHandle) | Out-Null
    }
  }
  Start-Sleep -Milliseconds 200
  Add-Type -AssemblyName System.Windows.Forms
  [System.Windows.Forms.SendKeys]::SendWait([string]$P.keys)
  $script:result = [ordered]@{ ok = $true; keys = [string]$P.keys }
} catch { $script:result = [ordered]@{ ok = $false; error = $_.Exception.Message } }
"#;
    run_uia(action, params, 30).await
}

/// Bring a window to the foreground by hwnd or title substring.
pub async fn window_activate(params: Value) -> Result<Value> {
    let action = r#"
try {
  $h = [IntPtr]::Zero
  $title = ''
  if ($P.window) {
    $h = [IntPtr]::new([Convert]::ToInt64([string]$P.window, 16))
  } elseif ($P.title) {
    $needle = [string]$P.title
    $proc = Get-Process | Where-Object { $_.MainWindowTitle -and $_.MainWindowTitle.ToLower().Contains($needle.ToLower()) } | Select-Object -First 1
    if ($proc) { $h = $proc.MainWindowHandle }
  }
  if ($h -eq [IntPtr]::Zero) { throw 'window not found' }
  [UiaNative]::ShowWindow($h, 9) | Out-Null
  [UiaNative]::SetForegroundWindow($h) | Out-Null
  Start-Sleep -Milliseconds 150
  $el = [System.Windows.Automation.AutomationElement]::FromHandle($h)
  $script:result = [ordered]@{ ok = $true; window = $el.Current.Name; hwnd = ('{0:x}' -f $h.ToInt64()) }
} catch { $script:result = [ordered]@{ ok = $false; error = $_.Exception.Message } }
"#;
    run_uia(action, params, 30).await
}

/// Close a window through its WindowPattern.
pub async fn window_close(params: Value) -> Result<Value> {
    let action = r#"
try {
  $win = Resolve-Window $P.window $P.title
  $name = $win.Current.Name
  $win.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Close()
  $script:result = [ordered]@{ ok = $true; window = $name }
} catch { $script:result = [ordered]@{ ok = $false; error = $_.Exception.Message } }
"#;
    run_uia(action, params, 30).await
}

/// Escape text for SendKeys so literal braces, plus and percent survive.
pub fn escape_sendkeys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '+' | '^' | '%' | '~' | '(' | ')' | '{' | '}' | '[' | ']' => {
                out.push('{');
                out.push(ch);
                out.push('}');
            }
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::escape_sendkeys;

    #[test]
    fn escapes_sendkeys_specials() {
        assert_eq!(
            escape_sendkeys("a+b^c%d~e(f)g{h}i[j]"),
            "a{+}b{^}c{%}d{~}e{(}f{)}g{{}h{}}i{[}j{]}"
        );
    }

    #[test]
    fn keeps_plain_text() {
        assert_eq!(escape_sendkeys("привет, мир!"), "привет, мир!");
    }
}
