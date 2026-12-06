# Security model

```mermaid
flowchart TD
    U["Пользователь"] -->|"approval"| P["Permission Manager"]
    P -->|"Allow"| T["Tool"]
    P -->|"Ask"| A["Approval queue"]
    P -->|"Deny"| X["Отказ"]
    T --> W["Workspace allowlist"]
    T --> N["Network allowlist"]
    T --> M["MCP process"]
    S["SecretVault"] --> D["DPAPI"]
    S --> DB[("SQLite ciphertext")]
```

| Угроза | Мера |
|---|---|
| Prompt injection из файлов/веба/MCP | внешние данные помечены недоверенными; system prompt приоритетнее |
| Выход за workspace | нормализация пути + allowlist |
| Опасная команда | deny-list + approval |
| Утечка ключа в лог | маскирование, DPAPI, ключ не в prompt |
| Доступ к API из сети | bind 127.0.0.1 + token |
| Несанкционированный tool call | permission + audit + approval |
| Зацикливание | duplicate/no-progress/iteration/time limits |
| Секреты в памяти | redaction + отказ записи |
| MCP-сервер как arbitrary code | отдельный процесс, approval, отключение |
| Нон-стоп без диалогов | опциональное `permissions.auto_approve_tools`; отключает Ask, но не Deny |

## Ограничения

- Это не OS-sandbox. Для недоверенного кода используйте WSL2/Hyper-V/отдельную VM.
- DPAPI защищает от других пользователей, но не от вредоносного процесса под той же учётной записью.
- Локальный API без TLS, потому что loopback; не выставляйте порт наружу.
- Авто-подтверждение (`auto_approve_tools`) — осознанное ослабление: команды, запись и системные действия выполняются без вопросов. Жёсткие запреты (пути, deny-list, сетевой allowlist, отключённые инструменты) сохраняются. Включайте только для доверенных задач и выключайте после.
- Debug-логи (`data/logs`) могут содержать фрагменты задач и служебные данные. API-ключи и токены маскируются, но журнал всё равно является чувствительным артефактом: не публикуйте его без проверки.
