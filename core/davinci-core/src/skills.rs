//! Built-in methodology skills shipped with the binary. They give the agent a
//! repeatable procedure for extending itself and for driving Windows through
//! UI Automation instead of screenshots.

use serde_json::{json, Value};

pub struct Skill {
    pub name: &'static str,
    pub summary: &'static str,
    pub body: &'static str,
}

pub const SKILLS: &[Skill] = &[
    Skill {
        name: "self-improvement",
        summary: "Как безопасно менять собственные настройки, провайдеров, MCP-серверы и профили агентов.",
        body: include_str!("../../../skills/self-improvement/SKILL.md"),
    },
    Skill {
        name: "computer-use",
        summary: "Управление Windows через UI Automation: окна, элементы, клики, ввод и проверка результата.",
        body: include_str!("../../../skills/computer-use/SKILL.md"),
    },
];

pub const SELF_IMPROVEMENT_GUIDE: &str = r#"=== САМОУЛУЧШЕНИЕ ===
Ты можешь менять собственную конфигурацию по просьбе пользователя:
- provider_upsert / provider_test — добавить, обновить и проверить LLM-провайдера;
- mcp_upsert / mcp_control — подключить, перезапустить или удалить MCP-сервер;
- agent_update — изменить свой системный промпт, модель, провайдера или список инструментов;
- config_set — рабочая папка, доступ ко всему диску, авто-подтверждение, язык.
Порядок: self_status (снимок) → одно изменение → self_verify и профильный тест → при ошибке вернуть прежние значения → memory_save и отчёт.
Не меняй себя без явной просьбы. Не выводи ключи и секреты в ответе. Подробная методика — skill_read("self-improvement")."#;

pub const COMPUTER_USE_GUIDE: &str = r#"=== УПРАВЛЕНИЕ КОМПЬЮТЕРОМ ===
Управляй окнами через UI Automation, а не по скриншотам:
windows_list → window_activate → ui_find / ui_read → ui_click / ui_type / ui_keys → ui_find / ui_read для проверки.
Селекторы: name (contains для подстроки), automation_id, control_type, class_name. Сначала найди элемент и прочитай его patterns, потом действуй.
ui_wait — если элемент появляется с задержкой. Скриншот — только для визуальной проверки результата.
Подробная методика — skill_read("computer-use")."#;

pub fn list() -> Value {
    json!(SKILLS
        .iter()
        .map(|s| json!({"name": s.name, "summary": s.summary}))
        .collect::<Vec<_>>())
}

pub fn get(name: &str) -> Option<&'static Skill> {
    SKILLS.iter().find(|s| s.name.eq_ignore_ascii_case(name.trim()))
}

pub fn index_block() -> String {
    let mut out = String::from(
        "\n=== СКИЛЛЫ ===\nПеред сложной задачей прочитай подходящий скилл через skill_read(name) и следуй его шагам.\n",
    );
    for skill in SKILLS {
        out.push_str(&format!("- {}: {}\n", skill.name, skill.summary));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_skills_are_available() {
        assert!(get("self-improvement").is_some());
        assert!(get("computer-use").is_some());
        assert!(index_block().contains("computer-use"));
        assert!(!list().as_array().unwrap().is_empty());
    }
}
