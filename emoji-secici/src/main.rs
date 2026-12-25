//! Small emoji picker for niri/wlroots-style Wayland compositors.
//!
//! If the focused app has an active text field (text-input-v3) we act as an input
//! method for as long as the picker is open: the compositor places our popup at the
//! text cursor and the emoji is committed as text. Otherwise the picker opens at the
//! mouse pointer on a layer surface and the emoji is typed with `wtype`.
mod data;
mod ui;

use std::{
    fs::File,
    io::{Read, Seek, Write},
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
    process::Command,
    time::{Duration, Instant},
};
use ui::Ui;
use wayland_client::{
    delegate_noop,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface,
    },
    Connection, Dispatch, EventQueue, QueueHandle, WEnum,
};
use wayland_protocols::wp::{
    cursor_shape::v1::client::{wp_cursor_shape_device_v1 as csd, wp_cursor_shape_manager_v1 as csm},
    viewporter::client::{wp_viewport, wp_viewporter},
};
use wayland_protocols_misc::{
    zwp_input_method_v2::client::{
        zwp_input_method_keyboard_grab_v2 as im_grab, zwp_input_method_manager_v2 as im_mgr,
        zwp_input_method_v2 as im, zwp_input_popup_surface_v2 as im_popup,
    },
    zwp_virtual_keyboard_v1::client::{
        zwp_virtual_keyboard_manager_v1 as vk_mgr, zwp_virtual_keyboard_v1 as vk,
    },
};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};
use xkbcommon::xkb;

type Qh = QueueHandle<App>;

#[derive(PartialEq)]
enum Mode {
    /// Waiting to learn whether a text field is active.
    Probe,
    Ime,
    Layer,
}

struct App {
    ui: Ui,
    scale: f64,
    mode: Mode,
    done: bool,
    picked: Option<&'static str>,
    dirty: bool,

    compositor: wl_compositor::WlCompositor,
    subcompositor: wl_subcompositor::WlSubcompositor,
    shm: wl_shm::WlShm,
    viewporter: wp_viewporter::WpViewporter,
    seat: wl_seat::WlSeat,
    cursor: Option<csd::WpCursorShapeDeviceV1>,

    im_active: bool,
    im_ready: bool,
    im_serial: u32,
    vkbd: Option<vk::ZwpVirtualKeyboardV1>,

    overlay: Option<wl_surface::WlSurface>,
    overlay_size: Option<(i32, i32)>,
    panel: Option<(wl_surface::WlSurface, wp_viewport::WpViewport)>,
    panel_sub: Option<wl_subsurface::WlSubsurface>,

    on_panel: bool,
    pos: (f64, f64),
    /// First pointer position on the overlay.
    anchor: Option<(f64, f64)>,
    axis: f64,

    xkb: Option<xkb::State>,
    pressed: Vec<u32>,
    repeat: Option<(u32, Instant)>,
    repeat_delay: Duration,
    repeat_every: Duration,
}

impl App {
    fn key(&mut self, code: u32, down: bool, time: u32) {
        if !down {
            self.repeat.take_if(|r| r.0 == code);
            match self.pressed.iter().position(|&c| c == code) {
                Some(i) => {
                    self.pressed.swap_remove(i);
                }
                // Pressed before we took the keyboard (Super of the shortcut): the app saw
                // the press, so it must see the release or the modifier stays stuck there.
                None => {
                    if let Some(v) = &self.vkbd {
                        v.key(time, code, 0);
                    }
                }
            }
            return;
        }
        self.pressed.push(code);
        let repeats = self.xkb.as_ref().is_some_and(|s| s.get_keymap().key_repeats((code + 8).into()));
        self.repeat = (repeats && !self.repeat_every.is_zero())
            .then(|| (code, Instant::now() + self.repeat_delay));
        self.act(code);
    }

