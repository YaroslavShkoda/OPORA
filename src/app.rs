use chrono::{Datelike, Local, NaiveDate, Weekday};
use eframe::egui::{self, Align2, RichText, Stroke};
use opora::db;
use opora::entry::{self, Entry};
use rusqlite::Connection;
use std::path::{Path, PathBuf};

use crate::{assistant, chat, theme};

const MONTHS: [&str; 12] = [
    "января",
    "февраля",
    "марта",
    "апреля",
    "мая",
    "июня",
    "июля",
    "августа",
    "сентября",
    "октября",
    "ноября",
    "декабря",
];

/// Разделы приложения.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Sleep,
    Notes,
    Tasks,
    Goals,
    /// Задумка на будущее: раздел пока пустой.
    Programming,
    /// Встроенный терминал с ИИ-помощником opencode.
    Assistant,
    /// Пока пустой раздел: появится позже, но место в навигации уже есть.
    Settings,
}

impl Section {
    const ALL: [Section; 6] = [
        Section::Assistant,
        Section::Notes,
        Section::Sleep,
        Section::Tasks,
        Section::Goals,
        Section::Programming,
    ];

    fn title(self) -> &'static str {
        match self {
            Section::Sleep => "Сон",
            Section::Notes => "Заметки",
            Section::Tasks => "Дела",
            Section::Goals => "Цели",
            Section::Programming => "Dev",
            Section::Assistant => "Помощник",
            Section::Settings => "Настройки",
        }
    }

    /// Ключ для таблицы `items`; у «Сна» и «Настроек» своих строк нет.
    fn key(self) -> &'static str {
        match self {
            Section::Sleep => "sleep",
            Section::Notes => "notes",
            Section::Tasks => "tasks",
            Section::Goals => "goals",
            Section::Programming => "programming",
            Section::Assistant => "assistant",
            Section::Settings => "settings",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "notes" => Some(Section::Notes),
            "tasks" => Some(Section::Tasks),
            "goals" => Some(Section::Goals),
            _ => None,
        }
    }
}

/// Строка в разделах «Заметки», «Дела», «Цели».
struct Item {
    id: i64,
    section: Section,
    /// Название — только у заметок.
    title: String,
    text: String,
    /// Отметка «сделано» — только у дел и целей.
    done: bool,
}

/// Заметка, открытая в полный размер. `editing == None` — новая.
#[derive(Default)]
struct NoteDraft {
    title: String,
    text: String,
    editing: Option<usize>,
}

/// Новое дело или цель до нажатия Ctrl+Enter.
struct TaskDraft {
    section: Section,
    text: String,
}

fn weekday_ru(day: NaiveDate) -> &'static str {
    match day.weekday() {
        Weekday::Mon => "понедельник",
        Weekday::Tue => "вторник",
        Weekday::Wed => "среда",
        Weekday::Thu => "четверг",
        Weekday::Fri => "пятница",
        Weekday::Sat => "суббота",
        Weekday::Sun => "воскресенье",
    }
}

pub struct App {
    conn: Connection,
    /// Открытый раздел.
    section: Section,
    /// Строки разделов «Заметки», «Дела», «Цели». Пока живут только в памяти.
    items: Vec<Item>,
    date: NaiveDate,
    sleep_text: String,
    mood: u8,
    /// Текст сновидений. «Не помню» хранится как пустая строка.
    note: String,
    /// Сновидение не запомнилось: поле скрыто, в базу уйдёт пустая строка.
    dream_unknown: bool,
    /// Форма сна открыта: по умолчанию она спрятана, чтобы видеть список.
    sleep_form: bool,
    /// Дата редактируемой записи сна; None — сегодняшняя.
    sleep_edit_date: Option<NaiveDate>,
    /// Задание для будущего OpenCode.
    programming_text: String,
    /// Заметка, открытая на весь экран. Пока одна на всё приложение.
    note_draft: Option<NoteDraft>,
    /// Новая строка дела/цели, которую ещё не создали.
    task_draft: Option<TaskDraft>,
    status: Option<String>,
    error: Option<String>,
    /// Лёгкое уведомление справа сверху: текст и момент, когда его гасить.
    toast: Option<(String, f64)>,
    /// Последние 30 дней — то, во что превращается нажатие «Сохранить».
    entries: Vec<Entry>,
    /// День, удаление которого ждёт подтверждения.
    pending_delete: Option<NaiveDate>,
    /// Только что добавленная строка ещё не получила курсор.
    focus_new: bool,
    /// Сколько кадров уже отрисовано — по нему ловится момент, когда окно показано.
    frames: u32,
    /// Множитель масштаба, дающий BASE_SCALE при системном масштабе (BASE_SCALE / native ppp).
    zoom_base: Option<f32>,
    /// Чат с ИИ-помощником: сообщения, поле ввода и текущий запрос.
    chat: chat::AssistantChat,
    /// Открыто ли окно «Справка» в разделе «Помощник».
    assistant_help: bool,
}

impl App {
    pub fn new(conn: Connection, ctx: &egui::Context) -> Self {
        theme::install(ctx);
        // Декодеры картинок для заметок и заданий.
        egui_extras::install_image_loaders(ctx);
        // Стартовый масштаб — как после Ctrl+0, независимо от прошлой сессии.
        // Системный масштаб (например 150%) приходит как native ppp, поэтому
        // сам множитель подгоняется под BASE_SCALE на первом кадре.
        ctx.set_zoom_factor(1.0);

        let mut app = Self {
            conn,
            // День начинается с заметок: «Сон» открывается по клику.
            section: Section::Notes,
            items: Vec::new(),
            date: entry::today(),
            sleep_text: String::new(),
            mood: 5,
            note: String::new(),
            dream_unknown: false,
            sleep_form: false,
            sleep_edit_date: None,
            programming_text: String::new(),
            note_draft: None,
            task_draft: None,
            status: None,
            error: None,
            toast: None,
            entries: Vec::new(),
            pending_delete: None,
            focus_new: false,
            frames: 0,
            zoom_base: None,
            chat: chat::AssistantChat::default(),
            assistant_help: false,
        };
        app.load_day();
        app.reload_entries();
        app.reload_items();
        app
    }

    fn reload_entries(&mut self) {
        match db::recent(&self.conn, 30) {
            Ok(entries) => self.entries = entries,
            Err(err) => self.error = Some(format!("не удалось прочитать список: {err}")),
        }
    }

    fn reload_items(&mut self) {
        match db::items(&self.conn) {
            Ok(rows) => {
                self.items = rows
                    .into_iter()
                    .filter_map(|row| {
                        Some(Item {
                            id: row.id,
                            section: Section::from_key(&row.section)?,
                            title: row.title,
                            text: row.text,
                            done: row.done,
                        })
                    })
                    .collect();
            }
            Err(err) => self.error = Some(format!("не удалось прочитать заметки и дела: {err}")),
        }
    }

    fn load_day(&mut self) {
        self.load_date(self.date);
    }

    fn load_date(&mut self, date: NaiveDate) {
        match db::load(&self.conn, date) {
            Ok(Some(entry)) => {
                self.sleep_text = entry.sleep_hours.map(|h| h.to_string()).unwrap_or_default();
                self.mood = entry.mood;
                // Пустая заметка в базе и есть «не помню»: отдельного поля под
                // это нет, а дописывать схему ради одного флага незачем.
                self.dream_unknown = entry.note.trim().is_empty();
                self.note = entry.note;
                self.status = None;
            }
            Ok(None) => {
                self.sleep_text.clear();
                self.mood = 5;
                self.dream_unknown = false;
                self.note.clear();
                self.status = None;
            }
            Err(err) => self.error = Some(format!("не удалось прочитать запись: {err}")),
        }
    }

    /// Дата, с которой работает открытая форма сна.
    fn form_date(&self) -> NaiveDate {
        self.sleep_edit_date.unwrap_or(self.date)
    }

    /// Открывает форму сна для уже сохранённого дня.
    fn open_sleep(&mut self, date: NaiveDate) {
        self.sleep_edit_date = Some(date);
        self.load_date(date);
        self.sleep_form = true;
        self.error = None;
        self.status = None;
    }

    fn parse_sleep(&self) -> Result<Option<f32>, String> {
        // Пустое поле — «не помню»: отдельный переключатель больше не нужен.
        let text = self.sleep_text.trim().replace(',', ".");
        if text.is_empty() {
            return Ok(None);
        }
        text.parse::<f32>()
            .map(Some)
            .map_err(|_| format!("сон: ожидается число часов, получено «{}»", self.sleep_text))
    }

