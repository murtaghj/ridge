use std::time::Instant;

use ridge::app::{App, LAUNCHED_AT};
use ridge::events::UserEvent;
use winit::event_loop::EventLoop;

fn main() {
    #[cfg(unix)]
    if std::env::args_os().next().is_some_and(|p| std::path::Path::new(&p).file_name().is_some_and(|n| n == "codex")) {
        let args = std::env::args().skip(1).collect::<Vec<_>>();
        std::process::exit(ridge::agent::codex::launch(&args));
    }
    // `ridge hook`, `ridge claude …`: quick commands that never open a window.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = ridge::cli::run(&args) {
        std::process::exit(code);
    }
    LAUNCHED_AT.set(Instant::now()).ok();
    // Loading fonts is the slowest part of start-up: overlap it with
    // creating the event loop and window.
    let fonts = std::thread::spawn(ridge::render::glyphs::load_fonts);
    env_logger::init();
    let event_loop = EventLoop::<UserEvent>::with_user_event().build().expect("event loop");
    log::debug!("event loop built: {} ms after launch", LAUNCHED_AT.get().unwrap().elapsed().as_millis());
    #[cfg(target_os = "macos")]
    ridge::platform::macos::intercept_quit(event_loop.create_proxy());
    #[cfg(target_os = "macos")]
    ridge::platform::macos::menu_proxy(event_loop.create_proxy());
    ridge::platform::macos_notify::init(event_loop.create_proxy());
    let mut app = App::new(event_loop.create_proxy(), fonts);
    event_loop.run_app(&mut app).expect("run");
}
