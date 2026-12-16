//! Native window + event-loop host (winit) and software presentation.
//!
//! Two lightweight windows are managed here:
//! * the main window — created once, painted on demand by egui into a
//!   softbuffer when visible; while minimized the loop blocks in
//!   `GetMessageW` and only runs headless state ticks on background wake-ups;
//! * the tray flyout — a borderless always-on-top window created only while
//!   open and dropped as soon as it is dismissed.
//!
//! Neither uses OpenGL, Vulkan or DXGI: everything is drawn by
//! [`crate::render::SoftRenderer`] on the CPU and presented through
//! `softbuffer`, keeping the process comfortably below 50 MB.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Context, FullOutput, ViewportId};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::platform::windows::WindowAttributesExtWindows;
use winit::window::{Window, WindowId, WindowLevel};

use crate::app::{App, MainCtl};
use crate::flyout::{self, FlyoutBridge, FlyoutRequest};
use crate::render::SoftRenderer;
use crate::waker::{UserEvent, Waker};

/// Window background `BG` in `softbuffer` RGB order.
const BG_RGB: [u8; 3] = [17, 17, 19];
const MAX_DELAY: Duration = Duration::from_secs(60 * 60 * 24);

type Surface = softbuffer::Surface<Arc<Window>, Arc<Window>>;

fn nonzero(size: PhysicalSize<u32>) -> Option<(NonZeroU32, NonZeroU32)> {
    Some((NonZeroU32::new(size.width)?, NonZeroU32::new(size.height)?))
}

fn deadline_from(now: Instant, delay: Duration) -> Instant {
    now.checked_add(delay.min(MAX_DELAY))
        .unwrap_or_else(|| now + MAX_DELAY)
}

struct Main {
    window: Arc<Window>,
    state: egui_winit::State,
    _context: softbuffer::Context<Arc<Window>>,
    surface: Surface,
    renderer: SoftRenderer,
    size: PhysicalSize<u32>,
}

struct Flyout {
    window: Arc<Window>,
    ctx: Context,
    state: egui_winit::State,
    _context: softbuffer::Context<Arc<Window>>,
    surface: Surface,
    renderer: SoftRenderer,
    size: PhysicalSize<u32>,
    bridge: Arc<FlyoutBridge>,
    focused_once: bool,
    deadline: Instant,
}

pub fn run() {
    let event_loop = match EventLoop::<UserEvent>::with_user_event().build() {
        Ok(el) => el,
        Err(_) => return,
    };
    event_loop.set_control_flow(ControlFlow::Wait);
    let waker = Waker::new(event_loop.create_proxy());
    let mut host = Host::new(waker);
    let _ = event_loop.run_app(&mut host);
}

struct Host {
    waker: Waker,
    ctx: Context,
    app: Option<App>,
    main: Option<Main>,
    flyout: Option<Flyout>,
    dirty: bool,
    main_deadline: Instant,
}

impl Host {
    fn new(waker: Waker) -> Self {
        let ctx = Context::default();
        let app = App::new(&ctx, waker.clone());
        let now = Instant::now();
        Self {
            waker,
            ctx,
            app: Some(app),
            main: None,
            flyout: None,
            dirty: true,
            main_deadline: now + MAX_DELAY,
        }
    }

    fn main_visible(&self) -> bool {
        self.main
            .as_ref()
            .map(|m| {
                !m.window.is_minimized().unwrap_or(false) && m.window.is_visible().unwrap_or(true)
            })
            .unwrap_or(false)
    }

    /// Run the root state machine without painting (main window minimized or
    /// hidden in the tray).
    fn run_headless(&mut self) {
        let Some(main) = self.main.as_mut() else {
            return;
        };
        let raw = main.state.take_egui_input(&main.window);
        let ctl = MainCtl {
            window: main.window.clone(),
            waker: self.waker.clone(),
        };
        let some_app = self.app.as_mut();
        let Some(app) = some_app else {
            return;
        };
        let full = self.ctx.run(raw, |ctx| app.tick(ctx, &ctl));
        main.state
            .handle_platform_output(&main.window, full.platform_output);
        let delay = full
            .viewport_output
            .get(&ViewportId::ROOT)
            .map(|v| v.repaint_delay)
            .unwrap_or(Duration::MAX);
        self.main_deadline = deadline_from(Instant::now(), delay);
    }

