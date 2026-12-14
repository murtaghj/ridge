//! macOS: the native traffic lights, moved into Ridge's tab strip, and
//! asking before quitting.

use std::cell::OnceCell;
use std::sync::OnceLock;

use objc2::ffi::NSUInteger;
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::rc::Retained;
use objc2::{class, ffi, msg_send, msg_send_id, sel};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply, NSView, NSWindowButton};
use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSNumber, NSPoint, ns_string};
use winit::event_loop::EventLoopProxy;

use crate::events::UserEvent;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

/// The close button's left edge, and the distance between button origins
/// (12 px button + 8 px gap), logical px.
const FIRST_X: f64 = 16.0;
const STEP_X: f64 = 20.0;

/// Centre the close, minimise and zoom buttons vertically in a strip
/// `strip_h` logical px tall. AppKit puts them back on resize, focus and
/// full-screen changes, so call it after each. Does nothing on failure.
pub fn place_traffic_lights(window: &Window, strip_h: f32) {
    let Ok(handle) = window.window_handle() else { return };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return };
    // SAFETY: winit's AppKit handle is a valid NSView for the window's life,
    // and we're on the main thread (window events arrive there).
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    let Some(ns_window) = view.window() else { return };
    let buttons = [
        NSWindowButton::NSWindowCloseButton,
        NSWindowButton::NSWindowMiniaturizeButton,
        NSWindowButton::NSWindowZoomButton,
    ]
    .map(|kind| ns_window.standardWindowButton(kind));
    let [Some(close), Some(_), Some(_)] = &buttons else { return };
    let strip_h = strip_h as f64;
    // The buttons live in the title bar container (their superview's
    // superview); make it as tall as the strip so they can sit in its middle.
    // SAFETY: plain view-hierarchy calls on the main thread.
    unsafe {
        let Some(container) = close.superview().and_then(|v| v.superview()) else { return };
        // AppKit lays the title bar out again whenever it likes (a title
        // change is enough), so this runs often: only touch what has moved.
        let mut frame = container.frame();
        let y = ns_window.frame().size.height - strip_h;
        if frame.size.height != strip_h || frame.origin.y != y {
            frame.size.height = strip_h;
            frame.origin.y = y;
            container.setFrame(frame);
        }
        for (i, button) in buttons.iter().flatten().enumerate() {
            let current = button.frame();
            // AppKit's y runs up from the bottom of the container.
            let wanted = NSPoint::new(FIRST_X + STEP_X * i as f64, (strip_h - current.size.height) / 2.0);
            if current.origin.x != wanted.x || current.origin.y != wanted.y {
                button.setFrameOrigin(wanted);
            }
        }
    }
}

/// The user's title-bar double-click setting, read once.
pub fn double_click_action() -> DoubleClick {
    static ACTION: OnceLock<DoubleClick> = OnceLock::new();
    *ACTION.get_or_init(|| {
        let out = std::process::Command::new("defaults")
            .args(["read", "-g", "AppleActionOnDoubleClick"])
            .output();
        // Unset (the default) is an error from `defaults`: zoom.
        out.ok()
            .filter(|o| o.status.success())
            .map_or(DoubleClick::Zoom, |o| map_double_click(&String::from_utf8_lossy(&o.stdout)))
    })
}

/// What double-clicking the title bar does (System Settings → Desktop &
/// Dock → "Double-click a window's title bar to").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoubleClick {
    Zoom,
    Minimise,
    Nothing,
}

