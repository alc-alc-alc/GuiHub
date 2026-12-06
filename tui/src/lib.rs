#![forbid(unsafe_code)]

use crossterm::{
    event::{self, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use guihub_core::{
    auth::{AuthError, AuthService, DevicePoll, TokenStorage},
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
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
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

enum LoginStage {
    Options,
    ClientIdEntry,
    PatEntry,
    StartingDevice,
    DevicePrompt {
        user_code: String,
        verification_uri: String,
    },
    Authenticating,
}

enum AuthEvent {
    DevicePrompt {
        user_code: String,
        verification_uri: String,
    },
    Success {
        login: String,
        storage: TokenStorage,
    },
    Failed(&'static str),
}

struct AppState {
    config: Config,
    paths: AppPaths,
    i18n: I18n,
    languages: Vec<LanguageInfo>,
    mode: Mode,
    login_screen: bool,
    login_selection: usize,
    login_stage: LoginStage,
    client_id_input: String,
    pat_input: String,
    login_cancel: Option<Arc<AtomicBool>>,
    auth_service: AuthService,
    auth_sender: UnboundedSender<AuthEvent>,
    auth_user: Option<String>,
    settings_selection: usize,
    settings_editing: bool,
    edit_buffer: String,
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
        if let Event::Paste(text) = event {
            if self.login_screen {
                match &self.login_stage {
                    LoginStage::ClientIdEntry => self
                        .client_id_input
                        .extend(text.chars().filter(|character| !character.is_control())),
                    LoginStage::PatEntry => self
                        .pat_input
                        .extend(text.chars().filter(|character| !character.is_control())),
                    _ => {}
                }
            }
            return;
        }
        let Event::Key(key) = event else {
            return;
        };
        if key.kind == crossterm::event::KeyEventKind::Release {
            return;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.running = false;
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
        if self.login_screen {
            self.update_login(key.code);
            return;
        }
        if self.mode == Mode::Settings {
            self.update_settings(key.code);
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
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.status_message = Some(self.tr("status.loading"))
            }
            _ => {}
        }
    }

    fn update_login(&mut self, code: KeyCode) {
        if matches!(&self.login_stage, LoginStage::ClientIdEntry) {
            match code {
                KeyCode::Esc => {
                    self.login_stage = LoginStage::Options;
                    self.client_id_input.clear();
                    self.status_message = None;
                }
                KeyCode::Enter => {
                    let client_id = self.client_id_input.trim().to_owned();
                    if client_id.is_empty() {
                        self.status_message = Some(self.tr("login.client_id_empty"));
                        return;
                    }
                    self.config.github_client_id = Some(client_id);
                    match self.config.save(&self.paths) {
                        Ok(()) => {
                            self.client_id_input.clear();
                            self.login_stage = LoginStage::Options;
                            self.status_message = None;
                            self.start_device_login();
                        }
                        Err(error) => {
                            self.status_message = Some(self.i18n.translate_with(
                                "settings.save_failed",
                                &[("error", &error.to_string())],
                            ));
                        }
                    }
                }
                KeyCode::Backspace => {
                    self.client_id_input.pop();
                }
                KeyCode::Char(character) if !character.is_control() => {
                    self.client_id_input.push(character)
                }
                KeyCode::Char('q') => self.running = false,
                _ => {}
            }
            return;
        }
        if matches!(&self.login_stage, LoginStage::PatEntry) {
            match code {
                KeyCode::Esc => {
                    self.login_stage = LoginStage::Options;
                    self.pat_input.clear();
                    self.status_message = None;
                }
                KeyCode::Enter => {
                    let token = std::mem::take(&mut self.pat_input);
                    self.start_pat_auth(token);
                }
                KeyCode::Backspace => {
                    self.pat_input.pop();
                }
                KeyCode::Char(character) if !character.is_control() => {
                    self.pat_input.push(character)
                }
                KeyCode::Char('q') => self.running = false,
                _ => {}
            }
            return;
        }
        if matches!(
            &self.login_stage,
            LoginStage::StartingDevice | LoginStage::DevicePrompt { .. }
        ) {
            match code {
                KeyCode::Esc => self.cancel_device_login(),
                KeyCode::Char('q') => self.running = false,
                _ => {}
            }
            return;
        }
        if matches!(&self.login_stage, LoginStage::Authenticating) {
            match code {
                KeyCode::Esc => self.cancel_login(),
                KeyCode::Char('q') => self.running = false,
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::Up => self.login_selection = self.login_selection.saturating_sub(1),
            KeyCode::Down => self.login_selection = (self.login_selection + 1).min(2),
            KeyCode::Enter => match self.login_selection {
                0 => self.start_device_login(),
                1 => {
                    self.login_stage = LoginStage::PatEntry;
                    self.pat_input.clear();
                    self.status_message = None;
                }
                _ => self.login_screen = false,
            },
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('q') | KeyCode::Esc => self.running = false,
            _ => {}
        }
    }

    fn start_device_login(&mut self) {
        let client_id = std::env::var("GUIHUB_CLIENT_ID")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .or_else(|| self.config.github_client_id.clone())
            .unwrap_or_default();
        if client_id.is_empty() {
            self.client_id_input.clear();
            self.login_stage = LoginStage::ClientIdEntry;
            self.status_message = None;
            let _ = tokio::task::spawn_blocking(|| {
                use std::process::{Command, Stdio};
                let _ = Command::new("xdg-open")
                    .arg("https://github.com/settings/applications/new")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            });
            return;
        }
        self.status_message = None;
        self.login_stage = LoginStage::StartingDevice;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.login_cancel = Some(Arc::clone(&cancelled));
        let service = self.auth_service.clone();
        let sender = self.auth_sender.clone();
        tokio::spawn(async move {
            let flow = match service.start_device_flow(&client_id).await {
                Ok(flow) => flow,
                Err(error) => {
                    if !cancelled.load(Ordering::Relaxed) {
                        let _ = sender.send(AuthEvent::Failed(auth_error_key(&error)));
                    }
                    return;
                }
            };
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            let verification_uri = flow.verification_uri.clone();
            if verification_uri == "https://github.com/login/device" {
                let _ = tokio::task::spawn_blocking(move || {
                    use std::process::{Command, Stdio};
                    let _ = Command::new("xdg-open")
                        .arg(verification_uri)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn();
                });
            }
            let _ = sender.send(AuthEvent::DevicePrompt {
                user_code: flow.user_code.clone(),
                verification_uri: flow.verification_uri.clone(),
            });
            let expires_at = tokio::time::Instant::now() + Duration::from_secs(flow.expires_in);
            let mut interval = flow.interval;
            loop {
                if cancelled.load(Ordering::Relaxed) {
                    return;
                }
                if tokio::time::Instant::now() >= expires_at {
                    let _ = sender.send(AuthEvent::Failed("login.expired"));
                    return;
                }
                tokio::time::sleep(Duration::from_secs(interval)).await;
                match service
                    .poll_device_flow(&client_id, &flow.device_code)
                    .await
                {
                    Ok(DevicePoll::Pending) => {}
                    Ok(DevicePoll::SlowDown) => interval = interval.saturating_add(5),
                    Ok(DevicePoll::AccessToken(token)) => {
                        if cancelled.load(Ordering::Relaxed) {
                            return;
                        }
                        complete_authentication(service, token, sender, Some(cancelled)).await;
                        return;
                    }
                    Err(error) => {
                        if !cancelled.load(Ordering::Relaxed) {
                            let _ = sender.send(AuthEvent::Failed(auth_error_key(&error)));
                        }
                        return;
                    }
                }
            }
        });
    }

    fn start_pat_auth(&mut self, token: String) {
        if token.trim().is_empty() {
            self.status_message = Some(self.tr("login.empty_token"));
            self.login_stage = LoginStage::PatEntry;
            return;
        }
        self.status_message = None;
        self.login_stage = LoginStage::Authenticating;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.login_cancel = Some(Arc::clone(&cancelled));
        let service = self.auth_service.clone();
        let sender = self.auth_sender.clone();
        tokio::spawn(async move {
            complete_authentication(service, token, sender, Some(cancelled)).await;
        });
    }

    fn cancel_device_login(&mut self) {
        self.cancel_login();
    }

    fn cancel_login(&mut self) {
        if let Some(cancelled) = self.login_cancel.take() {
            cancelled.store(true, Ordering::Relaxed);
        }
        self.login_stage = LoginStage::Options;
        self.status_message = None;
    }

    fn handle_auth(&mut self, event: AuthEvent) {
        match event {
            AuthEvent::DevicePrompt {
                user_code,
                verification_uri,
            } => {
                self.login_stage = LoginStage::DevicePrompt {
                    user_code,
                    verification_uri,
                };
            }
            AuthEvent::Success { login, storage } => {
                self.auth_user = Some(login.clone());
                self.config.current_account = Some(login.clone());
                self.login_screen = false;
                self.login_stage = LoginStage::Options;
                self.login_cancel = None;
                self.status_message = Some(if storage == TokenStorage::FileFallback {
                    self.tr("login.keyring_warning")
                } else {
                    self.i18n
                        .translate_with("login.signed_in", &[("login", &login)])
                });
                if let Err(error) = self.config.save(&self.paths) {
                    self.status_message =
                        Some(self.i18n.translate_with(
                            "settings.save_failed",
                            &[("error", &error.to_string())],
                        ));
                }
            }
            AuthEvent::Failed(key) => {
                self.login_stage = LoginStage::Options;
                self.login_cancel = None;
                self.pat_input.clear();
                self.status_message = Some(self.tr(key));
            }
        }
    }

    fn update_settings(&mut self, code: KeyCode) {
        if self.settings_editing {
            match code {
                KeyCode::Esc => {
                    self.settings_editing = false;
                    self.edit_buffer.clear();
                }
                KeyCode::Enter => {
                    if self.settings_selection == 4 {
                        self.config.git_executable.clone_from(&self.edit_buffer);
                    } else if self.settings_selection == 5 {
                        self.config.default_branch.clone_from(&self.edit_buffer);
                    }
                    self.settings_editing = false;
                    self.edit_buffer.clear();
                    self.status_message = Some(self.tr("settings.unsaved"));
                }
                KeyCode::Backspace => {
                    self.edit_buffer.pop();
                }
                KeyCode::Char(ch) if !ch.is_control() => self.edit_buffer.push(ch),
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::Up => self.settings_selection = self.settings_selection.saturating_sub(1),
            KeyCode::Down => self.settings_selection = (self.settings_selection + 1).min(6),
            KeyCode::Left => self.change_setting(-1),
            KeyCode::Right => self.change_setting(1),
            KeyCode::Enter => {
                if self.settings_selection == 4 || self.settings_selection == 5 {
                    self.edit_buffer = if self.settings_selection == 4 {
                        self.config.git_executable.clone()
                    } else {
                        self.config.default_branch.clone()
                    };
                    self.settings_editing = true;
                } else if self.settings_selection == 6 {
                    self.save_settings();
                } else {
                    self.change_setting(1);
                }
            }
            KeyCode::Esc => self.mode = Mode::Dashboard,
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('q') => self.running = false,
            _ => {}
        }
    }

    fn change_setting(&mut self, direction: isize) {
        match self.settings_selection {
            0 => {
                self.config.theme = match (self.config.theme, direction >= 0) {
                    (ThemeKind::Dark, true) | (ThemeKind::HighContrast, false) => ThemeKind::Light,
                    (ThemeKind::Light, true) => ThemeKind::HighContrast,
                    (ThemeKind::Light, false) => ThemeKind::Dark,
                    (ThemeKind::HighContrast, true) => ThemeKind::Dark,
                    (ThemeKind::Dark, false) => ThemeKind::HighContrast,
                };
            }
            1 if !self.languages.is_empty() => {
                let current = self
                    .config
                    .language
                    .as_deref()
                    .unwrap_or(self.i18n.language());
                let idx = self
                    .languages
                    .iter()
                    .position(|lang| lang.code == current)
                    .unwrap_or(0);
                let len = self.languages.len();
                let next = if direction >= 0 {
                    (idx + 1) % len
                } else {
                    (idx + len - 1) % len
                };
                self.config.language = Some(self.languages[next].code.clone());
                self.refresh_i18n();
            }
            2 => self.config.ascii = !self.config.ascii,
            3 => {
                const INTERVALS: [u64; 5] = [1, 2, 5, 10, 30];
                let idx = INTERVALS
                    .iter()
                    .position(|value| *value == self.config.refresh_interval_secs)
                    .unwrap_or(2);
                let next = if direction >= 0 {
                    (idx + 1) % INTERVALS.len()
                } else {
                    (idx + INTERVALS.len() - 1) % INTERVALS.len()
                };
                self.config.refresh_interval_secs = INTERVALS[next];
            }
            _ => return,
        }
        self.status_message = Some(self.tr("settings.unsaved"));
    }

    fn save_settings(&mut self) {
        match self.config.save(&self.paths) {
            Ok(()) => self.status_message = Some(self.tr("settings.saved")),
            Err(error) => {
                self.status_message = Some(
                    self.i18n
                        .translate_with("settings.save_failed", &[("error", &error.to_string())]),
                );
            }
        }
    }
}

fn auth_error_key(error: &AuthError) -> &'static str {
    match error {
        AuthError::ClientIdMissing => "login.client_id_missing",
        AuthError::InvalidClientId => "login.client_id_invalid",
        AuthError::DeviceFlowDisabled => "login.device_flow_disabled",
        AuthError::InvalidCredential => "login.invalid_token",
        AuthError::Denied => "login.denied",
        AuthError::Expired => "login.expired",
        AuthError::Network => "login.network_error",
        AuthError::DeviceCodeNetwork => "login.device_code_network",
        AuthError::DeviceTokenNetwork => "login.device_token_network",
        AuthError::UserApiNetwork => "login.user_api_network",
        AuthError::Response => "login.github_response",
        _ => "login.auth_failed",
    }
}

async fn complete_authentication(
    service: AuthService,
    token: String,
    sender: UnboundedSender<AuthEvent>,
    cancelled: Option<Arc<AtomicBool>>,
) {
    let login = match service.validate_token(&token).await {
        Ok(login) => login,
        Err(error) => {
            if !cancelled
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Relaxed))
            {
                let _ = sender.send(AuthEvent::Failed(auth_error_key(&error)));
            }
            return;
        }
    };
    if cancelled
        .as_ref()
        .is_some_and(|flag| flag.load(Ordering::Relaxed))
    {
        return;
    }
    let store_service = service.clone();
    let store_login = login.clone();
    let storage =
        match tokio::task::spawn_blocking(move || store_service.store_token(&store_login, &token))
            .await
        {
            Ok(Ok(storage)) => storage,
            _ => {
                let _ = sender.send(AuthEvent::Failed("login.storage_failed"));
                return;
            }
        };
    let _ = sender.send(AuthEvent::Success { login, storage });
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
    auth_service: AuthService,
    initial_user: Option<String>,
) -> Result<(), io::Error> {
    let stop_requested = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop_requested))?;
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop_requested))?;
    let mut terminal = setup_terminal()?;
    let (auth_sender, mut auth_receiver) = mpsc::unbounded_channel();
    let mut app = AppState {
        config,
        paths,
        i18n,
        languages: Vec::new(),
        mode: Mode::Dashboard,
        login_screen: initial_user.is_none(),
        login_selection: 0,
        login_stage: LoginStage::Options,
        client_id_input: String::new(),
        pat_input: String::new(),
        login_cancel: None,
        auth_service,
        auth_sender,
        auth_user: initial_user,
        settings_selection: 0,
        settings_editing: false,
        edit_buffer: String::new(),
        help: false,
        running: true,
        git_version,
        status_message: None,
    };
    app.languages = I18n::available(Some(&app.paths.config_dir.join("lang")));
    let loop_result = (|| -> Result<(), io::Error> {
        while app.running && !stop_requested.load(Ordering::Relaxed) {
            while let Ok(message) = auth_receiver.try_recv() {
                app.handle_auth(message);
            }
            terminal.draw(|frame| view(frame, &app))?;
            if event::poll(Duration::from_millis(120))? {
                let evt = event::read()?;
                if matches!(&evt, Event::Resize(_, _)) {
                    info!("terminal resized");
                }
                app.update(evt);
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
    if let Err(error) = execute!(stdout, EnterAlternateScreen, event::EnableBracketedPaste) {
        let _ = disable_raw_mode();
        return Err(error);
    }
    match Terminal::new(CrosstermBackend::new(stdout)) {
        Ok(terminal) => Ok(terminal),
        Err(error) => {
            let _ = disable_raw_mode();
            let _ = execute!(
                io::stdout(),
                LeaveAlternateScreen,
                event::DisableBracketedPaste
            );
            Err(error)
        }
    }
}
fn restore_terminal(mut terminal: Terminal<CrosstermBackend<io::Stdout>>) -> Result<(), io::Error> {
    let raw_mode = disable_raw_mode();
    let alternate_screen = execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        event::DisableBracketedPaste,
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
    if app.login_screen {
        draw_login(frame, app);
        if app.help {
            draw_help(frame, area, app, app.theme());
        }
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

fn draw_login(frame: &mut Frame<'_>, app: &AppState) {
    let area = frame.area();
    let theme = app.theme();
    let base = Style::default()
        .fg(rgb(theme.foreground))
        .bg(rgb(theme.background));
    let popup = centered_rect(82, 86, area);
    let mut lines = vec![
        Line::from(""),
        Line::from(Span::styled(
            app.tr("login.welcome"),
            base.fg(rgb(theme.accent)).add_modifier(Modifier::BOLD),
        )),
        Line::from(app.tr("login.subtitle")),
        Line::from(""),
    ];
    match &app.login_stage {
        LoginStage::Options => {
            let labels = ["login.github", "login.pat", "login.continue"];
            for (index, key) in labels.iter().enumerate() {
                let selected = index == app.login_selection;
                let style = if selected {
                    base.fg(rgb(theme.background))
                        .bg(rgb(theme.accent))
                        .add_modifier(Modifier::BOLD)
                } else {
                    base
                };
                lines.push(Line::from(Span::styled(
                    format!(" {} {}", if selected { "›" } else { " " }, app.tr(key)),
                    style,
                )));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(app.tr("login.hint")));
        }
        LoginStage::ClientIdEntry => {
            for key in [
                "login.client_id_setup_title",
                "login.client_id_setup_url",
                "login.client_id_setup_step1",
                "login.client_id_setup_step2",
                "login.client_id_setup_step3",
                "login.client_id_setup_step4",
            ] {
                lines.push(Line::from(app.tr(key)));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(app.tr("login.client_id_prompt")));
            lines.push(Line::from(Span::styled(
                format!("  {}▏", app.client_id_input),
                base.fg(rgb(theme.accent)).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(app.tr("login.client_id_hint")));
        }
        LoginStage::PatEntry => {
            let masked = "•".repeat(app.pat_input.chars().count());
            lines.push(Line::from(app.tr("login.token_prompt")));
            lines.push(Line::from(Span::styled(
                format!("  {masked}▏"),
                base.fg(rgb(theme.accent)).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(app.tr("login.pat_hint")));
        }
        LoginStage::StartingDevice | LoginStage::Authenticating => {
            lines.push(Line::from(Span::styled(
                app.tr("login.waiting"),
                base.fg(rgb(theme.warning)).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(app.tr("login.cancel_hint")));
        }
        LoginStage::DevicePrompt {
            user_code,
            verification_uri,
        } => {
            lines.push(Line::from(app.tr("login.device_instructions")));
            lines.push(Line::from(Span::styled(
                app.i18n
                    .translate_with("login.device_code", &[("code", user_code)]),
                base.fg(rgb(theme.accent)).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(Span::styled(
                verification_uri.clone(),
                base.fg(rgb(theme.success)),
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(app.tr("login.cancel_hint")));
        }
    }
    if let Some(message) = &app.status_message {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            message.clone(),
            base.fg(rgb(theme.warning)),
        )));
    }
    frame.render_widget(ratatui::widgets::Clear, popup);
    frame.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(app.tr("login.title"))
                    .border_style(base.fg(rgb(theme.accent))),
            )
            .style(base)
            .wrap(Wrap { trim: true }),
        popup,
    );
}

fn draw_header(frame: &mut Frame<'_>, area: Rect, app: &AppState, base: Style, theme: Theme) {
    let lines = vec![
        Line::from(vec![
            Span::styled(
                " GuiHub ",
                base.fg(rgb(theme.accent)).add_modifier(Modifier::BOLD),
            ),
            Span::styled("│ ", base),
            Span::styled(
                app.auth_user
                    .clone()
                    .unwrap_or_else(|| app.tr("header.user")),
                base.add_modifier(Modifier::BOLD),
            ),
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
        .find(|language| Some(language.code.as_str()) == app.config.language.as_deref())
        .map(|language| format!("{} ({})", language.native_name, language.code))
        .unwrap_or_else(|| app.i18n.language().to_owned());
    let theme_name = app.tr(match app.config.theme {
        ThemeKind::Dark => "settings.theme_dark",
        ThemeKind::Light => "settings.theme_light",
        ThemeKind::HighContrast => "settings.theme_contrast",
    });
    let ascii = app.tr(if app.config.ascii {
        "check.yes"
    } else {
        "check.no"
    });
    let mut entries = vec![
        (app.tr("settings.theme"), theme_name),
        (app.tr("settings.language"), language),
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
        (app.tr("settings.save"), String::new()),
    ];
    if app.settings_editing && app.settings_selection < 6 {
        entries[app.settings_selection].1 = format!("{}▏", app.edit_buffer);
    }
    let mut lines = vec![Line::from("")];
    for (index, (label, value)) in entries.into_iter().enumerate() {
        let selected = index == app.settings_selection;
        let style = if selected {
            base.fg(rgb(theme.background))
                .bg(rgb(theme.accent))
                .add_modifier(Modifier::BOLD)
        } else {
            base.fg(rgb(theme.accent))
        };
        let content = if value.is_empty() {
            format!(" {} {}", if selected { "›" } else { " " }, label)
        } else {
            format!(" {} {}: {}", if selected { "›" } else { " " }, label, value)
        };
        lines.push(Line::from(Span::styled(content, style)));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!(
            "  {}",
            app.tr(if app.settings_editing {
                "settings.editing_hint"
            } else {
                "settings.hint"
            })
        ),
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
        "help.marker",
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
    use super::{truncate_display, AppState, LoginStage, Mode};
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use guihub_core::{auth::AuthService, config::Config, i18n::I18n, paths::AppPaths};
    use tokio::sync::mpsc;
    use unicode_width::UnicodeWidthStr;

    fn test_state() -> AppState {
        let i18n = I18n::load("en", None);
        let (auth_sender, _auth_receiver) = mpsc::unbounded_channel();
        AppState {
            config: Config::default(),
            paths: AppPaths::discover(),
            languages: I18n::available(None),
            i18n,
            mode: Mode::Settings,
            login_screen: true,
            login_selection: 0,
            login_stage: LoginStage::Options,
            client_id_input: String::new(),
            pat_input: String::new(),
            login_cancel: None,
            auth_service: AuthService::new(std::env::temp_dir()).unwrap(),
            auth_sender,
            auth_user: None,
            settings_selection: 0,
            settings_editing: false,
            edit_buffer: String::new(),
            help: false,
            running: true,
            git_version: "2.39.5".into(),
            status_message: None,
        }
    }

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn login_is_first_and_local_continue_is_arrow_navigable() {
        let mut state = test_state();
        assert!(state.login_screen);
        state.update(key(KeyCode::Down));
        state.update(key(KeyCode::Down));
        state.update(key(KeyCode::Enter));
        assert!(!state.login_screen);
    }

    #[test]
    fn oauth_client_id_can_be_pasted_and_cancelled() {
        let mut state = test_state();
        state.login_stage = LoginStage::ClientIdEntry;
        state.update(Event::Paste("Iv1.public-client-id\n".into()));
        assert_eq!(state.client_id_input, "Iv1.public-client-id");
        state.update(key(KeyCode::Esc));
        assert!(state.client_id_input.is_empty());
        assert!(matches!(state.login_stage, LoginStage::Options));
    }

    #[test]
    fn personal_token_paste_filters_control_characters_and_is_masked_in_state() {
        let mut state = test_state();
        state.login_stage = LoginStage::PatEntry;
        state.update(Event::Paste("ghp_example\n\u{1b}token".into()));
        assert_eq!(state.pat_input, "ghp_exampletoken");
        state.update(key(KeyCode::Esc));
        assert!(state.pat_input.is_empty());
        assert!(matches!(state.login_stage, LoginStage::Options));
    }

    #[test]
    fn settings_use_arrows_to_select_and_change_values() {
        let mut state = test_state();
        state.login_screen = false;
        state.update(key(KeyCode::Down));
        assert_eq!(state.settings_selection, 1);
        state.update(key(KeyCode::Right));
        assert_eq!(state.config.language.as_deref(), Some("ru"));
        assert_eq!(state.i18n.language(), "ru");
    }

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