    fn save(&mut self) {
        self.error = None;
        let note = if self.dream_unknown {
            ""
        } else {
            self.note.trim()
        };
        let result = self
            .parse_sleep()
            .and_then(|sleep| {
                Entry::new(self.form_date(), sleep, self.mood, note).map_err(|e| e.to_string())
            })
            .and_then(|entry| db::save(&self.conn, &entry).map_err(|e| e.to_string()));

        match result {
            Ok(()) => {
                self.reload_entries();
                self.status = Some(format!("сохранено в {}", Local::now().format("%H:%M")));
            }
            Err(err) => self.error = Some(err),
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        // В открытой форме сна показываем дату редактируемой записи.
        let date = if self.section == Section::Sleep && self.sleep_form {
            self.form_date()
        } else {
            self.date
        };
        let mut add = false;

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(format!("{} {}", date.day(), MONTHS[date.month0() as usize]))
                        .font(theme::serif(34.0))
                        .color(theme::text()),
                );
                ui.label(
                    RichText::new(format!("{}, {}", weekday_ru(date), date.year()))
                        .font(theme::body(16.0))
                        .color(theme::text_dim()),
                );
                ui.add_space(6.0);
                // Название открытого раздела — под датой, крупно.
                ui.label(
                    RichText::new(self.section.title())
                        .font(theme::body(24.0))
                        .color(theme::text()),
                );
            });

            // Значок «новая запись» — там, где записи бывают, на уровне названия.
            // Пока открыт редактор, он не нужен: иначе можно потерять набранное.
            let editing = match self.section {
                Section::Notes => self.note_draft.is_some(),
                Section::Tasks | Section::Goals => self
                    .task_draft
                    .as_ref()
                    .is_some_and(|draft| draft.section == self.section),
                Section::Sleep | Section::Programming | Section::Assistant | Section::Settings => {
                    false
                }
            };
            if matches!(
                self.section,
                Section::Notes | Section::Tasks | Section::Goals
            ) && !editing
            {
                let remaining = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(remaining, theme::scaled(104.0)),
                    egui::Layout::right_to_left(egui::Align::BOTTOM),
                    |ui| {
                        if new_entry_button(ui, self.section).clicked() {
                            add = true;
                        }
                    },
                );
            }
        });

        if add {
            match self.section {
                Section::Notes => self.note_draft = Some(NoteDraft::default()),
                Section::Tasks | Section::Goals => {
                    self.task_draft = Some(TaskDraft {
                        section: self.section,
                        text: String::new(),
                    });
                }
                Section::Sleep | Section::Programming | Section::Assistant | Section::Settings => {}
            }
            self.focus_new = true;
        }
    }

    /// Разделы слева, вертикально: значок и подпись.
    fn nav(&mut self, ui: &mut egui::Ui) {
        let (area, _) = ui.allocate_exact_size(
            egui::vec2(NAV_W, ui.available_height()),
            egui::Sense::hover(),
        );
        let count = Section::ALL.len() as f32;
        const PAD: f32 = 8.0;
        // Зазор один для всех пунктов: на высоком окне родной NAV_GAP,
        // на низком сжимается, чтобы значки и подписи не наезжали друг на друга.
        let free = area.height() - PAD * 2.0 - NAV_ITEM_H * (count + 1.0);
        let gap = (free / count).clamp(6.0, NAV_GAP);

        for (index, section) in Section::ALL.into_iter().enumerate() {
            let y = area.top() + PAD + index as f32 * (NAV_ITEM_H + gap);
            let rect = egui::Rect::from_min_size(
                egui::pos2(area.left(), y),
                egui::vec2(NAV_W, NAV_ITEM_H),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                self.nav_item(ui, section);
            });
        }

        // Настройки — отдельно, у нижнего края панели.
        let settings_y = area.bottom() - PAD - NAV_ITEM_H;
        let rect = egui::Rect::from_min_size(
            egui::pos2(area.left(), settings_y),
            egui::vec2(NAV_W, NAV_ITEM_H),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            self.nav_item(ui, Section::Settings);
        });
    }

    fn nav_item(&mut self, ui: &mut egui::Ui, section: Section) {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(NAV_W, NAV_ITEM_H), egui::Sense::click());

        let selected = self.section == section;
        let color = if selected {
            theme::accent()
        } else if response.hovered() {
            theme::text()
        } else {
            theme::text_dim()
        };
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.clicked() && self.section != section {
            self.switch_section(section);
        }

        // Значок и подпись — по одной вертикальной оси; значок крупный.
        let icon_rect = egui::Rect::from_min_size(
            egui::pos2(rect.center().x - 14.0, rect.top() + 4.0),
            egui::vec2(28.0, 28.0),
        );
        let painter = ui.painter();
        section_icon(painter, icon_rect, section, color);
        painter.text(
            egui::pos2(rect.center().x, rect.top() + 40.0),
            Align2::CENTER_TOP,
            section.title(),
            theme::body(17.0),
            color,
        );
    }

    /// Переход между разделами: незаконченные строки не теряем.
    fn switch_section(&mut self, section: Section) {
        if self.section == section {
            return;
        }
        self.commit_task();
        self.finish_note();
        self.section = section;
    }

    /// Ctrl+Tab, Ctrl+Shift+Tab и Alt+1…Alt+7 переключают вкладки.
    fn handle_tab_shortcuts(&mut self, ctx: &egui::Context) {
        const TABS: [Section; 7] = [
            Section::Assistant,
            Section::Notes,
            Section::Sleep,
            Section::Tasks,
            Section::Goals,
            Section::Programming,
            Section::Settings,
        ];
        let current = TABS
            .iter()
            .position(|tab| *tab == self.section)
            .unwrap_or(0);
        let mut target = None;

        ctx.input_mut(|input| {
            if input.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::Tab,
            ) {
                target = Some((current + TABS.len() - 1) % TABS.len());
            } else if input.consume_key(egui::Modifiers::COMMAND, egui::Key::Tab) {
                target = Some((current + 1) % TABS.len());
            } else {
                const KEYS: [egui::Key; 7] = [
                    egui::Key::Num1,
                    egui::Key::Num2,
                    egui::Key::Num3,
                    egui::Key::Num4,
                    egui::Key::Num5,
                    egui::Key::Num6,
                    egui::Key::Num7,
                ];
                for (index, key) in KEYS.into_iter().enumerate() {
                    if input.consume_key(egui::Modifiers::ALT, key) {
                        target = Some(index);
                        break;
                    }
                }
            }
        });

        if let Some(index) = target {
            self.switch_section(TABS[index]);
        }

        // Ctrl+0 — ровно BASE_SCALE с учётом системного масштаба; встроенный сброс
        // egui вернул бы множитель 1.0, то есть системные 150%.
        if let Some(base) = self.zoom_base
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Num0))
        {
            ctx.set_zoom_factor(base);
        }
    }

    /// Лёгкое уведомление справа сверху; гаснет само через пару секунд.
    fn show_toast(&mut self, ctx: &egui::Context) {
        let Some((message, until)) = self.toast.clone() else {
            return;
        };
        let now = ctx.input(|i| i.time);
        if now >= until {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64((until - now).max(0.01)));
        // На Linux сверху своя шапка: плашка должна висеть под ней, а не на кнопках.
        #[cfg(windows)]
        let top = 18.0;
        #[cfg(not(windows))]
        let top = 18.0 + TITLE_BAR_HEIGHT;
        egui::Area::new(egui::Id::unique("toast"))
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-24.0, top))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(theme::surface())
                    .stroke(Stroke::new(1.0, theme::line()))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(14, 9))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(&message)
                                .font(theme::body(16.0))
                                .color(theme::text()),
                        );
                    });
            });
    }

    /// Содержимое открытого раздела.
    fn page(&mut self, ui: &mut egui::Ui) {
        // У «Помощника» нет даты и заголовка: раздел целиком отдан терминалу.
        if self.section != Section::Assistant {
            self.header(ui);
            ui.add_space(20.0);
            ui.separator();
            ui.add_space(24.0);
        }

        if let Some(err) = &self.error {
            ui.label(
                RichText::new(err)
                    .font(theme::body(16.0))
                    .color(theme::error()),
            );
            ui.add_space(12.0);
        }

        match self.section {
            Section::Sleep => self.day_form(ui),
            Section::Notes => self.notes_grid(ui),
            Section::Tasks | Section::Goals => self.checklist_page(ui),
            Section::Programming => self.programming_page(ui),
            Section::Assistant => self.assistant_page(ui),
            Section::Settings => self.settings_page(ui),
        }
    }

    /// «Помощник»: чат с opencode, который видит выжимку дневника.
    fn assistant_page(&mut self, ui: &mut egui::Ui) {
        self.chat.poll(ui.ctx());

        // Низ страницы занимает поле ввода, остальное — лента сообщений.
        // Страница статична: прокручивается только лента.
        let input_height = theme::scaled(132.0);
        let log_height = (ui.available_height() - input_height).max(120.0);

        egui::ScrollArea::vertical()
            .id_salt("assistant-chat")
            .max_height(log_height)
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if self.chat.messages.is_empty() {
                    ui.label(
                        RichText::new(
                            "Спросите что-нибудь о своём дневнике: сон, настроение, заметки, дела, цели.",
                        )
                        .font(theme::body(17.0))
                        .color(theme::text_dim()),
                    );
                    ui.add_space(theme::scaled(8.0));
                }
                for message in &self.chat.messages {
                    chat_bubble(ui, message);
                    ui.add_space(theme::scaled(10.0));
                }
                if self.chat.running {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("думает…")
                                .font(theme::body(16.0))
                                .color(theme::text_dim()),
                        );
                    });
                }
                if let Some(err) = &self.chat.error {
                    ui.label(
                        RichText::new(err)
                            .font(theme::body(16.0))
                            .color(theme::error()),
                    );
                }
            });

        ui.add_space(theme::scaled(10.0));

        let input_id = egui::Id::unique("assistant-input");
        let focused = ui.memory(|memory| memory.has_focus(input_id));
        let enter = focused
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));

        let mut send = false;
        ui.horizontal_top(|ui| {
            let button_width = theme::scaled(140.0);
            let width = (ui.available_width() - button_width - theme::scaled(10.0)).max(120.0);
            ui.add(
                egui::TextEdit::multiline(&mut self.chat.input)
                    .id(input_id)
                    .hint_text("Спросите о дневнике…")
                    .font(theme::body(17.0))
                    .desired_rows(2)
                    .desired_width(width),
            );
            let send_button = egui::Button::new(
                RichText::new("Отправить")
                    .font(theme::body(16.0))
                    .color(theme::text()),
            )
            .fill(theme::surface())
            .stroke(Stroke::new(1.0, theme::line()))
            .corner_radius(4.0)
            .min_size(egui::vec2(button_width, theme::scaled(48.0)));
            if ui
                .add_enabled(
                    !self.chat.running && !self.chat.input.trim().is_empty(),
                    send_button,
                )
                .clicked()
            {
                send = true;
            }
        });
        ui.add_space(theme::scaled(4.0));
        ui.label(
            RichText::new("Enter — отправить · Shift+Enter — новая строка")
                .font(theme::body(15.0))
                .color(theme::text_dim()),
        );

        if (send || enter) && !self.chat.running {
            let prompt = self.chat.input.trim().to_owned();
            if !prompt.is_empty() {
                self.chat.input.clear();
                let started =
                    assistant::prepare(&self.conn).and_then(|dir| self.chat.ask(dir, prompt));
                if let Err(err) = started {
                    self.chat.error = Some(format!("не удалось запустить помощника: {err}"));
                }
            }
        }

        // Знак вопроса — маленькая кнопка в правом нижнем углу поверх чата.
        let mut open_help = false;
        egui::Area::new(egui::Id::unique("assistant-help-fab"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-26.0, -22.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                if help_fab(ui).clicked() {
                    open_help = true;
                }
            });
        if open_help {
            self.assistant_help = true;
        }

        if self.assistant_help {
            let mut open = self.assistant_help;
            let mut close = false;
            egui::Window::new("Справка — Помощник")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ui.ctx(), |ui| {
                    ui.set_max_width(520.0);
                    for (heading, text) in [
                        (
                            "Кто это",
                            "Внутри OPORA работает ИИ-помощник OpenCode. Он видит выжимку всего дневника: записи по дням (сон, настроение, описание), заметки, дела и цели — и может сам смотреть базу только на чтение.",
                        ),
                        (
                            "Как спросить",
                            "Напиши вопрос в поле внизу и нажми Enter (Shift+Enter — перенос строки). Ответ появится в ленте, пока помощник думает — подожди немного. Колесо мыши листает ленту.",
                        ),
                        (
                            "Что можно спросить",
                            "«Как мой сон связан с настроением за последний месяц?» · «Какие темы повторяются в заметках?» · «Что я чаще всего откладываю в делах?» · «Найди закономерности по дням недели» · «Что изменить, чтобы спать больше?»",
                        ),
                        (
                            "Границы",
                            "Помощник только читает данные и советует: он не меняет записи, файлы и само приложение. Твои данные уходят в модель через OpenCode.",
                        ),
                    ] {
                        ui.label(
                            RichText::new(heading)
                                .font(theme::body(16.0))
                                .color(theme::text()),
                        );
                        ui.label(
                            RichText::new(text)
                                .font(theme::body(15.0))
                                .color(theme::text_dim()),
                        );
                        ui.add_space(10.0);
                    }
                    if ui.button("Понятно").clicked() {
                        close = true;
                    }
                });
            self.assistant_help = open && !close;
        }
    }

    /// Настройки: пока только выбор темы.
    fn settings_page(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Тема")
                .font(theme::body(16.0))
                .color(theme::text_dim()),
        );
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            for choice in theme::Theme::ALL {
                let selected = theme::theme() == choice;
                let button = egui::Button::new(
                    RichText::new(choice.title())
                        .font(theme::body(16.0))
                        .color(if selected { theme::bg() } else { theme::text() }),
                )
                .fill(if selected {
                    theme::accent()
                } else {
                    theme::surface()
                })
                .stroke(Stroke::new(
                    1.0,
                    if selected {
                        theme::accent()
                    } else {
                        theme::line()
                    },
                ))
                .corner_radius(4.0)
                .min_size(egui::vec2(theme::scaled(170.0), theme::scaled(38.0)));
                if ui.add(button).clicked() && !selected {
                    theme::set_theme(choice);
                    theme::apply(ui.ctx());
                }
            }
        });
    }

    /// «Dev»: пока только поле задания для будущего OpenCode.
    fn programming_page(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Задание для OpenCode")
                .font(theme::body(16.0))
                .color(theme::text_dim()),
        );
        ui.add_space(8.0);
        let id = egui::Id::unique("programming-task");
        auto_close(ui, id, &mut self.programming_text);
        let width = ui.available_width();
        egui::Frame::NONE
            .stroke(Stroke::new(1.0, theme::line()))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.add_sized(
                    egui::vec2(width - theme::scaled(22.0), theme::scaled(150.0)),
                    egui::TextEdit::multiline(&mut self.programming_text)
                        .id(id)
                        .frame(egui::Frame::NONE)
                        .hint_text("Что нужно сделать?")
                        .font(theme::body(17.0)),
                );
            });
        ui.add_space(8.0);
        if images_button(ui).clicked() {
            for relative in pick_images() {
                insert_image_markdown(ui.ctx(), id, &mut self.programming_text, &relative);
            }
        }
        image_gallery(ui, &self.programming_text);
    }

    /// Дела и цели: номер, отметка и текст строки.
    fn checklist_page(&mut self, ui: &mut egui::Ui) {
        let section = self.section;
        let has_draft = self
            .task_draft
            .as_ref()
            .is_some_and(|draft| draft.section == section);

        // Ctrl+Enter создаёт набранное дело и сразу открывает следующую строку.
        // Событие забираем до полей, чтобы Enter не вставился в текст.
        if has_draft
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter))
            && self.commit_task()
        {
            self.task_draft = Some(TaskDraft {
                section,
                text: String::new(),
            });
            // Пустая строка с тем же id: старый курсор сюда не переносим.
            let draft_id = egui::Id::unique(("task-draft", section.key()));
            egui::TextEdit::store_state(ui.ctx(), draft_id, Default::default());
            self.focus_new = true;
        }

        let mut any = false;
        // Курсор ставим в новую строку, а не в последнюю существующую.
        let focus_draft = std::mem::take(&mut self.focus_new);
        let count = self
            .items
            .iter()
            .filter(|item| item.section == section)
            .count();
        let hint = task_hint(section);

        for (index, item) in self
            .items
            .iter_mut()
            .filter(|item| item.section == section)
            .enumerate()
        {
            any = true;
            let number = index + 1;
            let mut changed = false;

            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(theme::scaled(30.0), theme::scaled(30.0)),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        ui.label(
                            RichText::new(format!("{number}."))
                                .font(theme::body(17.0))
                                .color(theme::text_dim()),
                        );
                    },
                );

                if checkbox(ui, item.done).clicked() {
                    item.done = !item.done;
                    changed = true;
                }
                ui.add_space(6.0);

                let width = ui.available_width();
                let field_id = egui::Id::unique(("item-text", item.id));
                auto_close(ui, field_id, &mut item.text);
                let mut field = egui::TextEdit::singleline(&mut item.text)
                    .id(field_id)
                    .frame(egui::Frame::NONE)
                    .hint_text(hint)
                    .desired_width(width)
                    .min_size(egui::vec2(width, theme::scaled(30.0)))
                    .font(theme::body(17.0));
                if item.done {
                    field = field.text_color(theme::text_dim());
                }
                let response = ui.add(field);
                underline(ui, &response);
                changed |= response.changed();
            });
            if changed {
                match db::update_item(&self.conn, item.id, &item.title, &item.text, item.done) {
                    Ok(()) => self.error = None,
                    Err(err) => {
                        self.error = Some(format!("не удалось сохранить дело: {err}"));
                    }
                }
            }
            ui.add_space(10.0);
        }

        // Новая строка живёт отдельно от списка, пока её не создали Ctrl+Enter.
        let mut drop_draft = false;
        if let Some(draft) = self
            .task_draft
            .as_mut()
            .filter(|draft| draft.section == section)
        {
            any = true;
            let number = count + 1;
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(theme::scaled(30.0), theme::scaled(30.0)),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        ui.label(
                            RichText::new(format!("{number}."))
                                .font(theme::body(17.0))
                                .color(theme::text_dim()),
                        );
                    },
                );
                checkbox(ui, false);
                ui.add_space(6.0);

                let width = ui.available_width();
                let draft_id = egui::Id::unique(("task-draft", section.key()));
                auto_close(ui, draft_id, &mut draft.text);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut draft.text)
                        .id(draft_id)
                        .frame(egui::Frame::NONE)
                        .hint_text(hint)
                        .desired_width(width)
                        .min_size(egui::vec2(width, theme::scaled(30.0)))
                        .font(theme::body(17.0)),
                );
                underline(ui, &response);
                if focus_draft {
                    response.request_focus();
                }
                // Пустая новая строка исчезает, если уйти из неё кликом.
                if response.lost_focus() && draft.text.trim().is_empty() {
                    drop_draft = true;
                }
            });
            ui.add_space(10.0);
        }
        if drop_draft {
            self.task_draft = None;
        }

        if !any {
            ui.label(
                RichText::new("Пока пусто")
                    .font(theme::body(16.0))
                    .color(theme::text_dim()),
            );
        }
    }

    /// Переносит набранное дело/цель в список.
    /// Сохраняет набранное дело или цель. Возвращает true, если строка создана.
    fn commit_task(&mut self) -> bool {
        self.error = None;
        let Some(draft) = self.task_draft.take() else {
            return false;
        };
        let text = draft.text.trim().to_string();
        if text.is_empty() {
            // Пустую строку не теряем: Ctrl+Enter на ней просто ничего не делает.
            self.task_draft = Some(draft);
            return false;
        }
        match db::insert_item(&self.conn, draft.section.key(), "", &text, false) {
            Ok(id) => {
                self.items.push(Item {
                    id,
                    section: draft.section,
                    title: String::new(),
                    text,
                    done: false,
                });
                true
            }
            Err(err) => {
                self.error = Some(format!("не удалось сохранить дело: {err}"));
                self.task_draft = Some(TaskDraft {
                    section: draft.section,
                    text,
                });
                false
            }
        }
    }

    /// Полноэкранный редактор заметки: «Сохранить» сверху слева, тело — на весь остаток.
    fn note_editor(&mut self, ui: &mut egui::Ui) {
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());

            // Ctrl+Enter завершает заметку до того, как Enter попадёт в текст.
            if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)) {
                self.finish_note();
                return;
            }

            let mut save = false;
            let focus = std::mem::take(&mut self.focus_new);

            // Кнопка «назад» — чуть ниже верхней границы, не впритык.
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if back_button(ui).clicked() {
                    save = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let button = egui::Button::new(
                        RichText::new("Сохранить")
                            .font(theme::body(16.0))
                            .color(theme::bg()),
                    )
                    .fill(theme::accent())
                    .min_size(egui::vec2(theme::scaled(150.0), theme::scaled(38.0)));
                    if ui.add(button).clicked() {
                        save = true;
                    }
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Ctrl + Enter — готово")
                            .font(theme::body(16.0))
                            .color(theme::text_dim()),
                    );
                });
            });
            ui.add_space(18.0);

            if let Some(err) = &self.error {
                ui.label(
                    RichText::new(err)
                        .font(theme::body(16.0))
                        .color(theme::error()),
                );
                ui.add_space(10.0);
            }

            let Some(draft) = self.note_draft.as_mut() else {
                return;
            };
            let width = ui.available_width();
            let title_id = egui::Id::unique("note-title");
            auto_close(ui, title_id, &mut draft.title);
            let title = ui.add(
                egui::TextEdit::singleline(&mut draft.title)
                    .id(title_id)
                    .frame(egui::Frame::NONE)
                    .hint_text("Название")
                    .desired_width(width)
                    .font(theme::serif(30.0)),
            );
            underline(ui, &title);
            if focus {
                title.request_focus();
            }
            ui.add_space(12.0);

            let body_id = egui::Id::unique("note-body");
            if images_button(ui).clicked() {
                for relative in pick_images() {
                    insert_image_markdown(ui.ctx(), body_id, &mut draft.text, &relative);
                }
            }
            image_gallery(ui, &draft.text);
            ui.add_space(8.0);

            let field_height = (ui.available_height() - 18.0).max(160.0);
            // Enter обрабатываем до TextEdit: иначе маркер списка появляется
            // на кадр позже и курсор успевает мигнуть на старом месте.
            handle_enter(ui, body_id, &mut draft.text);
            let active_line = cursor_line(ui.ctx(), body_id, &draft.text);
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
                note_layouter(ui, text.as_str(), wrap_width, active_line)
            };
            egui::Frame::NONE
                .stroke(Stroke::new(1.0, theme::line()))
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    // Большую заметку можно листать колесом; поле растёт
                    // по тексту, а высоту ограничивает окно.
                    egui::ScrollArea::vertical()
                        .id_salt("note-body-scroll")
                        .max_height(field_height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            auto_close(ui, body_id, &mut draft.text);
                            let body_width = ui.available_width();
                            let body = ui.add(
                                egui::TextEdit::multiline(&mut draft.text)
                                    .id(body_id)
                                    .frame(egui::Frame::NONE)
                                    .desired_width(body_width)
                                    // Пустое поле остаётся во всю высоту и ловит клик.
                                    .min_size(egui::vec2(body_width, field_height))
                                    .layouter(&mut layouter),
                            );
                            // Запас снизу: конец длинной заметки можно поднять
                            // в верхнюю часть окна, но прокрутка не бесконечная.
                            if body.rect.height() > field_height + 1.0 {
                                ui.add_space((field_height - 40.0).max(0.0));
                            }
                        });
                });

            if save {
                self.finish_note();
            }
        });
    }

    /// Сетка заметок: название и начало текста, клик открывает заметку.
    fn notes_grid(&mut self, ui: &mut egui::Ui) {
        let mut any = false;
        let mut open = None;
        let mut delete = None;
        let mut copied = false;

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(12.0, 12.0);
            for (index, item) in self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.section == Section::Notes)
            {
                any = true;
                let (_, rect) = ui.allocate_space(egui::vec2(NOTE_W, NOTE_H));
                ui.painter().rect_filled(rect, 6.0, theme::surface());

                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(rect.shrink(theme::scaled(12.0)))
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                    |ui| {
                        // Текст заметки не должен вылезать за квадрат карточки.
                        ui.set_clip_rect(
                            ui.clip_rect().intersect(rect.shrink(theme::scaled(12.0))),
                        );
                        ui.set_width(NOTE_W - theme::scaled(24.0));
                        ui.set_height(NOTE_H - theme::scaled(24.0));
                        let has_title = !item.title.trim().is_empty();
                        let title = if has_title {
                            item.title.trim()
                        } else {
                            "Без названия"
                        };
                        let color = if has_title {
                            theme::text()
                        } else {
                            theme::text_dim()
                        };
                        ui.add_sized(
                            egui::vec2(NOTE_W - theme::scaled(54.0), theme::scaled(24.0)),
                            egui::Label::new(
                                RichText::new(title).font(theme::body(16.0)).color(color),
                            )
                            .truncate(),
                        );
                        if !item.text.trim().is_empty() {
                            ui.add_space(4.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(note_preview(&item.text))
                                        .font(theme::body(15.0))
                                        .color(theme::text_dim()),
                                )
                                .wrap(),
                            );
                        }
                    },
                );

                // Реакции — поверх содержимого: иначе подписи перехватывают
                // правый клик и он не доходит до карточки.
                let response = ui.interact(
                    rect,
                    ui.scope_id().with(("note", index)),
                    egui::Sense::click(),
                );
                let dots_rect = egui::Rect::from_min_size(
                    egui::pos2(
                        rect.right() - theme::scaled(36.0),
                        rect.top() + theme::scaled(8.0),
                    ),
                    egui::vec2(theme::scaled(24.0), theme::scaled(24.0)),
                );
                let dots = ui.interact(
                    dots_rect,
                    ui.scope_id().with(("note-dots", index)),
                    egui::Sense::click(),
                );
                egui::Popup::menu(&dots).show(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 4.0);
                    if menu_action(ui, "Скопировать", theme::text(), MenuIcon::Copy) {
                        ui.ctx().copy_text(note_clipboard_text(item));
                        copied = true;
                        ui.close();
                    }
                    ui.separator();
                    if menu_action(ui, "Удалить", theme::error(), MenuIcon::Delete) {
                        delete = Some(index);
                        ui.close();
                    }
                });

                let hovered = response.hovered() || dots.hovered();
                if hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                ui.painter().rect_stroke(
                    rect,
                    6.0,
                    Stroke::new(
                        1.0,
                        if hovered {
                            theme::text_dim()
                        } else {
                            theme::line()
                        },
                    ),
                    egui::StrokeKind::Inside,
                );
                ui.painter().circle_filled(
                    dots_rect.center(),
                    theme::scaled(12.0),
                    theme::surface_hover(),
                );
                ui.painter().circle_stroke(
                    dots_rect.center(),
                    theme::scaled(12.0),
                    Stroke::new(1.0, theme::line()),
                );
                let dots_color = if dots.hovered() {
                    theme::text()
                } else {
                    theme::text_dim()
                };
                for offset in [-5.0, 0.0, 5.0].map(theme::scaled) {
                    ui.painter().circle_filled(
                        dots_rect.center() + egui::vec2(0.0, offset),
                        theme::scaled(1.4),
                        dots_color,
                    );
                }

                if response.clicked() && !dots.hovered() {
                    open = Some(index);
                }
                // Правая кнопка сразу копирует заметку: одним нажатием.
                if response.clicked_by(egui::PointerButton::Secondary) {
                    ui.ctx().copy_text(note_clipboard_text(item));
                    copied = true;
                }
            }
        });

        if copied {
            let until = ui.input(|i| i.time) + 2.0;
            self.toast = Some(("Скопировано в буфер".to_owned(), until));
        }
        if let Some(index) = delete {
            self.delete_note(index);
        }
        if let Some(index) = open {
            self.open_note(index);
        }
        if !any {
            ui.label(
                RichText::new("Пока пусто")
                    .font(theme::body(16.0))
                    .color(theme::text_dim()),
            );
        }
    }

    fn delete_note(&mut self, index: usize) {
        self.error = None;
        let Some(item) = self.items.get(index) else {
            return;
        };
        match db::delete_item(&self.conn, item.id) {
            Ok(()) => {
                self.items.remove(index);
            }
            Err(err) => self.error = Some(format!("не удалось удалить заметку: {err}")),
        }
    }

    fn open_note(&mut self, index: usize) {
        let Some(item) = self.items.get(index) else {
            return;
        };
        self.note_draft = Some(NoteDraft {
            title: item.title.clone(),
            text: item.text.clone(),
            editing: Some(index),
        });
        self.focus_new = true;
    }

    /// Сохраняет открытую заметку в список и в базу. Пустую новую — не создаёт.
    fn finish_note(&mut self) {
        self.error = None;
        let Some(draft) = self.note_draft.take() else {
            return;
        };
        let title = draft.title.trim().to_string();
        let text = draft.text.trim_end().to_string();

        if let Some(index) = draft.editing {
            let Some(id) = self.items.get(index).map(|item| item.id) else {
                return;
            };
            match db::update_item(&self.conn, id, &title, &text, false) {
                Ok(()) => {
                    if let Some(item) = self.items.get_mut(index) {
                        item.title = title;
                        item.text = text;
                    }
                }
                Err(err) => {
                    self.error = Some(format!("не удалось сохранить заметку: {err}"));
                    self.note_draft = Some(draft);
                }
            }
        } else if !title.is_empty() || !text.trim().is_empty() {
            match db::insert_item(&self.conn, Section::Notes.key(), &title, &text, false) {
                Ok(id) => self.items.push(Item {
                    id,
                    section: Section::Notes,
                    title,
                    text,
                    done: false,
                }),
                Err(err) => {
                    self.error = Some(format!("не удалось сохранить заметку: {err}"));
                    self.note_draft = Some(draft);
                }
            }
        }
    }

    /// «Сон»: кнопка новой записи, форма по запросу и список последних дней.
    fn day_form(&mut self, ui: &mut egui::Ui) {
        if self.sleep_form {
            // Ctrl+Enter в описании сна сохраняет запись, но только когда
            // заполнены остальные поля.
            if ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)) {
                self.submit_sleep();
            }
        }

        if self.sleep_form {
            field_row(ui, "Настроение", |ui| self.mood_value(ui));
            ui.add_space(14.0);
            field_row(ui, "Сон", |ui| self.sleep_value(ui));
            ui.add_space(14.0);
            field_row_top(ui, "Сновидения", |ui| self.dream_value(ui));

            ui.add_space(30.0);
            self.save_row(ui);
        } else {
            ui.horizontal(|ui| {
                let button = egui::Button::new(
                    RichText::new("Добавить сон")
                        .font(theme::body(16.0))
                        .color(theme::text()),
                )
                .fill(theme::surface())
                .stroke(Stroke::new(1.0, theme::line()))
                .corner_radius(4.0)
                .min_size(egui::vec2(theme::scaled(180.0), theme::scaled(38.0)));
                if ui.add(button).clicked() {
                    // Показываем то, что уже сохранено за сегодня.
                    self.sleep_edit_date = None;
                    self.load_day();
                    self.error = None;
                    self.sleep_form = true;
                }
                if let Some(status) = &self.status {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(status)
                            .font(theme::body(16.0))
                            .color(theme::text_dim()),
                    );
                }
            });
        }

        ui.add_space(28.0);
        ui.separator();
        ui.add_space(14.0);
        self.history(ui);
    }

    /// Сохраняет сон из формы и закрывает её при успехе.
    fn submit_sleep(&mut self) {
        if self.sleep_text.trim().is_empty() {
            self.error = Some("сон: сначала укажи, сколько часов".to_owned());
            return;
        }
        self.save();
        if self.error.is_none() {
            self.sleep_form = false;
            self.sleep_edit_date = None;
        }
    }

    fn mood_value(&mut self, ui: &mut egui::Ui) {
        mood_ruler(ui, &mut self.mood);
    }

    fn sleep_value(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.sleep_text)
                    .frame(egui::Frame::NONE)
                    .desired_width(theme::scaled(46.0))
                    // Клик по всей строке до линии, а не только по буквам.
                    .min_size(egui::vec2(theme::scaled(46.0), theme::scaled(30.0)))
                    .hint_text("7,5")
                    .font(theme::body(17.0)),
            );
            underline(ui, &response);

            ui.add_space(4.0);
            ui.label(
                RichText::new("часов")
                    .font(theme::body(16.0))
                    .color(theme::text_dim()),
            );
        });
    }

    /// Сновидения: поле в рамке или «не помню» вместо него.
    fn dream_value(&mut self, ui: &mut egui::Ui) {
        if self.dream_unknown {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Не помню")
                        .font(theme::body(17.0))
                        .color(theme::text_dim()),
                );
                ui.add_space(12.0);
                if link(ui, "Помню").clicked() {
                    self.dream_unknown = false;
                }
            });
            return;
        }

        // Ссылка стоит рядом с полем, а не под ним: иначе «Сохранить» уезжает
        // за нижний край развёрнутого окна.
        let action = theme::scaled(64.0);
        let width = (ui.available_width() - action - theme::scaled(8.0)).max(theme::scaled(200.0));
        let dream_id = egui::Id::unique("dream-note");
        ui.horizontal_top(|ui| {
            egui::Frame::NONE
                .stroke(Stroke::new(1.0, theme::line()))
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    auto_close(ui, dream_id, &mut self.note);
                    ui.add_sized(
                        egui::vec2(width - theme::scaled(22.0), theme::scaled(88.0)),
                        egui::TextEdit::multiline(&mut self.note)
                            .id(dream_id)
                            .frame(egui::Frame::NONE)
                            .font(theme::body(17.0)),
                    );
                });
            ui.add_space(4.0);
            if link(ui, "Не помню").clicked() {
                self.dream_unknown = true;
            }
        });
    }

    fn save_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let button = egui::Button::new(
                RichText::new("Сохранить")
                    .font(theme::body(16.0))
                    .color(theme::bg()),
            )
            .fill(theme::accent())
            .min_size(egui::vec2(theme::scaled(160.0), theme::scaled(38.0)));

            if ui.add(button).clicked() {
                self.submit_sleep();
            }
            ui.add_space(12.0);
            if link(ui, "Отмена").clicked() {
                self.sleep_edit_date = None;
                self.load_day();
                self.error = None;
                self.sleep_form = false;
            }

            if let Some(status) = &self.status {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(status)
                        .font(theme::body(16.0))
                        .color(theme::text_dim()),
                );
            }
        });
    }

    /// Последние дни под формой: сохранённая запись сразу видна здесь.
    fn history(&mut self, ui: &mut egui::Ui) {
        if self.entries.is_empty() {
            ui.label(
                RichText::new("пока нет записей")
                    .font(theme::body(16.0))
                    .color(theme::text_dim()),
            );
            return;
        }

        let mut ask: Option<NaiveDate> = None;
        let mut confirmed: Option<NaiveDate> = None;
        let mut cancel = false;
        let mut edit: Option<NaiveDate> = None;

        for entry in &self.entries {
            let date = entry.date;
            let pending = self.pending_delete == Some(date);

            ui.horizontal(|ui| {
                let day = date.format("%d.%m").to_string();
                let numbers = metrics(entry);
                history_cell(
                    ui,
                    theme::scaled(56.0),
                    &day,
                    15.0,
                    theme::text_dim(),
                    false,
                );
                history_cell(
                    ui,
                    theme::scaled(84.0),
                    &numbers,
                    15.0,
                    theme::text_dim(),
                    false,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if link(ui, "удалить").clicked() {
                        ask = Some(date);
                    }
                    if link(ui, "изменить").clicked() {
                        edit = Some(date);
                    }
                });
            });

            // Описание — отдельной строкой под датой и часами: у всех
            // записей оно начинается от одной вертикали.
            let (text, color) = if entry.note.trim().is_empty() {
                ("Не помню", theme::text_dim())
            } else {
                (entry.note.as_str(), theme::text())
            };
            ui.add(
                egui::Label::new(RichText::new(text).font(theme::body(17.0)).color(color)).wrap(),
            );

            if pending {
                ui.add_space(2.0);
                let width = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(width, theme::scaled(18.0)),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        // Кнопки-ссылки без вертикальных полей: иначе строка
                        // подтверждения вырастает до высоты обычной кнопки.
                        ui.spacing_mut().button_padding = egui::vec2(theme::scaled(6.0), 0.0);
                        if link(ui, "да").clicked() {
                            confirmed = Some(date);
                        }
                        if link(ui, "нет").clicked() {
                            cancel = true;
                        }
                        ui.label(
                            RichText::new(format!("удалить запись за {}?", date.format("%d.%m")))
                                .font(theme::body(16.0))
                                .color(theme::text_dim()),
                        );
                    },
                );
            }

            ui.add_space(10.0);
        }

        if cancel {
            self.pending_delete = None;
        }
        if let Some(date) = ask {
            self.pending_delete = Some(date);
        }
        if let Some(date) = confirmed {
            self.delete_day(date);
        }
        if let Some(date) = edit {
            self.open_sleep(date);
        }
    }

    /// Удаляет запись за день. Восстановить её будет нечем.
    fn delete_day(&mut self, date: NaiveDate) {
        match db::delete(&self.conn, date) {
            Ok(_) => {
                self.pending_delete = None;
                if self.sleep_edit_date == Some(date) {
                    self.sleep_form = false;
                    self.sleep_edit_date = None;
                }
                if date == self.date {
                    self.load_day();
                }
                self.reload_entries();
                self.status = Some(format!("удалено: {}", date.format("%d.%m")));
            }
            Err(err) => self.error = Some(format!("не удалось удалить: {err}")),
        }
    }
}