    fn redraw_main(&mut self, event_loop: &ActiveEventLoop) {
        if !self.main_visible() {
            self.run_headless();
            if self
                .app
                .as_ref()
                .map(|a| a.quit_requested())
                .unwrap_or(false)
            {
                event_loop.exit();
            }
            return;
        }
        let Some(main) = self.main.as_mut() else {
            return;
        };
        let raw = main.state.take_egui_input(&main.window);
        let ctl = MainCtl {
            window: main.window.clone(),
            waker: self.waker.clone(),
        };
        let some_app = self.app.as_mut();
        let Some(app) = some_app else {
            return;
        };
        let full = self.ctx.run(raw, |ctx| {
            app.tick(ctx, &ctl);
            if !app.quit_requested() {
                app.ui(ctx, &ctl);
            }
        });
        main.state
            .handle_platform_output(&main.window, full.platform_output);
        let FullOutput {
            textures_delta,
            shapes,
            pixels_per_point,
            viewport_output,
            ..
        } = full;
        main.renderer.apply_textures(&textures_delta);

        let size = main.window.inner_size();
        if let Some((w, h)) = nonzero(size) {
            if size != main.size {
                let _ = main.surface.resize(w, h);
                main.size = size;
            }
            let primitives = self.ctx.tessellate(shapes, pixels_per_point);
            if let Ok(mut buffer) = main.surface.buffer_mut() {
                main.renderer.render(
                    &mut buffer,
                    size.width as usize,
                    size.height as usize,
                    &primitives,
                    pixels_per_point,
                    BG_RGB,
                );
                let _ = buffer.present();
            }
        }

        let now = Instant::now();
        let delay = viewport_output
            .get(&ViewportId::ROOT)
            .map(|v| v.repaint_delay)
            .unwrap_or(Duration::MAX);
        self.main_deadline = deadline_from(now, delay);
        if self
            .app
            .as_ref()
            .map(|a| a.quit_requested())
            .unwrap_or(false)
        {
            event_loop.exit();
        }
    }

    fn create_flyout(
        &mut self,
        event_loop: &ActiveEventLoop,
        bridge: Arc<FlyoutBridge>,
        x: f32,
        y: f32,
    ) -> Option<Flyout> {
        let attrs = Window::default_attributes()
            .with_title(flyout::WINDOW_TITLE)
            .with_inner_size(LogicalSize::new(
                flyout::WIDTH as f64,
                flyout::HEIGHT as f64,
            ))
            .with_position(LogicalPosition::new(x as f64, y as f64))
            .with_decorations(false)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_active(true)
            .with_skip_taskbar(true);
        let window = Arc::new(event_loop.create_window(attrs).ok()?);

        #[cfg(windows)]
        {
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = window.window_handle() {
                if let RawWindowHandle::Win32(w) = handle.as_raw() {
                    flyout::apply_window_chrome(w.hwnd.get() as *mut std::ffi::c_void);
                }
            }
        }

        let ctx = Context::default();
        crate::widgets::install_style(&ctx);
        let state = egui_winit::State::new(
            ctx.clone(),
            ViewportId::ROOT,
            window.as_ref(),
            None,
            None,
            None,
        );
        let context = softbuffer::Context::new(window.clone()).ok()?;
        let size = window.inner_size();
        let mut surface = softbuffer::Surface::new(&context, window.clone()).ok()?;
        if let Some((w, h)) = nonzero(size) {
            let _ = surface.resize(w, h);
        }
        Some(Flyout {
            window,
            ctx,
            state,
            _context: context,
            surface,
            renderer: SoftRenderer::new(),
            size,
            bridge,
            focused_once: false,
            deadline: Instant::now(),
        })
    }

