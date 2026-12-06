# Промпты агентов

Файлы описывают профили из `agent_runtime` / `config.rs`. Текущая сборка использует встроенные константы; файлы предназначены для аудита и будущего горячего обновления. При изменении синхронизируйте `DEFAULT_*_PROMPT` в `core/davinci-core/src/config.rs`.

```mermaid
flowchart LR
    P["prompts/*.md"] -.-> C["config.rs constants"]
    C --> A["AgentProfile.system_prompt"]
    A --> R["Runtime prompt"]
```