fn map_double_click(s: &str) -> DoubleClick {
    match s.trim() {
        "Minimize" => DoubleClick::Minimise,
        "None" => DoubleClick::Nothing,
        _ => DoubleClick::Zoom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_click_mapping() {
        assert_eq!(map_double_click("Minimize\n"), DoubleClick::Minimise);
        assert_eq!(map_double_click("None"), DoubleClick::Nothing);
        assert_eq!(map_double_click("Maximize"), DoubleClick::Zoom);
        assert_eq!(map_double_click("Fill"), DoubleClick::Zoom);
        assert_eq!(map_double_click(""), DoubleClick::Zoom, "unset means the default, zoom");
    }
}

thread_local! {
    /// Where `applicationShouldTerminate:` sends its question (main thread).
    static QUIT_PROXY: OnceCell<EventLoopProxy<UserEvent>> = const { OnceCell::new() };
}

/// `applicationShouldTerminate:`: Cmd+Q, Quit in the Dock and logging out
/// all come here. Ridge answers later, after asking about anything still
/// running, through [`reply_to_quit`].
extern "C" fn should_terminate(_this: &AnyObject, _cmd: Sel, _sender: *mut AnyObject) -> NSUInteger {
    let asked = QUIT_PROXY.with(|p| p.get().is_some_and(|p| p.send_event(UserEvent::QuitRequested).is_ok()));
    if asked { NSApplicationTerminateReply::NSTerminateLater.0 } else { NSApplicationTerminateReply::NSTerminateNow.0 }
}

/// Route quitting through Ridge: winit's application delegate doesn't
/// answer `applicationShouldTerminate:`, so AppKit would quit at once and
/// every program in every tab would die unasked. Call once, after the event
/// loop is built (it creates the delegate).
pub fn intercept_quit(proxy: EventLoopProxy<UserEvent>) {
    QUIT_PROXY.with(|p| {
        let _ = p.set(proxy);
    });
    let Some(class) = AnyClass::get("WinitApplicationDelegate") else {
        log::warn!("winit's application delegate not found: Cmd+Q won't ask first");
        return;
    };
    type Imp = extern "C" fn(&AnyObject, Sel, *mut AnyObject) -> NSUInteger;
    // SAFETY: the signature matches `-(NSApplicationTerminateReply)
    // applicationShouldTerminate:(NSApplication *)` ("Q@:@": NSUInteger,
    // self, _cmd, sender); class_addMethod only adds (never replaces) and
    // the class lives for the whole process.
    let added = unsafe {
        let imp: unsafe extern "C" fn() = std::mem::transmute(should_terminate as Imp);
        ffi::class_addMethod(
            class as *const AnyClass as *mut ffi::objc_class,
            sel!(applicationShouldTerminate:).as_ptr(),
            Some(imp),
            c"Q@:@".as_ptr(),
        )
    };
    if added == ffi::NO {
        log::warn!("winit already answers applicationShouldTerminate: Cmd+Q won't ask first");
    } else {
        log::debug!("quit hook installed");
    }
}

/// Answer the quit request [`should_terminate`] left pending.
pub fn reply_to_quit(quit: bool) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    // SAFETY: main thread; AppKit ignores a reply with nothing pending.
    unsafe { NSApplication::sharedApplication(mtm).replyToApplicationShouldTerminate(quit) };
}

/// Stop macOS starting window drags by itself. The strip covers the title
/// bar, so without this a press on a tab is sometimes taken by the system
/// as a drag of the whole window. Ridge starts window drags itself (empty
/// strip space), which still works on a window that isn't "movable".
pub fn own_window_dragging(window: &Window) {
    let Ok(handle) = window.window_handle() else { return };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return };
    // SAFETY: winit's AppKit handle is a valid NSView for the window's life,
    // and we're on the main thread.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    if let Some(ns_window) = view.window() {
        ns_window.setMovable(false);
        // SAFETY: a plain getter on the main thread.
        log::debug!("system window dragging off (movable: {})", unsafe { ns_window.isMovable() });
    }
}

/// Winit can omit the final cursor move when the button comes up
/// outside the source view. Read that release in the source's coordinates,
/// even if the new window has become key in the meantime.
pub fn drag_release_point(window: &Window) -> Option<(f64, f64)> {
    let mtm = MainThreadMarker::new()?;
    let event = NSApplication::sharedApplication(mtm).currentEvent()?;
    let handle = window.window_handle().ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return None };
    // SAFETY: AppKit is on the main thread. The live winit window owns
    // its flipped content view. Only mouse events have this location.
    unsafe {
        if event.r#type() != objc2_app_kit::NSEventType::LeftMouseUp { return None; }
        let view: &NSView = handle.ns_view.cast().as_ref();
        let screen = event.window(mtm)?.convertPointToScreen(event.locationInWindow());
        let local = view.convertPoint_fromView(view.window()?.convertPointFromScreen(screen), None);
        let scale = window.scale_factor();
        Some((local.x * scale, local.y * scale))
    }
}