    fn act(&mut self, code: u32) {
        let Some(st) = &self.xkb else { return };
        use xkb::keysyms as k;
        let ctrl = st.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE);
        let other = st.mod_name_is_active(xkb::MOD_NAME_LOGO, xkb::STATE_MODS_EFFECTIVE)
            || st.mod_name_is_active(xkb::MOD_NAME_ALT, xkb::STATE_MODS_EFFECTIVE);
        let sym = st.key_get_one_sym((code + 8).into()).raw();
        match sym {
            k::KEY_Escape => self.done = true,
            k::KEY_Return | k::KEY_KP_Enter => self.pick(),
            k::KEY_Left | k::KEY_ISO_Left_Tab => self.ui.step(-1),
            k::KEY_Right | k::KEY_Tab => self.ui.step(1),
            k::KEY_Up => self.ui.step(-(ui::COLS as isize)),
            k::KEY_Down => self.ui.step(ui::COLS as isize),
            k::KEY_Page_Up => self.ui.scroll(-5),
            k::KEY_Page_Down => self.ui.scroll(5),
            k::KEY_BackSpace => {
                if ctrl {
                    self.ui.query.clear();
                } else {
                    self.ui.query.pop();
                }
                self.ui.refilter();
            }
            _ => {
                let s = st.key_get_utf8((code + 8).into());
                if ctrl || other || s.is_empty() || s.chars().any(char::is_control) {
                    return;
                }
                self.ui.query.push_str(&s);
                self.ui.refilter();
            }
        }
        self.dirty = true;
    }

    fn pick(&mut self) {
        if let Some(e) = self.ui.selected() {
            self.picked = Some(e);
            self.done = true;
        }
    }

    fn keymap(&mut self, fd: OwnedFd, size: u32) {
        if let Some(v) = &self.vkbd {
            v.keymap(1, fd.as_fd(), size);
        }
        let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map = unsafe {
            xkb::Keymap::new_from_fd(&ctx, fd, size as usize, xkb::KEYMAP_FORMAT_TEXT_V1, 0)
        };
        self.xkb = map.ok().flatten().map(|m| xkb::State::new(&m));
    }

    fn modifiers(&mut self, d: u32, la: u32, lo: u32, g: u32) {
        if let Some(s) = &mut self.xkb {
            s.update_mask(d, la, lo, 0, 0, g);
        }
        if let Some(v) = &self.vkbd {
            v.modifiers(d, la, lo, g);
        }
    }

    fn repeat_info(&mut self, rate: i32, delay: i32) {
        self.repeat_delay = Duration::from_millis(delay.max(0) as u64);
        self.repeat_every =
            if rate > 0 { Duration::from_millis(1000 / rate as u64) } else { Duration::ZERO };
    }

    fn attach(&self, qh: &Qh, s: &wl_surface::WlSurface, px: &[u8], w: i32, h: i32) {
        let fd = unsafe { libc::memfd_create(c"emoji".as_ptr(), libc::MFD_CLOEXEC) };
        assert!(fd >= 0, "memfd_create");
        let mut f = unsafe { File::from_raw_fd(fd) };
        f.write_all(px).expect("shm write");
        let pool = self.shm.create_pool(f.as_fd(), px.len() as i32, qh, ());
        let buf = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, qh, ());
        pool.destroy();
        s.attach(Some(&buf), 0, 0);
        s.damage_buffer(0, 0, w, h);
    }

    fn redraw(&mut self, qh: &Qh) {
        let Some((s, vp)) = &self.panel else { return };
        let (px, w, h) = self.ui.draw(self.scale);
        vp.set_destination(ui::W, ui::H);
        self.attach(qh, s, &px, w, h);
        s.commit();
        self.dirty = false;
    }

    fn new_panel(&mut self, qh: &Qh) -> wl_surface::WlSurface {
        let s = self.compositor.create_surface(qh, ());
        let vp = self.viewporter.get_viewport(&s, qh, ());
        self.panel = Some((s.clone(), vp));
        s
    }

    /// Put the panel next to the pointer, inside the screen.
    fn place_on_overlay(&mut self, qh: &Qh) {
        let (Some(ov), Some((sw, sh))) = (self.overlay.clone(), self.overlay_size) else { return };
        let (x, y) = match self.anchor {
            Some((x, y)) => {
                let x = (x as i32 - 20).clamp(8, (sw - ui::W - 8).max(8));
                let below = y as i32 + 14;
                let y = if below + ui::H <= sh { below } else { (y as i32 - 14 - ui::H).max(8) };
                (x, y)
            }
            None => ((sw - ui::W) / 2, (sh - ui::H) / 2),
        };
        let s = self.new_panel(qh);
        let sub = self.subcompositor.get_subsurface(&s, &ov, qh, ());
        sub.set_position(x, y);
        sub.set_desync();
        self.panel_sub = Some(sub);
        self.redraw(qh);
        ov.commit();
    }
}

fn focused_scale() -> f64 {
    // The focused output's "scale" is the only such key in this JSON.
    let out = Command::new("niri").args(["msg", "--json", "focused-output"]).output();
    out.ok()
        .and_then(|o| {
            let s = String::from_utf8(o.stdout).ok()?;
            let v = s.split("\"scale\":").nth(1)?;
            v.split([',', '}']).next()?.trim().parse().ok()
        })
        .filter(|s: &f64| *s > 0.1 && *s < 10.0)
        .unwrap_or(1.0)
}

