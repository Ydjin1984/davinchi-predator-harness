# Start whisper.cpp server on 127.0.0.1:8084 for the voice engine.
$ErrorActionPreference = 'Stop'
$bin = $env:WHISPER_BIN
if (-not $bin) { $bin = 'C:\Users\lex66\dsh-plugins\plugins\whisper-gpu\vendor\bin' }
$model = $env:WHISPER_MODEL
if (-not $model) { $model = 'C:\Users\lex66\.dsh\speech-to-text\whisper\ggml-large-v3-turbo-q5_0.bin' }
if (-not (Test-Path (Join-Path $bin 'whisper-server.exe'))) { throw "whisper-server.exe not found in $bin" }
if (-not (Test-Path $model)) { throw "Whisper model not found: $model" }
Start-Process -FilePath (Join-Path $bin 'whisper-server.exe') -WorkingDirectory $bin -ArgumentList @(
    '-m', $model, '--host', '127.0.0.1', '--port', '8084', '-l', 'ru'
)
Write-Host 'Whisper server started on http://127.0.0.1:8084'
