// SPDX-License-Identifier: GPL-3.0-or-later
// Written by claude-mythos-5-2
#![cfg(target_os = "linux")]

//! Runs the kiosk against a minimal fake Wayland compositor.
//!
//! The fake speaks just enough of the wire protocol to advertise globals,
//! answer `wl_display.sync`, describe one output, configure layer surfaces
//! and record what the client does with them.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_opos-shell");
const LIMIT: Duration = Duration::from_secs(5);

static DIR_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Kills and reaps the kiosk, including when an assertion fails.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A fresh directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> TempDir {
        let count = DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path =
            std::env::temp_dir().join(format!("opos-shell-fake-{}-{}", std::process::id(), count));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        TempDir(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Reads request arguments from a message body.
struct Args<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Args<'a> {
    fn new(data: &'a [u8]) -> Args<'a> {
        Args { data, pos: 0 }
    }

    fn uint(&mut self) -> u32 {
        let bytes = self
            .data
            .get(self.pos..self.pos + 4)
            .expect("request body too short");
        self.pos += 4;
        u32::from_ne_bytes(bytes.try_into().expect("four bytes"))
    }

    fn int(&mut self) -> i32 {
        i32::from_ne_bytes(self.uint().to_ne_bytes())
    }

    fn string(&mut self) -> String {
        let len = self.uint() as usize;
        if len == 0 {
            return String::new();
        }
        let bytes = self
            .data
            .get(self.pos..self.pos + len - 1)
            .expect("request string too short");
        let text = String::from_utf8(bytes.to_vec()).expect("utf-8 request string");
        self.pos += (len + 3) & !3;
        text
    }
}

/// Builds one event.
struct Event {
    object: u32,
    opcode: u16,
    body: Vec<u8>,
}

impl Event {
    fn new(object: u32, opcode: u16) -> Event {
        Event {
            object,
            opcode,
            body: Vec::new(),
        }
    }

    fn uint(mut self, value: u32) -> Event {
        self.body.extend_from_slice(&value.to_ne_bytes());
        self
    }

    fn int(mut self, value: i32) -> Event {
        self.body.extend_from_slice(&value.to_ne_bytes());
        self
    }

    fn string(mut self, value: &str) -> Event {
        let len = u32::try_from(value.len() + 1).expect("short string");
        self.body.extend_from_slice(&len.to_ne_bytes());
        self.body.extend_from_slice(value.as_bytes());
        self.body.push(0);
        while self.body.len() % 4 != 0 {
            self.body.push(0);
        }
        self
    }

    fn write_to(self, out: &mut Vec<u8>) {
        let size = u32::try_from(self.body.len() + 8).expect("small event");
        out.extend_from_slice(&self.object.to_ne_bytes());
        out.extend_from_slice(&((size << 16) | u32::from(self.opcode)).to_ne_bytes());
        out.extend_from_slice(&self.body);
    }
}

#[derive(Clone, Copy)]
enum Iface {
    Registry,
    Compositor,
    Shm,
    LayerShell,
    Surface,
    LayerSurface(usize),
    Pool,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Ack,
    Attach,
    Commit,
}

#[derive(Debug)]
struct LayerSurface {
    id: u32,
    surface: u32,
    layer: u32,
    namespace: String,
    size: Option<(u32, u32)>,
    anchor: Option<u32>,
    /// The `(width, height)` this layer surface was configured with.
    configured: Option<(u32, u32)>,
    acks: Vec<u32>,
}

struct Fake {
    scale: i32,
    compositor_version: u32,
    objects: HashMap<u32, Iface>,
    layer_surfaces: Vec<LayerSurface>,
    /// `(width, height, stride, format)` of every created buffer.
    buffers: Vec<(i32, i32, i32, u32)>,
    /// What happened to each surface, in order.
    logs: HashMap<u32, Vec<Step>>,
    /// Every `set_buffer_scale` value per surface.
    buffer_scales: HashMap<u32, Vec<i32>>,
    /// The opcode of every damage request (2 `damage`, 9 `damage_buffer`).
    damage_opcodes: Vec<u16>,
    /// Number of `wl_display.sync` requests answered.
    syncs: u32,
}

/// What the fake saw, plus how the kiosk exited.
struct Recorded {
    fake: Fake,
    exit_code: Option<i32>,
    stderr: String,
}

/// True when the log has an ack, then an attach, then a commit.
fn drawn(log: &[Step]) -> bool {
    let mut wanted = [Step::Ack, Step::Attach, Step::Commit]
        .into_iter()
        .peekable();
    for step in log {
        if wanted.peek() == Some(step) {
            wanted.next();
        }
    }
    wanted.peek().is_none()
}

impl Fake {
    fn new(scale: i32, compositor_version: u32) -> Fake {
        Fake {
            scale,
            compositor_version,
            objects: HashMap::new(),
            layer_surfaces: Vec::new(),
            buffers: Vec::new(),
            logs: HashMap::new(),
            buffer_scales: HashMap::new(),
            damage_opcodes: Vec::new(),
            syncs: 0,
        }
    }

    fn log(&mut self, surface: u32, step: Step) {
        self.logs.entry(surface).or_default().push(step);
    }

    fn done(&self) -> bool {
        self.layer_surfaces.len() == 2
            && self
                .layer_surfaces
                .iter()
                .all(|ls| self.logs.get(&ls.surface).is_some_and(|log| drawn(log)))
    }

    fn handle(&mut self, object: u32, opcode: u16, body: &[u8], out: &mut Vec<u8>) {
        let mut args = Args::new(body);
        if object == 1 {
            match opcode {
                0 => {
                    let callback = args.uint();
                    self.syncs += 1;
                    Event::new(callback, 0).uint(0).write_to(out);
                }
                1 => {
                    let registry = args.uint();
                    self.objects.insert(registry, Iface::Registry);
                    for (name, interface, version) in [
                        (1, "wl_compositor", self.compositor_version),
                        (2, "wl_shm", 2),
                        (3, "zwlr_layer_shell_v1", 3),
                        (4, "wl_seat", 5),
                        (5, "wl_output", 4),
                    ] {
                        Event::new(registry, 0)
                            .uint(name)
                            .string(interface)
                            .uint(version)
                            .write_to(out);
                    }
                }
                _ => {}
            }
            return;
        }
        let Some(iface) = self.objects.get(&object).copied() else {
            return;
        };
        match (iface, opcode) {
            (Iface::Registry, 0) => {
                let _name = args.uint();
                let interface = args.string();
                let version = args.uint();
                let id = args.uint();
                let iface = match interface.as_str() {
                    "wl_compositor" => Iface::Compositor,
                    "wl_shm" => Iface::Shm,
                    "zwlr_layer_shell_v1" => Iface::LayerShell,
                    "wl_output" => {
                        // mode(current, 2784x1800 @ 60 Hz), scale, done.
                        Event::new(id, 1)
                            .uint(1)
                            .int(2784)
                            .int(1800)
                            .int(60000)
                            .write_to(out);
                        if version >= 2 {
                            Event::new(id, 3).int(self.scale).write_to(out);
                            Event::new(id, 2).write_to(out);
                        }
                        Iface::Other
                    }
                    _ => Iface::Other,
                };
                self.objects.insert(id, iface);
            }
            (Iface::Compositor, 0) => {
                let id = args.uint();
                self.objects.insert(id, Iface::Surface);
                self.logs.entry(id).or_default();
            }
            (Iface::LayerShell, 0) => {
                let id = args.uint();
                let surface = args.uint();
                let _output = args.uint();
                let layer = args.uint();
                let namespace = args.string();
                let index = self.layer_surfaces.len();
                self.objects.insert(id, Iface::LayerSurface(index));
                self.layer_surfaces.push(LayerSurface {
                    id,
                    surface,
                    layer,
                    namespace,
                    size: None,
                    anchor: None,
                    configured: None,
                    acks: Vec::new(),
                });
            }
            (Iface::LayerSurface(index), 0) => {
                let size = (args.uint(), args.uint());
                self.layer_surfaces[index].size = Some(size);
            }
            (Iface::LayerSurface(index), 1) => {
                self.layer_surfaces[index].anchor = Some(args.uint());
            }
            (Iface::LayerSurface(index), 6) => {
                let serial = args.uint();
                self.layer_surfaces[index].acks.push(serial);
                let surface = self.layer_surfaces[index].surface;
                self.log(surface, Step::Ack);
            }
            (Iface::Shm, 0) => {
                // The fd travels out of band; the body is new_id and size.
                let id = args.uint();
                let _size = args.int();
                self.objects.insert(id, Iface::Pool);
            }
            (Iface::Pool, 0) => {
                let _id = args.uint();
                let _offset = args.int();
                let width = args.int();
                let height = args.int();
                let stride = args.int();
                let format = args.uint();
                self.buffers.push((width, height, stride, format));
            }
            (Iface::Surface, 1) => self.log(object, Step::Attach),
            (Iface::Surface, 2) | (Iface::Surface, 9) => self.damage_opcodes.push(opcode),
            (Iface::Surface, 8) => {
                let scale = args.int();
                self.buffer_scales.entry(object).or_default().push(scale);
            }
            (Iface::Surface, 6) => {
                self.log(object, Step::Commit);
                // The initial commit of a layer surface gets its configure:
                // the requested width and the output's logical height.
                let logical_height =
                    u32::try_from(1800 / self.scale.max(1)).expect("positive height");
                let found = self
                    .layer_surfaces
                    .iter_mut()
                    .enumerate()
                    .find(|(_, ls)| ls.surface == object && ls.configured.is_none());
                if let Some((index, ls)) = found {
                    let width = ls.size.map_or(0, |size| size.0);
                    ls.configured = Some((width, logical_height));
                    let serial = 100 + u32::try_from(index).expect("few layer surfaces");
                    Event::new(ls.id, 0)
                        .uint(serial)
                        .uint(width)
                        .uint(logical_height)
                        .write_to(out);
                }
            }
            _ => {}
        }
    }
}

/// Removes one complete message from the front of `pending`, if any.
fn take_message(pending: &mut Vec<u8>) -> Option<(u32, u16, Vec<u8>)> {
    let header = pending.get(..8)?;
    let object = u32::from_ne_bytes(header[..4].try_into().expect("four bytes"));
    let word = u32::from_ne_bytes(header[4..8].try_into().expect("four bytes"));
    let size = (word >> 16) as usize;
    let opcode = u16::try_from(word & 0xffff).expect("16-bit opcode");
    assert!(size >= 8 && size % 4 == 0, "bad request size {size}");
    if pending.len() < size {
        return None;
    }
    let body = pending[8..size].to_vec();
    pending.drain(..size);
    Some((object, opcode, body))
}

fn accept_within(listener: &UnixListener) -> UnixStream {
    let deadline = Instant::now() + LIMIT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => return stream,
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::Interrupted => {
                assert!(Instant::now() < deadline, "kiosk did not connect in 5 s");
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("accept failed: {e}"),
        }
    }
}

/// Runs the kiosk against a fake compositor with the given output scale and
/// advertised `wl_compositor` version until both panels are drawn, then
/// closes the socket and waits for the kiosk to exit.
fn run_fake(scale: i32, compositor_version: u32) -> Recorded {
    let dir = TempDir::new();
    let listener = UnixListener::bind(dir.0.join("wayland-test")).expect("bind fake compositor");
    listener
        .set_nonblocking(true)
        .expect("nonblocking listener");

    let mut child = ChildGuard(
        Command::new(BIN)
            .arg("run")
            .env("XDG_RUNTIME_DIR", &dir.0)
            .env("WAYLAND_DISPLAY", "wayland-test")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start kiosk"),
    );

    let mut stream = accept_within(&listener);
    stream.set_nonblocking(false).expect("blocking stream");
    stream
        .set_read_timeout(Some(LIMIT))
        .expect("set read timeout");

    let mut fake = Fake::new(scale, compositor_version);
    let mut pending = Vec::new();
    let mut chunk = [0u8; 4096];
    let deadline = Instant::now() + LIMIT;
    while !fake.done() {
        assert!(
            Instant::now() < deadline,
            "kiosk did not draw both panels in 5 s: {:?} {:?}",
            fake.layer_surfaces,
            fake.logs
        );
        // A plain read drops the SCM_RIGHTS descriptor, which is fine here.
        let n = match stream.read(&mut chunk) {
            Ok(0) => panic!("kiosk closed the connection early"),
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => panic!(
                "no request from the kiosk: {e}; {:?} {:?}",
                fake.layer_surfaces, fake.logs
            ),
        };
        pending.extend_from_slice(&chunk[..n]);
        let mut events = Vec::new();
        while let Some((object, opcode, body)) = take_message(&mut pending) {
            fake.handle(object, opcode, &body, &mut events);
        }
        if !events.is_empty() {
            stream.write_all(&events).expect("send events");
        }
    }

    // Drain anything still in flight so that closing is seen as a clean EOF.
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .expect("set drain timeout");
    let drain_deadline = Instant::now() + LIMIT;
    while let Ok(n) = stream.read(&mut chunk) {
        if n == 0 || Instant::now() >= drain_deadline {
            break;
        }
    }
    drop(stream);
    drop(listener);

    let deadline = Instant::now() + LIMIT;
    let status = loop {
        if let Some(status) = child.0.try_wait().expect("check kiosk status") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "kiosk still running 5 s after the compositor went away"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut stderr = String::new();
    if let Some(mut pipe) = child.0.stderr.take() {
        pipe.read_to_string(&mut stderr).expect("read kiosk stderr");
    }
    Recorded {
        fake,
        exit_code: status.code(),
        stderr,
    }
}

/// Checks that hold for every scale and compositor version.
fn assert_common(rec: &Recorded, panel_w: u32, logical_h: u32) {
    let fake = &rec.fake;
    assert_eq!(fake.syncs, 2, "two roundtrips before the surfaces");
    assert_eq!(fake.layer_surfaces.len(), 2);
    for ls in &fake.layer_surfaces {
        assert_eq!(ls.layer, 1, "layer must be bottom");
        assert_eq!(ls.namespace, "opos-kiosk");
        assert_eq!(ls.size, Some((panel_w, 0)));
        assert_eq!(ls.configured, Some((panel_w, logical_h)));
    }
    let mut anchors: Vec<Option<u32>> = fake.layer_surfaces.iter().map(|ls| ls.anchor).collect();
    anchors.sort_unstable();
    assert_eq!(anchors, [Some(7), Some(11)]);
    let mut acks: Vec<u32> = fake
        .layer_surfaces
        .iter()
        .flat_map(|ls| ls.acks.iter().copied())
        .collect();
    acks.sort_unstable();
    assert_eq!(acks, [100, 101]);
    assert_eq!(fake.buffers, [(1350, 1800, 5400, 0), (1350, 1800, 5400, 0)]);
    assert_eq!(fake.logs.len(), 2, "exactly two surfaces");
    for ls in &fake.layer_surfaces {
        let log = fake.logs.get(&ls.surface).expect("surface log");
        assert!(drawn(log), "surface {} log {log:?}", ls.surface);
    }
    assert_eq!(rec.exit_code, Some(0), "stderr {}", rec.stderr);
    assert!(
        rec.stderr.contains("kiosk drawing 2 panels"),
        "stderr {}",
        rec.stderr
    );
}

/// Checks that every surface got exactly `set_buffer_scale(scale)`.
fn assert_buffer_scale(rec: &Recorded, scale: i32) {
    for ls in &rec.fake.layer_surfaces {
        let scales = rec
            .fake
            .buffer_scales
            .get(&ls.surface)
            .cloned()
            .unwrap_or_default();
        assert_eq!(scales, [scale], "surface {}", ls.surface);
    }
}

#[test]
fn kiosk_draws_two_panels_on_a_fake_compositor() {
    let rec = run_fake(1, 6);
    assert_common(&rec, 1350, 1800);
    assert!(
        rec.fake.buffer_scales.values().all(|s| s.is_empty()),
        "no set_buffer_scale at scale 1: {:?}",
        rec.fake.buffer_scales
    );
    assert_eq!(rec.fake.damage_opcodes, [9, 9]);
}

#[test]
fn kiosk_uses_logical_sizes_on_a_scaled_output() {
    let rec = run_fake(2, 6);
    assert_common(&rec, 675, 900);
    assert_buffer_scale(&rec, 2);
    assert_eq!(rec.fake.damage_opcodes, [9, 9]);
}

#[test]
fn kiosk_uses_legacy_damage_on_compositor_v3() {
    let rec = run_fake(2, 3);
    assert_common(&rec, 675, 900);
    assert_buffer_scale(&rec, 2);
    assert_eq!(rec.fake.damage_opcodes, [2, 2]);
}
