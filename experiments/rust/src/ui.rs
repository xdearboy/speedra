use crate::{
    menu::{Action, Menu},
    parser::{self, Source, Stats},
    runner,
};
use crossterm::{
    cursor::Show,
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    symbols::Marker,
    text::{Line, Span},
    widgets::{Axis, Block, Borders, Chart, Dataset, GraphType, Paragraph, Wrap},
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
    chart_max: f64,
    from_menu: bool,
}
impl State {
    fn new(stats: Stats, source: Source) -> Self {
        // Compute once per result; only the current four exact rows are plotted.
        let max = stats.intervals.iter().copied().fold(0.0_f64, f64::max);
        let chart_max = if max.is_finite() && max > 0.0 {
            max
        } else {
            1.0
        };
        Self {
            stats,
            page: 0,
            source,
            chart_max,
            from_menu: false,
        }
    }
    fn page_range(&self) -> std::ops::Range<usize> {
        let first = self.page * PER_PAGE;
        first..(first + PER_PAGE).min(self.stats.intervals.len())
    }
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
pub(crate) fn quit_key(key: KeyEvent) -> bool {
    key.kind == KeyEventKind::Press
        && (matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
            || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL)))
}
fn metric(value: f64) -> String {
    // Preserve positive tiny values and avoid huge fixed-point strings.
    if value != 0.0 && !(0.01..1_000_000.0).contains(&value.abs()) {
        format!("{value:.2e}")
    } else {
        format!("{value:.2}")
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ResultsLayout {
    Wide,
    Stacked,
    Compact,
}
fn results_layout(area: Rect) -> ResultsLayout {
    if area.width >= 76 && area.height >= 18 {
        ResultsLayout::Wide
    } else if area.width >= 44 && area.height >= 30 {
        ResultsLayout::Stacked
    } else {
        ResultsLayout::Compact
    }
}
fn summary_lines(state: &State, compact: bool) -> Vec<Line<'static>> {
    let stats = &state.stats;
    let highlight = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    let rtt = stats
        .rtt_ms
        .map_or_else(|| "n/a".into(), |value| format!("{} ms", metric(value)));
    let duration = metric(stats.seconds);
    let mut lines = vec![Line::from(Span::styled(
        format!("Throughput   {} Mbps", metric(stats.mbps)),
        highlight,
    ))];
    if compact {
        lines.extend([
            Line::from(format!("RTT {rtt} | Duration {duration} s")),
            Line::from(format!(
                "Bytes {} | Retrans {}",
                stats.bytes,
                stats.retransmits_text()
            )),
        ]);
    } else {
        lines.extend([
            Line::from(format!("RTT          {rtt}")),
            Line::from(format!("Bytes        {}", stats.bytes)),
            Line::from(format!("Duration     {duration} s")),
            Line::from(format!("Retransmits  {}", stats.retransmits_text())),
        ]);
    }
    lines.push(Line::from(format!(
        "Intervals ({} total) / page {} of {}",
        stats.intervals.len(),
        state.page + 1,
        state.pages()
    )));
    if stats.intervals.is_empty() {
        lines.push(Line::from("No recorded intervals"));
    }
    for i in state.page_range() {
        lines.push(Line::from(format!(
            "  #{}  {} Mbps",
            i + 1,
            metric(stats.intervals[i])
        )));
    }
    lines
}
#[derive(Debug)]
struct PagePlot {
    points: Vec<(f64, f64)>,
    x_bounds: [f64; 2],
    indices: Vec<String>,
}
fn page_plot(state: &State) -> Option<PagePlot> {
    let range = state.page_range();
    if range.is_empty() {
        return None;
    }
    let first = range.start + 1;
    let last = range.end;
    // Internal Y normalization prevents overflow/underflow in canvas pixel
    // arithmetic. Displayed labels are actual zero-to-global-max Mbps.
    let points = range
        .map(|i| ((i + 1) as f64, state.stats.intervals[i] / state.chart_max))
        .collect();
    let (x_bounds, indices) = if last == first {
        // Center the sole measured point with matching centered index label;
        // there is no invented next interval at the chart endpoint.
        (
            [first as f64 - 0.5, first as f64 + 0.5],
            vec![String::new(), format!("#{first}"), String::new()],
        )
    } else {
        (
            [first as f64, last as f64],
            vec![format!("#{first}"), format!("#{last}")],
        )
    };
    Some(PagePlot {
        points,
        x_bounds,
        indices,
    })
}
fn draw_chart(frame: &mut Frame<'_>, area: Rect, state: &State) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Interval chart (page) | Mbps ");
    let Some(plot) = page_plot(state) else {
        frame.render_widget(Paragraph::new("No recorded intervals").block(block), area);
        return;
    };
    let color = Style::default().fg(Color::Cyan);
    let axis = Style::default().fg(Color::DarkGray);
    let dataset = Dataset::default()
        .marker(Marker::Braille)
        .graph_type(if plot.points.len() > 1 {
            GraphType::Line
        } else {
            GraphType::Scatter
        })
        .style(color)
        .data(&plot.points);
    let chart = Chart::new(vec![dataset])
        .block(block)
        .x_axis(
            Axis::default()
                .style(axis)
                .bounds(plot.x_bounds)
                .labels(plot.indices),
        )
        .y_axis(
            Axis::default()
                .style(axis)
                .bounds([0.0, 1.0])
                .labels(["0".into(), metric(state.chart_max)]),
        );
    frame.render_widget(chart, area);
}
fn draw(frame: &mut Frame<'_>, state: &State) {
    let area = frame.area();
    if area.is_empty() {
        return;
    }
    let mode = results_layout(area);
    let source = match state.source {
        Source::Loopback(port) if mode == ResultsLayout::Compact => {
            format!("LIVE LOOPBACK 127.0.0.1:{port}\nnot internet speed")
        }
        source => source.label(),
    };
    let source_height = if !source.contains('\n') && source.len() <= usize::from(area.width) {
        1
    } else {
        2
    };
    let [title, provenance, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(source_height),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new("SPEEDRA / 2.0 LAB").style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        title,
    );
    frame.render_widget(Paragraph::new(source).wrap(Wrap { trim: true }), provenance);
    let compact = mode == ResultsLayout::Compact;
    let summary = Paragraph::new(summary_lines(state, compact));
    match mode {
        ResultsLayout::Wide => {
            let [summary_area, chart_area] =
                Layout::horizontal([Constraint::Length(38), Constraint::Min(0)]).areas(body);
            frame.render_widget(
                summary.block(Block::default().borders(Borders::ALL).title(" Results ")),
                summary_area,
            );
            draw_chart(frame, chart_area, state);
        }
        ResultsLayout::Stacked => {
            let [summary_area, chart_area] =
                Layout::vertical([Constraint::Length(12), Constraint::Min(0)]).areas(body);
            frame.render_widget(
                summary.block(Block::default().borders(Borders::ALL).title(" Results ")),
                summary_area,
            );
            draw_chart(frame, chart_area, state);
        }
        ResultsLayout::Compact => frame.render_widget(summary, body),
    }
    let hint = if state.from_menu {
        "Arrows: page | Esc: menu | q: quit"
    } else if compact {
        "Arrows: page | q/Esc: quit | resize"
    } else {
        "Left/Right: page | q/Esc: quit"
    };
    frame.render_widget(
        Paragraph::new(hint).style(Style::default().fg(Color::DarkGray)),
        footer,
    );
}
// Restores the terminal on setup errors, draw errors and unwinding.
struct TerminalGuard;
impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let guard = Self;
        execute!(stdout(), EnterAlternateScreen)?;
        // Crossterm's legacy Windows backend explicitly returns Unsupported.
        // Preserve the typed-key workflow there instead of failing to open TUI.
        if let Err(err) = execute!(stdout(), EnableBracketedPaste)
            && err.kind() != io::ErrorKind::Unsupported
        {
            return Err(err);
        }
        Ok(guard)
    }
}
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(stdout(), DisableBracketedPaste);
        let _ = execute!(stdout(), LeaveAlternateScreen, Show);
        let _ = disable_raw_mode();
    }
}
type RealTerminal = Terminal<CrosstermBackend<Stdout>>;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Navigation {
    Back,
    Quit,
}

