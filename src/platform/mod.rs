//! Per-platform window chrome: title bar setup, the macOS traffic lights,
//! and Linux resize edges (Ridge draws its own decorations there).

pub mod linux;
pub mod macos_notify;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub mod macos_power;

use winit::window::{Window, WindowAttributes};

use crate::chrome::strip::Platform;

/// Window attributes for `platform`: the content runs under a transparent
/// title bar on macOS (the strip is the title bar); no system decorations
/// on Linux (Ridge draws its own buttons).
pub fn window_attributes(platform: Platform) -> WindowAttributes {
    let attrs = Window::default_attributes();
    #[cfg(target_os = "macos")]
    let attrs = {
        use winit::platform::macos::{OptionAsAlt, WindowAttributesExtMacOS};
        attrs
            .with_titlebar_transparent(true)
            .with_fullsize_content_view(true)
            .with_title_hidden(true)
            // Right Option composes characters; only left Option is Alt.
            .with_option_as_alt(OptionAsAlt::OnlyLeft)
    };
    match platform {
        Platform::Linux => attrs.with_decorations(false),
        Platform::MacOs => attrs,
    }
}

#[cfg(target_os = "macos")]
pub use macos::TabSpinners;

/// Working spinners animated by the system. Only macOS has them; elsewhere
/// Ridge draws its own frames.
#[cfg(not(target_os = "macos"))]
pub struct TabSpinners;

#[cfg(not(target_os = "macos"))]
impl TabSpinners {
    pub fn new(_window: &Window, _colour: crate::theme::Rgba) -> Option<TabSpinners> {
        None
    }

    pub fn set(&mut self, _slots: &[crate::chrome::strip::Rect], _window_height: f32, _scale: f32) {}
}

#[cfg(target_os = "macos")]
pub use macos_power::{PowerAssertion, set_dock_badge};

/// Keeping the machine awake: macOS only for now.
#[cfg(not(target_os = "macos"))]
#[derive(Default)]
pub struct PowerAssertion;

#[cfg(not(target_os = "macos"))]
impl PowerAssertion {
    pub fn set(&mut self, _on: bool) {}

    pub fn held(&self) -> bool {
        false
    }
}

#[cfg(not(target_os = "macos"))]
pub fn set_dock_badge(_count: usize) {}
