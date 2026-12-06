#[cfg(not(target_os = "linux"))]
compile_error!("GuiHub supports Linux only.");

use anyhow::{Context, Result};
use clap::Parser;
use crossterm::{
    execute,
    terminal::{disable_raw_mode, LeaveAlternateScreen},
};
use guihub_core::{
    auth::AuthService,
    config::Config,
    git::{supports_required_git, GitRunner},
    i18n::I18n,
    paths::AppPaths,
};
use std::io::{self, IsTerminal};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "guihub",
    version,
    about = "A keyboard-first GitHub and Git terminal workspace"
)]
struct Args {
    /// Print environment diagnostics and exit
    #[arg(long)]
    check: bool,
    /// Run Git commands in dry-run mode
    #[arg(long)]
    dry_run: bool,
    /// Override the interface language
    #[arg(long)]
    lang: Option<String>,
    /// Use ASCII graph rendering
    #[arg(long)]
    ascii: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    install_panic_hook();
    let paths = AppPaths::discover();
    std::fs::create_dir_all(&paths.data_dir).context("creating GuiHub data directory")?;
    std::fs::create_dir_all(&paths.config_dir).context("creating GuiHub config directory")?;
    let _log_guard = init_logging(&paths.log_file)?;
    let mut config = Config::load(&paths).context("loading configuration")?;
    if args.ascii || !locale_supports_unicode() {
        config.ascii = true;
    }
    let language = I18n::resolve_language(args.lang.as_deref(), config.language.as_deref());
    let i18n = I18n::load(&language, Some(&paths.config_dir.join("lang")));
    let runner = GitRunner::new(&config.git_executable, false);
    let git_result = runner.version();
    let git_version = git_result
        .as_ref()
        .ok()
        .map(|o| o.stdout_lossy().trim().to_owned());

    if args.check {
        print_diagnostics(&paths, git_version.as_deref(), &i18n);
        if git_version
            .as_deref()
            .map_or(true, |version| !supports_required_git(version))
        {
            std::process::exit(2);
        }
        return Ok(());
    }

    let Some(version) = git_version.filter(|version| supports_required_git(version)) else {
        let detail = match git_result {
            Ok(output) => {
                let version = output.stdout_lossy().trim().to_owned();
                i18n.translate_with("git.too_old", &[("version", &version), ("minimum", "2.30")])
            }
            Err(error) => format!("{}: {}", i18n.translate("git.missing"), error),
        };
        let message = detail;
        if io::stdin().is_terminal() && io::stdout().is_terminal() {
            let _ = guihub_tui::show_git_error(&message, &i18n);
        } else {
            eprintln!("{message}\n{}", i18n.translate("git.requirement"));
            eprintln!("{}", i18n.translate("git.install_hint"));
        }
        std::process::exit(2);
    };

    let auth_service =
        AuthService::new(paths.data_dir.clone()).context("initializing GitHub authentication")?;
    let initial_user = if let Some(login) = config.current_account.as_deref() {
        match auth_service.load_token(login)? {
            Some(token) => auth_service.validate_token(&token).await.ok(),
            None => None,
        }
    } else {
        None
    };
    if args.dry_run {
        println!("Dry-run is enabled; no Git operations will be executed.");
    }
    tokio::task::block_in_place(|| {
        guihub_tui::run(config, paths, i18n, version, auth_service, initial_user)
    })
    .context("running GuiHub terminal interface")?;
    Ok(())
}

fn init_logging(path: &std::path::Path) -> Result<tracing_appender::non_blocking::WorkerGuard> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("opening log file {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let (writer, guard) = tracing_appender::non_blocking(file);
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(writer)
        .with_ansi(false)
        .with_target(false)
        .init();
    Ok(guard)
}

fn print_diagnostics(paths: &AppPaths, git: Option<&str>, i18n: &I18n) {
    println!("{}", i18n.translate("git.diagnostics"));
    let git_value = git
        .map(str::to_owned)
        .unwrap_or_else(|| i18n.translate("check.git_missing"));
    println!("{}: {}", i18n.translate("check.git"), git_value);
    println!(
        "{}: {}",
        i18n.translate("check.keyring"),
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
            i18n.translate("check.keyring_available")
        } else {
            i18n.translate("check.keyring_unavailable")
        }
    );
    println!(
        "{}: {}",
        i18n.translate("check.terminal"),
        std::env::var("TERM").unwrap_or_else(|_| i18n.translate("git.not_checked"))
    );
    println!(
        "{}: {}",
        i18n.translate("check.color"),
        std::env::var("COLORTERM").unwrap_or_else(|_| "256-color / terminal default".into())
    );
    println!(
        "{}: {}",
        i18n.translate("check.config"),
        paths.config_dir.display()
    );
    println!(
        "{}: {}",
        i18n.translate("check.data"),
        paths.data_dir.display()
    );
    println!(
        "{}: {}",
        i18n.translate("check.cache"),
        paths.cache_dir.display()
    );
    println!(
        "{}: {}",
        i18n.translate("check.log"),
        paths.log_file.display()
    );
    println!("{}: {}", i18n.translate("check.language"), i18n.language());
    let unicode = locale_supports_unicode();
    println!(
        "{}: {}",
        i18n.translate("check.unicode"),
        i18n.translate(if unicode { "check.yes" } else { "check.no" })
    );
}

fn locale_supports_unicode() -> bool {
    std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_default()
        .to_ascii_uppercase()
        .contains("UTF-8")
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|_| {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            LeaveAlternateScreen,
            crossterm::event::DisableBracketedPaste
        );
        // Do not print panic payloads: they may contain sensitive command details.
        eprintln!("GuiHub encountered an unexpected error. See ~/.local/share/guihub/guihub.log for details.");
    }));
}
