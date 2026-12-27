//! The live picture of a screen the user shared, over PipeWire. It is there in a moment, where a
//! screenshot takes half a second, and it tells when the screen has stopped changing. Only the
//! last picture is kept, in memory.
//!
//! The library is loaded while running: without it the app works too, with screenshots. The
//! layouts below are PipeWire's stable C interface (version 0.3).
use crate::still::{Motion, Watch};
use crate::Result;
use image::RgbImage;
use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::os::fd::{IntoRawFd, OwnedFd};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Pictures per second, at most.
const RATE: u32 = 20;
/// The first picture takes about 30 ms.
const FIRST: Duration = Duration::from_millis(700);

const OBJECT_FORMAT: u32 = 0x40003;
const OBJECT_BUFFERS: u32 = 0x40004;
const PARAM_ENUM_FORMAT: u32 = 3;
const PARAM_FORMAT: u32 = 4;
const PARAM_BUFFERS: u32 = 5;
const MEDIA_TYPE: u32 = 1;
const MEDIA_SUBTYPE: u32 = 2;
const VIDEO_FORMAT: u32 = 0x20001;
const VIDEO_SIZE: u32 = 0x20003;
const VIDEO_RATE: u32 = 0x20004;
const VIDEO_MAX_RATE: u32 = 0x20005;
const BUFFERS_DATA_TYPE: u32 = 6;
const RGBX: u32 = 7;
const BGRX: u32 = 8;
const RGBA: u32 = 11;
const BGRA: u32 = 12;
/// Memory that can simply be read, as bits: a pointer or a memfd, not a buffer on the graphics card.
const READABLE: u32 = 1 << 1 | 1 << 2;

const TYPE_ID: u32 = 3;
const TYPE_INT: u32 = 4;
const TYPE_RECTANGLE: u32 = 10;
const TYPE_FRACTION: u32 = 11;
const TYPE_OBJECT: u32 = 15;
const TYPE_CHOICE: u32 = 19;
const CHOICE_RANGE: u32 = 1;
const CHOICE_ENUM: u32 = 3;
const CHOICE_FLAGS: u32 = 4;

#[repr(C)]
struct Events {
    version: u32,
    destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    state_changed: Option<unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char)>,
    control_info: Option<unsafe extern "C" fn(*mut c_void, u32, *const c_void)>,
    io_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *mut c_void, u32)>,
    param_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *const u32)>,
    add_buffer: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    remove_buffer: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    process: Option<unsafe extern "C" fn(*mut c_void)>,
    drained: Option<unsafe extern "C" fn(*mut c_void)>,
    command: Option<unsafe extern "C" fn(*mut c_void, *const c_void)>,
    trigger_done: Option<unsafe extern "C" fn(*mut c_void)>,
}

static EVENTS: Events = Events {
    version: 2,
    destroy: None,
    state_changed: Some(on_state),
    control_info: None,
    io_changed: None,
    param_changed: Some(on_param),
    add_buffer: None,
    remove_buffer: None,
    process: Some(on_picture),
    drained: None,
    command: None,
    trigger_done: None,
};

/// The start of `pw_buffer`.
#[repr(C)]
struct PwBuffer {
    buffer: *mut SpaBuffer,
}

#[repr(C)]
struct SpaBuffer {
    n_metas: u32,
    n_datas: u32,
    metas: *mut c_void,
    datas: *mut SpaData,
}

#[repr(C)]
struct SpaData {
    kind: u32,
    flags: u32,
    fd: i64,
    mapoffset: u32,
    maxsize: u32,
    data: *mut c_void,
    chunk: *mut SpaChunk,
}

#[repr(C)]
struct SpaChunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: i32,
}

type Ptr = *mut c_void;

