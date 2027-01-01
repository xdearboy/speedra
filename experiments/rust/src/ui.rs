use crate::{
    parser::{Source, Stats},
    runner,
};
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
use std::{
    io::{self, Stdout, stdout},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
const PER_PAGE: usize = 4;
struct State {
    stats: Stats,
    page: usize,
    source: Source,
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
        if quit_key(key) {
            return true;
        }
        match (key.code, key.modifiers) {
            (KeyCode::Left, _) | (KeyCode::Up, _) => self.previous(),
            (KeyCode::Right, _) | (KeyCode::Down, _) => self.next(),
            _ => {}
        }
        false
    }
}
fn quit_key(key: KeyEvent) -> bool {
    key.kind == KeyEventKind::Press
        && (matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
            || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL)))
}
fn draw(frame: &mut Frame<'_>, state: &State) {
    let s = &state.stats;
    let h = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    let mut lines = vec![
        Line::from(Span::styled("SPEEDRA / 2.0 LAB", h)),
        Line::from(state.source.label()),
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
type RealTerminal = Terminal<CrosstermBackend<Stdout>>;
fn results(
    terminal: &mut RealTerminal,
    stats: Stats,
    source: Source,
    cancel: Option<&AtomicBool>,
) -> io::Result<()> {
    let mut state = State {
        stats,
        page: 0,
        source,
    };
    loop {
        terminal.draw(|frame| draw(frame, &state))?;
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            break;
        }
        if event::poll(Duration::from_millis(100))?
            && let Event::Key(key) = event::read()?
            && state.key(key)
        {
            break;
        }
    }
    Ok(())
}
pub fn run(stats: Stats) -> io::Result<()> {
    let _guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    results(&mut terminal, stats, Source::Offline, None)
}

fn draw_running(frame: &mut Frame<'_>, port: u16, elapsed: Duration, stopping: bool) {
    let lines = [
        Line::from("SPEEDRA / 2.0 LAB"),
        Line::from(format!("LOCAL LOOPBACK: 127.0.0.1:{port}")),
        Line::from(if stopping {
            "Cancelling / cleaning up"
        } else {
            "Running iperf3 - awaiting final JSON"
        }),
        Line::from(format!(
            "Elapsed: {:.1} s (timeout: {} s)",
            elapsed.as_secs_f64(),
            runner::RUN_TIMEOUT.as_secs()
        )),
        Line::from("No live rate available with classic iperf3 JSON."),
        Line::from("q/Esc/Ctrl-C: cancel"),
    ];
    frame.render_widget(
        Paragraph::new(lines.to_vec()).block(Block::default().borders(Borders::ALL)),
        frame.area(),
    );
}

pub fn run_loopback(port: u16, cancel: Arc<AtomicBool>) -> Result<(), Box<dyn std::error::Error>> {
    let _guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    let started = Instant::now();
    let worker_cancel = Arc::clone(&cancel);
    let worker = thread::spawn(move || runner::run_loopback(port, &worker_cancel));
    let wait = (|| -> io::Result<()> {
        while !worker.is_finished() {
            terminal.draw(|frame| {
                draw_running(
                    frame,
                    port,
                    started.elapsed(),
                    cancel.load(Ordering::Acquire),
                )
            })?;
            if event::poll(Duration::from_millis(100))?
                && let Event::Key(key) = event::read()?
                && quit_key(key)
            {
                cancel.store(true, Ordering::Release);
            }
        }
        Ok(())
    })();
    // UI failure must cancel/reap the worker instead of leaving iperf3 running.
    if wait.is_err() {
        cancel.store(true, Ordering::Release);
    }
    let result = worker.join().map_err(|_| "Loopback worker panicked")?;
    wait?;
    let stats = result?;
    if cancel.load(Ordering::Acquire) {
        return Err(runner::RunError::Cancelled.into());
    }
    results(&mut terminal, stats, Source::Loopback(port), Some(&cancel))?;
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
            source: Source::Offline,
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
    #[test]
    fn running_and_live_results_have_distinct_truthful_provenance() {
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        t.draw(|frame| draw_running(frame, 5201, Duration::from_secs(1), false))
            .unwrap();
        let content: String = t
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(content.contains("LOCAL LOOPBACK: 127.0.0.1:5201"));
        assert!(content.contains("Elapsed: 1.0 s"));
        assert!(!content.contains("Throughput"));
        let mut s = state();
        s.source = Source::Loopback(5201);
        t.draw(|frame| draw(frame, &s)).unwrap();
        let content: String = t
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(content.contains("LIVE LOOPBACK (127.0.0.1:5201, not internet speed)"));
        assert!(!content.contains("OFFLINE FIXTURE"));
    }
}
