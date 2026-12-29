#![cfg_attr(windows, windows_subsystem = "windows")]

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use iconnect::{
    config::Settings,
    device,
    media::Still,
    session::{Options, Session, Status},
};

#[derive(Parser)]
#[command(version, about = "See and control your iPhone from your computer")]
struct Cli {
    #[arg(long, global = true, help = "Decode video on the processor instead of the graphics card")]
    software: bool,
    #[arg(long, value_name = "FILE", hide = true, help = "Show a raw HEVC file instead of a phone")]
    demo: Option<std::path::PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Check the connection step by step and say what's missing")]
    Doctor,
    #[command(about = "Save the phone's screen as a PNG")]
    Screenshot { file: std::path::PathBuf },
    #[command(about = "Forget phones that were set up for Wi-Fi")]
    Forget,
}

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    windows::use_parent_console();
    let cli = Cli::parse();
    let window = cli.command.is_none();
    start_log(window);
    std::panic::set_hook(Box::new(|panic| {
        tracing::error!("{panic}");
        #[cfg(windows)]
        if std::thread::current().name() == Some("main") {
            windows::show_error(&format!("IConnect ran into a problem and has to close.\n\n{panic}"));
        }
    }));
    let Err(error) = start(cli) else { return std::process::ExitCode::SUCCESS };
    tracing::error!("{error:#}");
    eprintln!("{error:#}");
    #[cfg(windows)]
    if window {
        windows::show_error(&format!("{error:#}"));
    }
    let _ = window;
    std::process::ExitCode::FAILURE
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::{
        System::Console::{ATTACH_PARENT_PROCESS, AttachConsole},
        UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
    };

    pub fn use_parent_console() {
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }

    pub fn show_error(text: &str) {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (text, title) = (wide(text), wide("IConnect"));
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
    }
}

fn start_log(window: bool) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "iconnect=info,error".into());
    let log = tracing_subscriber::fmt().with_env_filter(filter);
    if cfg!(windows) && window {
        let folder = iconnect::config::data_dir();
        let _ = std::fs::create_dir_all(&folder);
        if let Ok(file) = std::fs::File::create(folder.join("log.txt")) {
            log.with_ansi(false).with_writer(std::sync::Mutex::new(file)).init();
            tracing::info!("IConnect {}", env!("CARGO_PKG_VERSION"));
            return;
        }
    }
    log.with_writer(std::io::stderr).init();
}

fn start(cli: Cli) -> Result<()> {
    match cli.command {
        None => {
            let demo = cli.demo.map(|file| std::fs::read(&file).with_context(|| format!("reading {}", file.display())));
            iconnect::ui::run(cli.software, demo.transpose()?)
        }
        Some(Command::Doctor) => doctor(cli.software),
        Some(Command::Screenshot { file }) => screenshot(&file, cli.software),
        Some(Command::Forget) => {
            println!("Forgot {} phone(s).", device::wifi::forget_all()?);
            Ok(())
        }
    }
}

fn options(software_decoding: bool) -> Options {
    Options {
        computer_id: Settings::load().computer_id,
        software_decoding,
        volume: 0.0,
        share_clipboard: false,
        demo: None,
    }
}

fn go_live(session: &Session, patience: Duration) -> Result<()> {
    let start = Instant::now();
    let mut last = None;
    while start.elapsed() < patience {
        let status = session.status();
        if last.as_ref() != Some(&status) {
            println!("{:5.1}s  {status:?}", start.elapsed().as_secs_f32());
            last = Some(status.clone());
        }
        if status == Status::Live && session.pictures() > 0 {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    bail!("gave up after {} s", patience.as_secs())
}

fn doctor(software: bool) -> Result<()> {
    let session = Session::start(options(software), || {})?;
    go_live(&session, Duration::from_secs(60))?;
    if let Some(phone) = session.phone() {
        println!("Connected to {} (iOS {}, {})", phone.name, phone.ios, if phone.wireless { "Wi-Fi" } else { "USB" });
    }
    let (before, start) = (session.pictures(), Instant::now());
    std::thread::sleep(Duration::from_secs(5));
    let rate = (session.pictures() - before) as f32 / start.elapsed().as_secs_f32();
    if let Some(picture) = session.take_picture() {
        println!("Screen: {}x{}, {rate:.0} pictures/s (a still screen sends few)", picture.width, picture.height);
    }
    println!("Orientation: {:?}", session.orientation());
    Ok(())
}

fn screenshot(file: &std::path::Path, software: bool) -> Result<()> {
    let session = Session::start(options(software), || {})?;
    go_live(&session, Duration::from_secs(30))?;
    std::thread::sleep(Duration::from_millis(500));
    let picture = session.take_picture().context("no picture arrived")?;
    std::fs::write(file, Still::new(&picture, session.orientation().turns()).to_png()?)?;
    println!("Saved {}", file.display());
    Ok(())
}
