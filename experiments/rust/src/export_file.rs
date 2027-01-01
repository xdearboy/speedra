//! Explicit, no-clobber export of an already completed report.
use crate::export::Report;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{Frame, Terminal, backend::CrosstermBackend, widgets::Paragraph};
use std::{
    fs,
    io::{self, Stdout, Write},
    path::{Component, Path},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const MAX_PATH: usize = 200;
pub fn usable(width: u16, height: u16) -> bool {
    width >= 40 && height >= 12
}
pub fn open_key(key: KeyEvent) -> bool {
    key.kind == KeyEventKind::Press && key.code == KeyCode::Char('s') && key.modifiers.is_empty()
}

fn validate(text: &str) -> Result<&Path, &'static str> {
    let path = Path::new(text);
    if text.is_empty()
        || text.len() > MAX_PATH
        || !text.bytes().all(|b| (b' '..=b'~').contains(&b))
        || text.trim() != text
        || text.ends_with(std::path::is_separator)
        || !path.is_absolute()
        || path.file_name().is_none()
    {
        return Err("Absolute ASCII path required (max 200).");
    }
    // Reject lexical aliases, non-file components and Windows device/UNC paths.
    if text
        .split(std::path::is_separator)
        .any(|s| s == "." || s == "..")
        || path.components().any(|c| match c {
            Component::Prefix(prefix) => !matches!(prefix.kind(), std::path::Prefix::Disk(_)),
            _ => false,
        })
    {
        return Err("Use a direct absolute local file path.");
    }
    #[cfg(windows)]
    if text.split(std::path::is_separator).skip(1).any(|part| {
        part.ends_with(['.', ' ']) || part.contains([':', '<', '>', '"', '|', '?', '*'])
    }) {
        return Err("Invalid Windows file path.");
    }
    Ok(path)
}

fn save(report: &Report, text: &str) -> io::Result<()> {
    let path = validate(text).map_err(|why| io::Error::new(io::ErrorKind::InvalidInput, why))?;
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    match fs::symlink_metadata(path) {
        Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut tmp, report)?;
    tmp.write_all(b"\n")?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    // Never use persist (which replaces existing files). On unsupported filesystems
    // this fails rather than falling back to a truncating write.
    tmp.persist_noclobber(path).map_err(|err| err.error)?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Edit,
    Review,
    Saved,
}
struct Form {
    text: String,
    stage: Stage,
    notice: &'static str,
    hidden: bool,
    armed: bool,
}
impl Default for Form {
    fn default() -> Self {
        Self {
            text: String::new(),
            stage: Stage::Edit,
            notice: "No file will be written until F8.",
            hidden: true,
            armed: false,
        }
    }
}
#[derive(PartialEq, Eq)]
enum Action {
    None,
    Back,
    Quit,
    Save,
}
impl Form {
    fn hide(&mut self) {
        self.hidden = true;
        self.armed = false;
        if self.stage == Stage::Review {
            self.stage = Stage::Edit;
            self.notice = "Resized: review the destination again.";
        }
    }
    fn event(&mut self, e: Event, available: bool) -> Action {
        if !available || matches!(e, Event::Resize(w, h) if !usable(w, h)) {
            self.hide();
        }
        if let Event::Key(k) = e {
            if k.kind == KeyEventKind::Press {
                if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
                    return Action::Quit;
                }
                if k.code == KeyCode::Esc {
                    return Action::Back;
                }
                if !available || self.hidden {
                    return Action::None;
                }
                match self.stage {
                    Stage::Edit => match k.code {
                        KeyCode::Enter => match validate(&self.text) {
                            Ok(_) => {
                                self.stage = Stage::Review;
                                self.armed = false;
                                self.notice = "Review the full path. No overwrite.";
                            }
                            Err(why) => self.notice = why,
                        },
                        KeyCode::Backspace => {
                            self.text.pop();
                        }
                        KeyCode::Char(c)
                            if k.modifiers.is_empty() || k.modifiers == KeyModifiers::SHIFT =>
                        {
                            // Never silently truncate an invalid edit into a valid path.
                            if c.is_ascii() && !c.is_ascii_control() && self.text.len() < MAX_PATH {
                                self.text.push(c);
                            } else {
                                self.text.clear();
                                self.notice = "Invalid/long input; field cleared.";
                            }
                        }
                        _ => {}
                    },
                    Stage::Review
                        if self.armed && k.code == KeyCode::F(8) && k.modifiers.is_empty() =>
                    {
                        return Action::Save;
                    }
                    Stage::Review if k.code == KeyCode::Backspace => {
                        self.stage = Stage::Edit;
                        self.armed = false;
                    }
                    Stage::Review | Stage::Saved if k.code == KeyCode::Char('q') => {
                        return Action::Quit;
                    }
                    _ => {}
                }
            }
        } else if let Event::Paste(value) = e
            && available
            && !self.hidden
            && self.stage == Stage::Edit
        {
            if value.len() <= MAX_PATH && value.bytes().all(|b| (b' '..=b'~').contains(&b)) {
                self.text = value;
            } else {
                self.text.clear();
                self.notice = "Invalid paste; field cleared.";
            }
        }
        Action::None
    }
    fn draw(&self, frame: &mut Frame<'_>) {
        let area = frame.area();
        if !usable(area.width, area.height) {
            frame.render_widget(Paragraph::new("Resize to 40x12 | Esc: back"), area);
            return;
        }
        // ASCII-only input, fixed chunks, no trim or wrapping ambiguity.
        // 200 bytes need at most 5 rows at the minimum width of 40.
        let mut lines = vec![
            "SAVE RESULT AS JSON".to_owned(),
            match self.stage {
                Stage::Edit => "Type/paste absolute path; Enter review.",
                Stage::Review => "CONFIRM EXACT NEW FILE DESTINATION",
                Stage::Saved => "Saved successfully. Esc returns.",
            }
            .to_owned(),
            self.notice.to_owned(),
            "Destination:".to_owned(),
        ];
        lines.extend(
            self.text
                .as_bytes()
                .chunks(usize::from(area.width))
                .map(|part| String::from_utf8_lossy(part).into_owned()),
        );
        lines.push(match self.stage {
            Stage::Edit => "Esc: back | Ctrl-C: quit".to_owned(),
            Stage::Review => "F8: save | Backspace: edit | Esc: back".to_owned(),
            Stage::Saved => "Esc: result | q/Ctrl-C: quit".to_owned(),
        });
        frame.render_widget(Paragraph::new(lines.join("\n")), area);
    }
    fn finish(&mut self, outcome: io::Result<()>) {
        self.armed = false;
        match outcome {
            Ok(()) => {
                self.stage = Stage::Saved;
                self.notice = "New JSON file created.";
            }
            Err(err) => {
                self.stage = Stage::Edit;
                self.notice = match err.kind() {
                    io::ErrorKind::AlreadyExists => "File exists; choose a different path.",
                    io::ErrorKind::NotFound => "Parent missing; no folders created.",
                    io::ErrorKind::PermissionDenied => "Permission denied; choose another path.",
                    _ => "Save failed; result is still available.",
                };
            }
        }
    }
}

