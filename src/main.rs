#![windows_subsystem = "windows"]

mod app;
mod config;
mod ds5;
mod flyout;
mod host;
mod input_worker;
mod mapper;
mod render;
mod tray;
mod vigem;
mod waker;
mod widgets;

fn main() {
    host::run();
}
