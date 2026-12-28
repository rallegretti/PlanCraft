//! The "AI Agents (MCP)" panel: start/stop the live MCP server and show how
//! to connect Claude Code or other MCP clients.
//!
//! The server requires a bearer token that changes on every start. Claude Code connects through
//! `plancraft mcp --attach`, which reads the current URL and token from an owner-only session
//! file, so its configuration keeps working across restarts; other HTTP clients get the token.

use egui::{Context, RichText};

use crate::mcp_host::McpHost;
use crate::settings::AppSettings;
use crate::theme;

/// A command or value in a code box with a copy button; `shown` may mask secrets in `text`.
fn code_line(ui: &mut egui::Ui, shown: &str, text: &str) {
    ui.horizontal(|ui| {
        egui::Frame::new().fill(theme::pal().HEADER_BG).corner_radius(4.0).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(shown).monospace()).wrap());
        });
        if ui.small_button("📋").on_hover_text("Copy").clicked() {
            ui.ctx().copy_text(text.to_string());
        }
    });
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).strong());
}

/// The running executable, quoted for a shell command line.
fn exe() -> String {
    format!("\"{}\"", exe_path(std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR"), std::env::current_exe().ok()))
}

/// The program to start PlanCraft with: the AppImage file when running from one (the AppImage
/// runtime names it in `$APPIMAGE`; the executable itself sits in a temporary mount that is gone
/// once PlanCraft closes), else the executable.
fn exe_path(appimage: Option<std::ffi::OsString>, appdir: Option<std::ffi::OsString>, current: Option<std::path::PathBuf>) -> String {
    match current {
        Some(exe) => crate::dialogs::share::running_appimage(&exe, appimage, appdir).unwrap_or(exe).display().to_string(),
        None => "plancraft".into(),
    }
}

pub fn show(
    ctx: &Context,
    open: &mut bool,
    host: &mut McpHost,
    settings: &mut AppSettings,
    ws: &plancraft_core::workspace::SharedWorkspace,
) {
    egui::Window::new("AI Agents — MCP Server").id(egui::Id::new("mcp_panel"))
            .pivot(egui::Align2::CENTER_TOP)
            .default_pos(ctx.content_rect().center_top() + egui::vec2(0.0, 120.0)).open(open).default_width(600.0).show(ctx, |ui| {
        ui.label("PlanCraft includes a Model Context Protocol (MCP) server. AI agents such as Claude Code can read and edit every part of your projects: tasks, milestones, dependencies, resources, calendars, time tracking, workload and leveling.");
        ui.add_space(8.0);
        ui.label(RichText::new("Live connection to this window").strong().size(15.0));
        ui.label("Agents edit the documents open here. Changes appear immediately and can be undone like your own edits (marked ⚡ in the undo history).");
        ui.horizontal(|ui| {
            ui.label("Port:");
            let mut port = settings.mcp_port.to_string();
            if ui.add_enabled(!host.running(), egui::TextEdit::singleline(&mut port).desired_width(60.0)).changed()
                && let Ok(p) = port.parse()
            {
                settings.mcp_port = p;
            }
            if host.running() {
                if ui.button("■ Stop server").clicked() {
                    host.stop();
                }
                ui.label(RichText::new("⚡ running").color(theme::pal().OK));
            } else if ui.add(egui::Button::new(RichText::new("▶ Start server").color(egui::Color32::WHITE)).fill(theme::pal().ACCENT)).clicked() {
                host.start(ws.clone(), ctx.clone(), settings.mcp_port, settings.mcp_read_only);
            }
            let mut auto = settings.mcp_autostart;
            if ui.checkbox(&mut auto, "Start automatically").changed() {
                settings.mcp_autostart = auto;
                settings.save();
            }
        });
        let mut read_only = settings.mcp_read_only;
        if ui
            .add_enabled(!host.running(), egui::Checkbox::new(&mut read_only, "Read only: agents can look at the plans but not change them"))
            .on_hover_text(
                "Only the tools that read are offered. After changing this, reconnect the agent (in Claude Code: /mcp) so it sees \
                 the new list.",
            )
            .on_disabled_hover_text("Stop the server to change this; it applies from the next start.")
            .changed()
        {
            settings.mcp_read_only = read_only;
            settings.save();
        }
        if host.running() && settings.mcp_read_only {
            ui.label(RichText::new("Read only: agents cannot change, save or export your plans.").small().color(theme::pal().TEXT_WEAK));
        }
        // Windows only: this copy takes the plancraft:// link scheme, or gives it back (issue
        // #81). macOS and Linux register it through their packaging.
        #[cfg(windows)]
        {
            ui.add_space(4.0);
            let exe = std::env::current_exe().ok();
            let owns = exe.as_deref().is_some_and(crate::link_scheme::registered);
            let mut want = owns;
            if ui
                .checkbox(&mut want, "Open plancraft:// links with this PlanCraft")
                .on_hover_text("A link on a web page opens the Open from Server window with the server, the account and the plan filled in. Nothing connects until you sign in there.")
                .changed()
            {
                let r = if want {
                    exe.as_deref().map(crate::link_scheme::register).transpose().map(|_: ()| ())
                } else {
                    crate::link_scheme::unregister()
                };
                match r {
                    Ok(()) => settings.link_scheme_done = true,
                    Err(e) => ui.colored_label(theme::pal().ERROR, e),
                }
                settings.save();
            }
        }
        #[cfg(not(windows))]
        {
            let _ = settings.link_scheme_done;
        }
        if let Some(e) = &host.error {
            ui.colored_label(theme::pal().ERROR, e);
        }
        let exe = exe();
        heading(ui, "Claude Code (recommended)");
        let attach = format!("claude mcp add plancraft -- {exe} mcp --attach");
        code_line(ui, &attach, &attach);
        ui.label(
            RichText::new("Add it once: it connects to this window whenever the server is running, even after PlanCraft restarts.")
                .small()
                .color(theme::pal().TEXT_WEAK),
        );
        if let (Some(url), Some(token)) = (host.url(), host.token()) {
            heading(ui, "Other HTTP MCP clients");
            code_line(ui, &url, &url);
            let id = egui::Id::new("mcp_show_token");
            let mut show_token = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
            let header = format!("--header \"Authorization: Bearer {token}\"");
            let masked = format!("--header \"Authorization: Bearer {}\"", "•".repeat(16));
            ui.horizontal(|ui| {
                code_line(ui, if show_token { &header } else { &masked }, &header);
                let label = if show_token { "Hide" } else { "Show" };
                if ui.toggle_value(&mut show_token, label).on_hover_text("Show the bearer token").changed() {
                    ctx.data_mut(|d| d.insert_temp(id, show_token));
                }
            });
            ui.label(
                RichText::new("Clients must send this bearer token. It changes each time the server starts.").small().color(theme::pal().TEXT_WEAK),
            );
            ui.add_space(2.0);
            ui.label(RichText::new(format!("Changes made by agents this session: {}", host.changes())).small().color(theme::pal().TEXT_WEAK));
        }
        ui.add_space(10.0);
        ui.separator();
        ui.label(RichText::new("Headless (stdio) mode").strong().size(15.0));
        ui.label("Agents can also run PlanCraft without the window, working directly on files:");
        let headless = format!("claude mcp add plancraft-files -- {exe} mcp path/to/project.plancraft");
        code_line(ui, &headless, &headless);
        ui.label(RichText::new("Only connect agents you trust: they can change and save your project files.").small().color(theme::pal().TEXT_WEAK));
    });
}

// AppImages are Linux only.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// Regression: from an AppImage the panel offered the temporary mount's path, which stops
    /// existing when PlanCraft closes, so the agent setup command it showed never worked.
    #[test]
    fn the_command_names_the_appimage_when_there_is_one() {
        let mounted = Some(std::path::PathBuf::from("/tmp/.mount_PlanCrAbc/usr/bin/plancraft"));
        let dir = || Some("/tmp/.mount_PlanCrAbc".into());
        assert_eq!(exe_path(Some("/home/a/PlanCraft.AppImage".into()), dir(), mounted.clone()), "/home/a/PlanCraft.AppImage");
        assert_eq!(exe_path(None, dir(), mounted.clone()), "/tmp/.mount_PlanCrAbc/usr/bin/plancraft");
        assert_eq!(exe_path(Some("".into()), dir(), mounted), "/tmp/.mount_PlanCrAbc/usr/bin/plancraft");
        assert_eq!(exe_path(None, None, None), "plancraft");
        // Inherited from another AppImage: this PlanCraft is installed.
        let installed = Some(std::path::PathBuf::from("/usr/bin/plancraft"));
        assert_eq!(exe_path(Some("/home/a/Editor.AppImage".into()), Some("/tmp/.mount_EditorX".into()), installed), "/usr/bin/plancraft");
    }
}
