//! Opt-in diagnostics for the disposable B7 binary; normal builds do not start it.
use std::{
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct State {
    role: &'static str,
    records: mpsc::SyncSender<LogPacket>,
    dropped: AtomicU64,
    unblock: bool,
}
enum LogPacket {
    Record(Vec<u8>),
    Flush(mpsc::Sender<()>),
}
static STATE: OnceLock<Option<State>> = OnceLock::new();

pub fn enabled() -> bool {
    option_env!("TREADLE_UPGRADE_FIXTURE") == Some("b7") && STATE.get().is_some_and(Option::is_some)
}

macro_rules! scope {
    ($stage:expr, $target:expr $(,)?) => {
        if $crate::pty_host::profile::enabled() {
            $crate::pty_host::profile::span($stage, $target)
        } else {
            None
        }
    };
}
pub(crate) use scope;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64
}

pub fn start(directory: &Path, role: &'static str) {
    STATE.get_or_init(|| {
        if option_env!("TREADLE_UPGRADE_FIXTURE") != Some("b7")
            || !directory
                .ancestors()
                .take(3)
                .any(|path| path.join("fixture-profile-enable").is_file())
        {
            return None;
        }
        let directory = directory.join(format!("fixture-profile-{}", std::process::id()));
        let unblock = directory
            .ancestors()
            .take(4)
            .any(|path| path.join("fixture-profile-unblock").is_file());
        let directory = super::runtime::private_directory(&directory).ok()?;
        let file = OpenOptions::new()
            .append(true)
            .create_new(true)
            .mode(0o600)
            .open(directory.join("trace.jsonl"))
            .ok()?;
        let (records, receiver) = mpsc::sync_channel(8192);
        std::thread::spawn(move || write_records(file, receiver));
        std::thread::spawn(move || commands(directory));
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if std::env::var_os("TREADLE_FIXTURE_SYNC_STACKS").is_some() {
            std::thread::spawn(sampling::run);
        }
        Some(State {
            role,
            records,
            dropped: AtomicU64::new(0),
            unblock,
        })
    });
}

pub fn wait<T>(work: impl FnOnce() -> T) -> T {
    if enabled()
        && STATE
            .get()
            .and_then(Option::as_ref)
            .is_some_and(|state| state.unblock)
        && tokio::runtime::Handle::try_current().is_ok_and(|handle| {
            handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread
        })
    {
        tokio::task::block_in_place(work)
    } else {
        work()
    }
}

