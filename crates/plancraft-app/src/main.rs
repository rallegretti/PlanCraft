//! PlanCraft — project management in Rust.
//!
//! ```text
//! plancraft [FILE.plancraft]          open the desktop app
//! plancraft mcp [FILE...] [--http ADDR]  run the MCP server without a window
//! plancraft serve FOLDER [...]          share a folder of plans (PlanCraft Server)
//! ```

// Release builds on Windows are GUI applications (no console window). Command-line
// modes reattach to the console they were started from; see `attach_parent_console`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(target_os = "linux")]
mod bundled_libs;
mod columns;
mod commands;
mod dialogs;
mod disk_watch;
mod edit;
mod fields;
mod fonts;
mod format;
mod link;
mod link_open;
mod link_scheme;
mod logo;
#[cfg(target_os = "macos")]
mod mac_open;
mod mcp_host;
mod menubar;
mod open_requests;
mod printing;
mod recovery;
mod remote;
mod settings;
mod start_page;
mod state;
mod theme;
mod views;
mod widgets;

use plancraft_core::workspace::Workspace;

/// On Windows, a GUI-subsystem process has no console. When started from a terminal
/// for a command-line mode, attach to that terminal so output is visible. Inherited
/// pipes (e.g. an MCP client talking to `plancraft mcp`) already work and are left alone.
#[cfg(windows)]
#[allow(unsafe_code)]
fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
    // SAFETY: `GetStdHandle` and `AttachConsole` take plain integer arguments and no pointers, have
    // no preconditions, and only report failure through their return values (a failure just means
    // there is no console to attach to). The returned handle is only compared, never dereferenced.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        if out.is_null() || out == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

/// Graphics backend selection. On Windows we use Direct3D 12 by default: it is always
/// present on Windows 10+, while some Vulkan drivers (e.g. older Intel HD Graphics)
/// crash during surface creation. `WGPU_BACKEND` still overrides the choice.
fn wgpu_options() -> eframe::WgpuConfiguration {
    #[allow(unused_mut)]
    let mut config = eframe::WgpuConfiguration::default();
    #[cfg(windows)]
    if std::env::var_os("WGPU_BACKEND").is_none()
        && let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup
    {
        setup.instance_descriptor.backends = eframe::wgpu::Backends::DX12;
    }
    config
}

fn main() -> anyhow::Result<()> {
    // `args_os`: a file name that is not valid UTF-8 must not stop the app (`args` would panic);
    // files are opened by their real name, options read from a lossy copy.
    let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let args: Vec<String> = raw.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    #[cfg(windows)]
    if matches!(args.first().map(String::as_str), Some("mcp" | "serve" | "--version" | "--write-icon")) {
        attach_parent_console();
    }
    if args.first().map(String::as_str) == Some("mcp") {
        // Headless MCP server: `plancraft mcp [FILE...] [--http ADDR]`.
        let code = plancraft_mcp::cli::run(args.iter().skip(1).cloned().collect());
        std::process::exit(if code == std::process::ExitCode::SUCCESS { 0 } else { 1 });
    }
    if args.first().map(String::as_str) == Some("serve") {
        // PlanCraft Server, built in: `plancraft serve FOLDER`, the same as `plancraft-server`.
        // As given: a folder whose name is not valid UTF-8 is still that folder.
        std::process::exit(plancraft_server::cli::run(raw.iter().skip(1).cloned().collect()));
    }
    plancraft_core::lock::set_app_name(format!("PlanCraft {}", env!("CARGO_PKG_VERSION")));
    if args.first().map(String::as_str) == Some("--version") {
        println!("plancraft {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.first().map(String::as_str) == Some("--write-icon") {
        // Writes the rasterized logo as a PNG: `--write-icon [PATH] [SIZE]` (used by packaging).
        let size: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(512).clamp(16, 2048);
        let img =
            image::RgbaImage::from_raw(size, size, logo::rasterize(size)).ok_or_else(|| anyhow::anyhow!("icon buffer size mismatch"))?;
        img.save(args.get(1).map(String::as_str).unwrap_or("plancraft-icon.png"))?;
        return Ok(());
    }

    // Linux packages: fill in window-system libraries this system lacks (restarts once if so).
    #[cfg(target_os = "linux")]
    bundled_libs::use_where_missing();

    let mut ws = Workspace::default();
    for a in &raw {
        let text = a.to_string_lossy();
        if text.starts_with('-') {
            continue;
        }
        // A plancraft:// link (issue #81): it opens the Open from Server window once the app is
        // up; nothing connects until the person signs in there.
        if text.get(..12).map(|h| h.eq_ignore_ascii_case("plancraft://")).unwrap_or(false) {
            match crate::link_open::LinkRequest::parse(&text) {
                Ok(link) => open_requests::global().push_link(link),
                Err(e) => eprintln!("plancraft: {e}"),
            }
            continue;
        }
        // A file:// URL (Linux's desktop entry opens files with %u): the path under it.
        let path = text
            .get(7..)
            .filter(|_| text.get(..7).is_some_and(|h| h.eq_ignore_ascii_case("file://")))
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(a));
        // A spreadsheet opens in the Import Spreadsheet window once the app is up.
        if plancraft_core::tabular::is_table_path(&path) {
            open_requests::global().push([path]);
            continue;
        }
        if let Err(e) = ws.open(&path) {
            eprintln!("plancraft: {e}");
        }
    }
    if args.iter().any(|a| a == "--demo") {
        let today = plancraft_core::dates::today();
        let back = i64::from(plancraft_core::dates::weekday_index(today.weekday())) + 14;
        let monday = plancraft_core::dates::add_days(today, -back).unwrap_or(today);
        ws.add(plancraft_core::sample::demo_project(monday), None);
    }
    let shared = ws.shared();
    // macOS hands files opened from Finder to the app as events, not on the command line.
    #[cfg(target_os = "macos")]
    mac_open::install();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("PlanCraft")
            .with_app_id("plancraft")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([900.0, 560.0])
            .with_icon(logo::icon_data()),
        wgpu_options: wgpu_options(),
        ..Default::default()
    };
    // A missing display, graphics driver or system library shows up here, sometimes as a panic
    // inside the windowing library; either way, say plainly what is wrong.
    let started = plancraft_core::guard::catch("opening the window", || {
        eframe::run_native("PlanCraft", options, Box::new(move |cc| Ok(Box::new(app::PlanCraftApp::new(cc, shared)))))
    });
    match started {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(no_window(&e.to_string())),
        Err(p) => Err(no_window(&p.message)),
    }
}

/// The error shown when the window cannot be opened.
fn no_window(cause: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "PlanCraft's window could not be opened or failed: {cause}\n\
         PlanCraft needs a graphical desktop (X11 or Wayland) with working graphics drivers. If the message \
         above names a library, install it with your system's package manager. Without a desktop, \
         `plancraft mcp` runs the MCP server, which needs no window."
    )
}
