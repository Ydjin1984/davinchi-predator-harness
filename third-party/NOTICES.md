# Third-party notices

```mermaid
flowchart LR
    UP["Upstream projects"] --> L["Licenses"]
    L --> USE["What is bundled"]
    USE --> NOTE["Dictator code not copied"]
```

| Component | License | Use |
|---|---|---|
| Telegram Dictator | no root license (all rights reserved) | architecture audit only; no code copied |
| Hermes Agent (NousResearch) | MIT | architecture reference; not bundled |
| Hindsight (vectorize-io) | MIT | memory design reference; not bundled |
| Avalonia | MIT | GUI framework, NuGet |
| windows-rs | MIT / Apache-2.0 | Windows API bindings |
| whisper.cpp | MIT | optional external STT server, not bundled |
| faster-whisper | MIT | considered alternative, not bundled |
| MCP specification | open specification | protocol implementation |

See `docs/UPSTREAM_ANALYSIS.md` for the audit and license verification.