/// Папка вложений рядом с базой: `%APPDATA%\Opora\images`.
fn images_dir() -> Option<PathBuf> {
    let dir = db::default_path().ok()?.parent()?.join("images");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Копирует выбранную картинку к себе и возвращает путь для markdown.
fn copy_image(source: &Path) -> Option<String> {
    let dir = images_dir()?;
    let ext = source
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let name = format!("{stamp}.{ext}");
    std::fs::copy(source, dir.join(&name)).ok()?;
    Some(format!("images/{name}"))
}

/// Путь из markdown: относительный считается от папки данных OPORA.
fn resolve_image(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    if path.is_absolute() {
        Some(path.to_owned())
    } else {
        Some(db::default_path().ok()?.parent()?.join(path))
    }
}

fn image_uri(path: &Path) -> String {
    let normalized = path.display().to_string().replace('\\', "/");
    // Windows-путь вида `C:/...` требует три слэша, unix-путь уже начинается с `/`.
    if normalized.starts_with('/') {
        format!("file://{normalized}")
    } else {
        format!("file:///{normalized}")
    }
}

/// Все картинки из текста в порядке появления: `![alt](path)`.
fn markdown_images(text: &str) -> Vec<(String, String)> {
    let mut images = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("![") {
        let after = &rest[start + 2..];
        let Some(alt_end) = after.find("](") else {
            break;
        };
        let alt = &after[..alt_end];
        let after_alt = &after[alt_end + 2..];
        let Some(close) = after_alt.find(')') else {
            break;
        };
        let path = &after_alt[..close];
        if !alt.contains('\n') && !path.contains('\n') && !path.trim().is_empty() {
            images.push((alt.to_owned(), path.to_owned()));
        }
        rest = &after_alt[close + 1..];
    }
    images
}

/// Вставляет markdown-ссылку на картинку под курсор.
fn insert_image_markdown(ctx: &egui::Context, id: egui::Id, text: &mut String, relative: &str) {
    let state = egui::TextEdit::load_state(ctx, id);
    let chars: Vec<char> = text.chars().collect();
    let cursor = state
        .as_ref()
        .and_then(|state| state.cursor.char_range())
        .map_or(chars.len(), |range| range.primary.index.0.min(chars.len()));
    let at_line_start = cursor == 0 || chars.get(cursor - 1) == Some(&'\n');
    let mut insert = String::new();
    if !at_line_start {
        insert.push('\n');
    }
    insert.push_str("![картинка](");
    insert.push_str(relative);
    insert.push_str(")\n");
    let inserted = insert.chars().count();
    let mut new_chars = chars;
    new_chars.splice(cursor..cursor, insert.chars());
    *text = new_chars.into_iter().collect();
    if let Some(mut state) = state {
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(cursor + inserted),
            )));
        state.store(ctx, id);
    }
}

