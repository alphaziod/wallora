//! The JavaScript engine scripts run in. V8 by default (what Wallpaper Engine uses: scripts
//! that simulate whole scenes in JavaScript need its compiler), QuickJS with `WALLORA_JS=quickjs`
//! (small interpreter, kept to compare the two).
//!
//! Both get a time limit (`deadline`, shared with the host) and a memory limit.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub type Deadline = Arc<Mutex<Instant>>;

/// Memory a wallpaper's scripts may use.
const MEMORY: usize = 512 << 20;

pub enum Js {
    V8(Box<V8>),
    Quick(Quick),
}

impl Js {
    pub fn new(deadline: Deadline) -> Result<Self, String> {
        if std::env::var("WALLORA_JS").is_ok_and(|e| e.eq_ignore_ascii_case("quickjs")) {
            return Quick::new(deadline).map(Js::Quick);
        }
        Ok(Js::V8(Box::new(V8::new(deadline))))
    }

    /// Runs `code` (after setting the global `__input` to `input`) and gives its result as a
    /// string ("" for undefined).
    pub fn eval(&mut self, code: &str, input: Option<&str>) -> Result<String, String> {
        match self {
            Js::V8(v) => v.eval(code, input),
            Js::Quick(q) => q.eval(code, input),
        }
    }

    /// The bytes of each typed array in `globalThis.__walloraBuffers`.
    pub fn buffers(&mut self) -> Vec<Vec<u8>> {
        match self {
            Js::V8(v) => v.buffers(),
            Js::Quick(q) => q.buffers(),
        }
    }
}

// ---------- V8 ----------

pub struct V8 {
    // Dropped before the isolate (field order).
    context: v8::Global<v8::Context>,
    isolate: v8::OwnedIsolate,
    running: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    /// Boxed: its address is given to V8's heap-limit callback.
    _handle: Box<v8::IsolateHandle>,
}

fn init_v8() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let platform = v8::new_default_platform(0, false).make_shared();
        v8::V8::initialize_platform(platform);
        v8::V8::initialize();
    });
}

/// Near the memory limit: stop the script (it then fails like any script error) and give V8 a
/// little room to unwind instead of aborting the process.
unsafe extern "C" fn near_heap_limit(data: *mut std::ffi::c_void, current: usize, _initial: usize) -> usize {
    // `data` is the boxed IsolateHandle kept by `V8` for as long as the isolate lives.
    let handle = unsafe { &*(data as *const v8::IsolateHandle) };
    handle.terminate_execution();
    current + (64 << 20)
}