/// The functions used, which stay valid as long as `_library`.
struct Api {
    init: unsafe extern "C" fn(*mut c_int, *mut c_void),
    loop_new: unsafe extern "C" fn(*const c_char, *const c_void) -> Ptr,
    loop_destroy: unsafe extern "C" fn(Ptr),
    loop_start: unsafe extern "C" fn(Ptr) -> c_int,
    loop_stop: unsafe extern "C" fn(Ptr),
    loop_lock: unsafe extern "C" fn(Ptr),
    loop_unlock: unsafe extern "C" fn(Ptr),
    loop_inner: unsafe extern "C" fn(Ptr) -> Ptr,
    context_new: unsafe extern "C" fn(Ptr, Ptr, usize) -> Ptr,
    context_destroy: unsafe extern "C" fn(Ptr),
    connect_fd: unsafe extern "C" fn(Ptr, c_int, Ptr, usize) -> Ptr,
    core_disconnect: unsafe extern "C" fn(Ptr) -> c_int,
    properties: unsafe extern "C" fn(*const c_char) -> Ptr,
    stream_new: unsafe extern "C" fn(Ptr, *const c_char, Ptr) -> Ptr,
    stream_destroy: unsafe extern "C" fn(Ptr),
    stream_listen: unsafe extern "C" fn(Ptr, *mut Hook, *const Events, *mut c_void),
    stream_connect: unsafe extern "C" fn(Ptr, c_int, u32, c_int, *const *const u64, u32) -> c_int,
    stream_active: unsafe extern "C" fn(Ptr, bool) -> c_int,
    stream_params: unsafe extern "C" fn(Ptr, *const *const u64, u32) -> c_int,
    dequeue: unsafe extern "C" fn(Ptr) -> *mut PwBuffer,
    queue: unsafe extern "C" fn(Ptr, *mut PwBuffer) -> c_int,
    _library: Library,
}

/// `spa_hook`, filled in by the library.
type Hook = [u64; 6];