/// Кнопка выбора картинок; результат — относительные пути.
fn pick_images() -> Vec<String> {
    let Some(paths) = rfd::FileDialog::new()
        .add_filter("Изображения", &["png", "jpg", "jpeg", "webp", "gif", "bmp"])
        .pick_files()
    else {
        return Vec::new();
    };
    paths.iter().filter_map(|path| copy_image(path)).collect()
}

/// Превью картинок из текста — под полем ввода.
fn image_gallery(ui: &mut egui::Ui, text: &str) {
    let images = markdown_images(text);
    if images.is_empty() {
        return;
    }
    ui.add_space(6.0);
    egui::ScrollArea::horizontal()
        .id_salt("attached-images")
        .max_height(theme::scaled(104.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for (alt, path) in images {
                    let Some(full) = resolve_image(&path) else {
                        continue;
                    };
                    ui.add(
                        egui::Image::new(image_uri(&full))
                            .max_height(theme::scaled(96.0))
                            .max_width(theme::scaled(160.0))
                            .corner_radius(4.0),
                    )
                    .on_hover_text(alt);
                }
            });
        });
}

fn images_button(ui: &mut egui::Ui) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new("+ Картинка")
                .font(theme::body(16.0))
                .color(theme::text_dim()),
        )
        .fill(theme::surface())
        .stroke(Stroke::new(1.0, theme::line()))
        .corner_radius(4.0)
        .min_size(egui::vec2(theme::scaled(112.0), theme::scaled(30.0))),
    )
}

/// Ячейка строки истории: фиксированная ширина и текст от левого края,
/// чтобы колонки не съезжали от длины содержимого.
fn history_cell(
    ui: &mut egui::Ui,
    width: f32,
    text: &str,
    size: f32,
    color: egui::Color32,
    truncate: bool,
) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, theme::scaled(26.0)),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let mut label =
                egui::Label::new(RichText::new(text).font(theme::body(size)).color(color));
            if truncate {
                label = label.truncate();
            }
            ui.add(label);
        },
    );
}

/// Линия под полем — вместо рамки, как строка в бумажном дневнике.
/// В фокусе она акцентная: видно, куда встал курсор.
fn underline(ui: &egui::Ui, response: &egui::Response) {
    let (width, color) = if response.has_focus() {
        (1.5, theme::accent())
    } else {
        (1.0, theme::line())
    };
    let rect = response.rect;
    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(width, color),
    );
}

/// Кнопка «сделано»: залитый квадрат с галочкой, а не пустые скобки.
fn checkbox(ui: &mut egui::Ui, done: bool) -> egui::Response {
    // Чекбокс живёт только в рабочей колонке, поэтому растёт вместе с ней.
    let s = theme::scaled(1.0);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(24.0 * s, 24.0 * s), egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let box_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(22.0 * s, 22.0 * s));
    let painter = ui.painter();
    if done {
        painter.rect_filled(box_rect, 6.0 * s, theme::accent());
        painter.add(egui::Shape::line(
            vec![
                egui::pos2(box_rect.left() + 5.5 * s, box_rect.center().y + 0.5 * s),
                egui::pos2(box_rect.center().x - 0.5 * s, box_rect.bottom() - 5.5 * s),
                egui::pos2(box_rect.right() - 5.0 * s, box_rect.top() + 5.8 * s),
            ],
            Stroke::new(2.0 * s, theme::bg()),
        ));
    } else {
        let (fill, border) = if response.hovered() {
            (theme::surface_hover(), theme::text_dim())
        } else {
            (theme::surface(), theme::line())
        };
        painter.rect_filled(box_rect, 6.0 * s, fill);
        painter.rect_stroke(
            box_rect,
            6.0 * s,
            Stroke::new(1.3 * s, border),
            egui::StrokeKind::Inside,
        );
    }

    response
}

/// Пузырь сообщения в чате помощника: вопрос справа, ответ слева.
fn chat_bubble(ui: &mut egui::Ui, message: &chat::ChatMessage) {
    if message.text.trim().is_empty() {
        return;
    }
    let max_width = (ui.available_width() * 0.8).max(120.0);
    let fill = if message.user {
        theme::surface_hover()
    } else {
        theme::surface()
    };
    let layout = if message.user {
        egui::Layout::right_to_left(egui::Align::TOP)
    } else {
        egui::Layout::left_to_right(egui::Align::TOP)
    };
    ui.with_layout(layout, |ui| {
        egui::Frame::NONE
            .fill(fill)
            .stroke(Stroke::new(1.0, theme::line()))
            .corner_radius(10.0)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_max_width(max_width);
                ui.label(
                    RichText::new(&message.text)
                        .font(theme::body(17.0))
                        .color(theme::text()),
                );
            });
    });
}

/// Маленький круглый знак вопроса в правом нижнем углу — открывает справку.
fn help_fab(ui: &mut egui::Ui) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::click());
    let hovered = response.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let painter = ui.painter();
    let fill = if hovered {
        theme::surface_hover()
    } else {
        theme::surface()
    };
    let border = if hovered {
        theme::text_dim()
    } else {
        theme::line()
    };
    painter.circle_filled(rect.center(), rect.width() / 2.0, fill);
    painter.circle_stroke(rect.center(), rect.width() / 2.0, Stroke::new(1.0, border));
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        "?",
        theme::body(18.0),
        if hovered {
            theme::text()
        } else {
            theme::text_dim()
        },
    );
    response
}

/// Кнопка создания записи в шапке раздела: подпись сразу говорит, что появится.
/// Заметка открывает редактор, дело и цель — новую строку в списке.
fn new_entry_button(ui: &mut egui::Ui, section: Section) -> egui::Response {
    let label = match section {
        Section::Notes => "+ Новая заметка",
        Section::Tasks => "+ Новое дело",
        Section::Goals => "+ Новая цель",
        Section::Sleep | Section::Programming | Section::Assistant | Section::Settings => "+",
    };
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .font(theme::body(16.0))
                .color(theme::text()),
        )
        .fill(theme::surface())
        .stroke(Stroke::new(1.0, theme::line()))
        .corner_radius(4.0)
        .min_size(egui::vec2(0.0, theme::scaled(38.0))),
    )
}

/// Иконки разделов: месяц, лист, галочка, мишень.
fn section_icon(painter: &egui::Painter, rect: egui::Rect, section: Section, color: egui::Color32) {
    let stroke = Stroke::new(1.4, color);
    match section {
        Section::Sleep => {
            let radius = rect.width() * 0.44;
            painter.circle_filled(rect.center(), radius, color);
            // Вырезаем сдвинутый круг фоном — получается месяц.
            painter.circle_filled(
                rect.center() + egui::vec2(radius * 0.55, -radius * 0.45),
                radius * 0.85,
                theme::bg(),
            );
        }
        Section::Notes => {
            let sheet = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 4.0, rect.top() + 2.0),
                egui::pos2(rect.right() - 4.0, rect.bottom() - 2.0),
            );
            painter.rect_stroke(sheet, 2.0, stroke, egui::StrokeKind::Inside);
            for line in 0..3 {
                let y = sheet.top() + 5.5 + line as f32 * 4.2;
                painter.line_segment(
                    [
                        egui::pos2(sheet.left() + 3.5, y),
                        egui::pos2(sheet.right() - 3.5, y),
                    ],
                    Stroke::new(1.1, color),
                );
            }
        }
        Section::Tasks => {
            let box_rect = rect.shrink(3.0);
            painter.rect_stroke(box_rect, 3.0, stroke, egui::StrokeKind::Inside);
            painter.add(egui::Shape::line(
                vec![
                    egui::pos2(box_rect.left() + 4.0, box_rect.center().y + 0.5),
                    egui::pos2(box_rect.center().x - 0.5, box_rect.bottom() - 4.0),
                    egui::pos2(box_rect.right() - 3.5, box_rect.top() + 5.0),
                ],
                Stroke::new(1.6, color),
            ));
        }
        Section::Goals => {
            painter.circle_stroke(rect.center(), rect.width() * 0.45, stroke);
            painter.circle_stroke(rect.center(), rect.width() * 0.24, stroke);
            painter.circle_filled(rect.center(), 1.7, color);
        }
        Section::Programming => {
            let center = rect.center();
            let size = rect.width() * 0.26;
            for sign in [-1.0_f32, 1.0] {
                painter.add(egui::Shape::line(
                    vec![
                        center + egui::vec2(sign * size * 0.7, -size),
                        center + egui::vec2(sign * size * 1.5, 0.0),
                        center + egui::vec2(sign * size * 0.7, size),
                    ],
                    Stroke::new(1.5, color),
                ));
            }
            painter.line_segment(
                [
                    center + egui::vec2(size * 0.25, -size * 1.1),
                    center + egui::vec2(-size * 0.25, size * 1.1),
                ],
                Stroke::new(1.2, color),
            );
        }
        Section::Assistant => {
            // Искра: четыре луча, как у «магии»/ИИ.
            let center = rect.center();
            let outer = rect.width() * 0.42;
            let inner = outer * 0.28;
            let mut points = Vec::new();
            for step in 0..8 {
                let angle = step as f32 * std::f32::consts::TAU / 8.0 - std::f32::consts::FRAC_PI_2;
                let radius = if step % 2 == 0 { outer } else { inner };
                points.push(center + egui::vec2(angle.cos(), angle.sin()) * radius);
            }
            painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
        }
        Section::Settings => {
            let center = rect.center();
            let radius = rect.width() * 0.28;
            painter.circle_stroke(center, radius, stroke);
            for tooth in 0..8 {
                let angle = tooth as f32 * std::f32::consts::TAU / 8.0;
                let direction = egui::vec2(angle.cos(), angle.sin());
                painter.line_segment(
                    [
                        center + direction * (radius + 1.0),
                        center + direction * (radius + 4.0),
                    ],
                    Stroke::new(1.8, color),
                );
            }
            painter.circle_filled(center, 1.8, color);
        }
    }
}

