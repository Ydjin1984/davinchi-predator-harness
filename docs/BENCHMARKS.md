# Бенчмарки

> Все числа получены на рабочей станции 2026-12-06. Это не синтетические «целевые» значения, а замеры конкретных прогонов. Условия: Windows 11, RTX 3090 24 GB + RTX 3060 12 GB, 2× Xeon E5-2696 v4, 180 GB RAM, Kibborg 55B Q4_K_M уже загружен в 3090.

## 1. Что и чем измерялось

```mermaid
flowchart LR
    T["Task created"] --> F["First token<br/>TTFT"]
    F --> G["Генерация"]
    G --> D["Task completed"]
    W["WAV 308 KB"] --> S["Whisper server"]
    S --> X["Текст"]
    H["Harness process"] --> M["Working set / private bytes"]
```

| Метрика | Инструмент | Условие |
|---|---|---|
| TTFT | событие `task.usage.ttft_ms` | GUI-чат, `Kibborg_Flash_v5.7` |
| E2E задачи | `created_at → updated_at` | API |
| Tokens/sec | `output_tokens / latency` | из события |
| STT latency | `curl`/CLI вокруг whisper-server | WAV 308 240 байт, ru |
| RAM harness | `Process.WorkingSet64` | `davinci.exe` |
| VRAM | `nvidia-smi` | после загрузки Kibborg + Whisper |

## 2. LLM

| Сценарий | Вход | Выход | TTFT | Полное время | Примечание |
|---|---|---:|---:|---:|---|
| «ОК2» через GUI | 2454 | 4 | **922 ms** | **1.00 s** | реальный Kibborg 8091 |
| «что ты умеешь» | 2496 | 103 | — | **2.72 s** | ≈38 tok/s с учётом TTFT |
| «ФИНАЛ» (release) | 2373 | 4 | — | **1.55 s** | release backend 12.8 MB |
| «подтверди, что ты Kibborg» | 2386 | 21 | — | ~2.0 s | API |
| не-stream, 6 токенов | — | 6 | — | 3.35 s | холодный/короткий запрос |
| streaming, короткий | — | — | — | 3.27 s | один SSE-чанк от Kibborg |

> Kibborg отдаёт короткие ответы одним SSE-чанком; это свойство сервера, не harness. Для длинных ответов чанки идут потоком.

## 3. Голос

| Метрика | Значение |
|---|---:|
| WAV | 308 240 байт |
| Whisper HTTP (`/inference`) | **283 ms** |
| CLI `davinci transcribe` (включая старт runtime) | **597 ms** |
| Модель | `ggml-large-v3-turbo-q5_0.bin` |
| Устройство | CUDA, NVIDIA |
| Результат | «Проверка распознавания русской речи…» |

## 4. Память и GPU

| Процесс/устройство | Значение |
|---|---:|
| `davinci.exe` working set (debug) | **23.4 MB** |
| `davinci.exe` working set (release) | **12.8 MB** |
| `DaVinchi.Desktop.exe` working set | **160.9 MB** |
| `davinci.exe` private bytes | **7.5 MB** |
| RTX 3090 VRAM | 24 213 / 24 576 MB (Kibborg 55B) |
| RTX 3060 VRAM | 4 382 / 12 288 MB (Whisper/other) |
| Harness GPU | **0 VRAM** для LLM: модель внешняя |

## 5. Ограничения замеров

- Один прогон на сценарий; нет статистической выборки p50/p95.
- TTFT Kibborg включает очередь/холодный старт модели.
- Вход 2.4K токенов — системный промпт + история; это не «размер задачи».
- MCP latency и scheduler не замерялись отдельно; тесты фиксируют только факт выполнения.
- Измерения GUI RAM не включены, так как окно перезапускалось; `davinci.exe` — основной runtime.

## 6. Вывод

- Harness не создаёт заметной нагрузки на GPU: LLM обслуживается Kibborg, harness — 23 MB RAM.
- TTFT < 1 s и E2E короткой задачи ~1 s на локальной 55B модели — пригодно для интерактивного чата.
- Русский STT на GPU — суб-секундная задержка на 5-секундном фрагменте.