fn result_key(state: &mut State, key: KeyEvent) -> Option<Navigation> {
    if state.from_menu && key.kind == KeyEventKind::Press && key.code == KeyCode::Esc {
        Some(Navigation::Back)
    } else if state.key(key) {
        Some(Navigation::Quit)
    } else {
        None
    }
}

fn results(
    terminal: &mut RealTerminal,
    stats: Stats,
    source: Source,
    signal: Option<&AtomicBool>,
    from_menu: bool,
) -> io::Result<Navigation> {
    let mut state = State::new(stats, source);
    state.from_menu = from_menu;
    loop {
        terminal.draw(|frame| draw(frame, &state))?;
        if signal.is_some_and(|c| c.load(Ordering::Acquire)) {
            return Ok(Navigation::Quit);
        }
        if event::poll(Duration::from_millis(100))?
            && let Event::Key(key) = event::read()?
            && let Some(navigation) = result_key(&mut state, key)
        {
            return Ok(navigation);
        }
    }
}
pub fn run(stats: Stats) -> io::Result<()> {
    let _guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    results(&mut terminal, stats, Source::Offline, None, false)?;
    Ok(())
}

fn draw_running(
    frame: &mut Frame<'_>,
    port: u16,
    elapsed: Duration,
    stopping: bool,
    from_menu: bool,
) {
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
        Line::from(if from_menu {
            "Esc: cancel/back | q/Ctrl-C: quit"
        } else {
            "q/Esc/Ctrl-C: cancel"
        }),
    ];
    frame.render_widget(
        Paragraph::new(lines.to_vec()).block(Block::default().borders(Borders::ALL)),
        frame.area(),
    );
}