/// Кнопка «назад»: рамка и стрелка влево, как в браузере.
fn back_button(ui: &mut egui::Ui) -> egui::Response {
    let response = ui.add(
        egui::Button::new(
            RichText::new("← К заметкам")
                .font(theme::body(16.0))
                .color(theme::text_dim()),
        )
        .fill(theme::surface())
        .stroke(Stroke::new(1.0, theme::line()))
        .corner_radius(4.0)
        .min_size(egui::vec2(theme::scaled(132.0), theme::scaled(32.0))),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// Текстовая ссылка: без рамки, с линией под курсором.
fn link(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let response = ui.add(
        egui::Button::new(
            RichText::new(text)
                .font(theme::body(16.0))
                .color(theme::text_dim()),
        )
        .frame(false),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        let rect = response.rect;
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1.0, theme::text_dim()),
        );
    }
    response
}

#[derive(Clone, Copy)]
enum MenuIcon {
    Copy,
    Delete,
}

fn note_clipboard_text(item: &Item) -> String {
    let title = item.title.trim();
    let text = item.text.trim_end();
    if title.is_empty() {
        text.to_string()
    } else if text.is_empty() {
        title.to_string()
    } else {
        format!("{title}\n\n{text}")
    }
}

/// Пункт контекстного меню с иконкой: без стандартной кнопки, чтобы
/// управлять цветом удаления и отступом иконки.
fn menu_action(ui: &mut egui::Ui, label: &str, color: egui::Color32, icon: MenuIcon) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(190.0, 28.0), egui::Sense::click());
    let background = if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(rect.shrink(2.0), 4.0, theme::surface_hover());
        theme::surface_hover()
    } else {
        ui.visuals().window_fill
    };

    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 16.0, rect.center().y),
        egui::vec2(16.0, 16.0),
    );
    draw_menu_icon(ui.painter(), icon_rect, icon, color, background);
    ui.painter().text(
        egui::pos2(rect.left() + 32.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        theme::body(16.0),
        color,
    );

    response.clicked()
}

fn draw_menu_icon(
    painter: &egui::Painter,
    rect: egui::Rect,
    icon: MenuIcon,
    color: egui::Color32,
    background: egui::Color32,
) {
    let stroke = Stroke::new(1.3, color);
    match icon {
        MenuIcon::Copy => {
            let back =
                egui::Rect::from_min_size(rect.min + egui::vec2(2.0, 2.0), egui::vec2(9.0, 9.0));
            painter.rect_stroke(back, 1.5, stroke, egui::StrokeKind::Inside);
            let front =
                egui::Rect::from_min_size(rect.min + egui::vec2(5.0, 5.0), egui::vec2(9.0, 9.0));
            painter.rect_filled(front, 1.5, background);
            painter.rect_stroke(front, 1.5, stroke, egui::StrokeKind::Inside);
        }
        MenuIcon::Delete => {
            let lid = rect.top() + 3.0;
            painter.line_segment(
                [
                    egui::pos2(rect.left() + 3.0, lid),
                    egui::pos2(rect.right() - 3.0, lid),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(rect.center().x - 2.0, lid - 2.0),
                    egui::pos2(rect.center().x + 2.0, lid - 2.0),
                ],
                stroke,
            );
            let body = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 4.0, lid + 3.0),
                egui::pos2(rect.right() - 4.0, rect.bottom() - 2.0),
            );
            painter.rect_stroke(body, 2.0, stroke, egui::StrokeKind::Inside);
            for x in [rect.center().x - 2.0, rect.center().x + 2.0] {
                painter.line_segment(
                    [egui::pos2(x, lid + 6.0), egui::pos2(x, rect.bottom() - 5.0)],
                    Stroke::new(1.0, color),
                );
            }
        }
    }
}

/// Настроение и сон одной строкой: «7/10 · 7,5 ч».
fn metrics(entry: &Entry) -> String {
    let mood = format!("{}/10", entry.mood);
    match entry.sleep_hours {
        // f32 Display сам убирает хвостовой ноль: 7.0 -> «7».
        Some(hours) => format!("{mood} · {} ч", hours.to_string().replace('.', ",")),
        None => mood,
    }
}

/// Подсказка в пустом поле: у дел и целей она разная.
fn task_hint(section: Section) -> &'static str {
    if section == Section::Goals {
        "Цель"
    } else {
        "Дело"
    }
}

/// Начало текста для карточки заметки: несколько строк, дальше многоточие.
fn note_preview(text: &str) -> String {
    let mut chars = text.chars();
    let mut preview: String = chars.by_ref().take(120).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    // Пустые строки тоже считаются: иначе карточка может вырасти на весь экран.
    if preview.lines().count() > 6 {
        preview = preview.lines().take(6).collect::<Vec<_>>().join("\n");
        preview.push('…');
    }
    preview
}

#[derive(Clone, Copy)]
enum ListMarker {
    Dash,
    Number { value: u64, digits: usize },
}

/// Разобранное начало строки списка: отступ, маркер и где кончается префикс.
struct ListPrefix {
    indent: String,
    marker: ListMarker,
    content_start: usize,
    content_empty: bool,
}

fn list_prefix(line: &str) -> Option<ListPrefix> {
    let indent: String = line
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let rest = &line[indent.len()..];

    let marker = if let Some(after) = rest.strip_prefix('-') {
        if !after.is_empty() && !after.starts_with(' ') && !after.starts_with('\t') {
            return None;
        }
        ListMarker::Dash
    } else {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() || !rest[digits.len()..].starts_with('.') {
            return None;
        }
        ListMarker::Number {
            value: digits.parse().unwrap_or(0),
            digits: digits.len(),
        }
    };

    let mut content_start = indent.len()
        + match marker {
            ListMarker::Dash => 1,
            ListMarker::Number { digits, .. } => digits + 1,
        };
    if line[content_start..].starts_with(' ') || line[content_start..].starts_with('\t') {
        content_start += 1;
    }

    Some(ListPrefix {
        indent,
        marker,
        content_start,
        content_empty: line[content_start..].trim().is_empty(),
    })
}

/// Enter на строке списка продолжает его: «1.» → «2.», «-» → «-».
/// На пустом пункте Enter убирает маркер и оставляет пустую строку.
/// Возвращает true, если на новой строке появился маркер.
fn continue_list(text: &mut String, ctx: &egui::Context, id: egui::Id) -> bool {
    let Some(mut state) = egui::TextEdit::load_state(ctx, id) else {
        return false;
    };
    let Some(range) = state.cursor.char_range() else {
        return false;
    };
    let cursor = range.primary.index.0;
    let chars: Vec<char> = text.chars().collect();
    // Курсор должен стоять сразу после только что вставленного перевода строки.
    if cursor == 0 || chars.get(cursor - 1) != Some(&'\n') {
        return false;
    }

    let prev_end = cursor - 1;
    let prev_start = chars[..prev_end]
        .iter()
        .rposition(|&c| c == '\n')
        .map_or(0, |i| i + 1);
    let prev: String = chars[prev_start..prev_end].iter().collect();
    let Some(prefix) = list_prefix(&prev) else {
        return false;
    };

    if prefix.content_empty {
        // Пустой пункт не размножаем: стираем его вместе с переводом строки.
        let mut new_chars = chars;
        new_chars.drain(prev_start..cursor);
        *text = new_chars.into_iter().collect();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(prev_start),
            )));
        state.store(ctx, id);
        return false;
    }

    let marker = match prefix.marker {
        ListMarker::Dash => format!("{}- ", prefix.indent),
        ListMarker::Number { value, .. } => {
            format!("{}{}. ", prefix.indent, value.saturating_add(1))
        }
    };

    let marker_chars: Vec<char> = marker.chars().collect();
    let new_cursor = cursor + marker_chars.len();
    let mut new_chars = chars;
    new_chars.splice(cursor..cursor, marker_chars);
    *text = new_chars.into_iter().collect();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(new_cursor),
        )));
    state.store(ctx, id);
    true
}

/// Новый пункт вклинился в нумерацию: все следующие пункты того же
/// уровня становятся на единицу больше.
fn shift_numbers_after(text: &mut String, ctx: &egui::Context, id: egui::Id) {
    let Some(state) = egui::TextEdit::load_state(ctx, id) else {
        return;
    };
    let Some(range) = state.cursor.char_range() else {
        return;
    };
    let chars: Vec<char> = text.chars().collect();
    let cursor = range.primary.index.0.min(chars.len());
    let line_start = chars[..cursor]
        .iter()
        .rposition(|&c| c == '\n')
        .map_or(0, |i| i + 1);
    let line_end = chars[cursor..]
        .iter()
        .position(|&c| c == '\n')
        .map_or(chars.len(), |i| cursor + i);
    let line: String = chars[line_start..line_end].iter().collect();
    let Some(prefix) = list_prefix(&line) else {
        return;
    };
    if !matches!(prefix.marker, ListMarker::Number { .. }) {
        return;
    }

    let indent = prefix.indent.clone();
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    let line_index = text.chars().take(line_start).filter(|c| *c == '\n').count();

    for next in lines.iter_mut().skip(line_index + 1) {
        let Some(next_prefix) = list_prefix(next) else {
            break;
        };
        if next_prefix.indent.len() < indent.len() {
            break;
        }
        if next_prefix.indent != indent {
            // Вложенный уровень живёт своей нумерацией.
            continue;
        }
        let ListMarker::Number { value, digits } = next_prefix.marker else {
            break;
        };
        let start = next_prefix.indent.len();
        next.replace_range(start..start + digits, &(value + 1).to_string());
    }
    *text = lines.join("\n");
}

fn text_width(ui: &egui::Ui, text: &str, font: egui::FontId) -> f32 {
    let job = egui::text::LayoutJob::simple(text.to_owned(), font, theme::text(), f32::INFINITY);
    ui.fonts_mut(|fonts| fonts.layout_job(job).rect.width())
}

/// Начало заголовка: сколько символов спрятать и каким кеглем рисовать текст.
fn heading_prefix(line: &str) -> Option<(usize, f32)> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&hashes) || !line[hashes..].starts_with(' ') {
        return None;
    }
    let size = match hashes {
        1 => 28.0,
        2 => 25.0,
        3 => 22.0,
        4 => 20.0,
        5 => 18.0,
        _ => 17.0,
    };
    Some((hashes + 1, size))
}

fn is_rule(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed == "---" || trimmed == "***" || trimmed == "___"
}

/// Сколько символов занимает отступ: маркер списка или ведущие пробелы.
fn prefix_end(line: &str) -> usize {
    list_prefix(line)
        .map(|prefix| prefix.content_start)
        .unwrap_or_else(|| line.chars().take_while(|c| *c == ' ' || *c == '\t').count())
}

/// Строка с курсором: её рисуем как обычный текст, иначе при наборе «#»
/// строка меняет кегль, и курсор прыгает под новую раскладку.
fn cursor_line(ctx: &egui::Context, id: egui::Id, text: &str) -> Option<usize> {
    if !ctx.memory(|memory| memory.has_focus(id)) {
        return None;
    }
    let cursor = egui::TextEdit::load_state(ctx, id)?
        .cursor
        .char_range()?
        .primary
        .index
        .0;
    Some(text.chars().take(cursor).filter(|c| *c == '\n').count())
}

/// Перенос строки чуть правее её начала: видно, что это продолжение.
const WRAP_INDENT: f32 = 14.0;
/// Межстрочный интервал в редакторе заметки относительно обычного.
const NOTE_LINE_SPACING: f32 = 1.5;

/// Раскладка заметки: заголовки, горизонтальные линии и висячий отступ списков.
fn note_layouter(
    ui: &egui::Ui,
    text: &str,
    wrap_width: f32,
    active_line: Option<usize>,
) -> std::sync::Arc<egui::Galley> {
    // Тот же кегль, что у остальных полей формы: масштаб колонки добавится сам.
    let font = theme::body(17.0);
    let wrap_indent = theme::scaled(WRAP_INDENT);
    // Между строками заметки просторнее, чем по умолчанию: легче читать и писать.
    let body_line_height = ui.fonts_mut(|fonts| fonts.row_height(&font)) * NOTE_LINE_SPACING;
    let color = theme::text();
    let mut galleys = Vec::new();

    for (index, line) in text.split('\n').enumerate() {
        // Строку под курсором рисуем без разметки: заголовок становится
        // крупным только когда курсор уходит на следующую строку.
        let editing = active_line == Some(index);
        if !editing && let Some((prefix, size)) = heading_prefix(line) {
            let heading_font = theme::serif(size);
            let heading_height =
                ui.fonts_mut(|fonts| fonts.row_height(&heading_font)) * NOTE_LINE_SPACING;
            let mut prefix_format =
                egui::text::TextFormat::simple(theme::body(1.0), egui::Color32::TRANSPARENT);
            prefix_format.line_height = Some(heading_height);
            let mut heading_format = egui::text::TextFormat::simple(heading_font, color);
            heading_format.line_height = Some(heading_height);
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = wrap_width;
            job.keep_trailing_whitespace = true;
            job.append(&line[..prefix], 0.0, prefix_format);
            job.append(&line[prefix..], 0.0, heading_format);
            let galley = (*ui.fonts_mut(|fonts| fonts.layout_job(job))).clone();
            galleys.push(std::sync::Arc::new(galley));
            continue;
        }

        if !editing && is_rule(line) {
            let natural = text_width(ui, line, font.clone());
            let gaps = line.chars().count().saturating_sub(1).max(1) as f32;
            let extra = ((wrap_width - natural) / gaps).max(0.0);
            let mut format = egui::text::TextFormat::simple(font.clone(), theme::bg());
            format.strikethrough = Stroke::new(1.0, theme::line());
            format.line_height = Some(body_line_height);
            format.extra_letter_spacing = extra;

            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = wrap_width;
            job.keep_trailing_whitespace = true;
            job.append(line, 0.0, format);
            let galley = (*ui.fonts_mut(|fonts| fonts.layout_job(job))).clone();
            galleys.push(std::sync::Arc::new(galley));
            continue;
        }

        let prefix = prefix_end(line);
        if prefix == 0 {
            let width = (wrap_width - wrap_indent).max(1.0);
            let mut format = egui::text::TextFormat::simple(font.clone(), color);
            format.line_height = Some(body_line_height);
            let mut job = egui::text::LayoutJob::simple_format(line.to_owned(), format);
            job.wrap.max_width = width;
            job.keep_trailing_whitespace = true;
            let mut galley = (*ui.fonts_mut(|fonts| fonts.layout_job(job))).clone();
            for placed in galley.rows.iter_mut().skip(1) {
                let Some(first) = placed
                    .row
                    .glyphs
                    .iter()
                    .position(|glyph| !glyph.chr.is_whitespace())
                else {
                    continue;
                };
                placed.pos.x = wrap_indent - placed.row.glyphs[first].pos.x;
            }
            galleys.push(std::sync::Arc::new(galley));
            continue;
        }

        // Маркер списка бледный, как в прежнем просмотре; переносы строк
        // выравниваем по тексту, а не по маркеру. Пункты списка чуть
        // просторнее обычных строк — как было в просмотре.
        let is_list = list_prefix(line).is_some();
        let line_height = Some(if is_list {
            body_line_height + 4.0
        } else {
            body_line_height
        });
        let prefix_text = &line[..prefix];
        let prefix_chars = prefix_text.chars().count();
        let marker_color = if is_list { theme::text_dim() } else { color };
        let measured = text_width(ui, prefix_text, font.clone());
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = (wrap_width - measured - wrap_indent).max(1.0);
        job.keep_trailing_whitespace = true;
        let mut marker_format = egui::text::TextFormat::simple(font.clone(), marker_color);
        marker_format.line_height = line_height;
        job.append(prefix_text, 0.0, marker_format);
        let mut text_format = egui::text::TextFormat::simple(font.clone(), color);
        text_format.line_height = line_height;
        job.append(&line[prefix..], 0.0, text_format);
        let mut galley = (*ui.fonts_mut(|fonts| fonts.layout_job(job))).clone();

        // Сдвиг берём не из измерения префикса, а из реальной позиции первого
        // символа текста: так перенос совпадает с ним с точностью до пикселя.
        let indent = galley
            .rows
            .first()
            .and_then(|row| row.glyphs.get(prefix_chars))
            .map_or(measured, |glyph| glyph.pos.x);
        for placed in galley.rows.iter_mut().skip(1) {
            let Some(first) = placed
                .row
                .glyphs
                .iter()
                .position(|glyph| !glyph.chr.is_whitespace())
            else {
                continue;
            };
            placed.pos.x = indent + wrap_indent - placed.row.glyphs[first].pos.x;
        }
        galleys.push(std::sync::Arc::new(galley));
    }

    let job = egui::text::LayoutJob::simple(text.to_owned(), font, color, wrap_width);
    std::sync::Arc::new(egui::Galley::concat(
        std::sync::Arc::new(job),
        &galleys,
        ui.ctx().pixels_per_point(),
    ))
}