/// Reveal the destination strip and its insertion mark under the moving window.
pub fn show_drop_target(window: &Window, over_target: bool) {
    let Ok(handle) = window.window_handle() else { return };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return };
    // SAFETY: winit owns this view and we update the window on the main thread.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    if let Some(ns_window) = view.window() {
        unsafe { ns_window.setAlphaValue(if over_target { 0.38 } else { 1.0 }) };
    }
}

// ---- working spinners ----

/// Opaque Core Graphics types, so messages carrying them encode correctly.
#[repr(C)]
struct CGPath {
    _private: [u8; 0],
}
#[repr(C)]
struct CGColor {
    _private: [u8; 0],
}
// SAFETY: these match the Objective-C encodings `^{CGPath=}` and `^{CGColor=}`.
unsafe impl objc2::RefEncode for CGPath {
    const ENCODING_REF: objc2::Encoding = objc2::Encoding::Pointer(&objc2::Encoding::Struct("CGPath", &[]));
}
unsafe impl objc2::RefEncode for CGColor {
    const ENCODING_REF: objc2::Encoding = objc2::Encoding::Pointer(&objc2::Encoding::Struct("CGColor", &[]));
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPathCreateMutable() -> *mut CGPath;
    fn CGPathAddArc(path: *mut CGPath, m: *const std::ffi::c_void, x: f64, y: f64, r: f64, start: f64, end: f64, clockwise: bool);
    fn CGPathRelease(path: *const CGPath);
    fn CGColorCreateSRGB(r: f64, g: f64, b: f64, a: f64) -> *mut CGColor;
    fn CGColorRelease(colour: *const CGColor);
}

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

/// Seconds per turn.
const SPINNER_PERIOD: f64 = 1.0;

/// Working spinners as Core Animation layers above the window's content.
/// The system's compositor turns them, so a spinning tab costs Ridge no
/// redraws: Ridge only says where the spinners are.
pub struct TabSpinners {
    host: Retained<AnyObject>,
    colour: [f64; 4],
    layers: Vec<Retained<AnyObject>>,
    /// What `set` last applied, to skip repeats.
    applied: (Vec<crate::chrome::strip::Rect>, f32, f32),
}