pub async fn timed<F: std::future::Future>(
    stage: &'static str,
    target: Option<&str>,
    future: F,
) -> F::Output {
    if !enabled() {
        return future.await;
    }
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };
    use std::task::{Context, Wake, Waker};
    struct Ready {
        inner: Mutex<Waker>,
        at: AtomicU64,
    }
    impl Wake for Ready {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            let _ = self
                .at
                .compare_exchange(0, now(), Ordering::Relaxed, Ordering::Relaxed);
            self.inner.lock().unwrap().wake_by_ref();
        }
    }
    let began = Instant::now();
    let at = now();
    let mut future = std::pin::pin!(future);
    let mut ready: Option<Arc<Ready>> = None;
    let (mut poll_ns, mut max_poll_ns, mut ready_ns, mut max_ready_ns, mut polls) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    let result = futures_util::future::poll_fn(|cx| {
        let ready = ready.get_or_insert_with(|| {
            Arc::new(Ready {
                inner: Mutex::new(cx.waker().clone()),
                at: AtomicU64::new(0),
            })
        });
        *ready.inner.lock().unwrap() = cx.waker().clone();
        let notified = ready.at.swap(0, Ordering::Relaxed);
        if notified > 0 {
            let gap = now().saturating_sub(notified);
            ready_ns += gap;
            max_ready_ns = max_ready_ns.max(gap);
        }
        let waker = Waker::from(ready.clone());
        let started = Instant::now();
        let sample = sample_scope(stage, target);
        let value = future.as_mut().poll(&mut Context::from_waker(&waker));
        drop(sample);
        let elapsed = started.elapsed().as_nanos() as u64;
        poll_ns += elapsed;
        max_poll_ns = max_poll_ns.max(elapsed);
        polls += 1;
        value
    })
    .await;
    record(serde_json::json!({"stage":stage,"target":target,"at_ns":at,
        "elapsed_ns":began.elapsed().as_nanos() as u64,"poll_ns":poll_ns,
        "max_poll_ns":max_poll_ns,"ready_wait_ns":ready_ns,
        "max_ready_wait_ns":max_ready_ns,"polls":polls}));
    result
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod sampling {
    use super::*;
    use std::collections::{BTreeMap, HashSet};
    use std::sync::atomic::{AtomicU64, Ordering};

    #[derive(Clone)]
    struct Active {
        token: u64,
        port: u32,
        low: u64,
        high: u64,
        started: Instant,
        stage: &'static str,
        target: Option<String>,
    }
    static ACTIVE: OnceLock<Mutex<BTreeMap<u32, Vec<Active>>>> = OnceLock::new();
    static NEXT: AtomicU64 = AtomicU64::new(1);
    pub struct Guard {
        port: u32,
        token: u64,
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            let mut active = ACTIVE.get().unwrap().lock().unwrap();
            if let Some(stack) = active.get_mut(&self.port) {
                stack.retain(|entry| entry.token != self.token);
                if stack.is_empty() {
                    active.remove(&self.port);
                }
            }
        }
    }
    unsafe extern "C" {
        fn pthread_get_stackaddr_np(thread: libc::pthread_t) -> *mut libc::c_void;
        fn pthread_get_stacksize_np(thread: libc::pthread_t) -> usize;
        fn pthread_mach_thread_np(thread: libc::pthread_t) -> u32;
        fn thread_suspend(thread: u32) -> i32;
        fn thread_resume(thread: u32) -> i32;
        fn thread_get_state(thread: u32, flavor: u32, state: *mut u32, count: *mut u32) -> i32;
        fn mach_vm_read_overwrite(
            task: u32,
            address: u64,
            size: u64,
            destination: u64,
            read: *mut u64,
        ) -> i32;
        static mach_task_self_: u32;
        fn _dyld_get_image_header(index: u32) -> *const libc::c_void;
    }
    pub fn enter(stage: &'static str, target: Option<&str>) -> Guard {
        let thread = unsafe { libc::pthread_self() };
        let port = unsafe { pthread_mach_thread_np(thread) };
        let high = unsafe { pthread_get_stackaddr_np(thread) } as u64;
        let low = high.saturating_sub(unsafe { pthread_get_stacksize_np(thread) } as u64);
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        ACTIVE
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .entry(port)
            .or_default()
            .push(Active {
                token,
                port,
                low,
                high,
                started: Instant::now(),
                stage,
                target: target.map(str::to_owned),
            });
        Guard { port, token }
    }
    fn capture(entry: &Active) -> Vec<u64> {
        let mut state = [0u64; 34];
        let mut count = 68u32;
        let mut addresses = [0u64; 64];
        let mut used = 0;
        // No allocation, logging or application locks while the other thread is
        // suspended. Only this opt-in fixture process's own threads are sampled.
        unsafe {
            if thread_suspend(entry.port) != 0 {
                return Vec::new();
            }
            if thread_get_state(entry.port, 6, state.as_mut_ptr().cast(), &mut count) == 0 {
                addresses[used] = state[32] & 0x0000_ffff_ffff_ffff;
                used += 1;
                let mut frame = state[29] & 0x0000_ffff_ffff_ffff;
                while used < addresses.len()
                    && frame >= entry.low
                    && frame + 16 <= entry.high
                    && frame % 8 == 0
                {
                    let mut words = [0u64; 2];
                    let mut read = 0;
                    if mach_vm_read_overwrite(
                        mach_task_self_,
                        frame,
                        16,
                        words.as_mut_ptr() as u64,
                        &mut read,
                    ) != 0
                        || read != 16
                    {
                        break;
                    }
                    addresses[used] = words[1] & 0x0000_ffff_ffff_ffff;
                    used += 1;
                    let next = words[0] & 0x0000_ffff_ffff_ffff;
                    if next <= frame {
                        break;
                    }
                    frame = next;
                }
            }
            let _ = thread_resume(entry.port);
        }
        addresses[..used].to_vec()
    }
    pub fn run() {
        let own = unsafe { pthread_mach_thread_np(libc::pthread_self()) };
        let mut state = [0u64; 34];
        let mut count = 68u32;
        let mut read = 0;
        let mut words = [0u64; 2];
        unsafe {
            // Resolve the Mach calls before suspending any application thread.
            let _ = thread_get_state(own, 6, state.as_mut_ptr().cast(), &mut count);
            let _ = thread_resume(own);
            let _ = mach_vm_read_overwrite(
                mach_task_self_,
                words.as_ptr() as u64,
                16,
                words.as_mut_ptr() as u64,
                &mut read,
            );
        }
        let load = unsafe { _dyld_get_image_header(0) } as u64;
        let mut sampled = HashSet::new();
        let input_only = std::env::var_os("TREADLE_FIXTURE_INPUT_STACKS").is_some();
        loop {
            std::thread::sleep(Duration::from_millis(if input_only { 2 } else { 100 }));
            let entries: Vec<_> = ACTIVE
                .get_or_init(Default::default)
                .lock()
                .unwrap()
                .values()
                .filter_map(|stack| stack.last())
                .filter(|entry| {
                    entry.port != own
                        && entry.started.elapsed()
                            >= Duration::from_millis(if input_only { 5 } else { 500 })
                })
                .cloned()
                .collect();
            for entry in entries {
                if sampled.insert(entry.token) {
                    let addresses = capture(&entry);
                    record(
                        serde_json::json!({"stage":"blocked_stack","target":entry.target,"parent_stage":entry.stage,
                        "at_ns":now(),"thread":entry.port,"elapsed_ns":entry.started.elapsed().as_nanos() as u64,
                        "load_address":format!("0x{load:x}"),"addresses":addresses.iter().map(|address|format!("0x{address:x}")).collect::<Vec<_>>()}),
                    );
                    if sampled.len() >= 64 {
                        return;
                    }
                }
            }
        }
    }
}

