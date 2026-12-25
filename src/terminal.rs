//! Встроенный терминал: запускает TUI `opencode` в PTY и рисует его сетку в egui.

use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};

use anyhow::{Context, Result};
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Stroke, text::TextFormat};

use crate::theme;

/// Сколько строк истории терминала держать для прокрутки колесом.
const SCROLLBACK: usize = 2000;
/// Верхние строки TUI opencode (панель вкладок-сессий) не показываем: она
/// отвлекает, а управлять сессиями в OPORA всё равно не нужно. PTY при этом
/// получает на столько же строк больше, чтобы нижняя строка не пропадала.
const HIDDEN_TOP_ROWS: u16 = 1;

/// Живая сессия терминала: дочерний процесс, PTY и разобранный экран.
pub struct TerminalSession {
    parser: vt100::Parser,
    writer: Box<dyn Write + Send>,
    reader: Receiver<Vec<u8>>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    rows: u16,
    cols: u16,
    exited: Option<String>,
    /// Накопленное колесо мыши для пошаговой отправки в TUI.
    wheel_accum: f32,
}

impl TerminalSession {
    /// Открывает PTY и запускает `opencode` в каталоге `dir`.
    pub fn spawn_opencode(dir: &Path, ctx: &egui::Context) -> Result<Self> {
        let rows = 24u16;
        let cols = 80u16;
        let pair = portable_pty::native_pty_system()
            .openpty(portable_pty::PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("не удалось открыть PTY")?;

        let mut cmd = portable_pty::CommandBuilder::new("opencode");
        cmd.cwd(dir);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");

        let child = pair
            .slave
            .spawn_command(cmd)
            .context("не удалось запустить opencode (он установлен и в PATH?)")?;
        drop(pair.slave);

        let writer = pair
            .master
            .take_writer()
            .context("не удалось открыть ввод терминала")?;
        let mut reader = pair
            .master
            .try_clone_reader()
            .context("не удалось открыть вывод терминала")?;

        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                        // egui сам не узнает о выводе из PTY — будим его.
                        repaint.request_repaint();
                    }
                }
            }
        });

        Ok(Self {
            parser: vt100::Parser::new(nonzero(rows), nonzero(cols), SCROLLBACK),
            writer,
            reader: rx,
            child,
            master: pair.master,
            rows,
            cols,
            exited: None,
            wheel_accum: 0.0,
        })
    }

    pub fn exited(&self) -> Option<&str> {
        self.exited.as_deref()
    }

    /// Забирает накопленный вывод из PTY. `true`, если экран изменился.
    fn pump(&mut self) -> bool {
        let mut changed = false;
        while let Ok(bytes) = self.reader.try_recv() {
            self.parser.process(&bytes);
            changed = true;
        }
        if self.exited.is_none()
            && let Ok(Some(status)) = self.child.try_wait()
        {
            self.exited = Some(format!("opencode завершён ({status})"));
        }
        changed
    }

    fn write(&mut self, bytes: &[u8]) {
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        self.parser.set_size(nonzero(rows), nonzero(cols));
        let _ = self.master.resize(portable_pty::PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    /// Рисует терминал в колонку и передаёт ему ввод, пока тот в фокусе.
    pub fn show(&mut self, ui: &mut egui::Ui, height: f32) {
        let width = ui.available_width();
        let font = FontId::monospace(theme::scaled(14.0));
        let sample =
            ui.painter()
                .layout_no_wrap("MMMMMMMMMM".to_owned(), font.clone(), Color32::WHITE);
        let cell_w = (sample.size().x / 10.0).max(1.0);
        let cell_h = ui.fonts_mut(|fonts| fonts.row_height(&font)).max(1.0);

        let cols = ((width / cell_w).floor() as u16).clamp(20, 400);
        let rows = ((height / cell_h).floor() as u16).clamp(5, 200);
        self.pump();
        self.resize(rows + HIDDEN_TOP_ROWS, cols);

        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        let id = ui.make_persistent_id("opora-terminal");
        let response = ui.interact(rect, id, egui::Sense::click());
        if response.clicked() {
            response.request_focus();
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        let focused = response.has_focus();
        if focused {
            ui.memory_mut(|memory| {
                let filter = egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                };
                memory.set_focus_lock_filter(id, filter);
            });
        }

        // Колесо мыши: если TUI включил мышиный протокол (opencode включает),
        // передаём ему SGR-события; иначе листаем собственную историю.
        let mouse_mode = self.parser.screen().mouse_protocol_mode();
        let mouse_sgr = self.parser.screen().mouse_protocol_encoding()
            == vt100::MouseProtocolEncoding::Sgr
            && mouse_mode != vt100::MouseProtocolMode::None;
        let scroll = if response.hovered() {
            ui.input(|input| input.smooth_scroll_delta.y)
        } else {
            0.0
        };
        if mouse_sgr {
            if scroll != 0.0
                && let Some(pos) = ui.ctx().input(|input| input.pointer.hover_pos())
            {
                let col =
                    (((pos.x - rect.left()) / cell_w).floor() as i64).clamp(0, cols as i64 - 1) + 1;
                let row = (((pos.y - rect.top()) / cell_h).floor() as i64)
                    .clamp(0, rows as i64 - 1)
                    + HIDDEN_TOP_ROWS as i64
                    + 1;
                let modifiers = ui.ctx().input(|input| input.modifiers);
                let extra = (modifiers.shift as u8) * 4
                    + (modifiers.alt as u8) * 8
                    + ((modifiers.ctrl || modifiers.command) as u8) * 16;
                self.wheel_accum += scroll;
                while self.wheel_accum.abs() >= 25.0 {
                    let code = if self.wheel_accum > 0.0 { 64 } else { 65 };
                    self.write(sgr_mouse(code + extra, col as u16, row as u16, false).as_bytes());
                    self.wheel_accum -= self.wheel_accum.signum() * 25.0;
                }
            }

            // Клик левой/правой кнопкой тоже отдаём TUI.
            if response.hovered()
                && let Some(pos) = ui.ctx().input(|input| input.pointer.hover_pos())
            {
                let modifiers = ui.ctx().input(|input| input.modifiers);
                let extra = (modifiers.shift as u8) * 4
                    + (modifiers.alt as u8) * 8
                    + ((modifiers.ctrl || modifiers.command) as u8) * 16;
                let col =
                    (((pos.x - rect.left()) / cell_w).floor() as i64).clamp(0, cols as i64 - 1) + 1;
                let row = (((pos.y - rect.top()) / cell_h).floor() as i64)
                    .clamp(0, rows as i64 - 1)
                    + HIDDEN_TOP_ROWS as i64
                    + 1;
                let (pressed, released) = ui.ctx().input(|input| {
                    (
                        [
                            input.pointer.button_pressed(egui::PointerButton::Primary),
                            input.pointer.button_pressed(egui::PointerButton::Secondary),
                        ],
                        [
                            input.pointer.button_released(egui::PointerButton::Primary),
                            input
                                .pointer
                                .button_released(egui::PointerButton::Secondary),
                        ],
                    )
                });
                for (index, code) in [0u8, 2].into_iter().enumerate() {
                    if pressed[index] {
                        self.write(
                            sgr_mouse(code + extra, col as u16, row as u16, false).as_bytes(),
                        );
                    }
                    if released[index] {
                        self.write(
                            sgr_mouse(code + extra, col as u16, row as u16, true).as_bytes(),
                        );
                    }
                }
            }
        } else if scroll != 0.0 {
            let screen = self.parser.screen_mut();
            let old = screen.scrollback() as f32;
            let next = (old - scroll / cell_h).clamp(0.0, SCROLLBACK as f32) as usize;
            screen.set_scrollback(next);
        }

        if focused && self.exited.is_none() {
            let mut out = Vec::new();
            ui.ctx().input(|input| {
                for event in &input.events {
                    match event {
                        egui::Event::Text(text) => out.extend_from_slice(text.as_bytes()),
                        egui::Event::Paste(text) => {
                            if self.parser.screen().bracketed_paste() {
                                out.extend_from_slice(b"\x1b[200~");
                                out.extend_from_slice(text.as_bytes());
                                out.extend_from_slice(b"\x1b[201~");
                            } else {
                                out.extend_from_slice(text.as_bytes());
                            }
                        }
                        egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } => {
                            if let Some(bytes) = key_bytes(*key, *modifiers) {
                                out.extend_from_slice(&bytes);
                            }
                        }
                        _ => {}
                    }
                }
            });
            if !out.is_empty() {
                self.write(&out);
                self.parser.screen_mut().set_scrollback(0);
            }
        }

        self.paint(ui, rect, &font, cell_w, cell_h, rows, cols, focused);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        font: &FontId,
        cell_w: f32,
        cell_h: f32,
        rows: u16,
        cols: u16,
        focused: bool,
    ) {
        let painter = ui.painter_at(rect);
        let default_fg = theme::text();
        let default_bg = theme::bg();
        painter.rect_filled(rect, 0.0, default_bg);

        let screen = self.parser.screen();
        for row in 0..rows {
            let src_row = row + HIDDEN_TOP_ROWS;
            let y = rect.top() + row as f32 * cell_h;
            let mut col = 0u16;
            while col < cols {
                let Some(cell) = screen.cell(src_row, col) else {
                    break;
                };
                if cell.is_wide_continuation() {
                    col += 1;
                    continue;
                }
                let style = CellStyle::from_cell(cell, default_fg, default_bg);
                let start = col;
                let mut text = String::new();
                let mut end = col;
                while end < cols {
                    let Some(next) = screen.cell(src_row, end) else {
                        break;
                    };
                    if next.is_wide_continuation() {
                        text.push_str(next.contents());
                        end += 1;
                        continue;
                    }
                    if CellStyle::from_cell(next, default_fg, default_bg) != style {
                        break;
                    }
                    text.push_str(next.contents());
                    end += 1;
                }
                let x = rect.left() + start as f32 * cell_w;
                if style.bg != default_bg {
                    painter.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(x, y),
                            egui::vec2((end - start) as f32 * cell_w, cell_h),
                        ),
                        0.0,
                        style.bg,
                    );
                }
                if !text.trim_end().is_empty() {
                    let mut format = TextFormat::simple(font.clone(), style.fg);
                    format.italics = style.italic;
                    if style.underline {
                        format.underline = Stroke::new(1.0, style.fg);
                    }
                    let mut job = egui::text::LayoutJob::default();
                    job.wrap.max_width = f32::INFINITY;
                    job.append(&text, 0.0, format);
                    let galley = painter.layout_job(job);
                    painter.galley(Pos2::new(x, y), galley.clone(), style.fg);
                    if style.bold {
                        // В egui нет жирного моноширинного — подкрашиваем сдвигом.
                        painter.galley(Pos2::new(x + 0.6, y), galley, style.fg);
                    }
                }
                col = end.max(col + 1);
            }
        }

        let (cursor_row, cursor_col) = screen.cursor_position();
        if focused
            && !screen.hide_cursor()
            && screen.scrollback() == 0
            && cursor_row >= HIDDEN_TOP_ROWS
            && cursor_row - HIDDEN_TOP_ROWS < rows
            && cursor_col < cols
        {
            let pos = Pos2::new(
                rect.left() + cursor_col as f32 * cell_w,
                rect.top() + (cursor_row - HIDDEN_TOP_ROWS) as f32 * cell_h,
            );
            painter.rect_filled(
                Rect::from_min_size(pos, egui::vec2(cell_w, cell_h)),
                0.0,
                Color32::from_rgba_unmultiplied(255, 255, 255, 90),
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CellStyle {
    fg: Color32,
    bg: Color32,
    bold: bool,
    italic: bool,
    underline: bool,
}

impl CellStyle {
    fn from_cell(cell: &vt100::Cell, default_fg: Color32, default_bg: Color32) -> Self {
        let mut fg = terminal_color(cell.fgcolor(), default_fg);
        let mut bg = terminal_color(cell.bgcolor(), default_bg);
        if cell.inverse() {
            std::mem::swap(&mut fg, &mut bg);
        }
        Self {
            fg,
            bg,
            bold: cell.bold(),
            italic: cell.italic(),
            underline: cell.underline(),
        }
    }
}

fn terminal_color(color: vt100::Color, default: Color32) -> Color32 {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        vt100::Color::Idx(index) => indexed_color(index),
    }
}

/// Стандартная палитра xterm: 16 базовых, куб 6×6×6 и градации серого.
fn indexed_color(index: u8) -> Color32 {
    const BASE: [u32; 16] = [
        0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666,
        0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
    ];
    if index < 16 {
        let value = BASE[index as usize];
        return Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8);
    }
    if index < 232 {
        const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        let i = index - 16;
        return Color32::from_rgb(
            LEVELS[(i / 36) as usize],
            LEVELS[((i % 36) / 6) as usize],
            LEVELS[(i % 6) as usize],
        );
    }
    let gray = 8 + (index - 232) * 10;
    Color32::from_rgb(gray, gray, gray)
}

