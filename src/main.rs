#![windows_subsystem = "windows"]

mod app;
mod config;
mod ds5;
mod flyout;
mod input_worker;
mod mapper;
mod tray;
mod vigem;
mod widgets;

use std::sync::Arc;

fn main() -> eframe::Result<()> {
    let viewport = egui::ViewportBuilder::default()
        .with_title("DualSense → Xbox 360")
        // Sized to fit the status card, settings card and footer exactly
        // (no dead space, no scrollbar at default size); still resizable,
        // scrolling if made shorter.
        .with_inner_size([412.0, 522.0])
        .with_min_inner_size([360.0, 480.0])
        .with_icon(Arc::new(app::window_icon()));

    let options = eframe::NativeOptions {
        viewport,
        // glow (OpenGL) instead of wgpu: no Vulkan/DX12 device, shader
        // cache or extra GPU memory — the cheapest renderer egui offers.
        renderer: eframe::Renderer::Glow,
        vsync: true,
        multisampling: 0,
        ..Default::default()
    };

    eframe::run_native(
        "DualSense → Xbox 360",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}