pub struct SampleGuard {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    _guard: sampling::Guard,
}
pub fn sample_scope(stage: &'static str, target: Option<&str>) -> Option<SampleGuard> {
    if !enabled() || std::env::var_os("TREADLE_FIXTURE_SYNC_STACKS").is_none() {
        return None;
    }
    if std::env::var_os("TREADLE_FIXTURE_INPUT_STACKS").is_some()
        && !matches!(stage, "native_input_poll" | "facade_receipt_poll")
    {
        return None;
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Some(SampleGuard {
            _guard: sampling::enter(stage, target),
        })
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        let _ = (stage, target);
        None
    }
}

fn record(mut value: serde_json::Value) {
    let Some(Some(state)) = STATE.get() else {
        return;
    };
    value["pid"] = std::process::id().into();
    value["role"] = state.role.into();
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    if state.records.try_send(LogPacket::Record(bytes)).is_err() {
        state.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn point(stage: &'static str, target: Option<&str>, value: usize) {
    if STATE.get().is_some_and(Option::is_some) {
        record(serde_json::json!({"stage":stage,"target":target,"at_ns":now(),"value":value}));
    }
}

pub fn command_name(command: &super::wire::Command) -> &'static str {
    use super::wire::Command;
    match command {
        Command::Create { .. } => "create",
        Command::Configure { .. } => "configure",
        Command::List => "list",
        Command::Attach { .. } | Command::AttachCanonical { .. } => "attach",
        Command::Export { .. } => "export",
        Command::ReadScreen { .. } => "read_screen",
        Command::ReadHistory { .. } => "read_history",
        Command::Resize { .. } => "resize",
        _ => "other",
    }
}

pub struct Span {
    stage: &'static str,
    target: Option<String>,
    at: u64,
    began: Instant,
}

pub fn span(stage: &'static str, target: Option<&str>) -> Option<Span> {
    STATE.get().is_some_and(Option::is_some).then(|| Span {
        stage,
        target: target.map(str::to_owned),
        at: now(),
        began: Instant::now(),
    })
}

impl Drop for Span {
    fn drop(&mut self) {
        record(serde_json::json!({"stage":self.stage,"target":self.target,
            "at_ns":self.at,"elapsed_ns":self.began.elapsed().as_nanos() as u64}));
    }
}

#[cfg(target_os = "macos")]
fn allocator(relieve: bool) -> serde_json::Value {
    #[derive(Default)]
    #[repr(C)]
    struct Statistics {
        blocks_in_use: u32,
        size_in_use: usize,
        max_size_in_use: usize,
        size_allocated: usize,
    }
    unsafe extern "C" {
        fn malloc_zone_statistics(zone: *mut libc::c_void, stats: *mut Statistics);
        fn malloc_zone_pressure_relief(zone: *mut libc::c_void, goal: usize) -> usize;
    }
    let native_before = native_regions();
    let mut before = Statistics::default();
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &mut before) };
    let released = if relieve {
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) }
    } else {
        0
    };
    let mut after = Statistics::default();
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &mut after) };
    serde_json::json!({"before":{"blocks":before.blocks_in_use,"in_use":before.size_in_use,
        "max_in_use":before.max_size_in_use,"allocated":before.size_allocated},
        "released":released,"after":{"blocks":after.blocks_in_use,"in_use":after.size_in_use,
        "max_in_use":after.max_size_in_use,"allocated":after.size_allocated},
        "native_regions_before":native_before,"native_regions_after":native_regions()})
}