impl Api {
    fn load() -> Result<Self> {
        let failed = |e: libloading::Error| format!("no PipeWire: {e}");
        // SAFETY: the system's own library, and the types are those of its headers.
        unsafe {
            let library = Library::new("libpipewire-0.3.so.0").map_err(failed)?;
            macro_rules! get {
                ($name:literal) => {
                    *library.get($name).map_err(failed)?
                };
            }
            let api = Self {
                init: get!(b"pw_init\0"),
                loop_new: get!(b"pw_thread_loop_new\0"),
                loop_destroy: get!(b"pw_thread_loop_destroy\0"),
                loop_start: get!(b"pw_thread_loop_start\0"),
                loop_stop: get!(b"pw_thread_loop_stop\0"),
                loop_lock: get!(b"pw_thread_loop_lock\0"),
                loop_unlock: get!(b"pw_thread_loop_unlock\0"),
                loop_inner: get!(b"pw_thread_loop_get_loop\0"),
                context_new: get!(b"pw_context_new\0"),
                context_destroy: get!(b"pw_context_destroy\0"),
                connect_fd: get!(b"pw_context_connect_fd\0"),
                core_disconnect: get!(b"pw_core_disconnect\0"),
                properties: get!(b"pw_properties_new_string\0"),
                stream_new: get!(b"pw_stream_new\0"),
                stream_destroy: get!(b"pw_stream_destroy\0"),
                stream_listen: get!(b"pw_stream_add_listener\0"),
                stream_connect: get!(b"pw_stream_connect\0"),
                stream_active: get!(b"pw_stream_set_active\0"),
                stream_params: get!(b"pw_stream_update_params\0"),
                dequeue: get!(b"pw_stream_dequeue_buffer\0"),
                queue: get!(b"pw_stream_queue_buffer\0"),
                _library: library,
            };
            (api.init)(null_mut(), null_mut());
            Ok(api)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Format {
    width: usize,
    height: usize,
    /// Red is the first of the four bytes, not the third.
    red_first: bool,
}

#[derive(Default)]
struct State {
    format: Option<Format>,
    pixels: Vec<u8>,
    stride: usize,
    /// When the last picture came.
    at: Option<Instant>,
    watch: Watch,
    failed: bool,
}

struct Shared {
    api: Api,
    /// Set before any picture can come, and not changed after.
    stream: Mutex<usize>,
    /// What the screen measures. The desktop fits its picture into any other size, with borders
    /// around it, and everything would be in another place.
    size: (u32, u32),
    state: Mutex<State>,
    news: Condvar,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The feed of one screen. Dropping it ends it.
pub struct Feed {
    shared: Arc<Shared>,
    main: Ptr,
    context: Ptr,
    core: Ptr,
    stream: Ptr,
    /// Written to by the library as long as the stream lives.
    _hook: Box<Hook>,
    /// Since when it runs; `None` while it rests.
    running: Option<Instant>,
}

impl Feed {
    /// `fd` is the connection the desktop gave, `node` the number of the screen on it, and `size`
    /// how many pixels it has.
    pub fn start(fd: OwnedFd, node: u32, size: (u32, u32)) -> Result<Self> {
        let api = Api::load()?;
        let shared = Arc::new(Shared {
            api,
            stream: Mutex::new(0),
            size,
            state: Mutex::default(),
            news: Condvar::new(),
        });
        // Half made, `drop` takes down what is there.
        let mut feed = Self {
            shared: shared.clone(),
            main: null_mut(),
            context: null_mut(),
            core: null_mut(),
            stream: null_mut(),
            _hook: Box::default(),
            running: None,
        };
        let api = &shared.api;
        // SAFETY: called in the order the library asks for, with its lock held once its thread
        // runs. The listener's data outlives the stream: `drop` ends the stream first.
        unsafe {
            feed.main = (api.loop_new)(c"sennit-screen".as_ptr(), null());
            if feed.main.is_null() {
                return Err("PipeWire did not start".into());
            }
            feed.context = (api.context_new)((api.loop_inner)(feed.main), null_mut(), 0);
            if feed.context.is_null() || (api.loop_start)(feed.main) < 0 {
                return Err("PipeWire did not start".into());
            }
            let _held = Held::new(api, feed.main);
            feed.core = (api.connect_fd)(feed.context, fd.into_raw_fd(), null_mut(), 0);
            if feed.core.is_null() {
                return Err("no connection to the screen".into());
            }
            let about =
                c"media.type=Video media.category=Capture media.role=Screen node.name=sennit-screen";
            let properties = (api.properties)(about.as_ptr());
            feed.stream = (api.stream_new)(feed.core, c"sennit-screen".as_ptr(), properties);
            if feed.stream.is_null() {
                return Err("no connection to the screen".into());
            }
            *locked(&shared.stream) = feed.stream as usize;
            let data = Arc::as_ptr(&shared) as *mut c_void;
            (api.stream_listen)(feed.stream, &mut *feed._hook, &EVENTS, data);
            let format = format_pod(size).done();
            let params = [format.as_ptr()];
            // Connect by itself, and make the pictures readable.
            const FLAGS: c_int = 1 << 0 | 1 << 2;
            if (api.stream_connect)(feed.stream, 0, node, FLAGS, params.as_ptr(), 1) < 0 {
                return Err("the screen's picture could not be followed".into());
            }
        }
        feed.running = Some(Instant::now());
        Ok(feed)
    }

    fn active(&mut self, on: bool) {
        // SAFETY: both are alive until `drop`.
        unsafe {
            let _held = Held::new(&self.shared.api, self.main);
            (self.shared.api.stream_active)(self.stream, on);
        }
        self.running = on.then(Instant::now);
    }

    /// Stops the pictures until they are needed again, so an idle assistant costs nothing.
    pub fn rest(&mut self) {
        if self.running.is_some() {
            self.active(false);
            let mut state = locked(&self.shared.state);
            state.pixels = Vec::new();
            state.at = None;
            state.watch = Watch::default();
        }
    }

    /// Waits until there is a picture. After that a still screen sends none, as nothing changed.
    fn ready(&mut self) -> Result<MutexGuard<'_, State>> {
        if self.running.is_none() {
            self.active(true);
        }
        let end = Instant::now() + FIRST;
        let mut state = locked(&self.shared.state);
        while state.at.is_none() && !state.failed {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let woken = self.shared.news.wait_timeout(state, left);
            state = woken.unwrap_or_else(PoisonError::into_inner).0;
        }
        if state.failed || state.at.is_none() {
            return Err("the screen sends no pictures".into());
        }
        Ok(state)
    }

    pub fn picture(&mut self) -> Result<RgbImage> {
        let state = self.ready()?;
        let format = state.format.ok_or("the screen sends no pictures")?;
        let mut rgb = Vec::with_capacity(format.width * format.height * 3);
        for row in state.pixels.chunks(state.stride).take(format.height) {
            for p in row[..format.width * 4].as_chunks::<4>().0 {
                rgb.extend(colours(p, format.red_first));
            }
        }
        RgbImage::from_raw(format.width as u32, format.height as u32, rgb)
            .ok_or_else(|| "the screen's picture is incomplete".into())
    }

    /// The last movement on the screen.
    pub fn motion(&mut self) -> Result<Option<Motion>> {
        Ok(self.ready()?.watch.motion)
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let api = &self.shared.api;
        // SAFETY: taken down in the opposite order; what was not made is null.
        unsafe {
            if !self.main.is_null() {
                let held = Held::new(api, self.main);
                if !self.stream.is_null() {
                    (api.stream_destroy)(self.stream);
                }
                if !self.core.is_null() {
                    (api.core_disconnect)(self.core);
                }
                drop(held);
                (api.loop_stop)(self.main);
            }
            if !self.context.is_null() {
                (api.context_destroy)(self.context);
            }
            if !self.main.is_null() {
                (api.loop_destroy)(self.main);
            }
        }
    }
}

/// Keeps the library's thread out while its things are touched.
struct Held<'a>(&'a Api, Ptr);

impl<'a> Held<'a> {
    unsafe fn new(api: &'a Api, main: Ptr) -> Self {
        (api.loop_lock)(main);
        Self(api, main)
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        // SAFETY: locked in `new`, and the loop is destroyed only after this.
        unsafe { (self.0.loop_unlock)(self.1) }
    }
}

fn colours(p: &[u8], red_first: bool) -> [u8; 3] {
    if red_first {
        [p[0], p[1], p[2]]
    } else {
        [p[2], p[1], p[0]]
    }
}

unsafe extern "C" fn on_state(data: *mut c_void, _: c_int, now: c_int, error: *const c_char) {
    let shared = &*(data as *const Shared);
    if now == -1 {
        if !error.is_null() {
            eprintln!("screen feed: {}", CStr::from_ptr(error).to_string_lossy());
        }
        locked(&shared.state).failed = true;
        shared.news.notify_all();
    }
}

unsafe extern "C" fn on_param(data: *mut c_void, id: u32, param: *const u32) {
    if id != PARAM_FORMAT || param.is_null() {
        return;
    }
    let shared = &*(data as *const Shared);
    // SAFETY: a pod starts with the size of what follows its first 8 bytes.
    let words = std::slice::from_raw_parts(param, 2 + *param as usize / 4);
    let format = read_format(words)
        .filter(|f| (f.width, f.height) == (shared.size.0 as usize, shared.size.1 as usize));
    {
        let mut state = locked(&shared.state);
        state.format = format;
        state.failed |= format.is_none();
        shared.news.notify_all();
    }
    if format.is_some() {
        let buffers = buffers_pod().done();
        let params = [buffers.as_ptr()];
        let stream = *locked(&shared.stream) as Ptr;
        (shared.api.stream_params)(stream, params.as_ptr(), 1);
    }
}

unsafe extern "C" fn on_picture(data: *mut c_void) {
    let shared = &*(data as *const Shared);
    let stream = *locked(&shared.stream) as Ptr;
    // Only the newest counts.
    let mut newest: *mut PwBuffer = null_mut();
    loop {
        let next = (shared.api.dequeue)(stream);
        if next.is_null() {
            break;
        }
        if !newest.is_null() {
            (shared.api.queue)(stream, newest);
        }
        newest = next;
    }
    if newest.is_null() {
        return;
    }
    if let Some((pixels, stride)) = pixels(newest) {
        let mut state = locked(&shared.state);
        let state = &mut *state;
        if let Some(f) = state.format {
            // The last row may end where the picture does.
            let needed = stride * f.height.saturating_sub(1) + f.width * 4;
            if f.height > 0 && stride >= f.width * 4 && pixels.len() >= needed {
                state.pixels.clear();
                state.pixels.extend_from_slice(&pixels[..needed]);
                state.stride = stride;
                let now = Instant::now();
                state.at = Some(now);
                state.watch.picture(now, (f.width, f.height), |x, y| {
                    colours(&pixels[y * stride + x * 4..], f.red_first)
                });
                shared.news.notify_all();
            }
        }
    }
    (shared.api.queue)(stream, newest);
}

/// The bytes of a picture and the length of a row; `None` when there is nothing new in it.
unsafe fn pixels<'a>(buffer: *mut PwBuffer) -> Option<(&'a [u8], usize)> {
    let spa = (*buffer).buffer.as_ref()?;
    if spa.n_datas == 0 {
        return None;
    }
    let data = spa.datas.as_ref()?;
    let chunk = data.chunk.as_ref()?;
    // Bit 0: spoiled. Empty ones only tell that the mouse moved.
    if data.data.is_null() || chunk.flags & 1 != 0 || chunk.size == 0 || chunk.stride <= 0 {
        return None;
    }
    let start = chunk.offset.min(data.maxsize);
    let size = chunk.size.min(data.maxsize - start);
    let first = (data.data as *const u8).add(start as usize);
    Some((
        std::slice::from_raw_parts(first, size as usize),
        chunk.stride as usize,
    ))
}

/// Builds the library's description of an object: 32-bit words, each part padded to 8 bytes.
struct Pod(Vec<u32>);

impl Pod {
    fn object(kind: u32, id: u32) -> Self {
        Self(vec![0, TYPE_OBJECT, kind, id])
    }

