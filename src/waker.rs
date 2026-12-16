//! Tiny cross-thread wake-up handle for the UI event loop.
//!
//! Replaces `egui::Context::request_repaint()` from the worker/tray threads:
//! the UI thread only repaints when something actually changed, and the
//! event loop sleeps in `GetMessageW` (0 % CPU) in between.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use winit::event_loop::EventLoopProxy;

#[derive(Debug, Clone, Copy)]
pub enum UserEvent {
    /// Something changed on a background thread; re-check app state.
    Wake,
}

#[derive(Clone)]
pub struct Waker {
    proxy: EventLoopProxy<UserEvent>,
    dirty: Arc<AtomicBool>,
}

impl Waker {
    pub fn new(proxy: EventLoopProxy<UserEvent>) -> Self {
        Self {
            proxy,
            dirty: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Mark the UI as needing attention and wake the event loop. Coalesces
    /// bursts: only the first wake while dirty posts an event.
    pub fn wake(&self) {
        if !self.dirty.swap(true, Ordering::AcqRel) {
            let _ = self.proxy.send_event(UserEvent::Wake);
        }
    }

    /// Consume the dirty flag. Returns `true` if a wake was requested since
    /// the last call.
    pub fn take(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }
}
