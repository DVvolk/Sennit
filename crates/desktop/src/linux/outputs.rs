//! Asks the Wayland compositor how large the whole desktop is, in the same units the portal
//! places its screens in. The portal's screenshot shows all of it, also screens not shared.
use std::collections::HashMap;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_output::{self, Transform, WlOutput};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{Event, ZxdgOutputV1},
};

/// One screen.
#[derive(Debug, Default, Clone, Copy)]
struct Output {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    /// In real pixels, as the screen itself has them.
    pixels: (i32, i32),
    /// It stands on its side.
    turned: bool,
}

#[derive(Default)]
struct Outputs {
    list: HashMap<usize, Output>,
}

/// Left, top, right and bottom of the desktop.
pub fn desktop_bounds() -> Option<(i32, i32, i32, i32)> {
    let outputs = ask()?;
    let all = outputs.iter().filter(|o| o.width > 0 && o.height > 0);
    all.map(|o| (o.x, o.y, o.x + o.width, o.y + o.height))
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
}

/// How many real pixels the screen at this place of the desktop has, across and down.
pub fn pixels_at(x: i32, y: i32) -> Option<(u32, u32)> {
    let outputs = ask()?;
    let output = outputs.iter().find(|o| (o.x, o.y) == (x, y))?;
    let (w, h) = output.pixels;
    let (w, h) = if output.turned { (h, w) } else { (w, h) };
    Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?)).filter(|(w, h)| *w > 0 && *h > 0)
}

fn ask() -> Option<Vec<Output>> {
    let connection = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<Outputs>(&connection).ok()?;
    let handle = queue.handle();
    let manager: ZxdgOutputManagerV1 = globals.bind(&handle, 1..=3, ()).ok()?;
    let mut outputs = Outputs::default();
    let names = globals.contents().with_list(|list| {
        list.iter()
            .filter(|g| g.interface == "wl_output")
            .map(|g| (g.name, g.version))
            .collect::<Vec<_>>()
    });
    for (i, (name, version)) in names.into_iter().enumerate() {
        let output: WlOutput = globals.registry().bind(name, version.min(2), &handle, i);
        manager.get_xdg_output(&output, &handle, i);
    }
    queue.roundtrip(&mut outputs).ok()?;
    Some(outputs.list.into_values().collect())
}

impl Dispatch<ZxdgOutputV1, usize> for Outputs {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: Event,
        output: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let o = state.list.entry(*output).or_default();
        match event {
            Event::LogicalPosition { x, y } => (o.x, o.y) = (x, y),
            Event::LogicalSize { width, height } => (o.width, o.height) = (width, height),
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, usize> for Outputs {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        output: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let o = state.list.entry(*output).or_default();
        match event {
            wl_output::Event::Geometry {
                transform: WEnum::Value(t),
                ..
            } => {
                o.turned = matches!(
                    t,
                    Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
                );
            }
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                ..
            } if flags.contains(wl_output::Mode::Current) => o.pixels = (width, height),
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Outputs {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as wayland_client::Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Outputs: ignore ZxdgOutputManagerV1);