impl V8 {
    fn new(deadline: Deadline) -> Self {
        init_v8();
        let mut isolate = v8::Isolate::new(v8::CreateParams::default().heap_limits(0, MEMORY));
        let handle = Box::new(isolate.thread_safe_handle());
        isolate.add_near_heap_limit_callback(near_heap_limit, &*handle as *const v8::IsolateHandle as *mut std::ffi::c_void);
        let context = {
            v8::scope!(let scope, &mut isolate);
            let context = v8::Context::new(scope, Default::default());
            v8::Global::new(scope, context)
        };
        // Watchdog: stops the running script once the deadline has passed.
        let (running, alive) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(true)));
        {
            let (running, alive, watched) = (running.clone(), alive.clone(), isolate.thread_safe_handle());
            std::thread::spawn(move || {
                while alive.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(2));
                    if running.load(Ordering::Relaxed) && deadline.lock().is_ok_and(|d| Instant::now() > *d) {
                        watched.terminate_execution();
                    }
                }
            });
        }
        V8 { context, isolate, running, alive, _handle: handle }
    }

    fn eval(&mut self, code: &str, input: Option<&str>) -> Result<String, String> {
        let (isolate, context, running) = (&mut self.isolate, &self.context, &self.running);
        let result = {
            v8::scope!(let scope, isolate);
            let context = v8::Local::new(scope, context);
            let scope = &mut v8::ContextScope::new(scope, context);
            v8::tc_scope!(let tc, scope);
            if let Some(i) = input {
                let (k, v) = (v8::String::new(tc, "__input").ok_or("out of memory")?, v8::String::new(tc, i).ok_or("input too large")?);
                context.global(tc).set(tc, k.into(), v.into());
            }
            let source = v8::String::new(tc, code).ok_or("script too large")?;
            running.store(true, Ordering::Relaxed);
            let value = v8::Script::compile(tc, source, None).and_then(|s| s.run(tc));
            running.store(false, Ordering::Relaxed);
            match value {
                Some(v) if v.is_undefined() => Ok(String::new()),
                Some(v) => Ok(v.to_rust_string_lossy(tc)),
                None if tc.has_terminated() => Err("interrupted (time or memory limit)".to_string()),
                None => {
                    let message = tc.exception().map(|e| e.to_rust_string_lossy(tc)).unwrap_or_else(|| "script failed".into());
                    let line = tc.message().and_then(|m| m.get_line_number(tc)).map(|l| format!(" (line {l})")).unwrap_or_default();
                    Err(format!("{message}{line}"))
                }
            }
        };
        if isolate.is_execution_terminating() || result.as_ref().is_err_and(|e| e.starts_with("interrupted")) {
            isolate.cancel_terminate_execution();
        }
        result
    }

    fn buffers(&mut self) -> Vec<Vec<u8>> {
        let (isolate, context) = (&mut self.isolate, &self.context);
        v8::scope!(let scope, isolate);
        let context = v8::Local::new(scope, context);
        let scope = &mut v8::ContextScope::new(scope, context);
        let Some(key) = v8::String::new(scope, "__walloraBuffers") else { return Vec::new() };
        let Some(list) = context.global(scope).get(scope, key.into()).and_then(|v| v8::Local::<v8::Array>::try_from(v).ok()) else {
            return Vec::new();
        };
        (0..list.length())
            .map(|i| {
                let Some(view) = list.get_index(scope, i).and_then(|v| v8::Local::<v8::ArrayBufferView>::try_from(v).ok()) else {
                    return Vec::new();
                };
                let mut bytes = vec![0u8; view.byte_length()];
                view.copy_contents(&mut bytes);
                bytes
            })
            .collect()
    }
}

impl Drop for V8 {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

// ---------- QuickJS ----------

pub struct Quick {
    // Dropped before the runtime (field order).
    ctx: rquickjs::Context,
    _rt: rquickjs::Runtime,
}

impl Quick {
    fn new(deadline: Deadline) -> Result<Self, String> {
        let rt = rquickjs::Runtime::new().map_err(|e| e.to_string())?;
        rt.set_memory_limit(MEMORY);
        rt.set_max_stack_size(8 << 20);
        rt.set_interrupt_handler(Some(Box::new(move || deadline.lock().map(|d| Instant::now() > *d).unwrap_or(false))));
        let ctx = rquickjs::Context::full(&rt).map_err(|e| e.to_string())?;
        Ok(Quick { ctx, _rt: rt })
    }

    fn eval(&mut self, code: &str, input: Option<&str>) -> Result<String, String> {
        self.ctx.with(|ctx| {
            let err = |e: rquickjs::Error| {
                let detail = ctx.catch();
                let msg = detail.as_exception().map(|x| x.message().unwrap_or_default()).unwrap_or_default();
                format!("{e} {msg}")
            };
            if let Some(i) = input {
                ctx.globals().set("__input", i).map_err(err)?;
            }
            let v: rquickjs::Value = ctx.eval(code).map_err(err)?;
            if v.is_undefined() {
                return Ok(String::new());
            }
            v.as_string().and_then(|s| s.to_string().ok()).map_or_else(|| Ok(String::new()), Ok)
        })
    }

    fn buffers(&mut self) -> Vec<Vec<u8>> {
        self.ctx.with(|ctx| {
            let Ok(list) = ctx.globals().get::<_, rquickjs::Array>("__walloraBuffers") else { return Vec::new() };
            list.iter::<rquickjs::Value>()
                .map(|v| {
                    let Ok(v) = v else { return Vec::new() };
                    let raw = rquickjs::TypedArray::<f32>::from_value(v.clone())
                        .ok()
                        .and_then(|a| a.as_raw())
                        .or_else(|| rquickjs::TypedArray::<u16>::from_value(v).ok().and_then(|a| a.as_raw()));
                    // The pointer is valid until JavaScript runs again: copied at once.
                    raw.map(|r| unsafe { r.as_ref() }.to_vec()).unwrap_or_default()
                })
                .collect()
        })
    }
}
