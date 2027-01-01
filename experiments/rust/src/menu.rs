//! Interactive start reducer. Selecting or editing never launches a process.
use crate::parser::Direction;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Paragraph, Wrap},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Choice {
    Offline,
    Loopback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    None,
    Offline,
    Loopback(u16, Direction),
    Both(u16),
    Quit,
}

pub fn parse_port(text: &str) -> Option<u16> {
    (!text.is_empty() && text.len() <= 5 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse::<u16>().ok())
        .flatten()
        .filter(|port| *port != 0)
}

pub struct Menu {
    choice: Choice,
    direction: Direction,
    both: bool,
    port: String,
    invalid_edit: bool,
    notice: String,
}

impl Default for Menu {
    fn default() -> Self {
        Self {
            choice: Choice::Offline,
            direction: Direction::Upload,
            both: false,
            port: "5201".into(),
            invalid_edit: false,
            notice: String::new(),
        }
    }
}

impl Menu {
    pub fn notice(&mut self, text: impl Into<String>) {
        self.notice = text.into();
    }

    pub fn event(&mut self, event: Event) -> Action {
        match event {
            Event::Key(key) => self.key(key),
            Event::Paste(text) => {
                // Paste is one edit operation, never a sequence of keys or Enter.
                if self.choice == Choice::Loopback {
                    if !self.invalid_edit && parse_port(&text).is_some() {
                        self.port = text;
                        self.notice("Port pasted. Review it and press Enter to start.");
                    } else {
                        self.invalid_edit = true;
                        self.notice("Paste rejected. Backspace or Ctrl-U to edit; Enter never clears invalid input.");
                    }
                } else {
                    self.notice("Paste ignored; select loopback to edit its port.");
                }
                Action::None
            }
            _ => Action::None,
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> Action {
        if key.kind != KeyEventKind::Press {
            return Action::None;
        }
        if crate::ui::quit_key(key) {
            return Action::Quit;
        }
        match key.code {
            KeyCode::Up | KeyCode::Down | KeyCode::Tab | KeyCode::BackTab => {
                self.choice = match self.choice {
                    Choice::Offline => Choice::Loopback,
                    Choice::Loopback => Choice::Offline,
                };
                self.notice.clear();
            }
            KeyCode::Left | KeyCode::Right if self.choice == Choice::Loopback => {
                let index = if self.both {
                    2
                } else if self.direction == Direction::Download {
                    1
                } else {
                    0
                };
                let next = if key.code == KeyCode::Right {
                    (index + 1) % 3
                } else {
                    (index + 2) % 3
                };
                self.both = next == 2;
                self.direction = if next == 1 {
                    Direction::Download
                } else {
                    Direction::Upload
                };
                self.notice.clear();
            }
            KeyCode::Enter => match self.choice {
                Choice::Offline => {
                    self.notice.clear();
                    return Action::Offline;
                }
                Choice::Loopback => {
                    if !self.invalid_edit
                        && let Some(port) = parse_port(&self.port)
                    {
                        self.notice.clear();
                        return if self.both {
                            Action::Both(port)
                        } else {
                            Action::Loopback(port, self.direction)
                        };
                    }
                    self.notice("Port must be ASCII digits 1-65535; edit it before starting.");
                }
            },
            KeyCode::Backspace if self.choice == Choice::Loopback => {
                self.port.pop();
                self.invalid_edit = false;
                self.notice.clear();
            }
            KeyCode::Char('u')
                if self.choice == Choice::Loopback
                    && key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.port.clear();
                self.invalid_edit = false;
                self.notice.clear();
            }
            KeyCode::Char(c)
                if self.choice == Choice::Loopback
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                if self.invalid_edit {
                    // Do not normalize 1a2 to 12, even if the latest key is a digit.
                    self.notice("Invalid edit; Backspace or Ctrl-U before Enter.");
                } else if c.is_ascii_digit() && self.port.len() < 5 {
                    self.port.push(c);
                    self.notice.clear();
                } else {
                    self.invalid_edit = true;
                    self.notice("Only 1-5 ASCII digits; Backspace or Ctrl-U to edit.");
                }
            }
            _ => {}
        }
        Action::None
    }