/// Перевод нажатой клавиши egui в байты для PTY.
fn key_bytes(key: egui::Key, modifiers: egui::Modifiers) -> Option<Vec<u8>> {
    if modifiers.ctrl || modifiers.command {
        let code = match key {
            egui::Key::A => 0x01,
            egui::Key::B => 0x02,
            egui::Key::C => 0x03,
            egui::Key::D => 0x04,
            egui::Key::E => 0x05,
            egui::Key::F => 0x06,
            egui::Key::G => 0x07,
            egui::Key::H => 0x08,
            egui::Key::I => 0x09,
            egui::Key::J => 0x0a,
            egui::Key::K => 0x0b,
            egui::Key::L => 0x0c,
            egui::Key::M => 0x0d,
            egui::Key::N => 0x0e,
            egui::Key::O => 0x0f,
            egui::Key::P => 0x10,
            egui::Key::Q => 0x11,
            egui::Key::R => 0x12,
            egui::Key::S => 0x13,
            egui::Key::T => 0x14,
            egui::Key::U => 0x15,
            egui::Key::V => 0x16,
            egui::Key::W => 0x17,
            egui::Key::X => 0x18,
            egui::Key::Y => 0x19,
            egui::Key::Z => 0x1a,
            egui::Key::OpenBracket => 0x1b,
            egui::Key::Backslash => 0x1c,
            egui::Key::CloseBracket => 0x1d,
            egui::Key::Space => 0x00,
            _ => return None,
        };
        return Some(vec![code]);
    }
    if modifiers.alt {
        return None;
    }
    let bytes: &[u8] = match key {
        egui::Key::Enter => b"\r",
        egui::Key::Backspace => b"\x7f",
        egui::Key::Tab => b"\t",
        egui::Key::Escape => b"\x1b",
        egui::Key::ArrowUp => b"\x1b[A",
        egui::Key::ArrowDown => b"\x1b[B",
        egui::Key::ArrowRight => b"\x1b[C",
        egui::Key::ArrowLeft => b"\x1b[D",
        egui::Key::Home => b"\x1b[H",
        egui::Key::End => b"\x1b[F",
        egui::Key::PageUp => b"\x1b[5~",
        egui::Key::PageDown => b"\x1b[6~",
        egui::Key::Insert => b"\x1b[2~",
        egui::Key::Delete => b"\x1b[3~",
        egui::Key::F1 => b"\x1bOP",
        egui::Key::F2 => b"\x1bOQ",
        egui::Key::F3 => b"\x1bOR",
        egui::Key::F4 => b"\x1bOS",
        _ => return None,
    };
    Some(bytes.to_vec())
}