#[cfg(target_os = "macos")]
fn native_regions() -> serde_json::Value {
    #[repr(C)]
    #[derive(Default)]
    struct Region {
        protections: [u32; 4],
        offset: u64,
        values: [u32; 14],
        address: u64,
        size: u64,
    }
    let mut address = 0;
    let mut tags = std::collections::BTreeMap::<u32, (u64, u64, u64)>::new();
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
    loop {
        let mut region = Region::default();
        let size = std::mem::size_of::<Region>();
        let read = unsafe {
            libc::proc_pidinfo(
                std::process::id() as i32,
                7,
                address,
                (&mut region as *mut Region).cast(),
                size as i32,
            )
        };
        if read != size as i32 || region.size == 0 {
            break;
        }
        let entry = tags.entry(region.values[2]).or_default();
        entry.0 += region.values[3] as u64 * page_size;
        entry.1 += region.size;
        entry.2 += 1;
        let Some(next) = region
            .address
            .checked_add(region.size)
            .filter(|next| *next > address)
        else {
            break;
        };
        address = next;
    }
    let tags = tags.into_iter().map(|(tag,(resident,mapped,regions))|
        serde_json::json!({"tag":tag,"resident":resident,"mapped":mapped,"regions":regions}))
        .collect::<Vec<_>>();
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    let read = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as i32,
            libc::RUSAGE_INFO_V2,
            usage.as_mut_ptr().cast(),
        )
    };
    let footprint = (read == 0).then(|| unsafe { usage.assume_init().ri_phys_footprint });
    serde_json::json!({"tags":tags,"physical_footprint":footprint})
}

#[cfg(not(target_os = "macos"))]
fn allocator(_: bool) -> serde_json::Value {
    serde_json::json!({"unsupported":true})
}

fn write_records(mut file: File, receiver: mpsc::Receiver<LogPacket>) {
    while let Ok(packet) = receiver.recv() {
        match packet {
            LogPacket::Record(bytes) => {
                let _ = file.write_all(&bytes);
            }
            LogPacket::Flush(done) => {
                let _ = file.flush();
                let _ = done.send(());
            }
        }
    }
}

fn flush_records() -> u64 {
    let Some(Some(state)) = STATE.get() else {
        return 0;
    };
    let (done, reply) = mpsc::channel();
    if state.records.send(LogPacket::Flush(done)).is_ok() {
        let _ = reply.recv();
    }
    state.dropped.load(Ordering::Relaxed)
}

fn commands(directory: PathBuf) {
    while directory.exists() {
        let request = directory.join("command.json");
        if let Ok(bytes) = std::fs::read(&request) {
            let _ = std::fs::remove_file(&request);
            if let Ok(command) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                let data = allocator(command["relieve"].as_bool() == Some(true));
                let dropped_records = flush_records();
                let response = serde_json::json!({"id":command["id"],"at_ns":now(),"pid":std::process::id(),"allocator":data,"dropped_records":dropped_records});
                let _ = super::runtime::private_write(&directory, "reply.json", |file| {
                    serde_json::to_writer(file, &response)?;
                    Ok(())
                });
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