impl TabSpinners {
    /// `None` if the window has no layer to host them.
    pub fn new(window: &Window, colour: crate::theme::Rgba) -> Option<TabSpinners> {
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return None };
        // SAFETY: winit's AppKit handle is a valid NSView for the window's
        // life, and we're on the main thread.
        let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
        // SAFETY: `layer` returns the view's CALayer or nil.
        let host: Option<Retained<AnyObject>> = unsafe { msg_send_id![view, layer] };
        if let Some(ns_window) = view.window() {
            // SAFETY: a plain getter on the main thread.
            log::debug!("system spinners on window {}", unsafe { ns_window.windowNumber() });
        }
        let [r, g, b, a] = colour.0;
        Some(TabSpinners {
            host: host?,
            colour: [r.into(), g.into(), b.into(), a.into()],
            layers: Vec::new(),
            applied: (Vec::new(), 0.0, 0.0),
        })
    }

    /// Show one spinner in each of `slots` (logical px from the window's
    /// top-left), and none elsewhere.
    pub fn set(&mut self, slots: &[crate::chrome::strip::Rect], window_height: f32, scale: f32) {
        if self.applied.0 == slots && self.applied.1 == window_height && self.applied.2 == scale {
            return;
        }
        // SAFETY: Core Animation calls on the main thread, on layers this
        // struct owns and the view's own layer.
        unsafe {
            // Move layers at once: no implicit slide between positions.
            let _: () = msg_send![class!(CATransaction), begin];
            let _: () = msg_send![class!(CATransaction), setDisableActions: true];
            let flipped: bool = msg_send![&*self.host, contentsAreFlipped];
            while self.layers.len() > slots.len() {
                if let Some(layer) = self.layers.pop() {
                    let _: () = msg_send![&*layer, removeFromSuperlayer];
                }
            }
            while self.layers.len() < slots.len() {
                let layer = self.new_layer(flipped);
                let _: () = msg_send![&*self.host, addSublayer: &*layer];
                self.layers.push(layer);
            }
            for (i, (layer, slot)) in self.layers.iter().zip(slots).enumerate() {
                if self.applied.0.get(i).is_none_or(|old| old.w != slot.w) {
                    Self::size_ring(layer, slot.w);
                }
                let (cx, cy) = slot.centre();
                let y = if flipped { cy } else { window_height - cy };
                let _: () = msg_send![&**layer, setPosition: CGPoint::new(cx.into(), y.into())];
                let _: () = msg_send![&**layer, setContentsScale: f64::from(scale)];
            }
            let _: () = msg_send![class!(CATransaction), commit];
        }
        self.applied = (slots.to_vec(), window_height, scale);
    }

    /// Resize the path only when the tab changes size. Moving a tab
    /// leaves its rotation and path alone.
    unsafe fn size_ring(layer: &AnyObject, side: f32) {
        use crate::render::icons::{SPINNER_RADIUS, SPINNER_SIZE, SPINNER_STROKE};
        let factor = f64::from(side / SPINNER_SIZE);
        let side = f64::from(side);
        let half = side / 2.0;
        unsafe {
            let bounds = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(side, side));
            let _: () = msg_send![layer, setBounds: bounds];
            let path = CGPathCreateMutable();
            CGPathAddArc(path, std::ptr::null(), half, half, factor * f64::from(SPINNER_RADIUS), 0.0, 1.5 * std::f64::consts::PI, false);
            let _: () = msg_send![layer, setPath: path.cast_const()];
            CGPathRelease(path);
            let _: () = msg_send![layer, setLineWidth: factor * f64::from(SPINNER_STROKE)];
        }
    }

    /// A three-quarter ring that turns forever.
    unsafe fn new_layer(&self, flipped: bool) -> Retained<AnyObject> {
        unsafe {
            let layer: Retained<AnyObject> = msg_send_id![class!(CAShapeLayer), layer];
            let [r, g, b, a] = self.colour;
            let stroke = CGColorCreateSRGB(r, g, b, a);
            let _: () = msg_send![&*layer, setStrokeColor: stroke.cast_const()];
            CGColorRelease(stroke);
            let _: () = msg_send![&*layer, setFillColor: std::ptr::null::<CGColor>()];
            let _: () = msg_send![&*layer, setLineCap: ns_string!("round")];
            // Above the Metal layer the content is drawn into.
            let _: () = msg_send![&*layer, setZPosition: 1.0f64];

            let spin: Retained<AnyObject> =
                msg_send_id![class!(CABasicAnimation), animationWithKeyPath: ns_string!("transform.rotation.z")];
            // Clockwise on screen: the sign depends on which way y runs.
            let turn = if flipped { std::f64::consts::TAU } else { -std::f64::consts::TAU };
            let _: () = msg_send![&*spin, setFromValue: &*NSNumber::new_f64(0.0)];
            let _: () = msg_send![&*spin, setToValue: &*NSNumber::new_f64(turn)];
            let _: () = msg_send![&*spin, setDuration: SPINNER_PERIOD];
            let _: () = msg_send![&*spin, setRepeatCount: f32::INFINITY];
            // Keep turning after the window is hidden and shown again.
            let _: () = msg_send![&*spin, setRemovedOnCompletion: false];
            let _: () = msg_send![&*layer, addAnimation: &*spin, forKey: ns_string!("spin")];
            layer
        }
    }
}

impl Drop for TabSpinners {
    fn drop(&mut self) {
        for layer in self.layers.drain(..) {
            // SAFETY: our own layer, on the main thread.
            let _: () = unsafe { msg_send![&*layer, removeFromSuperlayer] };
        }
    }
}