    fn redraw_flyout(&mut self) {
        let Some(f) = self.flyout.as_mut() else {
            return;
        };
        let raw = f.state.take_egui_input(&f.window);
        let bridge = f.bridge.clone();
        let full = f.ctx.run(raw, |ctx| flyout::draw(ctx, &bridge));
        f.state
            .handle_platform_output(&f.window, full.platform_output);
        let FullOutput {
            textures_delta,
            shapes,
            pixels_per_point,
            ..
        } = full;
        f.renderer.apply_textures(&textures_delta);
        f.deadline = Instant::now() + Duration::from_millis(flyout::REFRESH_MS);

        let size = f.window.inner_size();
        if let Some((w, h)) = nonzero(size) {
            if size != f.size {
                let _ = f.surface.resize(w, h);
                f.size = size;
            }
            let primitives = f.ctx.tessellate(shapes, pixels_per_point);
            if let Ok(mut buffer) = f.surface.buffer_mut() {
                f.renderer.render(
                    &mut buffer,
                    size.width as usize,
                    size.height as usize,
                    &primitives,
                    pixels_per_point,
                    BG_RGB,
                );
                let _ = buffer.present();
            }
        }
    }

    fn flyout_event(&mut self, event: WindowEvent) {
        let Some(f) = self.flyout.as_mut() else {
            return;
        };
        let response = f.state.on_window_event(&f.window, &event);
        if response.repaint {
            f.window.request_redraw();
        }
        match &event {
            WindowEvent::Focused(true) => f.focused_once = true,
            WindowEvent::Focused(false) if f.focused_once => {
                // Click outside / taskbar / another window: dismiss.
                f.bridge.push_request(FlyoutRequest::Dismiss);
            }
            WindowEvent::KeyboardInput { event: key, .. }
                if key.state == ElementState::Pressed
                    && key.logical_key == Key::Named(NamedKey::Escape) =>
            {
                f.bridge.push_request(FlyoutRequest::Dismiss);
            }
            WindowEvent::CloseRequested => {
                f.bridge.push_request(FlyoutRequest::Dismiss);
            }
            WindowEvent::Resized(size) => {
                if let Some((w, h)) = nonzero(*size) {
                    let _ = f.surface.resize(w, h);
                    f.size = *size;
                }
                f.window.request_redraw();
            }
            _ => {}
        }
    }

    fn sync_flyout(&mut self, event_loop: &ActiveEventLoop) {
        let Some(app) = self.app.as_ref() else {
            return;
        };
        let open = app.flyout_open();
        if open && self.flyout.is_none() {
            let (x, y) = app.flyout_pos();
            let bridge = app.flyout_bridge().clone();
            match self.create_flyout(event_loop, bridge, x, y) {
                Some(f) => self.flyout = Some(f),
                None => {
                    if let Some(app) = self.app.as_mut() {
                        app.close_flyout();
                    }
                }
            }
        } else if !open && self.flyout.is_some() {
            // Dropping the struct closes and destroys the native window.
            self.flyout = None;
        }
    }
}

