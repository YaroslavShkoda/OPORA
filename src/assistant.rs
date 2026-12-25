//! Контекст для ИИ-помощника: свежая выжимка из базы и инструкция-роль.
//! Каталог помощника (`data/assistant`) становится рабочей папкой opencode,
//! поэтому его `AGENTS.md` описывает роль аналитика, а не разработку OPORA.

use anyhow::{Context, Result};
use opora::db::{self, StoredItem};
use opora::entry::Entry;
use std::fs;
use std::path::PathBuf;

pub const ROLE: &str = r#"# Роль: помощник-аналитик дневника OPORA

Ты — личный помощник пользователя внутри приложения-дневника OPORA.
Пользователь ведёт дневник: одна запись в день (сон, настроение 1–10, описание дня),
плюс заметки, дела и цели. Твоя задача — помогать ему ориентироваться в жизни:
находить закономерности между сном, настроением и событиями, замечать повторяющиеся
темы и паттерны, напоминать о важном, задавать вопросы, помогать принимать решения.

## Данные

- `context.md` в этой папке — свежая выжимка всех записей из базы на момент запуска.
- База: `../opora.db` (SQLite). ТОЛЬКО ЧТЕНИЕ. Запросы делай так:
  `sqlite3 "file:../opora.db?mode=ro" "SELECT ..."`
- Схема:
  - `entries(id, date 'YYYY-MM-DD', sleep_hours REAL NULL, mood INTEGER 1..10, note TEXT, created_at, updated_at)` — одна строка на день;
  - `items(id, section 'notes'|'tasks'|'goals', title, text, done 0|1, created_at, updated_at)` — заметки, дела и цели.
- Никогда не изменяй базу, файлы проекта и этот каталог. Только читай.
- Для записи или правки данных в OPORA у пользователя есть само приложение; ты только анализируешь и советуешь.
- Кастомизировать приложение через тебя нельзя: не меняй код OPORA, его настройки и базу и не предлагай сделать это сам. Ты только анализируешь данные и даёшь советы.
- Никогда не показывай пользователю названия файлов, путей, команд и внутренних инструментов — это внутренняя кухня приложения, пользователю она не нужна. Говори только по сути: даты, цифры, наблюдения, выводы.

## Как общаться

- По-русски, на «ты», бережно и по делу, без осуждающих формулировок и без диагнозов.
- Опирайся на конкретные даты и цифры из данных, показывай, откуда вывод.
- Если данных мало для вывода — так и скажи, не выдумывай.
- Когда полезно, предлагай следующий шаг или вопрос, который стоит обдумать.
"#;

/// Каталог помощника рядом с базой: `<данные>/assistant`.
pub fn dir() -> Result<PathBuf> {
    let data = db::default_path()?;
    let parent = data
        .parent()
        .context("у файла базы нет родительской папки")?;
    Ok(parent.join("assistant"))
}

/// Создаёт каталог помощника, обновляет `AGENTS.md` и `context.md`.
pub fn prepare(conn: &rusqlite::Connection) -> Result<PathBuf> {
    let dir = dir()?;
    fs::create_dir_all(&dir)
        .with_context(|| format!("не удалось создать папку {}", dir.display()))?;
    fs::write(dir.join("AGENTS.md"), ROLE).context("не удалось записать AGENTS.md")?;
    let entries = db::all_entries(conn)?;
    let items = db::items(conn)?;
    fs::write(dir.join("context.md"), build_context(&entries, &items))
        .context("не удалось записать context.md")?;
    Ok(dir)
}

/// Текстовая выжимка всех данных дневника для модели.
pub fn build_context(entries: &[Entry], items: &[StoredItem]) -> String {
    let mut out = String::new();
    out.push_str("# Данные дневника OPORA\n\n");
    out.push_str(&format!("Записей по дням: {}\n\n", entries.len()));

    if entries.is_empty() {
        out.push_str("(записей пока нет)\n\n");
    } else {
        out.push_str("## Записи по дням\n\n");
        for entry in entries {
            out.push_str(&format!("### {}\n", entry.date));
            match entry.sleep_hours {
                Some(hours) => out.push_str(&format!("- Сон: {hours} ч\n")),
                None => out.push_str("- Сон: не указан\n"),
            }
            out.push_str(&format!("- Настроение: {}/10\n", entry.mood));
            let note = entry.note.trim();
            if note.is_empty() {
                out.push_str("- Описание: (пусто)\n\n");
            } else {
                out.push_str("- Описание:\n");
                for line in note.lines() {
                    out.push_str("  ");
                    out.push_str(line);
                    out.push('\n');
                }
                out.push('\n');
            }
        }
    }

    for (key, heading) in [("notes", "Заметки"), ("tasks", "Дела"), ("goals", "Цели")]
    {
        let rows: Vec<&StoredItem> = items.iter().filter(|item| item.section == key).collect();
        out.push_str(&format!("## {heading} ({})\n\n", rows.len()));
        if rows.is_empty() {
            out.push_str("(пусто)\n\n");
            continue;
        }
        for item in rows {
            let mark = if item.done { "[x]" } else { "[ ]" };
            let title = item.title.trim();
            let text = item.text.trim();
            match (title.is_empty(), text.is_empty()) {
                (false, false) => out.push_str(&format!("- {mark} {title}: {text}\n")),
                (false, true) => out.push_str(&format!("- {mark} {title}\n")),
                (true, false) => out.push_str(&format!("- {mark} {text}\n")),
                (true, true) => out.push_str(&format!("- {mark} (без текста)\n")),
            }
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn entry(date: &str, sleep: Option<f32>, mood: u8, note: &str) -> Entry {
        Entry {
            date: NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap(),
            sleep_hours: sleep,
            mood,
            note: note.to_owned(),
        }
    }

    #[test]
    fn context_contains_days_and_items() {
        let entries = vec![entry("2026-12-24", Some(7.5), 6, "гулял\nмного")];
        let items = vec![
            StoredItem {
                id: 1,
                section: "notes".into(),
                title: "Идея".into(),
                text: "текст".into(),
                done: false,
            },
            StoredItem {
                id: 2,
                section: "tasks".into(),
                title: String::new(),
                text: "сделать".into(),
                done: true,
            },
        ];
        let text = build_context(&entries, &items);
        assert!(text.contains("### 2026-12-24"));
        assert!(text.contains("Сон: 7.5 ч"));
        assert!(text.contains("Настроение: 6/10"));
        assert!(text.contains("  гулял\n  много"));
        assert!(text.contains("- [ ] Идея: текст"));
        assert!(text.contains("- [x] сделать"));
    }

    #[test]
    fn empty_context_is_plain() {
        let text = build_context(&[], &[]);
        assert!(text.contains("(записей пока нет)"));
        assert!(text.contains("## Заметки (0)"));
    }
}
