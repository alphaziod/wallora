//! The JavaScript engine scripts run in. V8 by default (what Wallpaper Engine uses: scripts
//! that simulate whole scenes in JavaScript need its compiler), QuickJS with `WALLORA_JS=quickjs`
//! (small interpreter, kept to compare the two).
//!
//! Both get a time limit (`deadline`, shared with the host) and a memory limit.

use std::alloc::Layout;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub type Deadline = Arc<Mutex<Instant>>;

/// Memory a wallpaper's scripts may use.
const MEMORY: usize = 512 << 20;

/// The bytes of the ArrayBuffers a wallpaper's scripts may hold at the same time.
/// They live outside the heap the cap above bounds, so they need a cap of their
/// own: a script that allocates them by the gigabyte takes the machine down, and
/// the unit then restarts the reader in a loop.
const BUFFER_MEMORY: usize = 256 << 20;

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

// ---------- the memory of the scripts' buffers ----------

/// The ArrayBuffers of one isolate: the bytes they hold, and the cap.
struct Buffers {
    /// The bytes a script may hold in buffers at the same time.
    limit: usize,
    /// The bytes the buffers of this isolate hold now.
    used: AtomicUsize,
    /// Set when a request was refused: the script asked for more than the cap.
    refused: AtomicBool,
}

impl Buffers {
    /// Takes the given bytes from the budget, or refuses them.
    fn take(&self, len: usize) -> bool {
        let mut used = self.used.load(Ordering::Relaxed);
        loop {
            let Some(next) = used.checked_add(len) else { return self.refuse() };
            if next > self.limit {
                return self.refuse();
            }
            match self.used.compare_exchange_weak(used, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return true,
                Err(current) => used = current,
            }
        }
    }

    /// The request was too big: the script is told its memory was not granted.
    fn refuse(&self) -> bool {
        self.refused.store(true, Ordering::Relaxed);
        false
    }
}

/// The memory of a buffer: a byte at least (a buffer of no length still has
/// room for its marker), aligned as the C allocator would.
fn buffer_layout(len: usize) -> Layout {
    Layout::from_size_align(len.max(1), 16).expect("a buffer's size")
}

/// V8 asks here for the memory of an ArrayBuffer. The budget is taken first,
/// so a script cannot hold more than the reader can afford; a request beyond it
/// is refused, and V8 tells the script its memory was not granted.
unsafe extern "C" fn allocate(handle: &Buffers, len: usize) -> *mut std::ffi::c_void {
    if !handle.take(len) {
        return std::ptr::null_mut();
    }
    let data = unsafe { std::alloc::alloc_zeroed(buffer_layout(len)) };
    if data.is_null() {
        handle.used.fetch_sub(len, Ordering::Relaxed);
        return std::ptr::null_mut();
    }
    data as *mut std::ffi::c_void
}

/// The same, for a memory V8 does not need cleared.
unsafe extern "C" fn allocate_uninitialized(handle: &Buffers, len: usize) -> *mut std::ffi::c_void {
    if !handle.take(len) {
        return std::ptr::null_mut();
    }
    let data = unsafe { std::alloc::alloc(buffer_layout(len)) };
    if data.is_null() {
        handle.used.fetch_sub(len, Ordering::Relaxed);
        return std::ptr::null_mut();
    }
    data as *mut std::ffi::c_void
}

/// The buffer is gone: its bytes go back to the budget.
unsafe extern "C" fn free(handle: &Buffers, data: *mut std::ffi::c_void, len: usize) {
    if !data.is_null() {
        unsafe { std::alloc::dealloc(data as *mut u8, buffer_layout(len)) };
    }
    // V8 gives back the length it asked for. A larger one would mean the budget drifted: the
    // counter is then left as it is instead of being emptied, which would make the budget useless.
    let _ = handle.used.try_update(Ordering::Relaxed, Ordering::Relaxed, |used| used.checked_sub(len));
}

/// The allocator is gone: the budget with it.
unsafe extern "C" fn drop_allocator(handle: *const Buffers) {
    // SAFETY: the handle is the raw pointer Arc::into_raw gave the allocator.
    drop(unsafe { Arc::from_raw(handle) });
}

static BUFFER_VTABLE: v8::RustAllocatorVtable<Buffers> = v8::RustAllocatorVtable {
    allocate,
    allocate_uninitialized,
    free,
    drop: drop_allocator,
};

/// The allocator V8 takes the memory of the ArrayBuffers from, and the budget it keeps.
fn buffer_allocator() -> (v8::SharedPtr<v8::Allocator>, Arc<Buffers>) {
    let budget = Arc::new(Buffers { limit: BUFFER_MEMORY, used: AtomicUsize::new(0), refused: AtomicBool::new(false) });
    // SAFETY: the handle stays valid until the allocator drops it, which gives
    // the Arc back (see drop_allocator).
    let allocator = unsafe { v8::new_rust_allocator(Arc::into_raw(budget.clone()), &BUFFER_VTABLE) }.into();
    (allocator, budget)
}

// ---------- V8 ----------

pub struct V8 {
    // Dropped before the isolate (field order).
    context: v8::Global<v8::Context>,
    isolate: v8::OwnedIsolate,
    running: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    /// The budget of the scripts' buffers: it tells a refused memory from a timeout.
    budget: Arc<Buffers>,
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
        // The buffers of the scripts live outside the heap: their own allocator.
        let (allocator, budget) = buffer_allocator();
        let mut isolate = v8::Isolate::new(
            v8::CreateParams::default()
                .heap_limits(0, MEMORY)
                .array_buffer_allocator(allocator),
        );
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
        V8 { context, isolate, running, alive, budget, _handle: handle }
    }

    fn eval(&mut self, code: &str, input: Option<&str>) -> Result<String, String> {
        let (isolate, context, running, budget) = (&mut self.isolate, &self.context, &self.running, &self.budget);
        // Every run starts with a clean slate: a refused memory is told from a timeout.
        budget.refused.store(false, Ordering::Relaxed);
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
                // The memory of the scripts' buffers was refused: the script asked for more
                // than the reader can afford, and it stops here instead of taking the machine down.
                None if budget.refused.load(Ordering::Relaxed) => {
                    Err(format!("not enough memory for the script's buffers ({} MiB allowed)", BUFFER_MEMORY >> 20))
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The buffers of the scripts have a cap: the bytes of a buffer that is gone
    /// go back to the budget.
    #[test]
    fn the_buffers_of_the_scripts_have_a_cap() {
        let budget = Buffers { limit: 100, used: AtomicUsize::new(0), refused: AtomicBool::new(false) };
        assert!(budget.take(60));
        assert!(budget.take(40));
        assert!(!budget.take(1), "the cap is reached");
        assert!(budget.refused.load(Ordering::Relaxed));
        budget.used.fetch_sub(100, Ordering::Relaxed);
        assert!(budget.take(100), "the bytes of a freed buffer go back to the budget");
    }
}