/// Returns true for explicit quit; false leaves original result available.
pub fn dialog(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    report: &Report,
    signal: Option<&AtomicBool>,
) -> io::Result<bool> {
    let mut form = Form::default();
    loop {
        if signal.is_some_and(|s| s.load(Ordering::Acquire)) {
            return Ok(true);
        }
        let size = terminal.size()?;
        let available = usable(size.width, size.height);
        if !available {
            form.hide();
        }
        // Drain previously queued inputs before the first usable render and
        // before arming review. Enter/F8 queued together cannot write a file.
        if (form.hidden || (form.stage == Stage::Review && !form.armed))
            && event::poll(Duration::ZERO)?
        {
            let e = event::read()?;
            let actual = terminal.size()?;
            // Ignore queued actions except cancellation/quit and hidden resize.
            if !usable(actual.width, actual.height)
                || matches!(e, Event::Resize(w, h) if !usable(w, h))
            {
                form.hide();
            }
            if let Event::Key(key) = e
                && key.kind == KeyEventKind::Press
            {
                if key.code == KeyCode::Esc {
                    return Ok(false);
                }
                if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL)
                    || (form.stage != Stage::Edit && key.code == KeyCode::Char('q'))
                {
                    return Ok(true);
                }
            }
            continue;
        }
        let mut rendered = false;
        terminal.draw(|frame| {
            let area = frame.area();
            rendered = usable(area.width, area.height);
            form.draw(frame);
        })?;
        let size = terminal.size()?;
        if usable(size.width, size.height) && available && rendered {
            form.hidden = false;
            form.armed = form.stage == Stage::Review;
        } else {
            form.hide();
        }
        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        let event = event::read()?;
        let size = terminal.size()?;
        match form.event(event, usable(size.width, size.height)) {
            Action::None => {}
            Action::Back => return Ok(false),
            Action::Quit => return Ok(true),
            Action::Save => {
                if signal.is_some_and(|s| s.load(Ordering::Acquire)) {
                    return Ok(true);
                }
                form.finish(save(report, &form.text));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parser, runner};
    use crossterm::event::KeyEvent;
    use ratatui::backend::TestBackend;

    fn report() -> Report {
        Report::offline(&parser::parse(include_bytes!("../fixtures/offline.json")).unwrap())
    }
    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }
    #[test]
    fn file_exact_schema_and_no_overwrite() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("new.json");
        let text = path.to_str().unwrap();
        let expected = serde_json::to_string(&report()).unwrap() + "\n";
        save(&report(), text).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        fs::write(&path, "original").unwrap();
        assert_eq!(
            save(&report(), text).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "original");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }
    #[test]
    fn failed_paths_do_not_create_files_or_dirs() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing/never.json");
        assert!(save(&report(), missing.to_str().unwrap()).is_err());
        assert!(save(&report(), "relative.json").is_err());
        assert!(save(&report(), " ").is_err());
        assert!(save(&report(), &"a".repeat(201)).is_err());
        assert!(save(&report(), temp.path().join("../no.json").to_str().unwrap()).is_err());
        assert!(save(&report(), temp.path().join("bad\nname").to_str().unwrap()).is_err());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    }
    #[cfg(unix)]
    #[test]
    fn existing_and_dangling_symlinks_are_not_followed() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("original");
        let link = temp.path().join("link");
        let missing = temp.path().join("missing");
        fs::write(&original, b"unchanged").unwrap();
        std::os::unix::fs::symlink(&original, &link).unwrap();
        assert_eq!(
            save(&report(), link.to_str().unwrap()).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&original).unwrap(), b"unchanged");
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&missing, &link).unwrap();
        assert_eq!(
            save(&report(), link.to_str().unwrap()).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(!missing.exists());
        assert!(fs::symlink_metadata(link).unwrap().is_symlink());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
    }
    #[test]
    fn partial_report_contains_only_confirmed_download() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("partial.json");
        let result = runner::run_both_with(|direction| {
            if direction == parser::Direction::Download {
                Ok(parser::parse(include_bytes!("../fixtures/offline.json")).unwrap())
            } else {
                Err(runner::RunError::Cancelled)
            }
        });
        let report = Report::both(&result);
        save(&report, path.to_str().unwrap()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(saved, serde_json::to_value(report).unwrap());
        assert_eq!(saved["status"], "partial");
        assert_eq!(saved["legs"][1]["error_kind"], "cancelled");
        assert!(saved["legs"][1]["measurement"].is_null());
    }
    #[test]
    fn review_requires_visible_render_and_separate_confirm() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("new.json");
        let text = path.to_str().unwrap().to_owned();
        let mut form = Form::default();
        assert!(form.event(Event::Paste(text.clone()), true) == Action::None);
        assert!(form.text.is_empty());
        form.hidden = false;
        assert!(form.event(Event::Paste(text.clone()), true) == Action::None);
        assert!(form.event(key(KeyCode::F(8)), true) == Action::None);
        assert!(form.event(key(KeyCode::Enter), true) == Action::None);
        assert!(form.stage == Stage::Review);
        assert!(form.event(key(KeyCode::F(8)), true) == Action::None);
        form.armed = true;
        assert!(form.event(key(KeyCode::Enter), true) == Action::None);
        assert!(form.event(Event::Paste("different".into()), true) == Action::None);
        assert_eq!(form.text, text);
        assert!(form.event(Event::Resize(20, 5), false) == Action::None);
        assert!(form.stage == Stage::Edit);
        assert!(form.event(key(KeyCode::F(8)), true) == Action::None);
        assert!(form.event(key(KeyCode::Esc), true) == Action::Back);
        assert!(!path.exists());
        form.hidden = false;
        assert!(form.event(key(KeyCode::Enter), true) == Action::None);
        form.armed = true;
        assert!(form.event(key(KeyCode::F(8)), true) == Action::Save);
        form.finish(save(&report(), &form.text));
        assert!(form.stage == Stage::Saved);
        assert!(path.exists());
    }
    #[test]
    fn full_path_is_visible_at_minimum_size() {
        let mut form = Form {
            text: (0..20).map(|i| format!("{i:02}abcdefgh")).collect(),
            stage: Stage::Review,
            ..Form::default()
        };
        assert_eq!(form.text.len(), MAX_PATH);
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).unwrap();
        terminal.draw(|frame| form.draw(frame)).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains(&form.text));
        assert!(screen.contains("F8: save"));
        form.finish(Err(io::ErrorKind::AlreadyExists.into()));
        assert!(form.stage == Stage::Edit);
        assert_eq!(form.text.len(), MAX_PATH);
    }
}
