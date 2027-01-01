//! Interactive start reducer. Selecting or editing never launches a process.
use crate::{parser::Direction, profiles::Profile};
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

#[derive(Debug)]
struct Picker {
    selected: usize,
    page_size: usize,
}

fn usable_viewport(width: u16, height: u16) -> bool {
    width >= 40 && height >= 12
}

pub struct Menu {
    choice: Choice,
    direction: Direction,
    both: bool,
    port: String,
    invalid_edit: bool,
    notice: String,
    profiles: Vec<Profile>,
    profile_warning: bool,
    picker: Option<Picker>,
    selected_name: Option<String>,
    rendered_usable: bool,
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
            profiles: Vec::new(),
            profile_warning: false,
            picker: None,
            selected_name: None,
            rendered_usable: false,
        }
    }
}

fn clip(name: &str, width: usize) -> String {
    if Line::from(name).width() <= width {
        return name.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    for ch in name.chars() {
        out.push(ch);
        if Line::from(out.as_str()).width() >= width {
            out.pop();
            break;
        }
    }
    out.push('…');
    out
}

impl Menu {
    pub fn with_profiles(profiles: Result<Vec<Profile>, Box<dyn std::error::Error>>) -> Self {
        match profiles {
            Ok(profiles) => Self {
                profiles,
                ..Self::default()
            },
            // Never render the error string, path or raw configuration.
            Err(_) => Self {
                profile_warning: true,
                ..Self::default()
            },
        }
    }

    fn picker_key(&mut self, key: KeyEvent) -> Action {
        let picker = self.picker.as_mut().expect("picker is open");
        let last = self.profiles.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => self.picker = None, // no change to main selection/port
            KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Down => picker.selected = (picker.selected + 1).min(last),
            KeyCode::PageUp => picker.selected = picker.selected.saturating_sub(picker.page_size),
            KeyCode::PageDown => picker.selected = (picker.selected + picker.page_size).min(last),
            KeyCode::Home => picker.selected = 0,
            KeyCode::End => picker.selected = last,
            KeyCode::Char(' ') if key.modifiers == KeyModifiers::NONE => {
                if let Some(profile) = self.profiles.get(picker.selected) {
                    self.port = profile.port.to_string();
                    self.selected_name = Some(profile.name.clone());
                    self.choice = Choice::Loopback;
                    self.invalid_edit = false;
                    self.notice("Profile applied. Enter starts the test.");
                    self.picker = None;
                }
            }
            // Enter intentionally does not apply or launch anything.
            _ => {}
        }
        Action::None
    }

    fn draw_picker(&mut self, frame: &mut Frame<'_>) {
        let area = frame.area();
        if !usable_viewport(area.width, area.height) {
            frame.render_widget(
                Paragraph::new("Resize to 40x12 | Esc back").wrap(Wrap { trim: true }),
                area,
            );
            return;
        }
        let [title, subtitle, list, status, help] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(2),
        ])
        .areas(area);
        let highlight = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        let muted = Style::default().fg(Color::DarkGray);
        frame.render_widget(
            Paragraph::new("SAVED LOCAL PROFILES").style(highlight),
            title,
        );
        frame.render_widget(Paragraph::new("127.0.0.1 only | read-only"), subtitle);
        let picker = self.picker.as_mut().expect("picker is open");
        picker.page_size = usize::from(list.height).max(1);
        picker.selected = picker.selected.min(self.profiles.len().saturating_sub(1));
        let page = picker.selected / picker.page_size;
        let start = page * picker.page_size;
        let total_pages = self.profiles.len().div_ceil(picker.page_size).max(1);
        let mut lines: Vec<Line<'static>> = self
            .profiles
            .iter()
            .enumerate()
            .skip(start)
            .take(picker.page_size)
            .map(|(index, profile)| {
                let prefix = format!(
                    "{} {:>5}  ",
                    if index == picker.selected { ">" } else { " " },
                    profile.port
                );
                let name = clip(
                    &profile.name,
                    usize::from(list.width).saturating_sub(Line::from(prefix.as_str()).width()),
                );
                let label = format!("{prefix}{name}");
                if index == picker.selected {
                    Line::styled(label, highlight)
                } else {
                    Line::from(label)
                }
            })
            .collect();
        if lines.is_empty() {
            lines.push(Line::from(if self.profile_warning {
                "Profiles unavailable; manual mode."
            } else {
                "No saved profiles."
            }));
        }
        frame.render_widget(Paragraph::new(lines), list);
        frame.render_widget(
            Paragraph::new(format!(
                "Page {}/{} | {} saved",
                page + 1,
                total_pages,
                self.profiles.len()
            ))
            .style(muted),
            status,
        );
        frame.render_widget(
            Paragraph::new(vec![
                Line::from("Up/Down/PgUp/PgDn | Space: apply"),
                Line::from("Esc: back | Enter never starts"),
            ])
            .style(muted),
            help,
        );
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        self.notice = text.into();
    }

    pub fn awaiting_usable_render(&self, width: u16, height: u16) -> bool {
        !self.rendered_usable && usable_viewport(width, height)
    }

    /// Launch/edit only when the last rendered view was usable *and* the
    /// terminal's actual size at input remains usable. Resize events never
    /// authorize a view which has not been drawn yet.
    pub fn event(&mut self, event: Event, width: u16, height: u16) -> Action {
        if let Event::Resize(event_width, event_height) = event {
            if !usable_viewport(event_width, event_height) || !usable_viewport(width, height) {
                self.rendered_usable = false;
            }
            return Action::None;
        }
        if !self.rendered_usable || !usable_viewport(width, height) {
            self.rendered_usable = false;
            // Keep escape/back/quit available on an unreadable viewport; all
            // other key/paste operations, even Enter/Space/F2, are inert.
            return match event {
                Event::Key(key) if crate::ui::quit_key(key) => self.key(key),
                _ => Action::None,
            };
        }
        self.apply_event(event)
    }

    fn apply_event(&mut self, event: Event) -> Action {
        if self.picker.is_some() {
            return match event {
                Event::Key(key) => self.key(key),
                _ => Action::None, // paste/resize/other input cannot apply or launch
            };
        }
        match event {
            Event::Key(key) => self.key(key),
            Event::Paste(text) => {
                // Paste is one edit operation, never a sequence of keys or Enter.
                if self.choice == Choice::Loopback {
                    self.selected_name = None;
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

    fn key(&mut self, key: KeyEvent) -> Action {
        if key.kind != KeyEventKind::Press {
            return Action::None;
        }
        if self.picker.is_some() {
            if key.code != KeyCode::Esc && crate::ui::quit_key(key) {
                return Action::Quit;
            }
            return self.picker_key(key);
        }
        if crate::ui::quit_key(key) {
            return Action::Quit;
        }
        match key.code {
            KeyCode::F(2) => {
                self.picker = Some(Picker {
                    selected: 0,
                    page_size: 7,
                })
            }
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
                self.selected_name = None;
                self.port.pop();
                self.invalid_edit = false;
                self.notice.clear();
            }
            KeyCode::Char('u')
                if self.choice == Choice::Loopback
                    && key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.selected_name = None;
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
                self.selected_name = None;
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

    pub fn draw(&mut self, frame: &mut Frame<'_>) {
        let area = frame.area();
        self.rendered_usable = usable_viewport(area.width, area.height);
        if self.picker.is_some() {
            self.draw_picker(frame);
            return;
        }
        let area = frame.area();
        if area.is_empty() {
            return;
        }
        if !usable_viewport(area.width, area.height) {
            frame.render_widget(
                Paragraph::new("Resize to 40x12 | q quit").wrap(Wrap { trim: true }),
                area,
            );
            return;
        }
        let [
            title,
            subtitle,
            choices,
            port,
            direction,
            safety,
            profile_row,
            message,
            help,
        ] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(2),
            Constraint::Length(1),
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
        let (profile_text, profile_style) = if self.profile_warning {
            (
                "Profiles unavailable; manual mode (F2)".to_owned(),
                Style::default().fg(Color::Yellow),
            )
        } else if let Some(name) = &self.selected_name {
            let prefix = "F2: profile ";
            (
                format!(
                    "{prefix}{}",
                    clip(
                        name,
                        usize::from(profile_row.width).saturating_sub(prefix.len())
                    )
                ),
                highlight,
            )
        } else {
            (
                format!("F2: saved profiles ({})", self.profiles.len()),
                muted,
            )
        };
        frame.render_widget(
            Paragraph::new(profile_text).style(profile_style),
            profile_row,
        );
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
    fn hidden_menu_and_picker_ignore_all_mutation_until_visible_redraw() {
        let mut menu = Menu::with_profiles(Ok(vec![
            Profile {
                port: 6201,
                name: "Alpha".into(),
            },
            Profile {
                port: 6202,
                name: "Beta".into(),
            },
        ]));
        let send =
            |menu: &mut Menu, code, width, height| menu.event(Event::Key(key(code)), width, height);
        let mut tiny = Terminal::new(TestBackend::new(35, 10)).unwrap();
        tiny.draw(|f| menu.draw(f)).unwrap();
        for code in [
            KeyCode::F(2),
            KeyCode::Down,
            KeyCode::Enter,
            KeyCode::Char(' '),
            KeyCode::Char('9'),
        ] {
            assert_eq!(send(&mut menu, code, 35, 10), Action::None);
        }
        assert_eq!(menu.choice, Choice::Offline);
        assert!(menu.picker.is_none());
        assert_eq!(menu.port, "5201");
        // Even a sufficiently large actual viewport must be redrawn before
        // a key can act on its previously hidden menu.
        assert_eq!(menu.event(Event::Resize(40, 12), 40, 12), Action::None);
        assert_eq!(send(&mut menu, KeyCode::Enter, 40, 12), Action::None);

        let mut normal = Terminal::new(TestBackend::new(40, 12)).unwrap();
        normal.draw(|f| menu.draw(f)).unwrap();
        // Race: terminal resized before keyboard event, last frame is large.
        assert_eq!(send(&mut menu, KeyCode::Enter, 35, 10), Action::None);
        assert_eq!(menu.choice, Choice::Offline);
        normal.draw(|f| menu.draw(f)).unwrap();
        assert_eq!(send(&mut menu, KeyCode::F(2), 40, 12), Action::None);
        normal.draw(|f| menu.draw(f)).unwrap();
        assert_eq!(menu.picker.as_ref().unwrap().selected, 0);
        // Race in picker: actual viewport tiny before resize event/render.
        for code in [
            KeyCode::Down,
            KeyCode::PageDown,
            KeyCode::End,
            KeyCode::Char(' '),
            KeyCode::Enter,
        ] {
            assert_eq!(send(&mut menu, code, 35, 10), Action::None);
        }
        assert_eq!(
            menu.event(Event::Paste("6202".into()), 35, 10),
            Action::None
        );
        assert_eq!(menu.picker.as_ref().unwrap().selected, 0);
        assert_eq!(menu.choice, Choice::Offline);
        assert_eq!(menu.port, "5201");
        tiny.draw(|f| menu.draw(f)).unwrap();
        assert_eq!(send(&mut menu, KeyCode::Char(' '), 40, 12), Action::None);
        normal.draw(|f| menu.draw(f)).unwrap();
        assert_eq!(send(&mut menu, KeyCode::Char(' '), 40, 12), Action::None);
        assert_eq!(menu.port, "6201");
        assert_eq!(menu.selected_name.as_deref(), Some("Alpha"));
        normal.draw(|f| menu.draw(f)).unwrap();
        assert_eq!(
            send(&mut menu, KeyCode::Enter, 40, 12),
            Action::Loopback(6201, Direction::Upload)
        );

        // Escape from a hidden picker and q/Ctrl-C remain available.
        send(&mut menu, KeyCode::F(2), 40, 12);
        tiny.draw(|f| menu.draw(f)).unwrap();
        assert_eq!(send(&mut menu, KeyCode::Esc, 35, 10), Action::None);
        assert!(menu.picker.is_none());
        assert_eq!(send(&mut menu, KeyCode::Char('q'), 35, 10), Action::Quit);
        assert_eq!(
            menu.event(
                Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
                35,
                10
            ),
            Action::Quit
        );
    }

    #[test]
    fn picker_is_read_only_until_space_then_main_enter_is_separate() {
        let profiles = vec![
            Profile {
                port: 5101,
                name: "First".into(),
            },
            Profile {
                port: 5102,
                name: "Second".into(),
            },
        ];
        let mut menu = Menu::with_profiles(Ok(profiles));
        assert_eq!(menu.choice, Choice::Offline);
        assert_eq!(menu.key(key(KeyCode::F(2))), Action::None);
        assert_eq!(menu.key(key(KeyCode::Down)), Action::None);
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
        assert_eq!(
            menu.apply_event(Event::Paste("5200\n".into())),
            Action::None
        );
        assert_eq!(menu.apply_event(Event::Resize(40, 12)), Action::None);
        assert_eq!(menu.key(key(KeyCode::Esc)), Action::None);
        assert_eq!(menu.choice, Choice::Offline);
        assert_eq!(menu.port, "5201");
        assert!(menu.selected_name.is_none());
        menu.key(key(KeyCode::Down));
        menu.key(key(KeyCode::Left)); // Both, preserved on apply
        menu.key(key(KeyCode::F(2)));
        menu.key(key(KeyCode::Down));
        assert_eq!(menu.key(key(KeyCode::Char(' '))), Action::None);
        assert!(menu.picker.is_none());
        assert_eq!(menu.choice, Choice::Loopback);
        assert_eq!(menu.port, "5102");
        assert_eq!(menu.selected_name.as_deref(), Some("Second"));
        assert!(!menu.invalid_edit);
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::Both(5102));
        menu.key(key(KeyCode::Backspace));
        assert!(menu.selected_name.is_none());
        assert_eq!(menu.port, "510");
        menu.key(key(KeyCode::F(2)));
        assert_eq!(menu.key(key(KeyCode::Char(' '))), Action::None);
        assert_eq!(menu.key(key(KeyCode::Right)), Action::None);
        assert_eq!(menu.selected_name.as_deref(), Some("First"));
        assert_eq!(
            menu.key(key(KeyCode::Enter)),
            Action::Loopback(5101, Direction::Upload)
        );
        menu.apply_event(Event::Paste("5103".into()));
        assert!(menu.selected_name.is_none());
        assert_eq!(menu.port, "5103");
    }

    #[test]
    fn picker_paging_resize_and_clip_long_unicode_without_losing_port() {
        let profiles = (1..=64)
            .map(|port| Profile {
                port,
                name: "界".repeat(64),
            })
            .collect();
        let mut menu = Menu::with_profiles(Ok(profiles));
        menu.key(key(KeyCode::F(2)));
        for (width, height) in [(40, 12), (80, 24), (120, 40), (8, 3), (40, 12)] {
            let mut t = Terminal::new(TestBackend::new(width, height)).unwrap();
            t.draw(|f| menu.draw(f)).unwrap();
            let text: String = t
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            if width >= 40 {
                assert!(text.contains("SAVED LOCAL PROFILES"));
                assert!(text.contains("Space: apply"));
                assert!(text.contains("Enter never starts"));
                menu.key(key(KeyCode::PageDown));
            } else {
                assert!(text.contains("Resize"));
            }
            assert!(menu.picker.as_ref().unwrap().selected < 64);
        }
        menu.key(key(KeyCode::End));
        menu.key(key(KeyCode::Down));
        menu.key(key(KeyCode::PageDown));
        let mut t = Terminal::new(TestBackend::new(40, 12)).unwrap();
        t.draw(|f| menu.draw(f)).unwrap();
        let text: String = t
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("   64"));
        assert!(text.contains('…'));
        assert!(Line::from(clip("界界界界界", 5)).width() <= 5);
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
        assert_eq!(menu.key(key(KeyCode::Char(' '))), Action::None);
        assert_eq!(menu.port, "64");
    }

    #[test]
    fn malformed_config_warning_visible_and_never_renders_raw_details() {
        let mut menu = Menu::with_profiles(Err(
            "malformed: secret path and controls \x1b and remote marker".into(),
        ));
        for _ in 0..2 {
            let mut t = Terminal::new(TestBackend::new(40, 12)).unwrap();
            t.draw(|f| menu.draw(f)).unwrap();
            let text: String = t
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(text.contains("Profiles unavailable; manual mode"));
            assert!(!text.contains("secret path"));
            menu.key(key(KeyCode::Tab));
        }
        menu.key(key(KeyCode::F(2)));
        assert_eq!(menu.key(key(KeyCode::Char(' '))), Action::None);
        assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
        assert_eq!(menu.key(key(KeyCode::Esc)), Action::None);
        menu.key(key(KeyCode::Down));
        assert_eq!(
            menu.key(key(KeyCode::Enter)),
            Action::Loopback(5201, Direction::Upload)
        );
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
        menu.apply_event(Event::Paste("1a2".into()));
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
        assert_eq!(
            menu.apply_event(Event::Paste("5201\n".into())),
            Action::None
        );
        assert_eq!(menu.choice, Choice::Offline);
        menu.key(key(KeyCode::Down));
        assert_eq!(menu.apply_event(Event::Paste("1234".into())), Action::None);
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
            assert_eq!(menu.apply_event(Event::Paste(invalid.into())), Action::None);
            assert!(menu.invalid_edit);
            assert_eq!(menu.port, "1234");
            assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
            assert_eq!(menu.apply_event(Event::Paste("1234".into())), Action::None);
            assert!(menu.invalid_edit);
            assert_eq!(menu.key(key(KeyCode::Enter)), Action::None);
            menu.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
            assert_eq!(menu.apply_event(Event::Paste("1234".into())), Action::None);
            assert!(!menu.invalid_edit);
        }
    }
}