/// One instance at a time; a second launch closes the first one (toggle).
fn lock_or_toggle() -> Option<File> {
    let dir = std::env::var("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR");
    let disp = std::env::var("WAYLAND_DISPLAY").unwrap_or_default().replace('/', "_");
    let mut f = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(format!("{dir}/emoji-secici-{disp}.lock"))
        .expect("lock file");
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let mut s = String::new();
        let _ = f.read_to_string(&mut s);
        if let Ok(pid) = s.trim().parse::<i32>() {
            if pid > 1 {
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        }
        return None;
    }
    f.set_len(0).ok();
    f.rewind().ok();
    write!(f, "{}", std::process::id()).ok();
    Some(f)
}

/// Dispatch events, waiting at most `wait` for new ones.
fn pump(q: &mut EventQueue<App>, app: &mut App, wait: Option<Duration>) {
    if q.dispatch_pending(app).expect("wayland") > 0 {
        return;
    }
    let _ = q.flush();
    let Some(guard) = q.prepare_read() else { return };
    let mut p = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let ms = wait.map_or(-1, |d| d.as_millis() as i32 + 1);
    if unsafe { libc::poll(&mut p, 1, ms) } > 0 {
        let _ = guard.read();
    } else {
        drop(guard);
    }
    q.dispatch_pending(app).expect("wayland");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // `--query X --pick` inserts the first match without interaction (used for testing).
    let query = args.iter().position(|a| a == "--query").and_then(|i| args.get(i + 1)).cloned();
    let auto = args.iter().any(|a| a == "--pick");
    // `--mouse` always uses the pointer position, even in a text field.
    let mouse = args.iter().any(|a| a == "--mouse");
    let verbose = args.iter().any(|a| a == "--verbose");

    let Some(_lock) = lock_or_toggle() else { return };
    let scale = std::thread::spawn(focused_scale);

    let conn = Connection::connect_to_env().expect("no Wayland display");
    let (globals, mut q) = registry_queue_init::<App>(&conn).expect("registry");
    let qh = q.handle();
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=8, ()).expect("wl_seat");
    let pointer = seat.get_pointer(&qh, ());
    let cursor = globals
        .bind::<csm::WpCursorShapeManagerV1, _, _>(&qh, 1..=1, ())
        .ok()
        .map(|m| m.get_pointer(&pointer, &qh, ()));
    let method = globals
        .bind::<im_mgr::ZwpInputMethodManagerV2, _, _>(&qh, 1..=1, ())
        .ok()
        .filter(|_| !mouse)
        .map(|m| m.get_input_method(&seat, &qh, ()));

    let mut app = App {
        ui: Ui::new(query.unwrap_or_default()),
        scale: 1.0,
        mode: Mode::Probe,
        done: false,
        picked: None,
        dirty: false,
        compositor: globals.bind(&qh, 4..=6, ()).expect("wl_compositor"),
        subcompositor: globals.bind(&qh, 1..=1, ()).expect("wl_subcompositor"),
        shm: globals.bind(&qh, 1..=1, ()).expect("wl_shm"),
        viewporter: globals.bind(&qh, 1..=1, ()).expect("wp_viewporter"),
        seat,
        cursor,
        im_active: false,
        im_ready: false,
        im_serial: 0,
        vkbd: None,
        overlay: None,
        overlay_size: None,
        panel: None,
        panel_sub: None,
        on_panel: false,
        pos: (0.0, 0.0),
        anchor: None,
        axis: 0.0,
        xkb: None,
        pressed: vec![],
        repeat: None,
        repeat_delay: Duration::from_millis(400),
        repeat_every: Duration::from_millis(40),
    };

    // Give the focused app a moment to announce its text field.
    let end = Instant::now() + Duration::from_millis(if method.is_some() { 150 } else { 0 });
    while !app.im_ready && !app.done && Instant::now() < end {
        pump(&mut q, &mut app, Some(end.saturating_duration_since(Instant::now())));
    }
    app.scale = scale.join().unwrap_or(1.0);
    app.done = false;
    // Only report whether the focused app has an active text field.
    if args.iter().any(|a| a == "--probe") {
        println!("{}", if app.im_ready { "text field" } else { "no text field" });
        return;
    }

    let mut im_objects = None;
    let mut layer = None;
    if let Some(m) = method.as_ref().filter(|_| app.im_ready) {
        app.mode = Mode::Ime;
        app.vkbd = globals
            .bind::<vk_mgr::ZwpVirtualKeyboardManagerV1, _, _>(&qh, 1..=1, ())
            .ok()
            .map(|g| g.create_virtual_keyboard(&app.seat, &qh, ()));
        let s = app.new_panel(&qh);
        im_objects = Some((m.get_input_popup_surface(&s, &qh, ()), m.grab_keyboard(&qh, ())));
        app.redraw(&qh);
    } else {
        app.mode = Mode::Layer;
        if let Some(m) = &method {
            m.destroy();
        }
        app.seat.get_keyboard(&qh, ());
        let shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 =
            globals.bind(&qh, 1..=4, ()).expect("layer shell");
        let s = app.compositor.create_surface(&qh, ());
        let ls = shell.get_layer_surface(
            &s,
            None,
            zwlr_layer_shell_v1::Layer::Overlay,
            "emoji-secici".into(),
            &qh,
            (),
        );
        ls.set_anchor(zwlr_layer_surface_v1::Anchor::all());
        ls.set_exclusive_zone(-1);
        ls.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive);
        s.commit();
        app.overlay = Some(s);
        while app.overlay_size.is_none() && !app.done {
            pump(&mut q, &mut app, None);
        }
        // Transparent and full screen: tells us where the pointer is and catches outside clicks.
        let s = app.overlay.clone().unwrap();
        let vp = app.viewporter.get_viewport(&s, &qh, ());
        let (w, h) = app.overlay_size.unwrap_or((1, 1));
        vp.set_destination(w, h);
        app.attach(&qh, &s, &[0; 4], 1, 1);
        s.commit();
        let end = Instant::now() + Duration::from_millis(120);
        while app.anchor.is_none() && !app.done && Instant::now() < end {
            pump(&mut q, &mut app, Some(end.saturating_duration_since(Instant::now())));
        }
        app.place_on_overlay(&qh);
        layer = Some((ls, vp, s));
    }
    if verbose {
        eprintln!("mode={} scale={}", if app.mode == Mode::Ime { "ime" } else { "layer" }, app.scale);
    }

    let auto_at = auto.then(|| Instant::now() + Duration::from_millis(1500));
    while !app.done {
        let next = [app.repeat.map(|r| r.1), auto_at].into_iter().flatten().min();
        pump(&mut q, &mut app, next.map(|t| t.saturating_duration_since(Instant::now())));
        let now = Instant::now();
        if let Some((code, _)) = app.repeat.filter(|r| r.1 <= now) {
            app.repeat = Some((code, now + app.repeat_every));
            app.act(code);
        }
        if auto_at.is_some_and(|t| t <= now) {
            app.pick();
        }
        if app.dirty && !app.done {
            app.redraw(&qh);
        }
    }

    let picked = app.picked;
    if let (Some(e), Some(m), true) = (picked, &method, app.mode == Mode::Ime) {
        m.commit_string(e.into());
        m.commit(app.im_serial);
    }
    if let Some((popup, grab)) = im_objects {
        grab.release();
        popup.destroy();
        if let Some(m) = &method {
            m.destroy();
        }
    }
    if let Some(sub) = app.panel_sub.take() {
        sub.destroy();
    }
    if let Some((s, vp)) = app.panel.take() {
        vp.destroy();
        s.destroy();
    }
    if let Some((ls, vp, s)) = layer {
        vp.destroy();
        ls.destroy();
        s.destroy();
    }
    let _ = q.roundtrip(&mut app);

    if let Some(e) = picked {
        if app.mode == Mode::Layer {
            // Let the app get the keyboard back first.
            std::thread::sleep(Duration::from_millis(80));
            if let Err(err) = Command::new("wtype").arg(e).status() {
                eprintln!("wtype: {err}");
            }
        }
        data::save_recent(std::mem::take(&mut app.ui.recent), e);
    }
}

