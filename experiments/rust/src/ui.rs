use crate::parser::Stats;
use crossterm::{
    cursor::Show,
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use std::io::{self, stdout};
const PER_PAGE: usize = 4;
struct State {
    stats: Stats,
    page: usize,
}
impl State {
    fn pages(&self) -> usize {
        self.stats.intervals.len().div_ceil(PER_PAGE).max(1)
    }
    fn next(&mut self) {
        if self.page + 1 < self.pages() {
            self.page += 1;
        }
    }
    fn previous(&mut self) {
        self.page = self.page.saturating_sub(1);
    }
    fn key(&mut self, key: KeyEvent) -> bool {
        if key.kind != KeyEventKind::Press {
            return false;
        }
        match (key.code, key.modifiers) {
            (KeyCode::Char('q'), _) | (KeyCode::Esc, _) => return true,
            (KeyCode::Char('c'), m) if m.contains(KeyModifiers::CONTROL) => return true,
            (KeyCode::Left, _) | (KeyCode::Up, _) => self.previous(),
            (KeyCode::Right, _) | (KeyCode::Down, _) => self.next(),
            _ => {}
        }
        false
    }
}
fn draw(frame: &mut Frame<'_>, state: &State) {
    let s = &state.stats;
    let h = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    let mut lines = vec![
        Line::from(Span::styled("SPEEDRA / 2.0 LAB", h)),
        Line::from("OFFLINE FIXTURE - not a live measurement"),
        Line::from(Span::styled(format!("Throughput   {:.2} Mbps", s.mbps), h)),
        Line::from(format!("RTT          {}", s.rtt_text())),
        Line::from(format!("Bytes        {}", s.bytes)),
        Line::from(format!("Duration     {:.2} s", s.seconds)),
        Line::from(format!("Retransmits  {}", s.retransmits_text())),
        Line::from(format!(
            "Intervals ({} total) / page {} of {}",
            s.intervals.len(),
            state.page + 1,
            state.pages()
        )),
    ];
    for (i, mbps) in s
        .intervals
        .iter()
        .enumerate()
        .skip(state.page * PER_PAGE)
        .take(PER_PAGE)
    {
        lines.push(Line::from(format!("  #{}  {mbps:.2} Mbps", i + 1)));
    }
    lines.extend([Line::from(""), Line::from("Left/Right: page | q/Esc: quit")]);
    frame.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL)),
        frame.area(),
    );
}
// Restores the terminal on setup errors, draw errors and unwinding.
struct TerminalGuard;
impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let guard = Self;
        execute!(stdout(), EnterAlternateScreen)?;
        Ok(guard)
    }
}
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(stdout(), LeaveAlternateScreen, Show);
        let _ = disable_raw_mode();
    }
}
pub fn run(stats: Stats) -> io::Result<()> {
    let _guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    let mut state = State { stats, page: 0 };
    loop {
        terminal.draw(|frame| draw(frame, &state))?;
        if let Event::Key(key) = event::read()?
            && state.key(key)
        {
            break;
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    fn state() -> State {
        State {
            stats: crate::parser::parse(include_bytes!("../fixtures/offline.json")).unwrap(),
            page: 0,
        }
    }
    #[test]
    fn paging_never_exceeds_bounds() {
        let mut s = state();
        s.previous();
        assert_eq!(s.page, 0);
        s.next();
        s.next();
        assert_eq!(s.page, 1);
        s.previous();
        assert_eq!(s.page, 0);
        assert!(s.key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)));
        assert!(s.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    }
    #[test]
    fn headless_results_draw_correct_data_and_original_index() {
        let mut s = state();
        s.next();
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        t.draw(|frame| draw(frame, &s)).unwrap();
        let b = t.backend().buffer();
        let content: String = b.content().iter().map(|c| c.symbol()).collect();
        assert!(content.contains("OFFLINE FIXTURE"));
        assert!(content.contains("118.00 Mbps"));
        assert!(content.contains("12.75 ms"));
        assert!(content.contains("#5  125.00 Mbps"));
        assert!(!content.contains("#1  105.00 Mbps"));
    }
}