/// Забирает Enter из очереди событий: его обрабатываем сами, до TextEdit.
fn take_enter(ui: &mut egui::Ui) -> Option<bool> {
    let mut shift = None;
    ui.input_mut(|input| {
        input.events.retain(|event| {
            if let egui::Event::Key {
                key: egui::Key::Enter,
                pressed: true,
                modifiers,
                ..
            } = event
                && !modifiers.command
                && !modifiers.alt
            {
                if shift.is_none() {
                    shift = Some(modifiers.shift);
                }
                false
            } else {
                true
            }
        });
    });
    shift
}

/// Enter в заметке: новый пункт списка, мягкий перенос или пустая строка
/// после заголовка. Всё делаем до TextEdit, чтобы не было мигания курсора.
fn handle_enter(ui: &mut egui::Ui, id: egui::Id, text: &mut String) {
    if !ui.memory(|memory| memory.has_focus(id)) {
        return;
    }
    let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) else {
        return;
    };
    let Some(range) = state.cursor.char_range() else {
        return;
    };
    if range.primary.index != range.secondary.index {
        return;
    }
    let Some(shift) = take_enter(ui) else {
        return;
    };

    let chars: Vec<char> = text.chars().collect();
    let cursor = range.primary.index.0.min(chars.len());
    let at_line_end = chars[cursor..]
        .iter()
        .position(|&c| c == '\n')
        .is_none_or(|offset| offset == 0);

    let mut new_chars = chars;
    new_chars.insert(cursor, '\n');
    *text = new_chars.into_iter().collect();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(cursor + 1),
        )));
    state.store(ui.ctx(), id);

    if shift {
        // Мягкий перенос с отступом до текста пункта.
        soft_line_indent(ui, id, text);
    } else {
        if continue_list(text, ui.ctx(), id) {
            shift_numbers_after(text, ui.ctx(), id);
        }
        if at_line_end {
            gap_after_heading(text, ui.ctx(), id);
        }
    }
}

/// После заголовка оставляем пустую строку — если следующая строка не заголовок.
fn gap_after_heading(text: &mut String, ctx: &egui::Context, id: egui::Id) {
    let Some(mut state) = egui::TextEdit::load_state(ctx, id) else {
        return;
    };
    let Some(range) = state.cursor.char_range() else {
        return;
    };
    let cursor = range.primary.index.0;
    let chars: Vec<char> = text.chars().collect();
    if cursor == 0 || chars.get(cursor - 1) != Some(&'\n') {
        return;
    }

    let prev_end = cursor - 1;
    let prev_start = chars[..prev_end]
        .iter()
        .rposition(|&c| c == '\n')
        .map_or(0, |i| i + 1);
    let prev: String = chars[prev_start..prev_end].iter().collect();
    if heading_prefix(&prev).is_none() {
        return;
    }

    let line_end = chars[cursor..]
        .iter()
        .position(|&c| c == '\n')
        .map_or(chars.len(), |i| cursor + i);
    let line: String = chars[cursor..line_end].iter().collect();
    // Подряд идущие заголовки стоят без пустой строки.
    if heading_prefix(&line).is_some() {
        return;
    }
    // Пустая строка уже есть — курсор просто стоит в ней.
    if line.trim().is_empty() && line_end < chars.len() {
        return;
    }

    let mut new_chars = chars;
    new_chars.insert(cursor, '\n');
    *text = new_chars.into_iter().collect();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(cursor + 1),
        )));
    state.store(ctx, id);
}

/// Shift+Enter: перенос с отступом до текста списка.
fn soft_line_indent(ui: &egui::Ui, id: egui::Id, text: &mut String) {
    let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) else {
        return;
    };
    let Some(range) = state.cursor.char_range() else {
        return;
    };
    let cursor = range.primary.index.0;
    let chars: Vec<char> = text.chars().collect();
    if cursor == 0 || chars.get(cursor - 1) != Some(&'\n') {
        return;
    }

    let prev_end = cursor - 1;
    let prev_start = chars[..prev_end]
        .iter()
        .rposition(|&c| c == '\n')
        .map_or(0, |i| i + 1);
    let prev: String = chars[prev_start..prev_end].iter().collect();
    let prefix = prefix_end(&prev);
    if prefix == 0 {
        return;
    }

    let font = theme::body(17.0);
    let prefix_width = text_width(ui, &prev[..prefix], font.clone());
    let space_width = text_width(ui, " ", font);
    if space_width <= 0.0 {
        return;
    }
    let spaces = (prefix_width / space_width).round() as usize;
    if spaces == 0 {
        return;
    }

    let mut new_chars = chars;
    new_chars.splice(cursor..cursor, std::iter::repeat_n(' ', spaces));
    *text = new_chars.into_iter().collect();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(cursor + spaces),
        )));
    state.store(ui.ctx(), id);
}

/// Закрывающий символ для открывающей скобки или кавычки.
fn pair_for(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '"' => Some('"'),
        '«' => Some('»'),
        _ => None,
    }
}

/// Пара для оборачивания выделения: годится и закрывающая скобка.
fn wrap_pair(ch: char) -> Option<(char, char)> {
    match ch {
        '(' | ')' => Some(('(', ')')),
        '[' | ']' => Some(('[', ']')),
        '{' | '}' => Some(('{', '}')),
        '"' => Some(('"', '"')),
        '«' | '»' => Some(('«', '»')),
        _ => None,
    }
}

/// Кавычка сразу после слова — закрывающая, вторую не ставим.
fn closing_quote(chars: &[char], cursor: usize) -> bool {
    cursor
        .checked_sub(1)
        .and_then(|index| chars.get(index))
        .is_some_and(|prev| prev.is_alphanumeric())
}

/// До вставки текста в поле дописывает парную скобку или кавычку.
/// События забираем у поля заранее: иначе при быстрой печати пара
/// вставляется в конец текста, а не под курсор.
fn auto_close(ui: &mut egui::Ui, id: egui::Id, text: &mut String) {
    if !ui.memory(|memory| memory.has_focus(id)) {
        return;
    }
    let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) else {
        return;
    };
    let Some(range) = state.cursor.char_range() else {
        return;
    };
    // Поле могло получить другой текст с тем же id: курсор из прошлого
    // состояния бывает дальше конца строки.
    let len = text.chars().count();
    let primary = range.primary.index.0.min(len);
    let secondary = range.secondary.index.0.min(len);
    if primary != secondary {
        let start = primary.min(secondary);
        let end = primary.max(secondary);

        let events = ui.input_mut(|input| std::mem::take(&mut input.events));
        let mut kept = Vec::new();
        let mut wrapped = None;
        for event in events {
            if wrapped.is_none()
                && let egui::Event::Text(value) = &event
                && value.chars().count() == 1
                && let Some(pair) = value.chars().next().and_then(wrap_pair)
            {
                wrapped = Some(pair);
            } else {
                kept.push(event);
            }
        }
        ui.input_mut(|input| input.events = kept);

        let Some((open, close)) = wrapped else {
            return;
        };
        let chars: Vec<char> = text.chars().collect();
        let mut new_chars = Vec::with_capacity(chars.len() + 3);
        new_chars.extend_from_slice(&chars[..start]);
        new_chars.push(open);
        new_chars.extend_from_slice(&chars[start..end]);
        new_chars.push(close);
        // После закрывающей — пробел, чтобы курсор встал за словом с отступом.
        // Внутри слова и перед уже стоящим пробелом второй не добавляем.
        let next = chars.get(end).copied();
        let added_space = next.is_none_or(|ch| !ch.is_alphanumeric() && ch != ' ');
        if added_space {
            new_chars.push(' ');
        }
        new_chars.extend_from_slice(&chars[end..]);
        *text = new_chars.into_iter().collect();
        let cursor = if next.is_some_and(|ch| ch.is_alphanumeric()) {
            end + 2
        } else {
            end + 3
        };
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(cursor),
            )));
        state.store(ui.ctx(), id);
        return;
    }

    let cursor = primary;
    let mut chars: Vec<char> = text.chars().collect();

    // Backspace внутри пустой пары стирает обе скобки: `("")` → `""`.
    if cursor > 0
        && let Some(close) = pair_for(chars[cursor - 1])
        && chars.get(cursor) == Some(&close)
    {
        let pressed = ui.input_mut(|input| {
            let before = input.events.len();
            input.events.retain(|event| {
                !matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::Backspace,
                        pressed: true,
                        ..
                    }
                )
            });
            before != input.events.len()
        });
        if pressed {
            chars.remove(cursor);
            chars.remove(cursor - 1);
            *text = chars.into_iter().collect();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(cursor - 1),
                )));
            state.store(ui.ctx(), id);
            return;
        }
    }

    let events = ui.input_mut(|input| std::mem::take(&mut input.events));
    let mut kept = Vec::new();
    let mut cursor = cursor;
    let mut changed = false;

    for event in events {
        let egui::Event::Text(value) = &event else {
            kept.push(event);
            continue;
        };
        let mut symbols = value.chars();
        let Some(ch) = symbols.next() else {
            kept.push(event);
            continue;
        };
        if symbols.next().is_some() {
            // Вставка нескольких символов — не наше дело.
            kept.push(event);
            continue;
        }

        if matches!(ch, ')' | ']' | '}' | '"' | '»') && chars.get(cursor) == Some(&ch) {
            // Пользователь сам набрал закрывающую — перешагиваем авто-пару.
            cursor += 1;
            changed = true;
        } else if let Some(close) = pair_for(ch) {
            if ch == '"' && closing_quote(&chars, cursor) {
                kept.push(event);
            } else {
                chars.insert(cursor, ch);
                chars.insert(cursor + 1, close);
                cursor += 1;
                changed = true;
            }
        } else {
            kept.push(event);
        }
    }
    ui.input_mut(|input| input.events = kept);

    if !changed {
        return;
    }

    *text = chars.into_iter().collect();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(cursor),
        )));
    state.store(ui.ctx(), id);
}

/// Ширина колонки контента: как страница, а не форма на весь экран.
const COLUMN: f32 = 930.0;
/// Стартовый масштаб интерфейса в долях от обычного (125% − 15% = 106.25%).
const BASE_SCALE: f32 = 1.25 * 0.85;
/// Высота своей шапки окна на Linux (на Windows заголовок рисует система).
#[cfg(not(windows))]
const TITLE_BAR_HEIGHT: f32 = 36.0;
/// Ширина левой навигации: по самой длинной подписи, без запаса справа.
const NAV_W: f32 = 64.0;
/// Высота пункта навигации: крупный значок сверху, подпись снизу.
const NAV_ITEM_H: f32 = 62.0;
/// Просвет между пунктами: подписи не должны слипаться.
const NAV_GAP: f32 = 26.0;
/// Поля окна: слева меньше, чтобы значки стояли ближе к краю.
const WINDOW_MARGIN: egui::Margin = egui::Margin {
    left: 20,
    right: 32,
    top: 32,
    bottom: 32,
};
/// Заметка — квадрат: сторона и внутренние отступы.
const NOTE_W: f32 = 220.0 * theme::CONTENT_SCALE;
const NOTE_H: f32 = 220.0 * theme::CONTENT_SCALE;
/// Ширина колонки подписей — по ней выровнены все строки формы.
const LABEL_W: f32 = 110.0 * theme::CONTENT_SCALE;
/// Строка формы: подпись фиксированной ширины, поле занимает остаток колонки.
fn field_row(ui: &mut egui::Ui, caption: &str, field: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(LABEL_W, theme::scaled(30.0)),
            egui::Sense::hover(),
        );
        ui.painter().text(
            rect.left_center(),
            Align2::LEFT_CENTER,
            caption,
            theme::body(16.0),
            theme::text_dim(),
        );
        field(ui);
    });
}

/// Та же строка, но подпись у верхней кромки — для высоких полей.
fn field_row_top(ui: &mut egui::Ui, caption: &str, field: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(LABEL_W, theme::scaled(30.0)),
            egui::Sense::hover(),
        );
        ui.painter().text(
            rect.left_center(),
            Align2::LEFT_CENTER,
            caption,
            theme::body(16.0),
            theme::text_dim(),
        );
        field(ui);
    });
}

/// Шкала 1–10: десять делений, выбранное залито акцентом.
fn mood_ruler(ui: &mut egui::Ui, mood: &mut u8) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for value in 1..=10u8 {
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2(theme::scaled(26.0), theme::scaled(30.0)),
                egui::Sense::click(),
            );

            let selected = *mood == value;
            if selected {
                ui.painter()
                    .rect_filled(rect.shrink(theme::scaled(1.0)), 4.0, theme::accent());
            } else if response.hovered() {
                ui.painter()
                    .rect_filled(rect.shrink(theme::scaled(1.0)), 4.0, theme::surface());
            }

            let color = if selected {
                theme::bg()
            } else if response.hovered() {
                theme::text()
            } else {
                theme::text_dim()
            };
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                value.to_string(),
                theme::body(15.0),
                color,
            );

            if response.clicked() {
                *mood = value;
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        }
    });
}