    pub fn draw(&self, frame: &mut Frame<'_>) {
        let area = frame.area();
        if area.is_empty() {
            return;
        }
        let [
            title,
            subtitle,
            choices,
            port,
            direction,
            safety,
            message,
            help,
        ] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(2),
        ])
        .areas(area);
        let highlight = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        let muted = Style::default().fg(Color::DarkGray);
        frame.render_widget(Paragraph::new("SPEEDRA / 2.0 LAB").style(highlight), title);
        frame.render_widget(Paragraph::new("Choose a mode. Enter starts."), subtitle);
        let options: Vec<_> = [
            (Choice::Offline, "Offline demo (recorded fixture)"),
            (Choice::Loopback, "Own loopback (127.0.0.1)"),
        ]
        .into_iter()
        .map(|(choice, label)| {
            if self.choice == choice {
                Line::styled(format!("> {label}"), highlight)
            } else {
                Line::from(format!("  {label}"))
            }
        })
        .collect();
        frame.render_widget(Paragraph::new(options), choices);
        let port_style = if self.choice == Choice::Loopback {
            highlight
        } else {
            muted
        };
        let shown = if self.port.is_empty() {
            "_"
        } else {
            &self.port
        };
        frame.render_widget(
            Paragraph::new(format!("Port: [{shown}] (BS/Ctrl-U: edit)")).style(port_style),
            port,
        );
        frame.render_widget(
            Paragraph::new(if self.both {
                "Both: Download then Upload".to_owned()
            } else {
                format!(
                    "Direction: {} ({})",
                    self.direction.label(),
                    self.direction.flow()
                )
            })
            .style(port_style),
            direction,
        );
        frame.render_widget(Paragraph::new("No network traffic until Enter."), safety);
        let notice = if self.notice.is_empty() && self.choice == Choice::Loopback && self.both {
            "Both needs your own persistent server."
        } else {
            &self.notice
        };
        if !notice.is_empty() {
            frame.render_widget(
                Paragraph::new(notice)
                    .wrap(Wrap { trim: true })
                    .style(Style::default().fg(Color::Yellow)),
                message,
            );
        }
        frame.render_widget(
            Paragraph::new(vec![
                Line::from("Up/Down/Tab: select | Enter: start"),
                Line::from("Left/Right: direction | q/Esc: quit"),
            ])
            .style(muted),
            help,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    #[test]
    fn only_enter_starts_selected_mode_and_ports_are_strict() {
        let mut menu = Menu::default();
        assert_eq!(menu.key(key(KeyCode::Down)), Action::None);
        assert_eq!(menu.key(key(KeyCode::Up)), Action::None);
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::Offline);
        assert_eq!(menu.key(key(KeyCode::Tab)), Action::None);
        assert_eq!(
            menu.key(key(KeyCode::Enter)),
            Action::Loopback(5201, Direction::Upload)
        );
        assert_eq!(
            menu.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)),
            Action::None
        );
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
        for c in "65536".chars() {
            assert_eq!(menu.key(key(KeyCode::Char(c))), Action::None);
        }
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
        menu.key(key(KeyCode::Backspace));
        menu.key(key(KeyCode::Char('5')));
        assert_eq!(
            menu.key(key(KeyCode::Enter)),
            Action::Loopback(65535, Direction::Upload)
        );
        menu.key(key(KeyCode::Char('9')));
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
        for bad in [
            "0",
            "65536",
            "-1",
            "+1",
            " localhost",
            "１２３",
            "1.2",
            "",
            "000001",
        ] {
            assert_eq!(parse_port(bad), None);
        }
        assert_eq!(parse_port("1"), Some(1));
        assert_eq!(parse_port("65535"), Some(65535));
        assert_eq!(menu.key(key(KeyCode::Esc)), Action::Quit);
    }
    #[test]
    fn direction_selection_does_not_start_or_clear_invalid_port() {
        let mut menu = Menu::default();
        assert_eq!(menu.key(key(KeyCode::Right)), Action::None);
        assert_eq!(menu.direction, Direction::Upload);
        menu.key(key(KeyCode::Down));
        assert_eq!(menu.key(key(KeyCode::Right)), Action::None);
        assert_eq!(
            menu.key(key(KeyCode::Enter)),
            Action::Loopback(5201, Direction::Download)
        );
        assert_eq!(menu.key(key(KeyCode::Left)), Action::None);
        assert_eq!(
            menu.key(key(KeyCode::Enter)),
            Action::Loopback(5201, Direction::Upload)
        );
        menu.key(key(KeyCode::Left));
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::Both(5201));
        menu.key(key(KeyCode::Right));
        assert_eq!(
            menu.key(key(KeyCode::Enter)),
            Action::Loopback(5201, Direction::Upload)
        );
        menu.event(Event::Paste("1a2".into()));
        menu.key(key(KeyCode::Right));
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
    }
    #[test]
    fn menu_render_preserves_provenance_and_focus_across_terminal_sizes() {
        let mut menu = Menu::default();
        for (width, height) in [(80, 24), (120, 40), (40, 12), (8, 3)] {
            let mut t = Terminal::new(TestBackend::new(width, height)).unwrap();
            t.draw(|f| menu.draw(f)).unwrap();
            if width >= 40 {
                let b = t.backend().buffer();
                let text: String = b.content().iter().map(|c| c.symbol()).collect();
                assert!(text.contains("> Offline demo"));
                assert!(text.contains("Own loopback (127.0.0.1)"));
                assert!(text.contains("No network traffic until Enter."));
            }
        }
        menu.key(key(KeyCode::Tab));
        menu.notice("Cancelled; no result");
        let mut t = Terminal::new(TestBackend::new(40, 12)).unwrap();
        t.draw(|f| menu.draw(f)).unwrap();
        let text: String = t
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("> Own loopback"));
        assert!(text.contains("Cancelled; no result"));
    }
    #[test]
    fn invalid_typed_input_stays_latched_until_explicit_correction() {
        let mut menu = Menu::default();
        menu.key(key(KeyCode::Down));
        menu.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        for c in "1a2".chars() {
            assert_eq!(menu.key(key(KeyCode::Char(c))), Action::None);
        }
        assert_eq!(menu.port, "1");
        assert!(menu.invalid_edit);
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
        menu.key(key(KeyCode::Up));
        menu.key(key(KeyCode::Down));
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
        menu.key(key(KeyCode::Backspace));
        assert!(!menu.invalid_edit);
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
        menu.key(key(KeyCode::Char('7')));
        assert_eq!(
            menu.key(key(KeyCode::Enter)),
            Action::Loopback(7, Direction::Upload)
        );
    }
    #[test]
    fn bracketed_paste_is_atomic_port_edit_only_and_cannot_start() {
        let mut menu = Menu::default();
        assert_eq!(menu.event(Event::Paste("5201\n".into())), Action::None);
        assert_eq!(menu.choice, Choice::Offline);
        menu.key(key(KeyCode::Down));
        assert_eq!(menu.event(Event::Paste("1234".into())), Action::None);
        assert_eq!(menu.port, "1234");
        assert_eq!(
            menu.key(key(KeyCode::Enter)),
            Action::Loopback(1234, Direction::Upload)
        );
        for invalid in [
            "1a2",
            "1\n2",
            "5201\r\n",
            " 5201",
            "65536",
            "0",
            "",
            "５２０１",
        ] {
            assert_eq!(menu.event(Event::Paste(invalid.into())), Action::None);
            assert!(menu.invalid_edit);
            assert_eq!(menu.port, "1234");
            assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
            assert_eq!(menu.event(Event::Paste("1234".into())), Action::None);
            assert!(menu.invalid_edit);
            assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
            menu.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
            assert_eq!(menu.event(Event::Paste("1234".into())), Action::None);
            assert!(!menu.invalid_edit);
        }
    }
}
