//! Clickable links in text (issue #84).
//!
//! Anything that renders as text — a notes cell, a tooltip, the notes tabs, the hyperlink
//! fields — paints URLs as links and opens them with the system's handler. What a link is, and
//! what may be opened, is decided by [`plancraft_core::links`] (shared with MCP reporting and
//! tests); this module only paints and opens.

use egui::{Sense, Ui};

use plancraft_core::links;

use crate::theme;

/// A text range that is a link or plain text, with its offsets (used by the tests).
#[cfg(test)]
pub struct Span {
    #[expect(dead_code)]
    pub start: usize,
    #[expect(dead_code)]
    pub end: usize,
    pub text: String,
}

/// Splits `text` into link and plain spans, in order (byte offsets on character bounds).
#[cfg(test)]
pub fn spans(text: &str) -> Vec<Span> {
    let found = links::find(text);
    if found.is_empty() {
        return vec![Span { start: 0, end: text.len(), text: text.to_string() }];
    }
    let mut out = Vec::with_capacity(found.len() + 1);
    let mut at = 0usize;
    for l in found {
        if l.start > at {
            out.push(Span { start: at, end: l.start, text: text.get(at..l.start).unwrap_or_default().to_string() });
        }
        out.push(Span { start: l.start, end: l.end, text: l.text(text).to_string() });
        at = l.end;
    }
    if at < text.len() {
        out.push(Span { start: at, end: text.len(), text: text.get(at..).unwrap_or_default().to_string() });
    }
    out
}

/// Opens `text`'s link with the system's handler (browser, mail): `xdg-open` on Linux, `start`
/// on Windows, `open` on macOS. Never blocks; the result reaches the caller as a message.
/// Only scheme links are passed on ([`links::openable`]); anything else is reported instead.
pub fn open(text: &str) -> Result<(), String> {
    let Some(url) = links::openable(text) else {
        return Err(format!("'{text}' is not a link that can be opened (use https:// or mailto:)"));
    };
    let mut cmd = std::process::Command::new(if cfg!(target_os = "windows") {
        "cmd"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    });
    if cfg!(target_os = "windows") {
        // `cmd /c start "" url`: the empty title keeps a URL with spaces from being a title.
        cmd.arg("/c").arg("start").arg("").arg(url);
    } else {
        cmd.arg(url);
    }
    #[cfg(target_os = "linux")]
    crate::bundled_libs::clean_child(&mut cmd);
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    cmd.spawn().map(|_| ()).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "no program is set to open links".to_string()
        } else {
            format!("could not open the link: {e}")
        }
    })
}

/// Paints `text` into `ui`, with its links in the accent colour, underlined, opening on click.
/// `clicks` collects what was clicked this frame (usually one). The text is scanned once.
pub fn painted(ui: &mut Ui, text: &str, clicks: &mut Vec<String>) {
    let found = links::find(text);
    if found.is_empty() {
        ui.label(text);
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut at = 0usize;
        for l in &found {
            if l.start > at {
                ui.label(text.get(at..l.start).unwrap_or_default());
            }
            let piece = l.text(text);
            let resp = ui.add(egui::Label::new(egui::RichText::new(piece).color(theme::pal().ACCENT).underline()).sense(Sense::click()));
            if resp.clicked() {
                clicks.push(piece.to_string());
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            at = l.end;
        }
        if at < text.len() {
            ui.label(text.get(at..).unwrap_or_default());
        }
    });
}