/// Красит заголовок окна в цвет фона приложения: DWM — единственный способ
/// задать цвет неклиентской области в Windows 11.
#[cfg(windows)]
fn tint_title_bar(frame: &eframe::Frame) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute,
    };

    let Ok(handle) = frame.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(window) = handle.as_raw() else {
        return;
    };

    // COLORREF — 0x00BBGGRR.
    let caption: u32 = 0x001A_1617; // BG   #17161A
    let text: u32 = 0x00DD_E7ED; // TEXT #EDE7DD

    let hwnd = window.hwnd.get() as *mut core::ffi::c_void;
    #[expect(unsafe_code)]
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR as u32,
            &raw const caption as *const core::ffi::c_void,
            size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR as u32,
            &raw const text as *const core::ffi::c_void,
            size_of::<u32>() as u32,
        );
    }
}

#[cfg(not(windows))]
fn tint_title_bar(_frame: &eframe::Frame) {}

/// Своя шапка окна на Linux: системный заголовок GNOME красится только темой
/// системы, поэтому окно идёт без декораций, а полосу с названием и кнопками
/// рисуем в цвет фона активной темы.
#[cfg(not(windows))]
fn title_bar(ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let width = ui.available_width();
    let (rect, bar) = ui.allocate_exact_size(
        egui::vec2(width, TITLE_BAR_HEIGHT),
        egui::Sense::click_and_drag(),
    );
    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));

    if bar.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if bar.double_clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::bg());
    painter.text(
        rect.left_center() + egui::vec2(16.0, 0.0),
        egui::Align2::LEFT_CENTER,
        "OPORA",
        theme::serif(15.0),
        theme::text_dim(),
    );
    painter.rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.bottom() - 1.0),
            rect.right_bottom(),
        ),
        0.0,
        theme::line(),
    );

    const BUTTON: f32 = 44.0;
    let button_rect = |index: f32| {
        let right = rect.right() - (2.0 - index) * BUTTON;
        egui::Rect::from_min_max(
            egui::pos2(right - BUTTON, rect.top()),
            egui::pos2(right, rect.bottom() - 1.0),
        )
    };
    let minimize = ui.interact(
        button_rect(0.0),
        ui.scope_id().with("title-minimize"),
        egui::Sense::click(),
    );
    let maximize = ui.interact(
        button_rect(1.0),
        ui.scope_id().with("title-maximize"),
        egui::Sense::click(),
    );
    let close = ui.interact(
        button_rect(2.0),
        ui.scope_id().with("title-close"),
        egui::Sense::click(),
    );

    if minimize.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }
    if maximize.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
    if close.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    for (response, fill) in [
        (&minimize, theme::surface_hover()),
        (&maximize, theme::surface_hover()),
        (&close, theme::error()),
    ] {
        if response.hovered() {
            painter.rect_filled(response.rect, 0.0, fill);
        }
    }

    let icon_color = |response: &egui::Response, on_close: bool| {
        if response.hovered() && on_close {
            egui::Color32::WHITE
        } else if response.hovered() {
            theme::text()
        } else {
            theme::text_dim()
        }
    };

    // Свернуть: горизонтальная черта.
    let center = minimize.rect.center();
    painter.line_segment(
        [
            center + egui::vec2(-5.0, 0.0),
            center + egui::vec2(5.0, 0.0),
        ],
        Stroke::new(1.5, icon_color(&minimize, false)),
    );

    // Развернуть: квадрат; вернуть из развёрнутого — два наложенных квадрата.
    let center = maximize.rect.center();
    let stroke = Stroke::new(1.5, icon_color(&maximize, false));
    if maximized {
        let back =
            egui::Rect::from_center_size(center + egui::vec2(1.0, -1.0), egui::vec2(8.0, 8.0));
        let front =
            egui::Rect::from_center_size(center + egui::vec2(-1.0, 1.0), egui::vec2(8.0, 8.0));
        painter.rect_stroke(back, 0.0, stroke, egui::StrokeKind::Middle);
        let fill = if maximize.hovered() {
            theme::surface_hover()
        } else {
            theme::bg()
        };
        painter.rect_filled(front, 0.0, fill);
        painter.rect_stroke(front, 0.0, stroke, egui::StrokeKind::Middle);
    } else {
        let square = egui::Rect::from_center_size(center, egui::vec2(10.0, 10.0));
        painter.rect_stroke(square, 0.0, stroke, egui::StrokeKind::Middle);
    }

    // Закрыть: крестик.
    let center = close.rect.center();
    let stroke = Stroke::new(1.5, icon_color(&close, true));
    painter.line_segment(
        [
            center + egui::vec2(-4.5, -4.5),
            center + egui::vec2(4.5, 4.5),
        ],
        stroke,
    );
    painter.line_segment(
        [
            center + egui::vec2(-4.5, 4.5),
            center + egui::vec2(4.5, -4.5),
        ],
        stroke,
    );
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // Окно появляется только после первого кадра, а «развернуть» скрытое окно
        // под Windows ненадёжно: с with_maximized на этой машине окно уезжает
        // за экран. Поэтому разворачиваем на втором кадре, когда оно уже видно.
        self.frames += 1;
        if self.frames == 1 {
            tint_title_bar(frame);
        }
        if self.zoom_base.is_none()
            && let Some(native) = ui.ctx().native_pixels_per_point()
        {
            let base = BASE_SCALE / native;
            self.zoom_base = Some(base);
            ui.ctx().set_zoom_factor(base);
        }
        if self.frames == 2 && !ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false)) {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        }

        self.handle_tab_shortcuts(ui.ctx());
        self.show_toast(ui.ctx());

        // Заливаем фоном всё окно: между шапкой и содержимым остаётся
        // вертикальный item_spacing, и без этого он просвечивал бы цветом окна.
        ui.painter().rect_filled(ui.max_rect(), 0.0, theme::bg());

        #[cfg(not(windows))]
        title_bar(ui);

        let mut divider_x = None;
        egui::Frame::NONE
            .fill(theme::bg())
            .inner_margin(WINDOW_MARGIN)
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    self.nav(ui);
                    // Линия ближе к навигации, но не задевает подписи.
                    ui.add_space(6.0);
                    divider_x = Some(ui.separator().rect.center().x);
                    ui.add_space(10.0);

                    // Заметка и «Помощник» занимают весь остаток экрана без
                    // внешней прокрутки: у заметки своя прокрутка текста, у
                    // помощника терминал не должен уезжать вверх-вниз.
                    let note_open = self.section == Section::Notes && self.note_draft.is_some();
                    if note_open || self.section == Section::Assistant {
                        theme::with_content_scale(|| {
                            ui.scope(|ui| {
                                theme::scale_content_style(ui.style_mut(), theme::CONTENT_SCALE);
                                // Та же колонка, что и у страниц разделов: та же
                                // ширина и то же центрирование.
                                let column = ui.available_width().min(COLUMN);
                                let offset = ((ui.available_width() - column) / 2.0).max(0.0);
                                ui.horizontal_top(|ui| {
                                    ui.add_space(offset);
                                    ui.vertical(|ui| {
                                        ui.set_width(column);
                                        if note_open {
                                            self.note_editor(ui);
                                        } else {
                                            self.page(ui);
                                        }
                                    });
                                });
                            });
                        });
                        return;
                    }

                    // Всё в рабочей колонке крупнее на CONTENT_SCALE; навигация,
                    // шапка окна и тосты остаются в обычном масштабе.
                    theme::with_content_scale(|| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .show(ui, |ui| {
                                ui.scope(|ui| {
                                    theme::scale_content_style(
                                        ui.style_mut(),
                                        theme::CONTENT_SCALE,
                                    );
                                    // Колонка не шире COLUMN и никогда не шире остатка окна:
                                    // на узком окне она сжимается, а не уезжает за край.
                                    let column = ui.available_width().min(COLUMN);
                                    let offset = ((ui.available_width() - column) / 2.0).max(0.0);

                                    ui.horizontal_top(|ui| {
                                        ui.add_space(offset);
                                        ui.vertical(|ui| {
                                            ui.set_width(column);
                                            self.page(ui);
                                        });
                                    });
                                });
                            });
                    });
                });
            });

        // Штатный separator живёт внутри полей кадра и не доходит до краёв окна,
        // поэтому по его оси проводим линию от шапки до самого низа.
        if let Some(x) = divider_x {
            #[cfg(not(windows))]
            let top = ui.max_rect().top() + TITLE_BAR_HEIGHT;
            #[cfg(windows)]
            let top = ui.max_rect().top();
            let stroke = ui.style().visuals.widgets.noninteractive.bg_stroke;
            ui.painter().vline(x, top..=ui.max_rect().bottom(), stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app(path: &std::path::Path) -> App {
        App {
            conn: db::open(path).unwrap(),
            section: Section::Sleep,
            items: Vec::new(),
            date: entry::today(),
            sleep_text: String::new(),
            mood: 5,
            note: String::new(),
            dream_unknown: false,
            sleep_form: false,
            sleep_edit_date: None,
            programming_text: String::new(),
            note_draft: None,
            task_draft: None,
            status: None,
            error: None,
            toast: None,
            entries: Vec::new(),
            pending_delete: None,
            focus_new: false,
            frames: 0,
            zoom_base: None,
            chat: chat::AssistantChat::default(),
            assistant_help: false,
        }
    }

    #[test]
    fn save_writes_day_to_db() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opora.db");
        let mut app = test_app(&path);

        app.mood = 7;
        app.sleep_text = "8,5".to_string();
        app.note = "тест формы".to_string();
        app.save();

        assert!(app.error.is_none(), "ошибка: {:?}", app.error);

        let check = db::open(&path).unwrap();
        let saved = db::load(&check, app.date).unwrap().unwrap();
        assert_eq!(saved.mood, 7);
        assert_eq!(saved.sleep_hours, Some(8.5));
        assert_eq!(saved.note, "тест формы");
    }

    #[test]
    fn saved_note_appears_in_history() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(&dir.path().join("opora.db"));

        app.note = "запись дня".to_string();
        app.save();

        assert!(app.error.is_none(), "ошибка: {:?}", app.error);
        assert_eq!(app.entries.len(), 1);
        assert_eq!(app.entries[0].date, app.date);
        assert_eq!(app.entries[0].note, "запись дня");
    }

    #[test]
    fn delete_clears_day_and_list() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(&dir.path().join("opora.db"));

        app.mood = 8;
        app.note = "удалить меня".to_string();
        app.save();
        assert_eq!(app.entries.len(), 1);

        let day = app.date;
        app.delete_day(day);

        assert!(app.error.is_none(), "ошибка: {:?}", app.error);
        assert!(app.entries.is_empty(), "список должен опустеть");
        assert_eq!(app.mood, 5, "форма возвращается к пустому дню");
        assert!(app.status.is_some());
    }

    #[test]
    fn bad_sleep_text_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(&dir.path().join("opora.db"));

        app.sleep_text = "много".to_string();
        app.save();

        assert!(app.status.is_none());
        assert!(app.error.is_some());
    }

    #[test]
    fn dream_unknown_saves_empty_note_and_survives_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opora.db");
        let mut app = test_app(&path);

        app.dream_unknown = true;
        app.note = "это не должно сохраниться".to_string();
        app.save();
        assert!(app.error.is_none(), "ошибка: {:?}", app.error);

        let check = db::open(&path).unwrap();
        let saved = db::load(&check, app.date).unwrap().unwrap();
        assert_eq!(saved.note, "");

        app.note.clear();
        app.load_day();
        assert!(app.dream_unknown, "пустая заметка снова скрывает поле");
    }

    #[test]
    fn note_is_created_only_after_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opora.db");
        let mut app = test_app(&path);

        app.note_draft = Some(NoteDraft {
            title: " идея ".to_string(),
            text: "текст заметки".to_string(),
            editing: None,
        });
        app.finish_note();

        assert!(app.note_draft.is_none());
        assert_eq!(app.items.len(), 1);
        assert!(app.items[0].section == Section::Notes);
        assert_eq!(app.items[0].title, "идея");
        assert_eq!(app.items[0].text, "текст заметки");

        let check = db::open(&path).unwrap();
        let rows = db::items(&check).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].section, "notes");
        assert_eq!(rows[0].title, "идея");
        assert_eq!(rows[0].text, "текст заметки");
    }

    #[test]
    fn empty_note_is_not_created() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(&dir.path().join("opora.db"));

        app.note_draft = Some(NoteDraft::default());
        app.finish_note();

        assert!(app.items.is_empty());
    }

    #[test]
    fn existing_note_is_updated_on_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opora.db");
        let mut app = test_app(&path);

        app.note_draft = Some(NoteDraft {
            title: "старое".to_string(),
            text: "старый текст".to_string(),
            editing: None,
        });
        app.finish_note();
        app.open_note(0);
        let draft = app.note_draft.as_mut().unwrap();
        draft.title = "новое".to_string();
        draft.text = "новый текст".to_string();
        app.finish_note();

        assert_eq!(app.items.len(), 1);
        assert_eq!(app.items[0].title, "новое");
        assert_eq!(app.items[0].text, "новый текст");

        let check = db::open(&path).unwrap();
        let rows = db::items(&check).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "новое");
        assert_eq!(rows[0].text, "новый текст");
    }

    #[test]
    fn task_is_created_on_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opora.db");
        let mut app = test_app(&path);

        app.task_draft = Some(TaskDraft {
            section: Section::Tasks,
            text: " купить хлеб ".to_string(),
        });
        app.commit_task();

        assert!(app.task_draft.is_none());
        assert_eq!(app.items.len(), 1);
        assert!(app.items[0].section == Section::Tasks);
        assert_eq!(app.items[0].text, "купить хлеб");

        let check = db::open(&path).unwrap();
        let rows = db::items(&check).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].section, "tasks");
        assert_eq!(rows[0].text, "купить хлеб");
        assert!(!rows[0].done);
    }

    fn run_continue(text: &mut String, cursor: usize) {
        let ctx = egui::Context::default();
        let id = egui::Id::unique("continue-list-test");
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(cursor),
            )));
        egui::TextEdit::store_state(&ctx, id, state);
        continue_list(text, &ctx, id);
    }

    #[test]
    fn numbered_list_continues_on_enter() {
        let mut text = "1. первое\n".to_string();
        let end = text.chars().count();
        run_continue(&mut text, end);
        assert_eq!(text, "1. первое\n2. ");

        let mut text = "  3. пункт\n".to_string();
        let end = text.chars().count();
        run_continue(&mut text, end);
        assert_eq!(text, "  3. пункт\n  4. ");
    }

    #[test]
    fn dash_list_continues_on_enter() {
        let mut text = "- пункт\n".to_string();
        let end = text.chars().count();
        run_continue(&mut text, end);
        assert_eq!(text, "- пункт\n- ");
    }

    #[test]
    fn plain_line_is_not_a_list() {
        let mut text = "обычная строка\n".to_string();
        let end = text.chars().count();
        run_continue(&mut text, end);
        assert_eq!(text, "обычная строка\n");

        let mut text = "1) не тот маркер\n".to_string();
        let end = text.chars().count();
        run_continue(&mut text, end);
        assert_eq!(text, "1) не тот маркер\n");
    }

    #[test]
    fn second_enter_removes_empty_list_item() {
        let mut text = "1. первое\n2. \n".to_string();
        let end = text.chars().count();
        run_continue(&mut text, end);
        assert_eq!(text, "1. первое\n");

        let mut text = "- \n".to_string();
        let end = text.chars().count();
        run_continue(&mut text, end);
        assert_eq!(text, "");
    }

    #[test]
    fn list_prefix_parses_markers() {
        let prefix = list_prefix("  10. пункт").unwrap();
        assert_eq!(prefix.indent, "  ");
        assert_eq!(prefix.content_start, 6);
        assert!(matches!(
            prefix.marker,
            ListMarker::Number { value: 10, .. }
        ));
        assert!(!prefix.content_empty);

        let prefix = list_prefix("- пункт").unwrap();
        assert_eq!(prefix.content_start, 2);
        assert!(matches!(prefix.marker, ListMarker::Dash));

        assert!(list_prefix("-пункт").is_none());
        assert!(list_prefix("---").is_none());
        assert!(list_prefix("1) пункт").is_none());
    }

    #[test]
    fn list_wraps_indent_continuation() {
        let mut galley = None;
        egui::__run_test_ui(|ui| {
            galley = Some(note_layouter(
                ui,
                "1. Очень длинный пункт списка, который должен переноситься на следующую строку и выравниваться по тексту, а не под цифрой.",
                300.0,
                None,
            ));
        });
        let galley = galley.unwrap();
        assert!(galley.rows.len() >= 2, "строка должна перенестись");
        let text_x = galley.rows[0].glyphs[3].pos.x;
        let row = &galley.rows[1];
        let first = row
            .glyphs
            .iter()
            .find(|glyph| !glyph.chr.is_whitespace())
            .unwrap();
        let wrapped_x = row.pos.x + first.pos.x;
        assert!(text_x > 5.0, "маркер должен занимать место: {text_x}");
        assert!(
            (wrapped_x - (text_x + WRAP_INDENT)).abs() < 1.0,
            "перенос {wrapped_x} должен быть правее текста {text_x}"
        );
    }

    #[test]
    fn plain_wrap_is_indented() {
        let mut galley = None;
        egui::__run_test_ui(|ui| {
            galley = Some(note_layouter(
                ui,
                "Очень длинная обычная строка без списка, которая точно должна перенестись на следующую строку и продолжиться с небольшим отступом.",
                260.0,
                None,
            ));
        });
        let galley = galley.unwrap();
        assert!(galley.rows.len() >= 2, "строка должна перенестись");
        let row = &galley.rows[1];
        let first = row
            .glyphs
            .iter()
            .find(|glyph| !glyph.chr.is_whitespace())
            .unwrap();
        let x = row.pos.x + first.pos.x;
        assert!(
            (x - WRAP_INDENT).abs() < 1.0,
            "перенос должен начинаться с отступа {WRAP_INDENT}, а не {x}"
        );
    }

    #[test]
    fn heading_is_plain_on_the_cursor_line() {
        let mut heights = (0.0, 0.0);
        egui::__run_test_ui(|ui| {
            let heading = note_layouter(ui, "# Заголовок", 300.0, None);
            let editing = note_layouter(ui, "# Заголовок", 300.0, Some(0));
            heights = (heading.rows[0].size.y, editing.rows[0].size.y);
        });
        assert!(
            heights.0 > heights.1 + 3.0,
            "заголовок {} должен быть крупнее строки под курсором {}",
            heights.0,
            heights.1
        );
    }

    #[test]
    fn selection_is_wrapped_in_pairs() {
        fn wrap(initial: &str, start: usize, end: usize, typed: &str) -> String {
            let ctx = egui::Context::default();
            ctx.set_fonts(egui::FontDefinitions::empty());
            let mut text = initial.to_owned();
            let body_id = egui::Id::unique("wrap-selection");
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let response = ui.add(egui::TextEdit::singleline(&mut text).id(body_id));
                response.request_focus();
            });
            output.drop_without_applying_deltas();
            let mut state = egui::TextEdit::load_state(&ctx, body_id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(start),
                    egui::text::CCursor::new(end),
                )));
            state.store(&ctx, body_id);

            let input = egui::RawInput {
                events: vec![egui::Event::Text(typed.to_owned())],
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                auto_close(ui, body_id, &mut text);
                ui.add(egui::TextEdit::singleline(&mut text).id(body_id));
            });
            output.drop_without_applying_deltas();
            text
        }

        assert_eq!(wrap("текст", 0, 5, "("), "(текст) ");
        assert_eq!(wrap("текст", 1, 4, ")"), "т(екс)т");
        assert_eq!(wrap("текст", 0, 5, "\""), "\"текст\" ");
        assert_eq!(wrap("текст дальше", 0, 5, "("), "(текст) дальше");
    }

    #[test]
    fn brackets_and_quotes_close_automatically() {
        fn typed(events: &[&str]) -> String {
            let ctx = egui::Context::default();
            ctx.set_fonts(egui::FontDefinitions::empty());
            let mut text = String::new();
            let body_id = egui::Id::unique("body");
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let response = ui.add(egui::TextEdit::singleline(&mut text).id(body_id));
                response.request_focus();
            });
            output.drop_without_applying_deltas();
            let mut state = egui::TextEdit::load_state(&ctx, body_id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(0),
                )));
            state.store(&ctx, body_id);

            for event in events {
                let input = egui::RawInput {
                    events: vec![egui::Event::Text((*event).to_owned())],
                    ..Default::default()
                };
                let output = ctx.run_ui(input, |ui| {
                    auto_close(ui, body_id, &mut text);
                    ui.add(egui::TextEdit::singleline(&mut text).id(body_id));
                });
                output.drop_without_applying_deltas();
            }
            text
        }

        assert_eq!(typed(&["("]), "()");
        assert_eq!(typed(&["(", "т", "е", "с", "т", ")"]), "(тест)");
        assert_eq!(typed(&["\""]), "\"\"");
        assert_eq!(typed(&["\"", "т", "е", "с", "т", "\""]), "\"тест\"");
        assert_eq!(typed(&["["]), "[]");
        assert_eq!(typed(&["{"]), "{}");
        assert_eq!(typed(&["«"]), "«»");
    }

    /// Набирает один символ в поле с курсором в конце текста.
    fn type_at_end(initial: &str, typed: &str) -> String {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        let mut text = initial.to_owned();
        let id = egui::Id::unique("type-at-end");
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let response = ui.add(egui::TextEdit::singleline(&mut text).id(id));
            response.request_focus();
        });
        output.drop_without_applying_deltas();
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        let end = text.chars().count();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(end),
            )));
        state.store(&ctx, id);

        let input = egui::RawInput {
            events: vec![egui::Event::Text(typed.to_owned())],
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            auto_close(ui, id, &mut text);
            ui.add(egui::TextEdit::singleline(&mut text).id(id));
        });
        output.drop_without_applying_deltas();
        text
    }

    #[test]
    fn quote_after_word_is_not_doubled() {
        assert_eq!(type_at_end("слово", "\""), "слово\"");
        assert_eq!(type_at_end("", "\""), "\"\"");
        assert_eq!(type_at_end("слово ", "\""), "слово \"\"");
    }

    #[test]
    fn stale_cursor_does_not_panic() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        let mut text = String::new();
        let id = egui::Id::unique("stale-cursor");
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let response = ui.add(egui::TextEdit::singleline(&mut text).id(id));
            response.request_focus();
        });
        output.drop_without_applying_deltas();
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(10),
            )));
        state.store(&ctx, id);

        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            auto_close(ui, id, &mut text);
            ui.add(egui::TextEdit::singleline(&mut text).id(id));
        });
        output.drop_without_applying_deltas();
        assert_eq!(text, "");
    }

    #[test]
    fn backspace_removes_an_empty_pair() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        let mut text = "\"\"".to_owned();
        let id = egui::Id::unique("backspace-pair");
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let response = ui.add(egui::TextEdit::singleline(&mut text).id(id));
            response.request_focus();
        });
        output.drop_without_applying_deltas();
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(1),
            )));
        state.store(&ctx, id);

        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            auto_close(ui, id, &mut text);
            ui.add(egui::TextEdit::singleline(&mut text).id(id));
        });
        output.drop_without_applying_deltas();
        assert_eq!(text, "");
    }

    fn run_enter(initial: &str, cursor: usize) -> (String, usize) {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        let mut text = initial.to_owned();
        let id = egui::Id::unique("enter-test");
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let response = ui.add(egui::TextEdit::multiline(&mut text).id(id));
            response.request_focus();
        });
        output.drop_without_applying_deltas();
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(cursor),
            )));
        state.store(&ctx, id);

        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            handle_enter(ui, id, &mut text);
            ui.add(egui::TextEdit::multiline(&mut text).id(id));
        });
        output.drop_without_applying_deltas();
        let state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        let cursor = state
            .cursor
            .char_range()
            .map_or(0, |range| range.primary.index.0);
        (text, cursor)
    }

    #[test]
    fn heading_gets_a_blank_line_after_enter() {
        let (text, cursor) = run_enter("# Заголовок", "# Заголовок".chars().count());
        assert_eq!(text, "# Заголовок\n\n");
        assert_eq!(cursor, text.chars().count());
    }

    #[test]
    fn next_heading_gets_no_extra_blank_line() {
        let (text, _) = run_enter("# А\n## Б", "# А".chars().count());
        assert_eq!(text, "# А\n\n## Б");
    }

    #[test]
    fn list_item_gets_no_blank_line() {
        let (text, cursor) = run_enter("1. пункт", "1. пункт".chars().count());
        assert_eq!(text, "1. пункт\n2. ");
        assert_eq!(cursor, text.chars().count());
    }

    #[test]
    fn new_item_renumbers_the_following_items() {
        let text = "1. а\n2. б\n3. в\n4. г";
        let cursor = "1. а\n2. б\n3. в".chars().count();
        let (text, _) = run_enter(text, cursor);
        assert_eq!(text, "1. а\n2. б\n3. в\n4. \n5. г");
    }

    #[test]
    fn nested_item_does_not_break_renumbering() {
        let text = "1. а\n2. б\n   - под\n3. в";
        let cursor = "1. а\n2. б".chars().count();
        let (text, _) = run_enter(text, cursor);
        assert_eq!(text, "1. а\n2. б\n3. \n   - под\n4. в");
    }

    #[test]
    fn last_item_just_adds_the_next_number() {
        let (text, _) = run_enter("1. а\n2. б", "1. а\n2. б".chars().count());
        assert_eq!(text, "1. а\n2. б\n3. ");
    }

    #[test]
    fn sleep_entry_can_be_edited_by_date() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opora.db");
        let mut app = test_app(&path);
        let past = app.date.checked_sub_days(chrono::Days::new(3)).unwrap();
        let entry = Entry::new(past, Some(6.0), 4, "старый сон").unwrap();
        db::save(&app.conn, &entry).unwrap();

        app.open_sleep(past);
        assert_eq!(app.form_date(), past);
        assert_eq!(app.sleep_text, "6");
        assert_eq!(app.note, "старый сон");

        app.note = "новый текст".to_owned();
        app.submit_sleep();
        assert!(!app.sleep_form);
        assert_eq!(app.form_date(), app.date);

        let updated = db::load(&app.conn, past).unwrap().unwrap();
        assert_eq!(updated.sleep_hours, Some(6.0));
        assert_eq!(updated.mood, 4);
        assert_eq!(updated.note, "новый текст");
    }

    #[test]
    fn sleep_needs_hours_before_saving() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opora.db");
        let mut app = test_app(&path);
        app.section = Section::Sleep;
        app.sleep_form = true;
        app.note = "поле и река".to_owned();

        app.submit_sleep();
        assert!(app.error.is_some(), "без часов сохранять нельзя");
        assert!(app.sleep_form);

        app.error = None;
        app.sleep_text = "7,5".to_owned();
        app.submit_sleep();
        assert!(app.error.is_none());
        assert!(!app.sleep_form, "после сохранения форма закрывается");

        let entry = db::load(&app.conn, app.date).unwrap().unwrap();
        assert_eq!(entry.sleep_hours, Some(7.5));
        assert_eq!(entry.note, "поле и река");
    }

    #[test]
    fn dots_click_opens_menu_without_opening_note() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opora.db");
        let mut app = test_app(&path);
        app.items.push(Item {
            id: 1,
            section: Section::Notes,
            title: "Тест".to_owned(),
            text: "текст заметки".to_owned(),
            done: false,
        });

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| app.notes_grid(ui),
        );
        output.drop_without_applying_deltas();

        // Точки стоят справа в верхней строке квадрата заметки.
        let dots = egui::pos2(NOTE_W - 20.0, 24.0);
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events: vec![
                egui::Event::PointerMoved(dots),
                egui::Event::PointerButton {
                    pos: dots,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: dots,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| app.notes_grid(ui));
        output.drop_without_applying_deltas();

        assert!(
            app.note_draft.is_none(),
            "точки не должны открывать заметку"
        );
        assert!(egui::Popup::is_any_open(&ctx), "меню должно открыться");
    }

    #[test]
    fn right_click_on_note_text_copies_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opora.db");
        let mut app = test_app(&path);
        app.items.push(Item {
            id: 1,
            section: Section::Notes,
            title: "Тест".to_owned(),
            text: "текст заметки".to_owned(),
            done: false,
        });

        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| app.notes_grid(ui),
        );
        output.drop_without_applying_deltas();

        // Клик по названию заметки, а не по пустому месту карточки.
        let pos = egui::pos2(40.0, 24.0);
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events: vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| app.notes_grid(ui));
        let copied = output.platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(text) if text.contains("текст заметки"))
        });
        assert!(copied, "правый клик по тексту должен копировать заметку");
        assert!(app.note_draft.is_none(), "правый клик не открывает заметку");
    }

    #[test]
    fn parses_markdown_images() {
        let images = markdown_images("до ![кошка](images/a.png) после\n![x](images/b.jpg)");
        assert_eq!(
            images,
            vec![
                ("кошка".to_owned(), "images/a.png".to_owned()),
                ("x".to_owned(), "images/b.jpg".to_owned()),
            ]
        );
    }

    #[test]
    fn image_markdown_is_inserted_at_cursor() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        let mut text = "заметка".to_owned();
        let id = egui::Id::unique("image-insert");
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let response = ui.add(egui::TextEdit::multiline(&mut text).id(id));
            response.request_focus();
        });
        output.drop_without_applying_deltas();
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        let end = text.chars().count();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(end),
            )));
        state.store(&ctx, id);

        insert_image_markdown(&ctx, id, &mut text, "images/a.png");
        assert_eq!(text, "заметка\n![картинка](images/a.png)\n");
    }

    #[test]
    fn clipboard_text_has_title_and_body() {
        let item = Item {
            id: 1,
            section: Section::Notes,
            title: "Идея".to_string(),
            text: "Текст заметки".to_string(),
            done: false,
        };
        assert_eq!(
            note_clipboard_text(&item),
            "Идея\n\nТекст заметки".to_string()
        );
    }
}
