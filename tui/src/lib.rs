#![forbid(unsafe_code)]

use crossterm::{
    event::{self, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use guihub_core::{
    config::Config,
    i18n::{I18n, LanguageInfo},
    paths::AppPaths,
    theme::{Theme, ThemeKind},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame, Terminal,
};
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tracing::info;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Dashboard,
    Repos,
    Branches,
    Changes,
    Log,
    Tracking,
    Settings,
}
impl Mode {
    fn from_number(n: u8) -> Option<Self> {
        Some(match n {
            1 => Self::Dashboard,
            2 => Self::Repos,
            3 => Self::Branches,
            4 => Self::Changes,
            5 => Self::Log,
            6 => Self::Tracking,
            7 => Self::Settings,
            _ => return None,
        })
    }
    fn title_key(self) -> &'static str {
        match self {
            Self::Dashboard => "tabs.dashboard",
            Self::Repos => "tabs.repos",
            Self::Branches => "tabs.branches",
            Self::Changes => "tabs.changes",
            Self::Log => "tabs.log",
            Self::Tracking => "tabs.tracking",
            Self::Settings => "tabs.settings",
        }
    }
}

struct AppState {
    config: Config,
    paths: AppPaths,
    i18n: I18n,
    languages: Vec<LanguageInfo>,
    mode: Mode,
    help: bool,
    running: bool,
    git_version: String,
    status_message: Option<String>,
}

impl AppState {
    fn theme(&self) -> Theme {
        Theme::from_kind(self.config.theme)
    }
    fn tr(&self, key: &str) -> String {
        self.i18n.translate(key)
    }
    fn refresh_i18n(&mut self) {
        self.i18n = I18n::load(
            self.config.language.as_deref().unwrap_or("en"),
            Some(&self.paths.config_dir.join("lang")),
        );
        self.languages = I18n::available(Some(&self.paths.config_dir.join("lang")));
    }
    fn update(&mut self, event: Event) {
        let Event::Key(key) = event else {
            return;
        };
        if key.kind == crossterm::event::KeyEventKind::Release {
            return;
        }
        if self.help {
            if matches!(
                key.code,
                KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q')
            ) {
                self.help = false;
            }
            return;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.running = false;
            return;
        }
        match key.code {
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('q') | KeyCode::Esc => self.running = false,
            KeyCode::Char('1'..='7') => {
                if let KeyCode::Char(n) = key.code {
                    self.mode = Mode::from_number(n as u8 - b'0').unwrap_or(Mode::Dashboard);
                }
            }
            KeyCode::Tab => {
                self.mode =
                    Mode::from_number(((self.mode as u8 + 1) % 7) + 1).unwrap_or(Mode::Dashboard)
            }
            KeyCode::Char('l') | KeyCode::Char('L') if self.mode == Mode::Settings => {
                let current = self
                    .config
                    .language
                    .clone()
                    .unwrap_or_else(|| self.i18n.language().to_owned());
                let idx = self
                    .languages
                    .iter()
                    .position(|lang| lang.code == current)
                    .unwrap_or(0);
                if !self.languages.is_empty() {
                    self.config.language = Some(
                        self.languages[(idx + 1) % self.languages.len()]
                            .code
                            .clone(),
                    );
                    self.refresh_i18n();
                }
            }
            KeyCode::Char('m') | KeyCode::Char('M') if self.mode == Mode::Settings => {
                self.config.mouse = !self.config.mouse
            }
            KeyCode::Char('a') | KeyCode::Char('A') if self.mode == Mode::Settings => {
                self.config.ascii = !self.config.ascii
            }
            KeyCode::Char('s') | KeyCode::Char('S') if self.mode == Mode::Settings => {
                match self.config.save(&self.paths) {
                    Ok(()) => self.status_message = Some(self.tr("settings.saved")),
                    Err(error) => {
                        self.status_message = Some(self.i18n.translate_with(
                            "settings.save_failed",
                            &[("error", &error.to_string())],
                        ))
                    }
                }
            }
            KeyCode::Enter if self.mode == Mode::Settings => {
                self.config.theme = match self.config.theme {
                    ThemeKind::Dark => ThemeKind::Light,
                    ThemeKind::Light => ThemeKind::HighContrast,
                    ThemeKind::HighContrast => ThemeKind::Dark,
                }
            }
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.status_message = Some(self.tr("status.loading"))
            }
            _ => {}
        }
    }
}

