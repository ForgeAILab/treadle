use std::time::{Duration, Instant};

pub const LIMIT: Duration = Duration::from_secs(30);

pub fn deadline() -> Instant {
    Instant::now() + LIMIT
}

pub fn until<T>(description: &str, mut poll: impl FnMut() -> Option<T>) -> T {
    let deadline = deadline();
    loop {
        if let Some(value) = poll() {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {description}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub struct CpuLoad {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl CpuLoad {
    pub fn start() -> Self {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let running = stop.clone();
        let worker = std::thread::spawn(move || {
            while !running.load(std::sync::atomic::Ordering::Relaxed) {
                std::hint::black_box((0..10_000u64).fold(0u64, u64::wrapping_add));
            }
        });
        Self {
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for CpuLoad {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.worker.take().unwrap().join().unwrap();
    }
}