// ---- the menu bar ----

thread_local! {
    static MENU_PROXY: OnceCell<EventLoopProxy<UserEvent>> = const { OnceCell::new() };
    /// The actions behind the menu items, by item tag.
    static MENU_ACTIONS: std::cell::RefCell<Vec<crate::input::shortcuts::Action>> = const { std::cell::RefCell::new(Vec::new()) };
    static MENU_DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Where chosen menu items are reported. Call once, at start.
pub fn menu_proxy(proxy: EventLoopProxy<UserEvent>) {
    MENU_PROXY.with(|p| {
        let _ = p.set(proxy);
    });
}

/// A menu item of Ridge's own was chosen: its tag names the action.
extern "C" fn menu_chosen(_this: &AnyObject, _cmd: Sel, sender: *mut AnyObject) {
    if sender.is_null() {
        return;
    }
    // SAFETY: AppKit passes the NSMenuItem that was chosen.
    let tag: isize = unsafe { msg_send![sender, tag] };
    let action = MENU_ACTIONS.with(|a| usize::try_from(tag).ok().and_then(|i| a.borrow().get(i).copied()));
    if let Some(action) = action {
        MENU_PROXY.with(|p| {
            if let Some(p) = p.get() {
                let _ = p.send_event(UserEvent::Menu(action));
            }
        });
    }
}

/// About Ridge: the standard panel, told what to say (run unbundled, the
/// system knows nothing about the app).
extern "C" fn show_about(_this: &AnyObject, _cmd: Sel, _sender: *mut AnyObject) {
    use objc2_foundation::NSString;
    let Some(mtm) = MainThreadMarker::new() else { return };
    // SAFETY: main thread; plain Foundation objects, and the keys are the
    // documented NSAboutPanelOption names.
    unsafe {
        let options: Retained<AnyObject> = msg_send_id![class!(NSMutableDictionary), new];
        let set = |key: &str, value: &AnyObject| {
            let _: () = msg_send![&*options, setObject: value, forKey: &*NSString::from_str(key)];
        };
        set("ApplicationName", &NSString::from_str("Ridge"));
        set("ApplicationVersion", &NSString::from_str(env!("CARGO_PKG_VERSION")));
        // Just "Version 0.1.0": no build number in brackets after it.
        set("Version", &NSString::from_str(""));
        // The icon in its own shape (the app's icon file fills its square,
        // for the Dock to cut; here nothing would cut it).
        let bundle: Retained<AnyObject> = msg_send_id![class!(NSBundle), mainBundle];
        let icon: Option<Retained<AnyObject>> = msg_send_id![&*bundle, imageForResource: ns_string!("RidgeAbout")];
        if let Some(icon) = icon {
            set("ApplicationIcon", &icon);
        }
        let credits: Retained<AnyObject> = msg_send_id![msg_send_id![class!(NSAttributedString), alloc], initWithString: &*NSString::from_str(ABOUT_CREDITS)];
        // The panel draws credits black, left-aligned, on any background
        // unless told: centred under the name, in the quieter label colour.
        let credits: Retained<AnyObject> = {
            let text: Retained<AnyObject> = msg_send_id![msg_send_id![class!(NSMutableAttributedString), alloc], initWithAttributedString: &*credits];
            let colour: Retained<AnyObject> = msg_send_id![class!(NSColor), secondaryLabelColor];
            let font: Retained<AnyObject> = msg_send_id![class!(NSFont), systemFontOfSize: 11.0f64];
            let style: Retained<AnyObject> = msg_send_id![class!(NSMutableParagraphStyle), new];
            // NSTextAlignmentCenter (the number differs on Intel Macs).
            let centre: isize = if cfg!(target_arch = "aarch64") { 1 } else { 2 };
            let _: () = msg_send![&*style, setAlignment: centre];
            let _: () = msg_send![&*style, setLineSpacing: 2.0f64];
            let len: NSUInteger = msg_send![&*text, length];
            let range = objc2_foundation::NSRange::new(0, len);
            let _: () = msg_send![&*text, addAttribute: ns_string!("NSColor"), value: &*colour, range: range];
            let _: () = msg_send![&*text, addAttribute: ns_string!("NSFont"), value: &*font, range: range];
            let _: () = msg_send![&*text, addAttribute: ns_string!("NSParagraphStyle"), value: &*style, range: range];
            text
        };
        set("Credits", &credits);
        let app = NSApplication::sharedApplication(mtm);
        let _: () = msg_send![&*app, orderFrontStandardAboutPanelWithOptions: &*options];
        let _: () = msg_send![&*app, activateIgnoringOtherApps: true];
    }
}

const ABOUT_CREDITS: &str = "A terminal for coding agents.\nSee who is working, answer who is waiting.";

/// Put up Ridge's menu bar in place of winit's bare default. Safe to call
/// again; only the first call builds it.
pub fn install_menu() {
    use crate::menu::{ALT, CMD, CTRL, Command, Entry, Role, SHIFT, menus};
    use objc2_foundation::NSString;
    let Some(mtm) = MainThreadMarker::new() else { return };
    if MENU_DONE.with(|d| d.replace(true)) {
        return;
    }
    // The object the items send to.
    let Some(mut builder) = objc2::declare::ClassBuilder::new("RidgeMenuTarget", class!(NSObject)) else {
        log::warn!("menu target class already exists: keeping the default menu");
        return;
    };
    // SAFETY: both functions match `-(void)x:(id)sender` ("v@:@").
    unsafe {
        builder.add_method(sel!(ridgeMenu:), menu_chosen as extern "C" fn(_, _, _));
        builder.add_method(sel!(ridgeAbout:), show_about as extern "C" fn(_, _, _));
    }
    let class = builder.register();
    // SAFETY: main thread; standard NSMenu / NSMenuItem calls. The target
    // is deliberately never released: menu items don't retain it.
    unsafe {
        let target: Retained<AnyObject> = msg_send_id![class, new];
        let target = Retained::into_raw(target);
        let app = NSApplication::sharedApplication(mtm);
        let new_menu = |title: &str| -> Retained<AnyObject> {
            msg_send_id![msg_send_id![class!(NSMenu), alloc], initWithTitle: &*NSString::from_str(title)]
        };
        let bar = new_menu("");
        for menu in menus() {
            let sub = new_menu(menu.title);
            for entry in menu.entries {
                let item: Retained<AnyObject> = match entry {
                    Entry::Separator => msg_send_id![class!(NSMenuItem), separatorItem],
                    Entry::Services => {
                        let services = new_menu("Services");
                        let item: Retained<AnyObject> = msg_send_id![msg_send_id![class!(NSMenuItem), alloc], initWithTitle: ns_string!("Services"), action: None::<Sel>, keyEquivalent: ns_string!("")];
                        let _: () = msg_send![&*item, setSubmenu: &*services];
                        let _: () = msg_send![&*app, setServicesMenu: &*services];
                        item
                    },
                    Entry::Item { title, key, mods, command } => {
                        let (selector, ours) = match command {
                            Command::Run(_) => (sel!(ridgeMenu:), true),
                            Command::About => (sel!(ridgeAbout:), true),
                            Command::Hide => (sel!(hide:), false),
                            Command::HideOthers => (sel!(hideOtherApplications:), false),
                            Command::ShowAll => (sel!(unhideAllApplications:), false),
                            Command::Quit => (sel!(terminate:), false),
                            Command::Minimize => (sel!(performMiniaturize:), false),
                            Command::Zoom => (sel!(performZoom:), false),
                            Command::FullScreen => (sel!(toggleFullScreen:), false),
                            Command::BringAllToFront => (sel!(arrangeInFront:), false),
                        };
                        let item: Retained<AnyObject> = msg_send_id![msg_send_id![class!(NSMenuItem), alloc], initWithTitle: &*NSString::from_str(title), action: Some(selector), keyEquivalent: &*NSString::from_str(key)];
                        // NSEventModifierFlags: shift, control, option, command.
                        let mask: NSUInteger = [(SHIFT, 1 << 17), (CTRL, 1 << 18), (ALT, 1 << 19), (CMD, 1 << 20)]
                            .iter()
                            .filter(|(bit, _)| mods & bit != 0)
                            .map(|(_, flag)| *flag as NSUInteger)
                            .sum();
                        let _: () = msg_send![&*item, setKeyEquivalentModifierMask: mask];
                        if ours {
                            let _: () = msg_send![&*item, setTarget: target];
                        }
                        if let Command::Run(action) = command {
                            let tag = MENU_ACTIONS.with(|a| {
                                a.borrow_mut().push(action);
                                a.borrow().len() - 1
                            });
                            let _: () = msg_send![&*item, setTag: tag as isize];
                        }
                        item
                    },
                };
                let _: () = msg_send![&*sub, addItem: &*item];
            }
            let holder: Retained<AnyObject> = msg_send_id![class!(NSMenuItem), new];
            let _: () = msg_send![&*holder, setSubmenu: &*sub];
            let _: () = msg_send![&*bar, addItem: &*holder];
            match menu.role {
                Role::Window => {
                    let _: () = msg_send![&*app, setWindowsMenu: &*sub];
                },
                Role::Help => {
                    let _: () = msg_send![&*app, setHelpMenu: &*sub];
                },
                Role::App | Role::Plain => {},
            }
        }
        let _: () = msg_send![&*app, setMainMenu: &*bar];
    }
    log::debug!("menu bar installed");
}

/// Finder launches have no controlling terminal. Never open a pane (or
/// start a hook listener) before a native secure field has been accepted.
pub(crate) fn unlock_profile<T>(unlock: impl Fn(&str) -> std::io::Result<T>) -> std::io::Result<T> {
    use objc2_foundation::NSString;
    let mtm = MainThreadMarker::new().expect("unlock on main thread");
    let app = NSApplication::sharedApplication(mtm);
    let mut failed = false;
    let mut message = String::from("Enter your Ridge passphrase to open your encrypted inbox and sessions.");
    loop {
        // SAFETY: standard NSAlert and NSSecureTextField selectors on the
        // main thread. All AppKit objects stay within this autorelease pool.
        let pass = objc2::rc::autoreleasepool(|_| unsafe {
            let _: () = msg_send![&app, activateIgnoringOtherApps: true];
            let alert: Retained<AnyObject> = msg_send_id![class!(NSAlert), new];
            let _: () = msg_send![&alert, setMessageText: ns_string!("Unlock Ridge")];
            let _: () = msg_send![&alert, setInformativeText: &*NSString::from_str(&message)];
            if failed {
                let _: *mut AnyObject = msg_send![&alert, addButtonWithTitle: ns_string!("Quit")];
                let _: isize = msg_send![&alert, runModal];
                return None;
            }
            let _: *mut AnyObject = msg_send![&alert, addButtonWithTitle: ns_string!("Unlock")];
            let _: *mut AnyObject = msg_send![&alert, addButtonWithTitle: ns_string!("Quit")];
            let rect = CGRect::new(CGPoint::new(0., 0.), CGSize::new(300., 24.));
            let field: Retained<AnyObject> = msg_send_id![msg_send_id![class!(NSSecureTextField), alloc], initWithFrame: rect];
            let _: () = msg_send![&alert, setAccessoryView: &*field];
            let window: *mut AnyObject = msg_send![&alert, window];
            let _: () = msg_send![window, setInitialFirstResponder: &*field];
            let button: isize = msg_send![&alert, runModal];
            if button != 1000 { return None; }
            let text: Retained<NSString> = msg_send_id![&field, stringValue];
            let value = zeroize::Zeroizing::new(text.to_string());
            let _: () = msg_send![&field, setStringValue: ns_string!("")];
            Some(value)
        });
        let Some(pass) = pass else { return Err(std::io::Error::other("Ridge remains locked.")); };
        match unlock(&pass) {
            Ok(value) => return Ok(value),
            Err(err) => {
                failed = err.kind() != std::io::ErrorKind::InvalidInput;
                message = err.to_string();
            }
        }
    }
}