    fn put(mut self, key: u32, kind: u32, value: &[u32]) -> Self {
        self.0.extend([key, 0, value.len() as u32 * 4, kind]);
        self.0.extend(value);
        self.pad()
    }

    /// The first of `values` is the one preferred.
    fn choice(mut self, key: u32, choice: u32, kind: u32, values: &[&[u32]]) -> Self {
        let each = values.first().map_or(0, |v| v.len()) as u32 * 4;
        let size = 16 + each * values.len() as u32;
        self.0
            .extend([key, 0, size, TYPE_CHOICE, choice, 0, each, kind]);
        self.0.extend(values.iter().copied().flatten());
        self.pad()
    }

    fn pad(mut self) -> Self {
        if self.0.len() % 2 == 1 {
            self.0.push(0);
        }
        self
    }

    fn words(mut self) -> Vec<u32> {
        self.0[0] = (self.0.len() as u32 - 2) * 4;
        self.0
    }

    /// The library wants it to start at a multiple of 8 bytes.
    fn done(self) -> Vec<u64> {
        let pair = |w: &[u32; 2]| {
            let [a, b, c, d] = w[0].to_ne_bytes();
            let [e, f, g, h] = w[1].to_ne_bytes();
            u64::from_ne_bytes([a, b, c, d, e, f, g, h])
        };
        self.words().as_chunks::<2>().0.iter().map(pair).collect()
    }
}

fn format_pod((width, height): (u32, u32)) -> Pod {
    Pod::object(OBJECT_FORMAT, PARAM_ENUM_FORMAT)
        .put(MEDIA_TYPE, TYPE_ID, &[2])
        .put(MEDIA_SUBTYPE, TYPE_ID, &[1])
        .choice(
            VIDEO_FORMAT,
            CHOICE_ENUM,
            TYPE_ID,
            &[&[BGRX], &[BGRX], &[RGBX], &[BGRA], &[RGBA]],
        )
        .choice(
            VIDEO_SIZE,
            CHOICE_RANGE,
            TYPE_RECTANGLE,
            &[&[width, height], &[1, 1], &[16384, 16384]],
        )
        .put(VIDEO_RATE, TYPE_FRACTION, &[0, 1])
        .choice(
            VIDEO_MAX_RATE,
            CHOICE_RANGE,
            TYPE_FRACTION,
            &[&[RATE, 1], &[0, 1], &[RATE, 1]],
        )
}

fn buffers_pod() -> Pod {
    Pod::object(OBJECT_BUFFERS, PARAM_BUFFERS).choice(
        BUFFERS_DATA_TYPE,
        CHOICE_FLAGS,
        TYPE_INT,
        &[&[READABLE]],
    )
}

/// The size and the order of the colours, of the format that was agreed on.
fn read_format(words: &[u32]) -> Option<Format> {
    let (mut size, mut order) = (None, None);
    let mut rest = words.get(4..)?;
    while let [key, _, bytes, kind, value @ ..] = rest {
        let len = *bytes as usize / 4;
        // One that is settled may still be written as a choice of one.
        let plain = if *kind == TYPE_CHOICE {
            value.get(4..)
        } else {
            value.get(..)
        };
        match (*key, plain) {
            (VIDEO_FORMAT, Some([f, ..])) => order = Some(*f),
            (VIDEO_SIZE, Some([w, h, ..])) => size = Some((*w as usize, *h as usize)),
            _ => {}
        }
        rest = value.get(len.next_multiple_of(2)..).unwrap_or_default();
    }
    let (width, height) =
        size.filter(|(w, h)| (1..=16384).contains(w) && (1..=16384).contains(h))?;
    let red_first = match order? {
        RGBX | RGBA => true,
        BGRX | BGRA => false,
        _ => return None,
    };
    Some(Format {
        width,
        height,
        red_first,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the macros of PipeWire's own headers make of the same description.
    #[test]
    fn describes_the_format_as_the_library_does() {
        let format = [
            248, 15, 262147, 3, 1, 0, 4, 3, 2, 0, 2, 0, 4, 3, 1, 0, 131073, 0, 36, 19, 3, 0, 4, 3,
            8, 8, 7, 12, 11, 0, 131075, 0, 40, 19, 1, 0, 8, 10, 1920, 1080, 1, 1, 16384, 16384,
            131076, 0, 8, 11, 0, 1, 131077, 0, 40, 19, 1, 0, 8, 11, 20, 1, 0, 1, 20, 1,
        ];
        assert_eq!(format_pod((1920, 1080)).words(), format);
        let buffers = [48, 15, 262148, 5, 6, 0, 20, 19, 4, 0, 4, 4, 6, 0];
        assert_eq!(buffers_pod().words(), buffers);
        assert_eq!(std::mem::offset_of!(Events, param_changed), 40);
        assert_eq!(std::mem::offset_of!(Events, process), 64);
        assert_eq!(size_of::<Events>(), 96);
        assert_eq!(size_of::<SpaData>(), 40);
    }

    #[test]
    fn reads_the_format_that_was_agreed_on() {
        let agreed = Pod::object(OBJECT_FORMAT, PARAM_FORMAT)
            .put(MEDIA_TYPE, TYPE_ID, &[2])
            .put(VIDEO_FORMAT, TYPE_ID, &[RGBA])
            .choice(VIDEO_SIZE, 0, TYPE_RECTANGLE, &[&[2560, 1440]])
            .words();
        let format = Format {
            width: 2560,
            height: 1440,
            red_first: true,
        };
        assert_eq!(read_format(&agreed), Some(format));
        for end in 0..agreed.len() {
            // Cut short it is refused or read, but never read past.
            let _ = read_format(&agreed[..end]);
        }
        assert_eq!(read_format(&format_pod((9, 9)).words()[..6]), None);
    }
}