enum WorkOutcome {
    Complete(Stats),
    Failed(runner::RunError),
    Back,
    Quit,
}

fn running_key(key: KeyEvent, from_menu: bool) -> Option<Navigation> {
    if !quit_key(key) {
        None
    } else if from_menu && key.code == KeyCode::Esc {
        Some(Navigation::Back)
    } else {
        Some(Navigation::Quit)
    }
}

// Each test owns a fresh local cancellation flag. The external SIGINT flag
// belongs to the whole UI session and must never be cleared for a new run.
fn run_worker(
    terminal: &mut RealTerminal,
    port: u16,
    signal: &AtomicBool,
    from_menu: bool,
) -> Result<WorkOutcome, Box<dyn std::error::Error>> {
    if signal.load(Ordering::Acquire) {
        return Ok(WorkOutcome::Quit);
    }
    let started = Instant::now();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let worker = thread::spawn(move || runner::run_loopback(port, &worker_cancel));
    let mut navigation = None;
    let wait = (|| -> io::Result<()> {
        while !worker.is_finished() {
            if signal.load(Ordering::Acquire) {
                navigation = Some(Navigation::Quit);
                cancel.store(true, Ordering::Release);
            }
            terminal.draw(|frame| {
                draw_running(
                    frame,
                    port,
                    started.elapsed(),
                    cancel.load(Ordering::Acquire),
                    from_menu,
                )
            })?;
            if event::poll(Duration::from_millis(100))?
                && let Event::Key(key) = event::read()?
                && let Some(next) = running_key(key, from_menu)
            {
                if navigation != Some(Navigation::Quit) {
                    navigation = Some(next);
                }
                cancel.store(true, Ordering::Release);
            }
        }
        Ok(())
    })();
    // Always join before displaying menu/results or permitting a repeat, even
    // on event/draw errors. A cleanup failure is fatal, not an invitation to retry.
    if wait.is_err() {
        cancel.store(true, Ordering::Release);
    }
    let result = worker.join().map_err(|_| "Loopback worker panicked")?;
    if matches!(&result, Err(runner::RunError::Cleanup(_))) {
        return Err(result.unwrap_err().into());
    }
    wait?;
    if signal.load(Ordering::Acquire) {
        navigation = Some(Navigation::Quit);
    }
    Ok(finish_work(result, navigation))
}

// Cancellation wins over a concurrently completed measurement. Never display
// stale rates when the user has left the running screen.
fn finish_work(
    result: Result<Stats, runner::RunError>,
    navigation: Option<Navigation>,
) -> WorkOutcome {
    match navigation {
        Some(Navigation::Back) => WorkOutcome::Back,
        Some(Navigation::Quit) => WorkOutcome::Quit,
        None => match result {
            Ok(stats) => WorkOutcome::Complete(stats),
            Err(err) => WorkOutcome::Failed(err),
        },
    }
}

pub fn run_loopback(port: u16, signal: Arc<AtomicBool>) -> Result<(), Box<dyn std::error::Error>> {
    let _guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    match run_worker(&mut terminal, port, &signal, false)? {
        WorkOutcome::Complete(stats) => {
            results(
                &mut terminal,
                stats,
                Source::Loopback(port),
                Some(&signal),
                false,
            )?;
            Ok(())
        }
        WorkOutcome::Failed(err) => Err(err.into()),
        WorkOutcome::Back | WorkOutcome::Quit => Err(runner::RunError::Cancelled.into()),
    }
}

