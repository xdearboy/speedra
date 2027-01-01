use crate::{
    export::Report,
    export_file,
    menu::{Action, Menu},
    parser::{self, Direction, Source, Stats},
    runner::{self, LiveProgress, StreamMode},
    stream::Sample,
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
        format!("Throughput   {} Mbps (sender)", metric(stats.mbps)),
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
    let intervals_label = if matches!(state.source, Source::Loopback(..)) {
        "Client intervals"
    } else {
        "Intervals"
    };
    lines.push(Line::from(format!(
        "{intervals_label}: {} | page {}/{}",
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
            stats.interval_indices[i],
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
fn plot_samples(samples: impl Iterator<Item = (usize, f64)>, chart_max: f64) -> Option<PagePlot> {
    // Normalize Y internally to keep pixel arithmetic bounded; labels show
    // actual Mbps. Each X coordinate is the original interval ordinal.
    let points: Vec<_> = samples
        .map(|(i, mbps)| (i as f64, mbps / chart_max))
        .collect();
    let first = points.first()?.0;
    let last = points.last()?.0;
    let (x_bounds, indices) = if first == last {
        (
            [first - 0.5, first + 0.5],
            vec![String::new(), format!("#{}", first as usize), String::new()],
        )
    } else {
        (
            [first, last],
            vec![
                format!("#{}", first as usize),
                format!("#{}", last as usize),
            ],
        )
    };
    Some(PagePlot {
        points,
        x_bounds,
        indices,
    })
}
fn page_plot(state: &State) -> Option<PagePlot> {
    plot_samples(
        state
            .page_range()
            .map(|i| (state.stats.interval_indices[i], state.stats.intervals[i])),
        state.chart_max,
    )
}
fn draw_plot(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    chart_max: f64,
    plot: Option<PagePlot>,
) {
    let block = Block::default().borders(Borders::ALL).title(title);
    let Some(plot) = plot else {
        frame.render_widget(Paragraph::new("No recorded intervals").block(block), area);
        return;
    };
    let axis = Style::default().fg(Color::DarkGray);
    // Do not connect samples across an omitted warm-up interval.
    let contiguous = plot
        .points
        .windows(2)
        .all(|pair| pair[1].0 - pair[0].0 == 1.0);
    let dataset = Dataset::default()
        .marker(Marker::Braille)
        .graph_type(if contiguous && plot.points.len() > 1 {
            GraphType::Line
        } else {
            GraphType::Scatter
        })
        .style(Style::default().fg(Color::Cyan))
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
                .labels(["0".into(), metric(chart_max)]),
        );
    frame.render_widget(chart, area);
}
fn draw_chart(frame: &mut Frame<'_>, area: Rect, state: &State) {
    draw_plot(
        frame,
        area,
        " Interval chart (page) | Mbps ",
        state.chart_max,
        page_plot(state),
    );
}
fn draw(frame: &mut Frame<'_>, state: &State) {
    let area = frame.area();
    if area.is_empty() {
        return;
    }
    let mode = results_layout(area);
    let source = match state.source {
        Source::Loopback(port, direction) if mode == ResultsLayout::Compact => {
            format!(
                "LIVE LOOPBACK 127.0.0.1:{port} {}\n{} | not internet speed",
                direction.label(),
                direction.flow()
            )
        }
        Source::Offline => format!(
            "{} | Direction: {}",
            Source::Offline.label(),
            state
                .stats
                .direction
                .map_or("unspecified", Direction::label)
        ),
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
    let hint = if !export_file::usable(area.width, area.height) {
        "Resize for save | q/Esc: quit"
    } else if state.from_menu {
        "Arrows: page | s: save | Esc: menu | q"
    } else if compact {
        "s: save | q/Esc: quit | resize | arrows"
    } else {
        "Arrows: page | s: save | q/Esc: quit"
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
        {
            let size = terminal.size()?;
            if export_file::open_key(key) && export_file::usable(size.width, size.height) {
                let report = match source {
                    Source::Offline => Report::offline(&state.stats),
                    Source::Loopback(_, direction) => {
                        Report::loopback_complete(direction, &state.stats)
                    }
                };
                if export_file::dialog(terminal, &report, signal)? {
                    return Ok(Navigation::Quit);
                }
            } else if let Some(navigation) = result_key(&mut state, key) {
                return Ok(navigation);
            }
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
    target: (u16, Direction, bool),
    elapsed: Duration,
    stopping: bool,
    from_menu: bool,
    mode: StreamMode,
    samples: &[Sample],
) {
    let (port, direction, dual) = target;
    let highlight = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    let compact = frame.area().width < 64;
    let mut lines = vec![Line::from(if dual {
        match direction {
            Direction::Download => "SPEEDRA / BOTH 1/2: DOWNLOAD",
            Direction::Upload => "SPEEDRA / BOTH 2/2: UPLOAD",
        }
    } else {
        "SPEEDRA / 2.0 LAB"
    })];
    if compact {
        lines.extend([
            Line::from(format!("LOCAL LOOPBACK: 127.0.0.1:{port}")),
            Line::from(format!("{} ({})", direction.label(), direction.flow())),
        ]);
    } else {
        lines.push(Line::from(format!(
            "LOCAL LOOPBACK: 127.0.0.1:{port} | {} ({})",
            direction.label(),
            direction.flow()
        )));
    }
    lines.push(Line::from(if stopping {
        "Cancelling / cleaning up"
    } else {
        match (mode, compact) {
            (StreamMode::Probing, _) => "Checking local iperf3 capabilities",
            (StreamMode::Classic, true) => "Running iperf3 - final JSON only",
            (StreamMode::Classic, false) => "Running iperf3 - awaiting final JSON",
            (StreamMode::Streaming, true) => "Running iperf3 - interval events",
            (StreamMode::Streaming, false) => "Running iperf3 - actual interval events",
        }
    }));
    lines.push(Line::from(if compact {
        format!(
            "Elapsed: {:.1}s incl probe; test max {}s",
            elapsed.as_secs_f64(),
            runner::RUN_TIMEOUT.as_secs()
        )
    } else {
        format!(
            "Elapsed: {:.1} s (includes capability probe; test timeout: {} s)",
            elapsed.as_secs_f64(),
            runner::RUN_TIMEOUT.as_secs()
        )
    }));
    let chart_visible = !stopping
        && mode == StreamMode::Streaming
        && !samples.is_empty()
        && frame.area().width >= 44
        && frame.area().height >= 16;
    if stopping {
        lines.push(Line::from("No final result; waiting for cleanup."));
    } else {
        match mode {
            StreamMode::Probing => lines.push(Line::from("No test connected yet.")),
            StreamMode::Classic => lines.push(Line::from(if compact {
                "No live rate; classic JSON."
            } else {
                "No live rate available with classic iperf3 JSON."
            })),
            StreamMode::Streaming => {
                if let Some(last) = samples.last() {
                    lines.push(Line::styled(
                        if compact {
                            format!("Client avg: #{} {} Mbps", last.index, metric(last.mbps))
                        } else {
                            format!(
                                "Latest interval avg: #{} {} Mbps (client)",
                                last.index,
                                metric(last.mbps)
                            )
                        },
                        highlight,
                    ));
                    lines.push(Line::from(format!(
                        "Measured intervals: {} | provisional",
                        samples.len()
                    )));
                } else {
                    lines.push(Line::from(if compact {
                        "Waiting for first actual interval."
                    } else {
                        "Waiting for first actual interval event."
                    }));
                }
            }
        }
    }
    lines.push(Line::from(if from_menu {
        "Esc: cancel/back | q/Ctrl-C: quit"
    } else {
        "q/Esc/Ctrl-C: cancel"
    }));
    let block = Block::default().borders(Borders::ALL);
    if chart_visible {
        let [status, chart] = Layout::vertical([
            Constraint::Length(if compact { 10 } else { 9 }),
            Constraint::Min(0),
        ])
        .areas(frame.area());
        frame.render_widget(Paragraph::new(lines).block(block), status);
        let max = samples.iter().map(|s| s.mbps).fold(0.0_f64, f64::max);
        let chart_max = if max > 0.0 { max } else { 1.0 };
        let latest = &samples[samples.len().saturating_sub(PER_PAGE)..];
        draw_plot(
            frame,
            chart,
            " Live intervals (last four) | Mbps ",
            chart_max,
            plot_samples(latest.iter().map(|s| (s.index, s.mbps)), chart_max),
        );
    } else {
        frame.render_widget(Paragraph::new(lines).block(block), frame.area());
    }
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
    direction: Direction,
    signal: &AtomicBool,
    from_menu: bool,
    dual: bool,
) -> Result<WorkOutcome, runner::RunError> {
    if signal.load(Ordering::Acquire) {
        return Ok(WorkOutcome::Quit);
    }
    let started = Instant::now();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let progress = Arc::new(LiveProgress::default());
    let worker_progress = Arc::clone(&progress);
    let worker = thread::spawn(move || {
        runner::run_live_loopback(port, direction, &worker_cancel, &worker_progress)
    });
    let mut samples = Vec::new();
    let mut navigation = None;
    let wait = (|| -> io::Result<()> {
        while !worker.is_finished() {
            if signal.load(Ordering::Acquire) {
                navigation = Some(Navigation::Quit);
                cancel.store(true, Ordering::Release);
            }
            let mode = progress.snapshot(&mut samples);
            terminal.draw(|frame| {
                draw_running(
                    frame,
                    (port, direction, dual),
                    started.elapsed(),
                    cancel.load(Ordering::Acquire),
                    from_menu,
                    mode,
                    &samples,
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
    let result = worker
        .join()
        .map_err(|_| runner::RunError::Io(io::Error::other("Loopback worker panicked")))?;
    if matches!(&result, Err(runner::RunError::Cleanup(_))) {
        return Err(result.unwrap_err());
    }
    wait.map_err(runner::RunError::Io)?;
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

pub fn run_loopback(
    port: u16,
    direction: Direction,
    signal: Arc<AtomicBool>,
) -> Result<(), Box<dyn std::error::Error>> {
    let _guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    match run_worker(&mut terminal, port, direction, &signal, false, false)? {
        WorkOutcome::Complete(stats) => {
            results(
                &mut terminal,
                stats,
                Source::Loopback(port, direction),
                Some(&signal),
                false,
            )?;
            Ok(())
        }
        WorkOutcome::Failed(err) => Err(err.into()),
        WorkOutcome::Back | WorkOutcome::Quit => Err(runner::RunError::Cancelled.into()),
    }
}

type DualUiResult = runner::DualResult<runner::RunError>;

fn dual_workers(
    terminal: &mut RealTerminal,
    port: u16,
    signal: &AtomicBool,
    from_menu: bool,
) -> (DualUiResult, Option<Navigation>, bool) {
    let mut navigation = None;
    let mut fatal = false;
    let result = runner::run_both_with(|direction| {
        // Check the external signal and any queued cancellation before the
        // next leg. Each earlier worker has already been joined.
        if signal.load(Ordering::Acquire) {
            navigation = Some(Navigation::Quit);
            return Err(runner::RunError::Cancelled);
        }
        if direction == Direction::Upload {
            let pending = (|| -> io::Result<Option<Navigation>> {
                // Drain queued resize/key events; do not start a second
                // leg behind a pending cancel key or an unbounded event flood.
                for _ in 0..32 {
                    if !event::poll(Duration::ZERO)? {
                        return Ok(None);
                    }
                    if let Event::Key(key) = event::read()?
                        && let Some(next) = running_key(key, from_menu)
                    {
                        return Ok(Some(next));
                    }
                }
                Ok(Some(if from_menu {
                    Navigation::Back
                } else {
                    Navigation::Quit
                }))
            })();
            match pending {
                Ok(Some(next)) => {
                    navigation = Some(next);
                    return Err(runner::RunError::Cancelled);
                }
                Ok(None) => {}
                Err(err) => {
                    fatal = true;
                    return Err(runner::RunError::Io(err));
                }
            }
        }
        match run_worker(terminal, port, direction, signal, from_menu, true) {
            Ok(WorkOutcome::Complete(stats)) => Ok(stats),
            Ok(WorkOutcome::Failed(err)) => Err(err),
            Ok(WorkOutcome::Back) => {
                navigation = Some(Navigation::Back);
                Err(runner::RunError::Cancelled)
            }
            Ok(WorkOutcome::Quit) => {
                navigation = Some(Navigation::Quit);
                Err(runner::RunError::Cancelled)
            }
            Err(err) => {
                fatal = true;
                Err(err)
            }
        }
    });
    (result, navigation, fatal)
}

fn draw_dual<E: std::fmt::Display>(
    frame: &mut Frame<'_>,
    port: u16,
    result: &runner::DualResult<E>,
    selected: Direction,
) {
    let area = frame.area();
    if area.is_empty() {
        return;
    }
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);
    let status = if result.complete() {
        "Complete"
    } else if result.download.is_some() {
        "Partial / incomplete"
    } else {
        "Failed / incomplete"
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(format!("DUAL LOOPBACK 127.0.0.1:{port}")),
            Line::from("Not internet speed | sender results"),
            Line::from(format!("Status: {status}")),
        ]),
        header,
    );
    let mut lines = Vec::new();
    for (direction, stats) in [
        (Direction::Download, &result.download),
        (Direction::Upload, &result.upload),
    ] {
        let label = if direction == selected { ">" } else { " " };
        if let Some(stats) = stats {
            lines.push(Line::from(format!(
                "{label} {}: {} Mbps (sender)",
                direction.label(),
                metric(stats.mbps)
            )));
            lines.push(Line::from(format!(
                "  RTT {} | {} s",
                stats.rtt_text(),
                metric(stats.seconds)
            )));
        } else if let Some((failed, err)) = &result.failure
            && *failed == direction
        {
            lines.push(Line::from(format!(
                "{label} {}: incomplete",
                direction.label()
            )));
            lines.push(Line::from(format!("  {err}")));
        } else {
            lines.push(Line::from(format!(
                "{label} {}: not started",
                direction.label()
            )));
        }
    }
    let chosen = match selected {
        Direction::Download => &result.download,
        Direction::Upload => &result.upload,
    };
    if area.width >= 76 && area.height >= 18 {
        let [summary, chart] =
            Layout::horizontal([Constraint::Length(44), Constraint::Min(0)]).areas(body);
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), summary);
        if let Some(stats) = chosen {
            let max = stats.intervals.iter().copied().fold(0.0_f64, f64::max);
            let max = if max > 0.0 { max } else { 1.0 };
            draw_plot(
                frame,
                chart,
                &format!(" {} client intervals | Mbps ", selected.label()),
                max,
                plot_samples(
                    stats
                        .interval_indices
                        .iter()
                        .copied()
                        .zip(stats.intervals.iter().copied())
                        .take(PER_PAGE),
                    max,
                ),
            );
        } else {
            frame.render_widget(Paragraph::new("No completed intervals"), chart);
        }
    } else {
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), body);
    }
    frame.render_widget(
        Paragraph::new(
            if result.download.is_some() && export_file::usable(area.width, area.height) {
                "Arrows: chart | s: save | Esc: back | q"
            } else {
                "Arrows: chart | Esc: back | q: quit"
            },
        ),
        footer,
    );
}
fn dual_results(
    terminal: &mut RealTerminal,
    port: u16,
    result: &DualUiResult,
    signal: &AtomicBool,
    from_menu: bool,
) -> io::Result<Navigation> {
    let mut selected = Direction::Download;
    loop {
        terminal.draw(|frame| draw_dual(frame, port, result, selected))?;
        if signal.load(Ordering::Acquire) {
            return Ok(Navigation::Quit);
        }
        if event::poll(Duration::from_millis(100))?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            let size = terminal.size()?;
            if result.download.is_some()
                && export_file::open_key(key)
                && export_file::usable(size.width, size.height)
                && export_file::dialog(terminal, &Report::both(result), Some(signal))?
            {
                return Ok(Navigation::Quit);
            }
            if key.code == KeyCode::Esc && from_menu {
                return Ok(Navigation::Back);
            }
            if quit_key(key) {
                return Ok(Navigation::Quit);
            }
            if matches!(
                key.code,
                KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down
            ) {
                selected = if selected == Direction::Download {
                    Direction::Upload
                } else {
                    Direction::Download
                };
            }
        }
    }
}
pub fn run_both(port: u16, signal: Arc<AtomicBool>) -> Result<(), Box<dyn std::error::Error>> {
    let _guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    let (result, navigation, fatal) = dual_workers(&mut terminal, port, &signal, false);
    if !fatal && navigation != Some(Navigation::Quit) {
        dual_results(&mut terminal, port, &result, &signal, false)?;
    }
    if result.complete() {
        Ok(())
    } else {
        Err(result.summary(port).into())
    }
}

pub fn interactive(
    signal: Arc<AtomicBool>,
    profile_file: Option<&std::path::Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    // Caller has already validated TTY. Configuration only writes on an
    // explicitly confirmed profile save; malformed data cannot block manual tests.
    let mut store = crate::profiles::read_menu(profile_file);
    let mut menu = Menu::with_profiles(match &store {
        Ok(store) => Ok(store.profiles.clone()),
        Err(_) => Err("profile store unavailable".into()),
    });
    let _guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    loop {
        if signal.load(Ordering::Acquire) {
            return Ok(());
        }
        // Before restoring a usable view, drain already queued hidden-view
        // keys with the reducer still locked. In particular a queued Enter
        // from before resize must not start a newly visible selection.
        let size = terminal.size()?;
        if menu.awaiting_usable_render(size.width, size.height) && event::poll(Duration::ZERO)? {
            let queued = event::read()?;
            let actual = terminal.size()?;
            if menu.event(queued, actual.width, actual.height) == Action::Quit {
                return Ok(());
            }
            continue;
        }
        terminal.draw(|frame| menu.draw(frame))?;
        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        let event = event::read()?;
        // Backend size is queried after reading the event, not inferred from
        // the most recently queued resize or the previous rendered frame.
        let size = terminal.size()?;
        match menu.event(event, size.width, size.height) {
            Action::None => {}
            Action::Quit => return Ok(()),
            Action::SaveProfile => {
                if let Some(profile) = menu.pending_profile() {
                    let saved = match store.as_mut() {
                        Ok(store) => store.save(profile).ok().map(|()| store.profiles.clone()),
                        _ => None,
                    };
                    menu.finish_save(saved);
                }
            }
            Action::Offline => {
                let stats = parser::parse(include_bytes!("../fixtures/offline.json"))?;
                if results(&mut terminal, stats, Source::Offline, Some(&signal), true)?
                    == Navigation::Quit
                {
                    return Ok(());
                }
            }
            Action::Both(port) => {
                let (result, navigation, fatal) = dual_workers(&mut terminal, port, &signal, true);
                if fatal {
                    return Err(result.summary(port).into());
                }
                if navigation == Some(Navigation::Quit) {
                    if result.download.is_some() {
                        return Err(result.summary(port).into());
                    }
                    return Ok(());
                }
                if dual_results(&mut terminal, port, &result, &signal, true)? == Navigation::Quit {
                    return Ok(());
                }
                menu.notice(if result.complete() {
                    "Both directions complete"
                } else {
                    "Dual test incomplete"
                });
            }
            Action::Loopback(port, direction) => {
                match run_worker(&mut terminal, port, direction, &signal, true, false)? {
                    WorkOutcome::Complete(stats) => {
                        if results(
                            &mut terminal,
                            stats,
                            Source::Loopback(port, direction),
                            Some(&signal),
                            true,
                        )? == Navigation::Quit
                        {
                            return Ok(());
                        }
                    }
                    WorkOutcome::Back => {
                        menu.notice("Cancelled; no result. Choose a mode to retry.")
                    }
                    WorkOutcome::Quit => return Ok(()),
                    WorkOutcome::Failed(err) => menu.notice(err.to_string()),
                }
            }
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
    fn dual_card_shows_separate_complete_and_partial_metrics_on_small_and_wide_terminals() {
        let fixture = || parser::parse(include_bytes!("../fixtures/offline.json")).unwrap();
        let full = runner::run_both_with(|_| Ok::<_, runner::RunError>(fixture()));
        let partial = runner::run_both_with(|dir| {
            if dir == Direction::Download {
                Ok(fixture())
            } else {
                Err(runner::RunError::Cancelled)
            }
        });
        for (width, height) in [(40, 12), (80, 24), (120, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|f| draw_dual(f, 5201, &full, Direction::Upload))
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(text.contains("Status: Complete"));
            assert!(text.contains("Download: 118.00 Mbps"));
            assert!(text.contains("Upload: 118.00 Mbps"));
            terminal
                .draw(|f| draw_dual(f, 5201, &partial, Direction::Download))
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(text.contains("Status: Partial / incomplete"));
            assert!(text.contains("Download: 118.00 Mbps"));
            assert!(text.contains("Upload: incomplete"));
            assert!(!text.contains("Upload: 118.00 Mbps"));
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
        t.draw(|frame| {
            draw_running(
                frame,
                (5201, Direction::Upload, false),
                Duration::from_secs(1),
                false,
                false,
                StreamMode::Classic,
                &[],
            )
        })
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
        s.source = Source::Loopback(5201, Direction::Upload);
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
        live.source = Source::Loopback(5201, Direction::Upload);
        let small_live = render_state(&live, 40, 12);
        assert!(small_live.contains("LIVE LOOPBACK"));
        assert!(small_live.contains("not internet speed"));
        assert!(small_live.contains("#4  130.00 Mbps"), "{small_live}");
        assert!(!small_live.contains("OFFLINE FIXTURE"));
        let _very_small = render_state(&s, 8, 3);
    }
    #[test]
    fn compact_direction_and_provenance_are_unclipped_in_running_and_results() {
        let samples = [Sample {
            index: 1,
            mbps: 2.5,
        }];
        for direction in [Direction::Upload, Direction::Download] {
            let mut t = Terminal::new(TestBackend::new(40, 12)).unwrap();
            t.draw(|f| {
                draw_running(
                    f,
                    (65535, direction, false),
                    Duration::from_secs(1),
                    false,
                    true,
                    StreamMode::Streaming,
                    &samples,
                )
            })
            .unwrap();
            let running = screen(&t);
            assert!(
                running.contains("LOCAL LOOPBACK: 127.0.0.1:65535"),
                "{running}"
            );
            assert!(running.contains(direction.label()), "{running}");
            assert!(running.contains(direction.flow()), "{running}");
            assert!(
                running.contains("Elapsed: 1.0s incl probe; test max 8s"),
                "{running}"
            );
            assert!(running.contains("Client avg: #1 2.50 Mbps"), "{running}");
            assert!(running.contains("provisional"), "{running}");
            assert!(
                running.contains("Esc: cancel/back | q/Ctrl-C: quit"),
                "{running}"
            );

            let mut state = state();
            state.source = Source::Loopback(65535, direction);
            let result = render_state(&state, 40, 12);
            assert!(result.contains("LIVE LOOPBACK 127.0.0.1:65535"), "{result}");
            assert!(result.contains(direction.label()), "{result}");
            assert!(result.contains(direction.flow()), "{result}");
            assert!(result.contains("not internet speed"), "{result}");
            assert!(result.contains("118.00 Mbps (sender)"), "{result}");
            assert!(
                result.contains("Client intervals: 5 | page 1/2"),
                "{result}"
            );
            assert!(result.contains("#4  130.00 Mbps"), "{result}");
        }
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
            stats.interval_indices = (1..=samples.len()).collect();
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
    #[test]
    fn streaming_draws_only_real_arrived_intervals_and_hides_cancelled_data() {
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        t.draw(|f| {
            draw_running(
                f,
                (5201, Direction::Upload, false),
                Duration::from_secs(1),
                false,
                false,
                StreamMode::Streaming,
                &[],
            )
        })
        .unwrap();
        let initial = screen(&t);
        assert!(initial.contains("Waiting for first actual interval event"));
        assert!(!initial.contains("Latest interval avg"));
        assert!(!has_chart_points(&initial));
        let samples = [
            Sample {
                index: 2,
                mbps: 0.0,
            },
            Sample {
                index: 4,
                mbps: 2.5,
            },
        ];
        t.draw(|f| {
            draw_running(
                f,
                (5201, Direction::Upload, false),
                Duration::from_secs(1),
                false,
                false,
                StreamMode::Streaming,
                &samples[..1],
            )
        })
        .unwrap();
        let zero = screen(&t);
        assert!(zero.contains("Latest interval avg: #2 0.00 Mbps"));
        assert!(has_chart_points(&zero));
        assert!(!zero.contains("Throughput"));
        t.draw(|f| {
            draw_running(
                f,
                (5201, Direction::Upload, false),
                Duration::from_secs(2),
                false,
                true,
                StreamMode::Streaming,
                &samples,
            )
        })
        .unwrap();
        let live = screen(&t);
        assert!(live.contains("Latest interval avg: #4 2.50 Mbps"));
        assert!(live.contains("Live intervals"));
        assert!(has_chart_points(&live));
        t.draw(|f| {
            draw_running(
                f,
                (5201, Direction::Upload, false),
                Duration::from_secs(2),
                true,
                true,
                StreamMode::Streaming,
                &samples,
            )
        })
        .unwrap();
        let cancelled = screen(&t);
        assert!(cancelled.contains("No final result"));
        assert!(!cancelled.contains("Latest interval avg"));
        assert!(!has_chart_points(&cancelled));
        let mut stats = state().stats;
        stats.intervals = vec![0.0, 2.5];
        stats.interval_indices = vec![2, 4];
        let final_state = State::new(stats, Source::Loopback(5201, Direction::Upload));
        let rendered = render_state(&final_state, 80, 24);
        assert!(rendered.contains("#2  0.00 Mbps"));
        assert!(rendered.contains("#4  2.50 Mbps"));
        assert!(!rendered.contains("#1  0.00 Mbps"));
    }
}
