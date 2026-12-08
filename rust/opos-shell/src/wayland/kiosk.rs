// SPDX-License-Identifier: GPL-3.0-or-later
// Written by claude-mythos-5-2

//! The kiosk Wayland client: two layer-shell panels drawn with `wl_shm`.
//!
//! The client is single-threaded and uses a blocking Unix stream. It binds
//! the few globals it needs, creates one `zwlr_layer_surface_v1` per panel
//! (left and right of the hinge), paints each panel in software and starts
//! the Settings helper when the Settings button is tapped or clicked.
//!
//! Panel geometry is computed in logical (surface-local) units from the
//! output's logical size, and buffers are drawn at the output's integer
//! scale, so the kiosk works on scaled and on smaller outputs.

use std::path::{Path, PathBuf};

use crate::config::Config;

/// Resolves the Wayland socket path from the environment values.
///
/// An absolute `WAYLAND_DISPLAY` is used as is; otherwise the display name
/// (default `wayland-0`) is looked up inside `XDG_RUNTIME_DIR`.
///
/// `WAYLAND_SOCKET` (an inherited, already connected descriptor) is not
/// supported.
pub fn socket_path(
    wayland_display: Option<&str>,
    xdg_runtime_dir: Option<&str>,
) -> Result<PathBuf, String> {
    let display = wayland_display.filter(|name| !name.is_empty());
    if let Some(name) = display {
        if Path::new(name).is_absolute() {
            return Ok(PathBuf::from(name));
        }
    }
    let runtime = xdg_runtime_dir
        .filter(|dir| !dir.is_empty())
        .ok_or_else(|| {
            "cannot connect to Wayland display: XDG_RUNTIME_DIR is not set".to_string()
        })?;
    Ok(Path::new(runtime).join(display.unwrap_or("wayland-0")))
}