/// SGR-мышь: `ESC [ < код ; колонка ; строка M` (нажатие) или `m` (отпускание).
fn sgr_mouse(code: u8, col: u16, row: u16, release: bool) -> String {
    let suffix = if release { 'm' } else { 'M' };
    format!("\x1b[<{code};{col};{row}{suffix}")
}

fn nonzero(value: u16) -> NonZeroU16 {
    NonZeroU16::new(value).unwrap_or(NonZeroU16::MIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi_palette_covers_indexed_colors() {
        assert_eq!(indexed_color(0), Color32::from_rgb(0, 0, 0));
        assert_eq!(indexed_color(15), Color32::from_rgb(255, 255, 255));
        assert_eq!(indexed_color(16), Color32::from_rgb(0, 0, 0));
        assert_eq!(indexed_color(231), Color32::from_rgb(255, 255, 255));
        assert_eq!(indexed_color(232), Color32::from_rgb(8, 8, 8));
    }

    #[test]
    fn sgr_mouse_formats_wheel_and_clicks() {
        assert_eq!(sgr_mouse(64, 10, 5, false), "\x1b[<64;10;5M");
        assert_eq!(sgr_mouse(0, 3, 2, true), "\x1b[<0;3;2m");
    }

    #[test]
    fn keys_map_to_terminal_bytes() {
        assert_eq!(
            key_bytes(egui::Key::Enter, egui::Modifiers::NONE),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            key_bytes(egui::Key::C, egui::Modifiers::CTRL),
            Some(vec![0x03])
        );
        assert_eq!(
            key_bytes(egui::Key::ArrowUp, egui::Modifiers::NONE),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(key_bytes(egui::Key::A, egui::Modifiers::NONE), None);
    }
}
