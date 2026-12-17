use std::time::Instant;

use ridge::app::{App, LAUNCHED_AT};
use ridge::events::UserEvent;
use winit::event_loop::EventLoop;

fn main() {
    #[cfg(unix)]
    if std::env::args_os().next().is_some_and(|p| {
        std::path::Path::new(&p)
            .file_name()
            .is_some_and(|n| n == "codex")
    }) {
        let args = std::env::args().skip(1).collect::<Vec<_>>();
        std::process::exit(ridge::agent::codex::launch(&args));
    }
    // `ridge hook`, `ridge claude …`: quick commands that never open a window.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = ridge::cli::run(&args) {
        std::process::exit(code);
    }
    let shell_tabs_in = if ridge::cli::allow_shell_tabs_here(&args) {
        std::env::current_dir().ok()
    } else { None };
    // An explicit terminal unlock must fail closed even without a display.
    let use_terminal = args.first().is_some_and(|s| s == "--unlock")
        || (cfg!(unix) && std::fs::File::open("/dev/tty").is_ok());
    let prepared = use_terminal.then(|| {
        ridge::agent::profile::Launch::prepare(args.first().map(String::as_str)).unwrap_or_else(
            |err| {
                eprintln!("ridge: {err}");
                std::process::exit(1);
            },
        )
    });
    LAUNCHED_AT.set(Instant::now()).ok();
    // Loading fonts is the slowest part of start-up: overlap it with
    // creating the event loop and window.
    let fonts = std::thread::spawn(ridge::render::glyphs::load_fonts);
    env_logger::init();
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .expect("event loop");
    log::debug!(
        "event loop built: {} ms after launch",
        LAUNCHED_AT.get().unwrap().elapsed().as_millis()
    );
    let proxy = event_loop.create_proxy();
    let mut startup = Startup {
        app: None,
        start: Some(move || {
            let profile = match prepared {
                Some(profile) => profile,
                None => ridge::agent::profile::Launch::prepare(args.first().map(String::as_str))?,
            };
            #[cfg(target_os = "macos")]
            ridge::platform::macos::intercept_quit(proxy.clone());
            #[cfg(target_os = "macos")]
            ridge::platform::macos::menu_proxy(proxy.clone());
            ridge::platform::macos_notify::init(proxy.clone());
            Ok(App::new(proxy, fonts, profile, shell_tabs_in))
        }),
    };
    event_loop.run_app(&mut startup).expect("run");
}

// Finder needs a fully launched NSApplication for the native unlock dialog.
// No hook socket, session files, or panes exist until the user has unlocked.
use winit::{
    application::ApplicationHandler, event::WindowEvent, event_loop::ActiveEventLoop,
    window::WindowId,
};

struct Startup<F> {
    app: Option<App>,
    start: Option<F>,
}

impl<F: FnOnce() -> std::io::Result<App>> ApplicationHandler<UserEvent> for Startup<F> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(start) = self.start.take() {
            self.app = Some(start().unwrap_or_else(|err| {
                eprintln!("ridge: {err}");
                std::process::exit(1);
            }));
        }
        if let Some(app) = self.app.as_mut() {
            app.resumed(event_loop);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(app) = self.app.as_mut() {
            app.about_to_wait(event_loop);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        if let Some(app) = self.app.as_mut() {
            app.user_event(event_loop, event);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(app) = self.app.as_mut() {
            app.window_event(event_loop, id, event);
        }
    }
}