/// Runs the kiosk until the compositor goes away or closes a panel.
///
/// Returns `Ok(())` on a clean socket EOF or a layer surface `closed` event,
/// and an error message (without the `opos-shell: ` prefix) otherwise.
pub fn run_kiosk(config: &Config) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        imp::run(config)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = config;
        Err("Wayland kiosk needs Linux".into())
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;
    use std::fs::{File, OpenOptions};
    use std::io::{ErrorKind, Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{FileExt, OpenOptionsExt};
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};

    use super::socket_path;
    use crate::config::Config;
    use crate::geometry::{Output, Rect};
    use crate::layout::{self, Layout};
    use crate::paint;
    use crate::posture::Posture;
    use crate::wayland::fdpass;
    use crate::wayland::wire::{self, Message, MessageBuilder, Reader, WireError};

    /// Width of the whole Surface Duo output in physical pixels.
    const DUO_WIDTH: u32 = 2784;
    /// Height of the Surface Duo output in physical pixels.
    const DUO_HEIGHT: u32 = 1800;
    /// Width of one Duo panel in physical pixels.
    const PANEL_W: f64 = 1350.0;
    /// Height of one Duo panel in physical pixels.
    const PANEL_H: f64 = 1800.0;
    /// Largest panel edge the client is willing to allocate a buffer for.
    const MAX_EDGE: u32 = 16384;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Side {
        Left,
        Right,
    }

    impl Side {
        fn index(self) -> usize {
            match self {
                Side::Left => 0,
                Side::Right => 1,
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Registry,
        Callback,
        Compositor,
        Shm,
        LayerShell,
        Seat,
        Output,
        XdgOutputManager,
        XdgOutput,
        Surface(Side),
        LayerSurface(Side),
        Pool,
        Buffer,
        Pointer,
        Touch,
    }

    /// The buffer currently attached to a panel.
    struct Shown {
        id: u32,
        /// Logical (surface-local) width.
        width: u32,
        /// Logical (surface-local) height.
        height: u32,
        /// Buffer scale the buffer was drawn at.
        scale: u32,
        /// Keeps the backing shm file open for as long as the buffer lives.
        _file: File,
    }

    struct Panel {
        surface: u32,
        buffer: Option<Shown>,
        /// The buffer scale last sent with `set_buffer_scale` (1 initially).
        sent_scale: u32,
    }

    impl Panel {
        fn new() -> Panel {
            Panel {
                surface: 0,
                buffer: None,
                sent_scale: 1,
            }
        }
    }

    /// Advertised globals as `(name, version)`.
    #[derive(Default)]
    struct Globals {
        compositor: Option<(u32, u32)>,
        shm: Option<(u32, u32)>,
        layer_shell: Option<(u32, u32)>,
        seat: Option<(u32, u32)>,
        output: Option<(u32, u32)>,
        xdg_output_manager: Option<(u32, u32)>,
    }

    struct Client<'a> {
        stream: UnixStream,
        inbuf: Vec<u8>,
        chunk: Vec<u8>,
        next_id: u32,
        objects: HashMap<u32, Kind>,
        globals: Globals,
        /// True once the startup globals have been bound.
        bound_globals: bool,
        seat_bound: bool,
        sync_callback: u32,
        sync_done: bool,
        compositor_version: u32,
        shm: u32,
        panels: [Panel; 2],
        seat_version: u32,
        pointer: Option<u32>,
        touch: Option<u32>,
        pointer_focus: Option<Side>,
        pointer_pos: (i32, i32),
        /// Current output mode in physical pixels, if known.
        out_mode: Option<(u32, u32)>,
        /// Integer output scale, 1..=4.
        out_scale: u32,
        /// Logical output size from `zxdg_output_v1`, if known.
        xdg_logical: Option<(u32, u32)>,
        /// Logical output size used for the panel geometry.
        logical: (u32, u32),
        /// Logical panel width requested from the compositor.
        panel_w: u32,
        layout: Layout,
        config: &'a Config,
        child: Option<Child>,
        shm_counter: u32,
        shm_dir: PathBuf,
    }

    fn wire_err(error: WireError) -> String {
        error.to_string()
    }

    /// Scales a coordinate or length by `factor`, keeping the field's type.
    fn scale_value<T>(value: T, factor: f64, min: i64) -> T
    where
        T: Copy + Into<f64> + TryFrom<i64>,
    {
        let scaled = (value.into() * factor).round() as i64;
        T::try_from(scaled.max(min)).unwrap_or(value)
    }

    /// Connects to the compositor and runs the kiosk event loop.
    pub(super) fn run(config: &Config) -> Result<(), String> {
        let display = std::env::var("WAYLAND_DISPLAY").ok();
        let runtime = std::env::var("XDG_RUNTIME_DIR")
            .ok()
            .filter(|dir| !dir.is_empty());
        let path = socket_path(display.as_deref(), runtime.as_deref())?;
        let stream = UnixStream::connect(&path).map_err(|err| {
            format!(
                "cannot connect to Wayland display {}: {err}",
                path.display()
            )
        })?;
        let shm_dir = runtime
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let mut client = Client::new(stream, config, shm_dir);
        client.run(&path)
    }

    impl<'a> Client<'a> {
        fn new(stream: UnixStream, config: &'a Config, shm_dir: PathBuf) -> Client<'a> {
            Client {
                stream,
                inbuf: Vec::new(),
                chunk: vec![0u8; 64 * 1024],
                next_id: 2,
                objects: HashMap::new(),
                globals: Globals::default(),
                bound_globals: false,
                seat_bound: false,
                sync_callback: 0,
                sync_done: false,
                compositor_version: 1,
                shm: 0,
                panels: [Panel::new(), Panel::new()],
                seat_version: 0,
                pointer: None,
                touch: None,
                pointer_focus: None,
                pointer_pos: (0, 0),
                out_mode: None,
                out_scale: 1,
                xdg_logical: None,
                logical: (DUO_WIDTH, DUO_HEIGHT),
                panel_w: 1350,
                layout: layout::plan(Posture::Spanned, &Output::surface_duo(), config.hotspot_px),
                config,
                child: None,
                shm_counter: 0,
                shm_dir,
            }
        }

        fn new_id(&mut self, kind: Kind) -> u32 {
            let id = self.next_id;
            self.next_id += 1;
            self.objects.insert(id, kind);
            id
        }

        fn send(&mut self, bytes: Vec<u8>) -> Result<(), String> {
            self.stream
                .write_all(&bytes)
                .map_err(|e| format!("cannot write to Wayland display: {e}"))
        }

        fn bind(
            &mut self,
            registry: u32,
            name: u32,
            interface: &str,
            version: u32,
            kind: Kind,
        ) -> Result<u32, String> {
            let id = self.new_id(kind);
            self.send(
                MessageBuilder::new(registry, 0)
                    .uint(name)
                    .bind_new_id(interface, version, id)
                    .finish(),
            )?;
            Ok(id)
        }

        fn bind_seat(&mut self, registry: u32, name: u32, advertised: u32) -> Result<(), String> {
            let version = advertised.clamp(1, 5);
            if self.seat_version == 0 {
                self.seat_version = version;
            }
            self.bind(registry, name, "wl_seat", version, Kind::Seat)?;
            self.seat_bound = true;
            Ok(())
        }

        /// Sends `wl_display.sync` and waits for its `done`.
        ///
        /// Returns `Ok(true)` when the kiosk should exit cleanly.
        fn roundtrip(&mut self) -> Result<bool, String> {
            let callback = self.new_id(Kind::Callback);
            self.sync_callback = callback;
            self.sync_done = false;
            self.send(MessageBuilder::new(1, 0).new_id(callback).finish())?;
            while !self.sync_done {
                if self.read_events()? {
                    return Ok(true);
                }
            }
            Ok(false)
        }

        /// The output size in logical units.
        fn logical_size(&self) -> (u32, u32) {
            if let Some((w, h)) = self.xdg_logical {
                if w > 0 && h > 0 {
                    return (w, h);
                }
            }
            if let Some((w, h)) = self.out_mode {
                let scale = self.out_scale.clamp(1, 4);
                let (lw, lh) = (w / scale, h / scale);
                if lw > 0 && lh > 0 {
                    return (lw, lh);
                }
            }
            (DUO_WIDTH, DUO_HEIGHT)
        }

        fn run(&mut self, path: &Path) -> Result<(), String> {
            let registry = self.new_id(Kind::Registry);
            self.send(MessageBuilder::new(1, 1).new_id(registry).finish())?;
            if self.roundtrip()? {
                return Ok(());
            }

            let (compositor_name, compositor_adv) = self
                .globals
                .compositor
                .ok_or_else(|| format!("compositor lacks {}", "wl_compositor"))?;
            let (shm_name, _) = self
                .globals
                .shm
                .ok_or_else(|| format!("compositor lacks {}", "wl_shm"))?;
            let (shell_name, shell_adv) = self
                .globals
                .layer_shell
                .ok_or_else(|| format!("compositor lacks {}", "zwlr_layer_shell_v1"))?;

            self.compositor_version = compositor_adv.min(4);
            let compositor = self.bind(
                registry,
                compositor_name,
                "wl_compositor",
                self.compositor_version,
                Kind::Compositor,
            )?;
            self.shm = self.bind(registry, shm_name, "wl_shm", 1, Kind::Shm)?;
            let layer_shell = self.bind(
                registry,
                shell_name,
                "zwlr_layer_shell_v1",
                shell_adv.min(3),
                Kind::LayerShell,
            )?;
            if let Some((name, adv)) = self.globals.seat {
                self.bind_seat(registry, name, adv)?;
            }
            let output = match self.globals.output {
                Some((name, adv)) => {
                    self.bind(registry, name, "wl_output", adv.min(4), Kind::Output)?
                }
                None => 0,
            };
            if output != 0 {
                if let Some((name, adv)) = self.globals.xdg_output_manager {
                    let manager = self.bind(
                        registry,
                        name,
                        "zxdg_output_manager_v1",
                        adv.min(3),
                        Kind::XdgOutputManager,
                    )?;
                    let xdg_output = self.new_id(Kind::XdgOutput);
                    self.send(
                        MessageBuilder::new(manager, 1)
                            .new_id(xdg_output)
                            .object(output)
                            .finish(),
                    )?;
                }
            }
            self.bound_globals = true;

            // A second roundtrip so that the output events have arrived
            // before the panel geometry is computed.
            if self.roundtrip()? {
                return Ok(());
            }
            self.logical = self.logical_size();
            let ratio = f64::from(self.logical.0) / f64::from(DUO_WIDTH);
            self.panel_w = ((PANEL_W * ratio).round() as u32).max(1);

            eprintln!("opos-shell: kiosk drawing 2 panels on {}", path.display());

            for side in [Side::Left, Side::Right] {
                let surface = self.new_id(Kind::Surface(side));
                self.send(MessageBuilder::new(compositor, 0).new_id(surface).finish())?;
                self.panels[side.index()].surface = surface;

                let layer_surface = self.new_id(Kind::LayerSurface(side));
                self.send(
                    MessageBuilder::new(layer_shell, 0)
                        .new_id(layer_surface)
                        .object(surface)
                        .object(output)
                        .uint(1)
                        .string("opos-kiosk")
                        .finish(),
                )?;
                // Height 0: stretch between the top and bottom anchors.
                self.send(
                    MessageBuilder::new(layer_surface, 0)
                        .uint(self.panel_w)
                        .uint(0)
                        .finish(),
                )?;
                let anchor = match side {
                    Side::Left => 7,
                    Side::Right => 11,
                };
                self.send(MessageBuilder::new(layer_surface, 1).uint(anchor).finish())?;
                self.send(MessageBuilder::new(layer_surface, 2).int(0).finish())?;
                self.send(MessageBuilder::new(layer_surface, 4).uint(0).finish())?;
                self.send(MessageBuilder::new(surface, 6).finish())?;
            }

            loop {
                if self.read_events()? {
                    return Ok(());
                }
            }
        }

        /// Reads once and dispatches every complete message.
        ///
        /// Returns `Ok(true)` when the kiosk should exit cleanly.
        fn read_events(&mut self) -> Result<bool, String> {
            let n = match self.stream.read(&mut self.chunk) {
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => return Ok(false),
                Err(e) => return Err(format!("cannot read from Wayland display: {e}")),
            };
            if n == 0 {
                return Ok(true);
            }
            let Some(data) = self.chunk.get(..n) else {
                return Err("read returned more bytes than requested".to_string());
            };
            self.inbuf.extend_from_slice(data);
            let messages = wire::take_messages(&mut self.inbuf).map_err(wire_err)?;
            for message in &messages {
                if self.dispatch(message)? {
                    return Ok(true);
                }
            }
            self.reap_child();
            Ok(false)
        }

        fn reap_child(&mut self) {
            if let Some(child) = self.child.as_mut() {
                if !matches!(child.try_wait(), Ok(None)) {
                    self.child = None;
                }
            }
        }

        fn surface_side(&self, id: u32) -> Option<Side> {
            match self.objects.get(&id) {
                Some(Kind::Surface(side)) => Some(*side),
                _ => None,
            }
        }

        /// The buffer scale to draw with: the output scale when the bound
        /// `wl_compositor` supports `wl_surface.set_buffer_scale`.
        fn buffer_scale(&self) -> u32 {
            if self.compositor_version >= 3 {
                self.out_scale.clamp(1, 4)
            } else {
                1
            }
        }

        /// Handles one event; returns `Ok(true)` when the kiosk should exit.
        fn dispatch(&mut self, msg: &Message) -> Result<bool, String> {
            let mut r = Reader::new(&msg.body);
            if msg.object == 1 {
                match msg.opcode {
                    0 => {
                        let id = r.object().map_err(wire_err)?;
                        let code = r.uint().map_err(wire_err)?;
                        let text = r.string().map_err(wire_err)?.unwrap_or_default();
                        return Err(format!("protocol error on object {id} code {code}: {text}"));
                    }
                    1 => {
                        let id = r.uint().map_err(wire_err)?;
                        self.objects.remove(&id);
                    }
                    _ => {}
                }
                return Ok(false);
            }
            let Some(kind) = self.objects.get(&msg.object).copied() else {
                return Ok(false);
            };
            match kind {
                Kind::Registry => {
                    if msg.opcode == 0 {
                        let name = r.uint().map_err(wire_err)?;
                        let interface = r.string().map_err(wire_err)?;
                        let version = r.uint().map_err(wire_err)?;
                        let entry = Some((name, version));
                        match interface.as_deref() {
                            Some("wl_compositor") => self.globals.compositor = entry,
                            Some("wl_shm") => self.globals.shm = entry,
                            Some("zwlr_layer_shell_v1") => self.globals.layer_shell = entry,
                            Some("wl_seat") => {
                                if !self.bound_globals {
                                    self.globals.seat = entry;
                                } else if !self.seat_bound {
                                    // A seat that appeared after startup.
                                    self.bind_seat(msg.object, name, version)?;
                                }
                            }
                            Some("wl_output") if self.globals.output.is_none() => {
                                self.globals.output = entry;
                            }
                            Some("zxdg_output_manager_v1") => {
                                self.globals.xdg_output_manager = entry;
                            }
                            _ => {}
                        }
                    }
                }
                Kind::Callback => {
                    if msg.opcode == 0 && msg.object == self.sync_callback {
                        self.sync_done = true;
                    }
                }
                Kind::Output => match msg.opcode {
                    1 => {
                        let flags = r.uint().map_err(wire_err)?;
                        let width = r.int().map_err(wire_err)?;
                        let height = r.int().map_err(wire_err)?;
                        let _refresh = r.int().map_err(wire_err)?;
                        if flags & 1 != 0 {
                            if let (Ok(w), Ok(h)) = (u32::try_from(width), u32::try_from(height)) {
                                if w > 0 && h > 0 {
                                    self.out_mode = Some((w, h));
                                }
                            }
                        }
                    }
                    3 => {
                        let factor = r.int().map_err(wire_err)?;
                        self.out_scale = u32::try_from(factor.clamp(1, 4)).unwrap_or(1);
                    }
                    _ => {}
                },
                Kind::XdgOutput => {
                    if msg.opcode == 1 {
                        let width = r.int().map_err(wire_err)?;
                        let height = r.int().map_err(wire_err)?;
                        if let (Ok(w), Ok(h)) = (u32::try_from(width), u32::try_from(height)) {
                            if w > 0 && h > 0 {
                                self.xdg_logical = Some((w, h));
                            }
                        }
                    }
                }
                Kind::LayerSurface(side) => match msg.opcode {
                    0 => {
                        let serial = r.uint().map_err(wire_err)?;
                        let width = r.uint().map_err(wire_err)?;
                        let height = r.uint().map_err(wire_err)?;
                        self.send(MessageBuilder::new(msg.object, 6).uint(serial).finish())?;
                        let width = if width == 0 { self.panel_w } else { width };
                        let height = if height == 0 { self.logical.1 } else { height };
                        let scale = self.buffer_scale();
                        let panel = &self.panels[side.index()];
                        let surface = panel.surface;
                        let current = panel.buffer.as_ref().map(|b| (b.width, b.height, b.scale));
                        if current == Some((width, height, scale)) {
                            self.send(MessageBuilder::new(surface, 6).finish())?;
                        } else {
                            self.draw(side, width, height, scale)?;
                        }
                    }
                    1 => return Ok(true),
                    _ => {}
                },
                Kind::Seat => {
                    if msg.opcode == 0 {
                        let caps = r.uint().map_err(wire_err)?;
                        // The compositor removes and re-adds capabilities when
                        // input devices come and go; the old objects go inert,
                        // so they are dropped and fetched again.
                        if caps & 1 == 0 {
                            if let Some(id) = self.pointer.take() {
                                if self.seat_version >= 3 {
                                    self.send(MessageBuilder::new(id, 1).finish())?;
                                }
                                self.objects.remove(&id);
                                self.pointer_focus = None;
                            }
                        } else if self.pointer.is_none() {
                            let id = self.new_id(Kind::Pointer);
                            self.send(MessageBuilder::new(msg.object, 0).new_id(id).finish())?;
                            self.pointer = Some(id);
                        }
                        if caps & 4 == 0 {
                            if let Some(id) = self.touch.take() {
                                if self.seat_version >= 3 {
                                    self.send(MessageBuilder::new(id, 0).finish())?;
                                }
                                self.objects.remove(&id);
                            }
                        } else if self.touch.is_none() {
                            let id = self.new_id(Kind::Touch);
                            self.send(MessageBuilder::new(msg.object, 2).new_id(id).finish())?;
                            self.touch = Some(id);
                        }
                    }
                }
                Kind::Pointer => match msg.opcode {
                    0 => {
                        let _serial = r.uint().map_err(wire_err)?;
                        let surface = r.object().map_err(wire_err)?;
                        let x = r.fixed().map_err(wire_err)?;
                        let y = r.fixed().map_err(wire_err)?;
                        self.pointer_focus = self.surface_side(surface);
                        self.pointer_pos = (wire::fixed_to_i32(x), wire::fixed_to_i32(y));
                    }
                    1 => self.pointer_focus = None,
                    2 => {
                        let _time = r.uint().map_err(wire_err)?;
                        let x = r.fixed().map_err(wire_err)?;
                        let y = r.fixed().map_err(wire_err)?;
                        self.pointer_pos = (wire::fixed_to_i32(x), wire::fixed_to_i32(y));
                    }
                    3 => {
                        let _serial = r.uint().map_err(wire_err)?;
                        let _time = r.uint().map_err(wire_err)?;
                        let _button = r.uint().map_err(wire_err)?;
                        let state = r.uint().map_err(wire_err)?;
                        if state == 1 {
                            let (x, y) = self.pointer_pos;
                            self.tap(self.pointer_focus, x, y);
                        }
                    }
                    _ => {}
                },
                Kind::Touch => {
                    if msg.opcode == 0 {
                        let _serial = r.uint().map_err(wire_err)?;
                        let _time = r.uint().map_err(wire_err)?;
                        let surface = r.object().map_err(wire_err)?;
                        let _id = r.int().map_err(wire_err)?;
                        let x = r.fixed().map_err(wire_err)?;
                        let y = r.fixed().map_err(wire_err)?;
                        let side = self.surface_side(surface);
                        self.tap(side, wire::fixed_to_i32(x), wire::fixed_to_i32(y));
                    }
                }
                Kind::Compositor
                | Kind::Shm
                | Kind::LayerShell
                | Kind::XdgOutputManager
                | Kind::Surface(_)
                | Kind::Pool
                | Kind::Buffer => {}
            }
            Ok(false)
        }

        /// Handles a tap at surface-local logical `(x, y)` on `side`.
        fn tap(&mut self, side: Option<Side>, x: i32, y: i32) {
            if side != Some(Side::Right) {
                return;
            }
            let Some((w, h)) = self.panels[Side::Right.index()]
                .buffer
                .as_ref()
                .map(|b| (b.width, b.height))
            else {
                return;
            };
            if w == 0 || h == 0 {
                return;
            }
            // Logical surface coordinates to Duo panel pixels.
            let px = (f64::from(x) * PANEL_W / f64::from(w)).round() as i32;
            let py = (f64::from(y) * PANEL_H / f64::from(h)).round() as i32;
            let ox = px.saturating_add(Output::surface_duo().right_panel().x);
            let Some(argv) = layout::settings_launch(&self.layout, ox, py, self.config) else {
                return;
            };
            let Some((program, rest)) = argv.split_first() else {
                return;
            };
            if let Some(child) = self.child.as_mut() {
                if matches!(child.try_wait(), Ok(None)) {
                    return;
                }
            }
            match Command::new(program)
                .args(rest)
                .stdin(Stdio::null())
                .spawn()
            {
                Ok(child) => {
                    eprintln!("opos-shell: started settings: {program}");
                    self.child = Some(child);
                }
                Err(e) => eprintln!("opos-shell: could not start settings: {e}"),
            }
        }

        /// The Settings hotspot in buffer pixels of a right panel buffer.
        fn settings_in_buffer(&self, bw: u32, bh: u32) -> Option<Rect> {
            let offset = Output::surface_duo().right_panel().x;
            let fx = f64::from(bw) / PANEL_W;
            let fy = f64::from(bh) / PANEL_H;
            self.layout.settings_hotspot.map(|r| {
                Rect::new(
                    scale_value(r.x.saturating_sub(offset), fx, i64::MIN),
                    scale_value(r.y, fy, i64::MIN),
                    scale_value(r.w, fx, 1),
                    scale_value(r.h, fy, 1),
                )
            })
        }

        fn create_shm_file(&mut self, bytes: &[u8]) -> Result<File, String> {
            self.shm_counter = self.shm_counter.wrapping_add(1);
            let path = self.shm_dir.join(format!(
                "opos-kiosk-shm-{}-{}",
                std::process::id(),
                self.shm_counter
            ));
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|e| format!("cannot create shm file {}: {e}", path.display()))?;
            let _ = std::fs::remove_file(&path);
            file.set_len(bytes.len() as u64)
                .map_err(|e| e.to_string())?;
            file.write_all_at(bytes, 0).map_err(|e| e.to_string())?;
            Ok(file)
        }

        /// Draws a panel of logical size `width`x`height` at buffer `scale`.
        fn draw(&mut self, side: Side, width: u32, height: u32, scale: u32) -> Result<(), String> {
            if width > MAX_EDGE || height > MAX_EDGE {
                return Err(format!("unsupported panel size {width}x{height}"));
            }
            let scale = scale.clamp(1, 4);
            let buf_w = width.saturating_mul(scale);
            let buf_h = height.saturating_mul(scale);
            if buf_w > MAX_EDGE || buf_h > MAX_EDGE {
                return Err(format!("unsupported panel size {buf_w}x{buf_h}"));
            }
            let too_large = |_| "panel buffer too large".to_string();
            let w = i32::try_from(width).map_err(too_large)?;
            let h = i32::try_from(height).map_err(too_large)?;
            let bw = i32::try_from(buf_w).map_err(too_large)?;
            let bh = i32::try_from(buf_h).map_err(too_large)?;
            let scale_i = i32::try_from(scale).map_err(too_large)?;
            let stride = bw
                .checked_mul(4)
                .ok_or_else(|| "panel buffer too large".to_string())?;

            let canvas = match side {
                Side::Left => paint::paint_left(buf_w, buf_h),
                Side::Right => {
                    paint::paint_right(buf_w, buf_h, self.settings_in_buffer(buf_w, buf_h))
                }
            };
            let bytes = canvas.to_argb_bytes();
            let size = i32::try_from(bytes.len()).map_err(too_large)?;
            let file = self.create_shm_file(&bytes)?;

            let pool = self.new_id(Kind::Pool);
            let create_pool = MessageBuilder::new(self.shm, 0)
                .new_id(pool)
                .int(size)
                .finish();
            fdpass::send_with_fd(&self.stream, &create_pool, file.as_raw_fd())
                .map_err(|e| format!("cannot pass shm file to Wayland display: {e}"))?;

            let buffer = self.new_id(Kind::Buffer);
            self.send(
                MessageBuilder::new(pool, 0)
                    .new_id(buffer)
                    .int(0)
                    .int(bw)
                    .int(bh)
                    .int(stride)
                    .uint(0)
                    .finish(),
            )?;
            self.send(MessageBuilder::new(pool, 1).finish())?;

            let surface = self.panels[side.index()].surface;
            if self.panels[side.index()].sent_scale != scale && self.compositor_version >= 3 {
                self.send(MessageBuilder::new(surface, 8).int(scale_i).finish())?;
                self.panels[side.index()].sent_scale = scale;
            }
            self.send(
                MessageBuilder::new(surface, 1)
                    .object(buffer)
                    .int(0)
                    .int(0)
                    .finish(),
            )?;
            if self.compositor_version >= 4 {
                // damage_buffer: buffer coordinates.
                self.send(
                    MessageBuilder::new(surface, 9)
                        .int(0)
                        .int(0)
                        .int(bw)
                        .int(bh)
                        .finish(),
                )?;
            } else {
                // damage: surface-local coordinates.
                self.send(
                    MessageBuilder::new(surface, 2)
                        .int(0)
                        .int(0)
                        .int(w)
                        .int(h)
                        .finish(),
                )?;
            }
            self.send(MessageBuilder::new(surface, 6).finish())?;

            let old = self.panels[side.index()].buffer.replace(Shown {
                id: buffer,
                width,
                height,
                scale,
                _file: file,
            });
            if let Some(old) = old {
                self.send(MessageBuilder::new(old.id, 0).finish())?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::socket_path;
    use std::path::PathBuf;

    #[test]
    fn absolute_display_is_used_as_is() {
        assert_eq!(
            socket_path(Some("/tmp/custom/wayland-7"), None),
            Ok(PathBuf::from("/tmp/custom/wayland-7"))
        );
        assert_eq!(
            socket_path(Some("/tmp/custom/wayland-7"), Some("/run/user/1000")),
            Ok(PathBuf::from("/tmp/custom/wayland-7"))
        );
    }

    #[test]
    fn relative_display_joins_the_runtime_dir() {
        assert_eq!(
            socket_path(Some("wayland-1"), Some("/run/user/1000")),
            Ok(PathBuf::from("/run/user/1000/wayland-1"))
        );
    }

    #[test]
    fn default_display_is_wayland_0() {
        assert_eq!(
            socket_path(None, Some("/run/user/1000")),
            Ok(PathBuf::from("/run/user/1000/wayland-0"))
        );
    }

    #[test]
    fn missing_runtime_dir_is_an_error() {
        let expected =
            Err("cannot connect to Wayland display: XDG_RUNTIME_DIR is not set".to_string());
        assert_eq!(socket_path(None, None), expected);
        assert_eq!(socket_path(Some("wayland-1"), None), expected);
    }
}