pub fn interactive(signal: Arc<AtomicBool>) -> Result<(), Box<dyn std::error::Error>> {
    let _guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    let mut menu = Menu::default();
    loop {
        if signal.load(Ordering::Acquire) {
            return Ok(());
        }
        terminal.draw(|frame| menu.draw(frame))?;
        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        match menu.event(event::read()?) {
            Action::None => {}
            Action::Quit => return Ok(()),
            Action::Offline => {
                let stats = parser::parse(include_bytes!("../fixtures/offline.json"))?;
                if results(&mut terminal, stats, Source::Offline, Some(&signal), true)?
                    == Navigation::Quit
                {
                    return Ok(());
                }
            }
            Action::Loopback(port) => match run_worker(&mut terminal, port, &signal, true)? {
                WorkOutcome::Complete(stats) => {
                    if results(
                        &mut terminal,
                        stats,
                        Source::Loopback(port),
                        Some(&signal),
                        true,
                    )? == Navigation::Quit
                    {
                        return Ok(());
                    }
                }
                WorkOutcome::Back => menu.notice("Cancelled; no result. Choose a mode to retry."),
                WorkOutcome::Quit => return Ok(()),
                WorkOutcome::Failed(err) => menu.notice(err.to_string()),
            },
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    fn state() -> State {
        State::new(
            crate::parser::parse(include_bytes!("../fixtures/offline.json")).unwrap(),
            Source::Offline,
        )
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
        t.draw(|frame| draw_running(frame, 5201, Duration::from_secs(1), false, false))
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
    fn screen(terminal: &Terminal<TestBackend>) -> String {
        let buffer = terminal.backend().buffer();
        buffer
            .content()
            .chunks(usize::from(buffer.area.width))
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }
    fn render_state(state: &State, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| draw(frame, state)).unwrap();
        screen(&terminal)
    }
    fn has_chart_points(screen: &str) -> bool {
        screen
            .chars()
            .any(|ch| ('\u{2801}'..='\u{28ff}').contains(&ch))
    }
    #[test]
    fn responsive_chart_and_compact_results_show_actual_data() {
        let s = state();
        for (width, height) in [(80, 24), (120, 40), (60, 35)] {
            let rendered = render_state(&s, width, height);
            assert!(rendered.contains("OFFLINE FIXTURE"));
            assert!(rendered.contains("118.00 Mbps"));
            assert!(rendered.contains("#1  105.00 Mbps"));
            assert!(rendered.contains("#4  130.00 Mbps"));
            assert!(rendered.contains("Interval chart (page)"), "{rendered}");
            assert!(
                rendered.contains("Interval chart (page) | Mbps"),
                "{rendered}"
            );
            assert!(has_chart_points(&rendered), "{rendered}");
        }
        let compact = render_state(&s, 40, 12);
        assert!(compact.contains("OFFLINE FIXTURE"), "{compact}");
        assert!(compact.contains("118.00 Mbps"));
        assert!(compact.contains("12.75 ms"));
        assert!(compact.contains("Duration 5.00 s"));
        assert!(compact.contains("Bytes 73750000"));
        assert!(compact.contains("#1  105.00 Mbps"));
        assert!(compact.contains("#4  130.00 Mbps"), "{compact}");
        assert!(compact.contains("q/Esc: quit"));
        assert!(!compact.contains("Interval chart"));
        assert!(!has_chart_points(&compact));
        let mut live = state();
        live.source = Source::Loopback(5201);
        let small_live = render_state(&live, 40, 12);
        assert!(small_live.contains("LIVE LOOPBACK"));
        assert!(small_live.contains("not internet speed"));
        assert!(small_live.contains("#4  130.00 Mbps"), "{small_live}");
        assert!(!small_live.contains("OFFLINE FIXTURE"));
        let _very_small = render_state(&s, 8, 3);
    }
    #[test]
    fn plot_uses_original_page_indices_and_one_scale_across_pages() {
        let mut s = state();
        let first = page_plot(&s).unwrap();
        assert_eq!(s.chart_max, 130.0);
        assert_eq!(first.x_bounds, [1.0, 4.0]);
        assert_eq!(first.indices, ["#1", "#4"]);
        assert_eq!(first.points.len(), 4);
        for (index, point) in first.points.iter().enumerate() {
            assert_eq!(point.0, (index + 1) as f64);
            assert_eq!(point.1, s.stats.intervals[index] / 130.0);
        }
        s.next();
        assert_eq!(s.chart_max, 130.0);
        let second = page_plot(&s).unwrap();
        assert_eq!(second.x_bounds, [4.5, 5.5]);
        assert_eq!(second.indices, ["", "#5", ""]);
        assert_eq!(second.points, vec![(5.0, 125.0 / 130.0)]);
        let rendered = render_state(&s, 80, 24);
        assert!(has_chart_points(&rendered), "{rendered}");
        assert!(rendered.contains("#5  125.00 Mbps"));
        assert!(!rendered.contains("#1  105.00 Mbps"));
    }
    #[test]
    fn plot_bounds_are_finite_for_zero_equal_empty_tiny_and_large_values() {
        for samples in [
            vec![],
            vec![0.0; 4],
            vec![5.25; 4],
            vec![f64::from_bits(1), f64::MIN_POSITIVE],
            vec![0.0, f64::MAX / 1e6],
        ] {
            let mut stats = state().stats;
            stats.intervals = samples.clone();
            let s = State::new(stats, Source::Offline);
            assert!(s.chart_max.is_finite() && s.chart_max > 0.0);
            let rendered = render_state(&s, 120, 40);
            if samples.is_empty() {
                assert!(page_plot(&s).is_none());
                assert!(rendered.contains("No recorded intervals"));
                assert!(!has_chart_points(&rendered));
            } else {
                let plot = page_plot(&s).unwrap();
                assert!(
                    plot.x_bounds[0].is_finite()
                        && plot.x_bounds[1].is_finite()
                        && plot.x_bounds[0] < plot.x_bounds[1]
                );
                assert_eq!(plot.points.len(), samples.len());
                for ((i, y), sample) in plot.points.iter().zip(&samples) {
                    assert!(i.is_finite() && y.is_finite() && (0.0..=1.0).contains(y));
                    assert_eq!(*y, *sample / s.chart_max);
                }
                assert!(has_chart_points(&rendered), "{rendered}");
            }
        }
        assert_ne!(metric(f64::from_bits(1)), "0.00");
    }
    #[test]
    fn resize_preserves_page_and_exact_interval_provider() {
        let mut s = state();
        let mut t = Terminal::new(TestBackend::new(120, 40)).unwrap();
        t.draw(|frame| draw(frame, &s)).unwrap();
        assert!(screen(&t).contains("Interval chart"));
        s.key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        t.backend_mut().resize(40, 12);
        t.draw(|frame| draw(frame, &s)).unwrap();
        assert_eq!(s.page, 1);
        let compact = screen(&t);
        assert!(compact.contains("#5  125.00 Mbps"));
        assert!(!compact.contains("#1  105.00 Mbps"));
        assert!(!compact.contains("Interval chart"));
        t.backend_mut().resize(80, 24);
        t.draw(|frame| draw(frame, &s)).unwrap();
        let resized = screen(&t);
        assert!(resized.contains("#5  125.00 Mbps"));
        assert!(resized.contains("Interval chart"));
        s.key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        t.draw(|frame| draw(frame, &s)).unwrap();
        let first = screen(&t);
        assert!(first.contains("#1  105.00 Mbps"));
        assert!(!first.contains("#5  125.00 Mbps"));
    }
    #[test]
    fn menu_result_back_and_running_cancel_are_distinct_from_quit() {
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        let q = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let mut s = state();
        assert_eq!(result_key(&mut s, esc), Some(Navigation::Quit));
        s.from_menu = true;
        assert_eq!(result_key(&mut s, esc), Some(Navigation::Back));
        assert_eq!(result_key(&mut s, q), Some(Navigation::Quit));
        assert_eq!(result_key(&mut s, ctrl_c), Some(Navigation::Quit));
        assert_eq!(running_key(esc, true), Some(Navigation::Back));
        assert_eq!(running_key(esc, false), Some(Navigation::Quit));
        assert_eq!(running_key(ctrl_c, true), Some(Navigation::Quit));
        assert_eq!(
            running_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), true),
            None
        );
    }
    #[test]
    fn completed_measurement_is_discarded_on_back_or_quit() {
        assert!(matches!(
            finish_work(Ok(state().stats), Some(Navigation::Back)),
            WorkOutcome::Back
        ));
        assert!(matches!(
            finish_work(Ok(state().stats), Some(Navigation::Quit)),
            WorkOutcome::Quit
        ));
        assert!(matches!(
            finish_work(Err(runner::RunError::Timeout), None),
            WorkOutcome::Failed(runner::RunError::Timeout)
        ));
        assert!(matches!(
            finish_work(Ok(state().stats), None),
            WorkOutcome::Complete(_)
        ));
        assert!(matches!(
            finish_work(Err(runner::RunError::Cancelled), Some(Navigation::Back)),
            WorkOutcome::Back
        ));
    }
}