impl ApplicationHandler<UserEvent> for Host {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.main.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("DualSense → XInput")
            // Sized to fit the status card, settings card and footer exactly
            // (no dead space, no scrollbar at default size); still resizable,
            // scrolling if made shorter.
            .with_inner_size(LogicalSize::new(412.0, 522.0))
            .with_min_inner_size(LogicalSize::new(360.0, 480.0))
            .with_window_icon(crate::app::window_icon());
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(_) => {
                event_loop.exit();
                return;
            }
        };
        // Centre on the primary monitor like the previous eframe window.
        if let Some(monitor) = window
            .current_monitor()
            .or_else(|| window.primary_monitor())
        {
            let msize = monitor.size();
            let mpos = monitor.position();
            let wsize = window.outer_size();
            let x = mpos.x + (msize.width.saturating_sub(wsize.width) / 2) as i32;
            let y = mpos.y + (msize.height.saturating_sub(wsize.height) / 2) as i32;
            window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
        }
        let size = window.inner_size();
        let state = egui_winit::State::new(
            self.ctx.clone(),
            ViewportId::ROOT,
            window.as_ref(),
            None,
            None,
            None,
        );
        let context = match softbuffer::Context::new(window.clone()) {
            Ok(c) => c,
            Err(_) => {
                event_loop.exit();
                return;
            }
        };
        let mut surface = match softbuffer::Surface::new(&context, window.clone()) {
            Ok(s) => s,
            Err(_) => {
                event_loop.exit();
                return;
            }
        };
        if let Some((w, h)) = nonzero(size) {
            let _ = surface.resize(w, h);
        }
        self.main = Some(Main {
            window,
            state,
            _context: context,
            surface,
            renderer: SoftRenderer::new(),
            size,
        });
        self.dirty = false;
        if let Some(m) = &self.main {
            m.window.request_redraw();
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: UserEvent) {
        // Wakes handled in `about_to_wait` via the shared dirty flag.
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let is_main = self
            .main
            .as_ref()
            .map(|m| m.window.id() == window_id)
            .unwrap_or(false);
        if is_main {
            if matches!(event, WindowEvent::CloseRequested) {
                // X button minimizes to tray instead of exiting; only the
                // explicit Quit actions end the process.
                if let (Some(app), Some(m)) = (self.app.as_mut(), self.main.as_ref()) {
                    if !app.quit_requested() {
                        let ctl = MainCtl {
                            window: m.window.clone(),
                            waker: self.waker.clone(),
                        };
                        app.hide_to_tray(&ctl);
                    }
                }
                return;
            }
            if matches!(event, WindowEvent::RedrawRequested) {
                self.redraw_main(event_loop);
                return;
            }
            let repaint = if let Some(m) = self.main.as_mut() {
                let response = m.state.on_window_event(&m.window, &event);
                if let WindowEvent::Resized(size) = event {
                    if let Some((w, h)) = nonzero(size) {
                        let _ = m.surface.resize(w, h);
                        m.size = size;
                    }
                    true
                } else {
                    response.repaint
                }
            } else {
                false
            };
            if repaint {
                if let Some(m) = &self.main {
                    m.window.request_redraw();
                }
            }
            return;
        }

        let is_flyout = self
            .flyout
            .as_ref()
            .map(|f| f.window.id() == window_id)
            .unwrap_or(false);
        if is_flyout {
            if matches!(event, WindowEvent::RedrawRequested) {
                self.redraw_flyout();
            } else {
                self.flyout_event(event);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.app.is_none() {
            return;
        }
        if self.waker.take() {
            self.dirty = true;
        }
        let now = Instant::now();

        // 1. Background/tray wake-up: run the root logic. Paint only if the
        //    main window is on screen; otherwise a headless tick is enough.
        if self.dirty {
            self.dirty = false;
            if self.main_visible() {
                if let Some(m) = &self.main {
                    m.window.request_redraw();
                }
                self.main_deadline = now + Duration::from_millis(80);
            } else {
                self.run_headless();
            }
        }

        // 2. Create/destroy the flyout window to match app state.
        self.sync_flyout(event_loop);

        // 3. Fire due repaint timers.
        if self.main_visible() && self.main_deadline <= now {
            if let Some(m) = &self.main {
                m.window.request_redraw();
            }
            self.main_deadline = now + Duration::from_millis(80);
        }
        if let Some(f) = self.flyout.as_mut() {
            let wants = f.bridge.take_flyout_repaint();
            if wants || f.deadline <= now {
                f.window.request_redraw();
                f.deadline = now + Duration::from_millis(80);
            }
        }

        if self
            .app
            .as_ref()
            .map(|a| a.quit_requested())
            .unwrap_or(false)
        {
            event_loop.exit();
            return;
        }

        // 4. Sleep in GetMessageW until the earliest pending repaint.
        let mut next = now + MAX_DELAY;
        if self.main_visible() {
            next = next.min(self.main_deadline);
        }
        if let Some(f) = &self.flyout {
            next = next.min(f.deadline);
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(next));
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(app) = self.app.as_mut() {
            app.cleanup();
        }
        self.flyout = None;
        self.main = None;
    }
}
