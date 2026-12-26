//! Диалог с ИИ-помощником: OPORA запускает `opencode run` как внешний процесс
//! в headless-режиме и разбирает его JSON-события. Сама OPORA в сеть не ходит.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use anyhow::{Context, Result};

/// Одно сообщение в ленте чата.
pub struct ChatMessage {
    pub user: bool,
    pub text: String,
}

enum ChatEvent {
    Session(String),
    Text(String),
    Done(Option<String>),
}

/// Состояние чата с помощником: история сообщений, поле ввода и текущий запрос.
#[derive(Default)]
pub struct AssistantChat {
    pub messages: Vec<ChatMessage>,
    pub input: String,
    pub running: bool,
    pub error: Option<String>,
    /// Идентификатор сессии opencode, чтобы каждый вопрос продолжал один диалог.
    session: Option<String>,
    rx: Option<Receiver<ChatEvent>>,
}

impl AssistantChat {
    /// Добавляет вопрос пользователя и запускает `opencode run` в фоне.
    pub fn ask(&mut self, dir: PathBuf, prompt: String) -> Result<()> {
        self.error = None;
        self.messages.push(ChatMessage {
            user: true,
            text: prompt.clone(),
        });
        self.messages.push(ChatMessage {
            user: false,
            text: String::new(),
        });

        let mut cmd = Command::new("opencode");
        cmd.current_dir(&dir)
            .arg("run")
            .arg("--format")
            .arg("json")
            .arg("--auto");
        if let Some(session) = &self.session {
            cmd.arg("--session").arg(session);
        }
        cmd.arg(&prompt)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .with_context(|| "не удалось запустить opencode (он установлен и в PATH?)")?;
        let stdout = child.stdout.take().context("нет stdout у opencode")?;
        let stderr = child.stderr.take().context("нет stderr у opencode")?;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.running = true;

        std::thread::spawn(move || {
            let stderr_reader = std::thread::spawn(move || {
                let mut text = String::new();
                for line in BufReader::new(stderr)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    text.push_str(&line);
                    text.push('\n');
                }
                text
            });

            for line in BufReader::new(stdout)
                .lines()
                .map_while(std::result::Result::ok)
            {
                let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
                    continue;
                };
                if let Some(session) = value.get("sessionID").and_then(|v| v.as_str())
                    && tx.send(ChatEvent::Session(session.to_owned())).is_err()
                {
                    return;
                }
                match value.get("type").and_then(|v| v.as_str()) {
                    Some("text") => {
                        if let Some(text) = value.pointer("/part/text").and_then(|v| v.as_str())
                            && tx.send(ChatEvent::Text(text.to_owned())).is_err()
                        {
                            return;
                        }
                    }
                    Some("error") => {
                        let message = value
                            .pointer("/error/message")
                            .or_else(|| value.get("message"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("помощник не смог ответить");
                        if tx.send(ChatEvent::Done(Some(message.to_owned()))).is_err() {
                            return;
                        }
                    }
                    _ => {}
                }
            }

            let status = child.wait();
            let stderr_text = stderr_reader.join().unwrap_or_default();
            let failure = match status {
                Ok(status) if status.success() => None,
                Ok(_) => Some(
                    stderr_text
                        .lines()
                        .rev()
                        .find(|line| !line.trim().is_empty())
                        .unwrap_or("помощник завершился с ошибкой")
                        .to_owned(),
                ),
                Err(err) => Some(format!("не удалось дождаться помощника: {err}")),
            };
            let _ = tx.send(ChatEvent::Done(failure));
        });

        Ok(())
    }

    /// Забирает пришедшие события и просит egui перерисоваться, пока идёт ответ.
    pub fn poll(&mut self, ctx: &eframe::egui::Context) {
        let Some(rx) = self.rx.take() else {
            return;
        };
        let mut done = false;
        loop {
            match rx.try_recv() {
                Ok(ChatEvent::Session(session)) => self.session = Some(session),
                Ok(ChatEvent::Text(text)) => {
                    if let Some(message) = self.messages.last_mut() {
                        if !message.text.is_empty() && !message.text.ends_with('\n') {
                            message.text.push_str("\n\n");
                        }
                        message.text.push_str(&text);
                    }
                }
                Ok(ChatEvent::Done(error)) => {
                    self.running = false;
                    if let Some(error) = error {
                        self.error = Some(error);
                    }
                    done = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.running = false;
                    done = true;
                    break;
                }
            }
        }
        if !done {
            self.rx = Some(rx);
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}
