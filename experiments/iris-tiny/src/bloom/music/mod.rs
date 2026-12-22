mod analysis;
mod dance;
mod loopback;

use self::analysis::{Analyzer, Music};
pub(super) use self::dance::{Dance, Pose};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

struct Worker {
    stop: Arc<AtomicBool>,
    latest: Arc<Mutex<Music>>,
    thread: JoinHandle<()>,
}

#[derive(Default)]
pub(super) struct Listener {
    worker: Option<Worker>,
    retry: Option<Instant>,
    snapshot: Music,
}

impl Listener {
    pub fn stop(&mut self) {
        self.snapshot = Music::default();
        if let Some(worker) = &self.worker {
            if !worker.stop.swap(true, Ordering::Relaxed) {
                worker.thread.thread().unpark();
            }
        }
    }

    pub fn poll(&mut self) -> Music {
        if self
            .worker
            .as_ref()
            .is_some_and(|job| job.thread.is_finished())
        {
            self.worker = None;
            self.snapshot = Music::default();
        }
        if self.worker.is_none() && self.retry.is_none_or(|retry| Instant::now() >= retry) {
            let stop = Arc::new(AtomicBool::new(false));
            let latest = Arc::new(Mutex::new(Music::default()));
            let signal = Arc::clone(&stop);
            let bus = Arc::clone(&latest);
            self.retry = Some(Instant::now() + Duration::from_secs(2));
            if let Ok(thread) = thread::Builder::new()
                .name("Bloom WASAPI loopback".into())
                .spawn(move || {
                    let mut analyzer = Analyzer::new();
                    loopback::run(&signal, |frame| {
                        let feature = if let Some(sample) = frame {
                            analyzer.sample(sample)
                        } else {
                            analyzer = Analyzer::new();
                            Some(Music::default())
                        };
                        if let Some(feature) = feature
                            && let Ok(mut snapshot) = bus.lock()
                        {
                            *snapshot = feature;
                        }
                    });
                })
            {
                self.worker = Some(Worker {
                    stop,
                    latest,
                    thread,
                });
            }
        }
        if let Some(snapshot) = self
            .worker
            .as_ref()
            .filter(|job| !job.stop.load(Ordering::Relaxed))
            .and_then(|job| job.latest.try_lock().ok().map(|value| *value))
        {
            self.snapshot = snapshot;
        }
        self.snapshot
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop();
    }
}