impl Dispatch<im::ZwpInputMethodV2, ()> for App {
    fn event(a: &mut Self, _: &im::ZwpInputMethodV2, e: im::Event, _: &(), _: &Connection, _: &Qh) {
        match e {
            im::Event::Activate => a.im_active = true,
            im::Event::Deactivate => a.im_active = false,
            im::Event::Done => {
                a.im_serial += 1;
                a.im_ready = a.im_active;
                // The text field went away (focus moved, window closed).
                if a.mode == Mode::Ime && !a.im_active {
                    a.done = true;
                }
            }
            im::Event::Unavailable => {
                a.im_ready = false;
                a.done = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<im_grab::ZwpInputMethodKeyboardGrabV2, ()> for App {
    fn event(
        a: &mut Self,
        _: &im_grab::ZwpInputMethodKeyboardGrabV2,
        e: im_grab::Event,
        _: &(),
        _: &Connection,
        _: &Qh,
    ) {
        match e {
            im_grab::Event::Keymap { fd, size, .. } => a.keymap(fd, size),
            im_grab::Event::Key { time, key, state, .. } => {
                a.key(key, state == WEnum::Value(wl_keyboard::KeyState::Pressed), time)
            }
            im_grab::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                a.modifiers(mods_depressed, mods_latched, mods_locked, group)
            }
            im_grab::Event::RepeatInfo { rate, delay } => a.repeat_info(rate, delay),
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for App {
    fn event(a: &mut Self, _: &wl_keyboard::WlKeyboard, e: wl_keyboard::Event, _: &(), _: &Connection, _: &Qh) {
        match e {
            wl_keyboard::Event::Keymap { fd, size, .. } => a.keymap(fd, size),
            wl_keyboard::Event::Key { time, key, state, .. } => {
                a.key(key, state == WEnum::Value(wl_keyboard::KeyState::Pressed), time)
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                a.modifiers(mods_depressed, mods_latched, mods_locked, group)
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => a.repeat_info(rate, delay),
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for App {
    fn event(a: &mut Self, _: &wl_pointer::WlPointer, e: wl_pointer::Event, _: &(), _: &Connection, _: &Qh) {
        match e {
            wl_pointer::Event::Enter { serial, surface, surface_x, surface_y } => {
                if let Some(c) = &a.cursor {
                    c.set_shape(serial, csd::Shape::Default);
                }
                a.on_panel = a.panel.as_ref().is_some_and(|p| p.0 == surface);
                a.pos = (surface_x, surface_y);
                if a.overlay.as_ref() == Some(&surface) && a.anchor.is_none() {
                    a.anchor = Some(a.pos);
                }
            }
            wl_pointer::Event::Leave { .. } => a.on_panel = false,
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                a.pos = (surface_x, surface_y);
                if a.on_panel && a.ui.hover(surface_x, surface_y) {
                    a.dirty = true;
                }
            }
            wl_pointer::Event::Button { state: WEnum::Value(wl_pointer::ButtonState::Pressed), .. } => {
                if !a.on_panel {
                    a.done = true;
                } else if a.ui.hover(a.pos.0, a.pos.1) {
                    a.pick();
                }
            }
            wl_pointer::Event::Axis { axis: WEnum::Value(wl_pointer::Axis::VerticalScroll), value, .. } => {
                a.axis += value;
                let rows = (a.axis / 15.0).trunc();
                if rows != 0.0 && a.on_panel {
                    a.axis -= rows * 15.0;
                    a.ui.scroll(rows as isize);
                    a.dirty = true;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for App {
    fn event(
        a: &mut Self,
        s: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        e: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &Qh,
    ) {
        match e {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                s.ack_configure(serial);
                a.overlay_size = Some((width.max(1) as i32, height.max(1) as i32));
            }
            zwlr_layer_surface_v1::Event::Closed => a.done = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for App {
    fn event(_: &mut Self, b: &wl_buffer::WlBuffer, e: wl_buffer::Event, _: &(), _: &Connection, _: &Qh) {
        if let wl_buffer::Event::Release = e {
            b.destroy();
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &Qh,
    ) {
    }
}

delegate_noop!(App: ignore im_popup::ZwpInputPopupSurfaceV2);
delegate_noop!(App: ignore wl_seat::WlSeat);
delegate_noop!(App: ignore wl_shm::WlShm);
delegate_noop!(App: ignore wl_surface::WlSurface);
delegate_noop!(App: wl_compositor::WlCompositor);
delegate_noop!(App: wl_subcompositor::WlSubcompositor);
delegate_noop!(App: wl_subsurface::WlSubsurface);
delegate_noop!(App: wl_shm_pool::WlShmPool);
delegate_noop!(App: wl_region::WlRegion);
delegate_noop!(App: wp_viewporter::WpViewporter);
delegate_noop!(App: wp_viewport::WpViewport);
delegate_noop!(App: csm::WpCursorShapeManagerV1);
delegate_noop!(App: csd::WpCursorShapeDeviceV1);
delegate_noop!(App: im_mgr::ZwpInputMethodManagerV2);
delegate_noop!(App: vk_mgr::ZwpVirtualKeyboardManagerV1);
delegate_noop!(App: vk::ZwpVirtualKeyboardV1);
delegate_noop!(App: zwlr_layer_shell_v1::ZwlrLayerShellV1);
