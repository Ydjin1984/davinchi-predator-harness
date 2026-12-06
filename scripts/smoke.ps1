# End-to-end smoke: health, providers, chat, task result. Requires a running backend.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$cfgPath = Join-Path $env:LOCALAPPDATA 'davinchi\DaVinchiDictator\data\config.json'
if (-not (Test-Path $cfgPath)) { throw "Config not found: $cfgPath. Start the GUI or davinci.exe serve first." }
$cfg = Get-Content $cfgPath -Raw | ConvertFrom-Json
$headers = @{ 'x-davinci-token' = $cfg.api.token; 'content-type' = 'application/json' }
$base = "http://$($cfg.api.host):$($cfg.api.port)"
$health = Invoke-RestMethod -Uri "$base/api/health" -TimeoutSec 5
Write-Host "health: $($health.ok) $($health.version)"
$models = Invoke-RestMethod -Uri "$base/api/providers/kibborg/test" -Method POST -Headers $headers -Body '{}'
Write-Host "models: $($models.models.Count)"
$body = @{ agent_id = 'orchestrator'; message = 'Reply with the single word OK.' } | ConvertTo-Json
$task = (Invoke-RestMethod -Uri "$base/api/chat" -Method POST -Headers $headers -Body $body).task
for ($i = 0; $i -lt 120; $i++) {
    Start-Sleep -Milliseconds 500
    $t = (Invoke-RestMethod -Uri "$base/api/tasks/$($task.id)" -Headers $headers).task
    if ($t.status -in 'COMPLETED','FAILED','BLOCKED','CANCELLED') {
        Write-Host "task: $($t.status) tokens=$($t.input_tokens)/$($t.output_tokens)"
        Write-Host "result: $($t.result)"
        exit 0
    }
}
throw 'task did not finish in 60s'