pub fn show_git_error(message: &str, i18n: &I18n) -> Result<(), io::Error> {
    let stop_requested = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop_requested))?;
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop_requested))?;
    let mut terminal = setup_terminal()?;
    let result = terminal.draw(|frame| {
        let area = frame.area();
        let block = Block::default()
            .borders(Borders::ALL)
            .title(i18n.translate("git.error_title"))
            .border_style(Style::default().fg(Color::Red));
        let text = vec![
            Line::from(Span::styled(
                message,
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(i18n.translate("git.requirement")),
            Line::from(i18n.translate("git.install_hint")),
            Line::from(i18n.translate("git.press_exit")),
        ];
        frame.render_widget(
            Paragraph::new(text).block(block).wrap(Wrap { trim: true }),
            area,
        );
    });
    let draw_result = result.map(|_| ());
    let wait_result = (|| -> Result<(), io::Error> {
        if draw_result.is_ok() {
            while !stop_requested.load(Ordering::Relaxed) {
                if event::poll(Duration::from_millis(100))? {
                    let _ = event::read()?;
                    break;
                }
            }
        }
        Ok(())
    })();
    let restore_result = restore_terminal(terminal);
    draw_result?;
    wait_result?;
    restore_result
}

pub fn run(
    config: Config,
    paths: AppPaths,
    i18n: I18n,
    git_version: String,
) -> Result<(), Box<dyn std::error::Error>> {
    let stop_requested = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop_requested))?;
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop_requested))?;
    let mut terminal = setup_terminal()?;
    let mut app = AppState {
        config,
        paths,
        i18n,
        languages: Vec::new(),
        mode: Mode::Dashboard,
        help: false,
        running: true,
        git_version,
        status_message: None,
    };
    app.languages = I18n::available(Some(&app.paths.config_dir.join("lang")));
    let loop_result = (|| -> Result<(), io::Error> {
        let mut mouse_enabled = app.config.mouse;
        if mouse_enabled {
            let _ = crossterm::execute!(io::stdout(), event::EnableMouseCapture);
        }
        while app.running && !stop_requested.load(Ordering::Relaxed) {
            terminal.draw(|frame| view(frame, &app))?;
            if event::poll(Duration::from_millis(120))? {
                let evt = event::read()?;
                if matches!(&evt, Event::Resize(_, _)) {
                    info!("terminal resized");
                }
                app.update(evt);
                if app.config.mouse != mouse_enabled {
                    let mut stdout = io::stdout();
                    let capture_result = if app.config.mouse {
                        crossterm::execute!(stdout, event::EnableMouseCapture)
                    } else {
                        crossterm::execute!(stdout, event::DisableMouseCapture)
                    };
                    if capture_result.is_ok() {
                        mouse_enabled = app.config.mouse;
                    }
                }
            }
        }
        Ok(())
    })();
    let restore_result = restore_terminal(terminal);
    loop_result?;
    restore_result?;
    Ok(())
}

fn setup_terminal() -> Result<Terminal<CrosstermBackend<io::Stdout>>, io::Error> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    if let Err(error) = execute!(stdout, EnterAlternateScreen) {
        let _ = disable_raw_mode();
        return Err(error);
    }
    match Terminal::new(CrosstermBackend::new(stdout)) {
        Ok(terminal) => Ok(terminal),
        Err(error) => {
            let _ = disable_raw_mode();
            let _ = execute!(io::stdout(), LeaveAlternateScreen);
            Err(error)
        }
    }
}
fn restore_terminal(mut terminal: Terminal<CrosstermBackend<io::Stdout>>) -> Result<(), io::Error> {
    let raw_mode = disable_raw_mode();
    let alternate_screen = execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        event::DisableMouseCapture
    );
    let cursor = terminal.show_cursor();
    raw_mode.and(alternate_screen).and(cursor)
}

