//! Files (and `plancraft://` links) the app is asked to open while it runs. On macOS,
//! double-clicking a plan in Finder (or dropping it on PlanCraft's Dock icon) sends an "open
//! documents" event to the app, whether it is starting or already running, instead of passing
//! the file on the command line (`mac_open.rs`); spreadsheets named on the command line wait
//! here too, so they open in the Import Spreadsheet window. A `plancraft://` link from a web
//! page (issue #81) arrives the same ways: as a command-line argument when the OS starts the
//! app for it, or as a Get URL event on macOS. The requests are queued here and the app is
//! woken, which handles them at the start of its next frame, the same way as File ▸ Open.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::link_open::LinkRequest;

/// At most this many files wait at once; a request beyond it is dropped (the system sends
/// requests one at a time as the user acts, so only a runaway sender reaches it).
pub const MAX_PENDING: usize = 256;

/// Paths and links waiting to be opened, and the window to wake when one arrives.
#[derive(Default)]
pub struct Inbox {
    paths: Mutex<Vec<PathBuf>>,
    links: Mutex<Vec<LinkRequest>>,
    wake: Mutex<Option<egui::Context>>,
}

impl Inbox {
    /// Queues files to open and asks the app to draw a frame.
    pub fn push(&self, paths: impl IntoIterator<Item = PathBuf>) {
        {
            let mut queue = self.paths.lock().unwrap_or_else(PoisonError::into_inner);
            let room = MAX_PENDING.saturating_sub(queue.len());
            queue.extend(paths.into_iter().take(room));
        }
        self.wake_up();
    }

    /// Queues a `plancraft://` link's request (issue #81) and asks the app to draw a frame.
    /// Nothing connects: the link only fills in the Open from Server window, where the person
    /// signs in.
    pub fn push_link(&self, request: LinkRequest) {
        let mut queue = self.links.lock().unwrap_or_else(PoisonError::into_inner);
        if queue.len() < MAX_PENDING {
            queue.push(request);
        }
        drop(queue);
        self.wake_up();
    }

    fn wake_up(&self) {
        if let Some(ctx) = self.wake.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            ctx.request_repaint();
        }
    }

    /// The window to wake when files arrive (set once the window exists; earlier requests wait).
    pub fn wake_with(&self, ctx: &egui::Context) {
        *self.wake.lock().unwrap_or_else(PoisonError::into_inner) = Some(ctx.clone());
    }

    /// Takes every waiting path, oldest first.
    pub fn take(&self) -> Vec<PathBuf> {
        std::mem::take(&mut *self.paths.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Takes every waiting `plancraft://` link request, oldest first (issue #81).
    pub fn take_links(&self) -> Vec<LinkRequest> {
        std::mem::take(&mut *self.links.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The app's inbox, which the system's event handler fills.
pub fn global() -> Arc<Inbox> {
    static GLOBAL: OnceLock<Arc<Inbox>> = OnceLock::new();
    GLOBAL.get_or_init(Default::default).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_wait_in_order_and_are_taken_once() {
        let inbox = Inbox::default();
        inbox.push([PathBuf::from("a.plancraft"), PathBuf::from("b.plancraft")]);
        inbox.push([PathBuf::from("c.plancraft")]);
        assert_eq!(inbox.take(), ["a.plancraft", "b.plancraft", "c.plancraft"].map(PathBuf::from));
        assert!(inbox.take().is_empty());
    }

    #[test]
    fn links_wait_and_are_taken_once() {
        let inbox = Inbox::default();
        let link = LinkRequest { server: "pc:47340".into(), account: "pat".into(), plan: "A.plancraft".into(), fingerprint: String::new() };
        inbox.push_link(link.clone());
        assert_eq!(inbox.take_links(), vec![link]);
        assert!(inbox.take_links().is_empty());
    }

    #[test]
    fn a_flood_of_links_is_capped() {
        let inbox = Inbox::default();
        let link =
            LinkRequest { server: "pc:47340".into(), account: String::new(), plan: "A.plancraft".into(), fingerprint: String::new() };
        for _ in 0..(MAX_PENDING + 10) {
            inbox.push_link(link.clone());
        }
        assert_eq!(inbox.take_links().len(), MAX_PENDING);
    }

    #[test]
    fn a_request_wakes_the_window() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let ctx = egui::Context::default();
        let woken = Arc::new(AtomicBool::new(false));
        let flag = woken.clone();
        ctx.set_request_repaint_callback(move |_| flag.store(true, Ordering::SeqCst));
        let inbox = Inbox::default();
        inbox.wake_with(&ctx);
        assert!(!woken.load(Ordering::SeqCst));
        inbox.push([PathBuf::from("a.plancraft")]);
        assert!(woken.load(Ordering::SeqCst));
    }

    #[test]
    fn a_flood_of_requests_is_capped() {
        let inbox = Inbox::default();
        inbox.push((0..MAX_PENDING + 50).map(|i| PathBuf::from(format!("{i}.plancraft"))));
        inbox.push([PathBuf::from("late.plancraft")]);
        let taken = inbox.take();
        assert_eq!(taken.len(), MAX_PENDING);
        assert_eq!(taken.last(), Some(&PathBuf::from(format!("{}.plancraft", MAX_PENDING - 1))));
    }
}