fn view(frame: &mut Frame<'_>, app: &AppState) {
    let area = frame.area();
    if area.width < 80 || area.height < 24 {
        frame.render_widget(
            Paragraph::new(app.tr("status.terminal_small_detail"))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(app.tr("status.terminal_small")),
                )
                .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }
    let theme = app.theme();
    let base = Style::default()
        .fg(rgb(theme.foreground))
        .bg(rgb(theme.background));
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(3),
        ])
        .split(area);
    draw_header(frame, outer[0], app, base, theme);
    let panels = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(24),
            Constraint::Percentage(51),
            Constraint::Percentage(25),
        ])
        .split(outer[1]);
    draw_sidebar(frame, panels[0], app, base, theme);
    draw_main(frame, panels[1], app, base, theme);
    draw_details(frame, panels[2], app, base, theme);
    draw_footer(frame, outer[2], app, base, theme);
    if app.help {
        draw_help(frame, area, app, theme);
    }
}

fn draw_header(frame: &mut Frame<'_>, area: Rect, app: &AppState, base: Style, theme: Theme) {
    let lines = vec![
        Line::from(vec![
            Span::styled(
                " GuiHub ",
                base.fg(rgb(theme.accent)).add_modifier(Modifier::BOLD),
            ),
            Span::styled("│ ", base),
            Span::styled(app.tr("header.user"), base.add_modifier(Modifier::BOLD)),
            Span::raw("  │  "),
            Span::styled(
                format!("Git {}", app.git_version),
                base.fg(rgb(theme.success)),
            ),
            Span::raw("  │  "),
            Span::raw(app.tr("header.network")),
            Span::raw(": "),
            Span::styled(app.tr("header.offline"), base.fg(rgb(theme.warning))),
        ]),
        Line::from(vec![
            Span::raw(format!(" {}: ", app.tr("header.mode"))),
            Span::styled(app.tr(app.mode.title_key()), base.fg(rgb(theme.accent))),
            Span::raw("  │  "),
            Span::raw(app.tr("header.rate_limit")),
            Span::raw(": —"),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .borders(Borders::BOTTOM)
                    .border_style(base.fg(rgb(theme.accent))),
            )
            .style(base),
        area,
    );
}

fn draw_sidebar(frame: &mut Frame<'_>, area: Rect, app: &AppState, base: Style, theme: Theme) {
    let keys = [
        "tabs.dashboard",
        "tabs.repos",
        "tabs.branches",
        "tabs.changes",
        "tabs.log",
        "tabs.tracking",
        "tabs.settings",
    ];
    let mut lines = Vec::new();
    for (index, key) in keys.iter().enumerate() {
        let selected = Mode::from_number(index as u8 + 1) == Some(app.mode);
        let style = if selected {
            base.fg(rgb(theme.accent)).add_modifier(Modifier::BOLD)
        } else {
            base
        };
        lines.push(Line::from(Span::styled(
            format!(" {} {}", if selected { "›" } else { " " }, app.tr(key)),
            style,
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        app.tr("header.network"),
        base.add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(format!("  {}", app.tr("header.offline"))));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        app.tr("dashboard.repositories"),
        base.add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(format!(
        "  {}",
        app.tr("status.no_repositories")
    )));
    frame.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .borders(Borders::RIGHT)
                    .title(" GuiHub ")
                    .border_style(base.fg(rgb(theme.accent))),
            )
            .style(base)
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn draw_main(frame: &mut Frame<'_>, area: Rect, app: &AppState, base: Style, theme: Theme) {
    let title = app.tr(app.mode.title_key());
    let lines = match app.mode {
        Mode::Dashboard => vec![
            Line::from(""),
            Line::from(Span::styled(
                format!("  {}", app.tr("dashboard.welcome")),
                base.fg(rgb(theme.accent)).add_modifier(Modifier::BOLD),
            )),
            Line::from(format!("  {}", app.tr("dashboard.ready"))),
            Line::from(""),
            Line::from(Span::styled(
                format!("  {}", app.tr("dashboard.activity")),
                base.add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            graph_line(base, theme, app.config.ascii),
            Line::from(if app.config.ascii {
                "  .-+*#*+-..-+*#"
            } else {
                "  ▂▄▆▃▇▅▂▆▇▃▅▄▇▂▆"
            }),
            Line::from(""),
            Line::from(format!("  {}", app.tr("dashboard.placeholder"))),
        ],
        Mode::Settings => settings_lines(app, base, theme),
        _ => vec![
            Line::from(""),
            Line::from(Span::styled(
                format!("  {}", app.tr("dashboard.welcome")),
                base.fg(rgb(theme.accent)).add_modifier(Modifier::BOLD),
            )),
            Line::from(format!("  {}", app.tr("dashboard.placeholder"))),
        ],
    };
    frame.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" {title} "))
                    .border_style(base.fg(rgb(theme.accent))),
            )
            .style(base)
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn settings_lines(app: &AppState, base: Style, theme: Theme) -> Vec<Line<'static>> {
    let language = app
        .languages
        .iter()
        .find(|l| Some(l.code.as_str()) == app.config.language.as_deref())
        .map(|l| format!("{} ({})", l.native_name, l.code))
        .unwrap_or_else(|| app.i18n.language().to_owned());
    let theme_name = app.tr(match app.config.theme {
        ThemeKind::Dark => "settings.theme_dark",
        ThemeKind::Light => "settings.theme_light",
        ThemeKind::HighContrast => "settings.theme_contrast",
    });
    let mouse = app.tr(if app.config.mouse {
        "settings.mouse_on"
    } else {
        "settings.mouse_off"
    });
    let ascii = app.tr(if app.config.ascii {
        "check.yes"
    } else {
        "check.no"
    });
    let entries = vec![
        (app.tr("settings.theme"), theme_name),
        (app.tr("settings.language"), language),
        (app.tr("settings.mouse"), mouse),
        (app.tr("settings.ascii"), ascii),
        (
            app.tr("settings.refresh"),
            format!("{} s", app.config.refresh_interval_secs),
        ),
        (
            app.tr("settings.git_path"),
            app.config.git_executable.clone(),
        ),
        (
            app.tr("settings.default_branch"),
            app.config.default_branch.clone(),
        ),
    ];
    let mut lines = vec![Line::from("")];
    for (label, value) in entries {
        lines.push(Line::from(vec![
            Span::raw(format!("  {label}: ")),
            Span::styled(
                value,
                base.fg(rgb(theme.accent)).add_modifier(Modifier::BOLD),
            ),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("  {}", app.tr("settings.hint")),
        base.fg(rgb(theme.warning)),
    )));
    if let Some(message) = &app.status_message {
        lines.push(Line::from(Span::styled(
            format!("  {message}"),
            base.fg(rgb(theme.success)),
        )));
    }
    lines
}

fn graph_line(base: Style, theme: Theme, ascii: bool) -> Line<'static> {
    let graph = if ascii {
        "  _.-=+*#*+=-._.-=+*#"
    } else {
        "  ⡀⣄⣆⡇⣇⣧⣇⣇⣧⣷⣧⣇⣆⣀⡇⣧⣷"
    };
    Line::from(Span::styled(graph.to_owned(), base.fg(rgb(theme.success))))
}

fn draw_details(frame: &mut Frame<'_>, area: Rect, app: &AppState, base: Style, theme: Theme) {
    let rows = vec![
        Line::from(Span::styled(
            app.tr("dashboard.commits"),
            base.add_modifier(Modifier::BOLD),
        )),
        Line::from("—"),
        Line::from(""),
        Line::from(Span::styled(
            app.tr("header.rate_limit"),
            base.add_modifier(Modifier::BOLD),
        )),
        Line::from(app.tr("details.api")),
        Line::from(""),
        Line::from(Span::styled(
            app.tr("git.ready"),
            base.fg(rgb(theme.success)),
        )),
    ];
    frame.render_widget(
        Paragraph::new(rows)
            .block(
                Block::default()
                    .borders(Borders::LEFT)
                    .title(format!(" {} ", app.tr("details.title")))
                    .border_style(base.fg(rgb(theme.accent))),
            )
            .style(base)
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn draw_footer(frame: &mut Frame<'_>, area: Rect, app: &AppState, base: Style, theme: Theme) {
    let keys: Vec<&str> = if area.width < 110 {
        vec!["help.modes", "hints.help", "hints.quit"]
    } else {
        vec![
            "hints.dashboard",
            "hints.repos",
            "hints.branches",
            "hints.changes",
            "hints.log",
            "hints.tracking",
            "hints.settings",
            "hints.help",
            "hints.quit",
        ]
    };
    let chunks: Vec<Span> = keys
        .iter()
        .enumerate()
        .flat_map(|(idx, key)| {
            let value = app.tr(key);
            let color = if area.width >= 110
                && idx < 7
                && Mode::from_number(idx as u8 + 1) == Some(app.mode)
            {
                rgb(theme.accent)
            } else {
                rgb(theme.foreground)
            };
            vec![
                Span::styled(value, base.fg(color)),
                Span::raw(if idx + 1 == keys.len() { "" } else { "  " }),
            ]
        })
        .collect();
    let message = truncate_display(
        app.status_message.as_deref().unwrap_or(""),
        area.width.saturating_sub(2) as usize,
    );
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(chunks),
            Line::from(Span::styled(message, base.fg(rgb(theme.warning)))),
        ])
        .block(
            Block::default()
                .borders(Borders::TOP)
                .border_style(base.fg(rgb(theme.accent))),
        )
        .style(base),
        area,
    );
}

fn draw_help(frame: &mut Frame<'_>, area: Rect, app: &AppState, theme: Theme) {
    let popup = centered_rect(60, 56, area);
    let lines = [
        "help.modes",
        "help.navigate",
        "help.confirm",
        "help.back",
        "help.help",
        "help.settings",
        "help.close",
    ]
    .iter()
    .map(|k| Line::from(app.tr(k)))
    .collect::<Vec<_>>();
    let widget = Paragraph::new(lines)
        .block(
            Block::default()
                .title(app.tr("help.title"))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(rgb(theme.accent))),
        )
        .wrap(Wrap { trim: true });
    frame.render_widget(ratatui::widgets::Clear, popup);
    frame.render_widget(widget, popup);
}
fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - height) / 2),
            Constraint::Percentage(height),
            Constraint::Percentage((100 - height) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - width) / 2),
            Constraint::Percentage(width),
            Constraint::Percentage((100 - width) / 2),
        ])
        .split(vertical[1])[1]
}
fn truncate_display(text: &str, max_width: usize) -> String {
    if UnicodeWidthStr::width(text) <= max_width {
        return text.to_owned();
    }
    if max_width == 0 {
        return String::new();
    }
    let budget = max_width.saturating_sub(1);
    let mut output = String::new();
    let mut width = 0;
    for character in text.chars() {
        let character_width = UnicodeWidthChar::width(character).unwrap_or(0);
        if width + character_width > budget {
            break;
        }
        output.push(character);
        width += character_width;
    }
    output.push('…');
    output
}

#[cfg(test)]
mod tests {
    use super::truncate_display;
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn truncation_respects_wide_characters() {
        let truncated = truncate_display("仓库状态", 5);
        assert_eq!(truncated, "仓库…");
        assert!(UnicodeWidthStr::width(truncated.as_str()) <= 5);
    }

    #[test]
    fn truncation_keeps_short_text() {
        assert_eq!(truncate_display("ready", 8), "ready");
    }
}

fn rgb(rgb: (u8, u8, u8)) -> Color {
    let truecolor = std::env::var("COLORTERM")
        .map(|value| matches!(value.to_ascii_lowercase().as_str(), "truecolor" | "24bit"))
        .unwrap_or(false);
    if truecolor {
        Color::Rgb(rgb.0, rgb.1, rgb.2)
    } else {
        let r = (u16::from(rgb.0) * 5 + 127) / 255;
        let g = (u16::from(rgb.1) * 5 + 127) / 255;
        let b = (u16::from(rgb.2) * 5 + 127) / 255;
        Color::Indexed((16 + 36 * r + 6 * g + b) as u8)
    }
}
