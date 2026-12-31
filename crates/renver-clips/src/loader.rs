//! Work in the background: previews of the clips, the newest first, and
//! closer pictures for the strip.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex};

use crate::library::Clip;
use crate::store::{Info, Previews};

/// Two at a time keep the computer quick.
const WORKERS: usize = 2;
static NEVER: AtomicBool = AtomicBool::new(false);

enum Job {
    Preview(Clip),
    Closer(Clip, Vec<u32>),
}

/// What came out of a job.
pub enum Done {
    Preview(String, Result<Info, String>),
    Closer(String, u32, PathBuf),
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<VecDeque<Job>>,
    more: Condvar,
}

pub struct Loader(Arc<Queue>);

impl Loader {
    pub fn start(previews: Previews, report: impl Fn(Done) + Send + Sync + 'static) -> Self {
        let (queue, report) = (Arc::new(Queue::default()), Arc::new(report));
        for _ in 0..WORKERS {
            let (queue, previews, report) = (queue.clone(), previews.clone(), report.clone());
            std::thread::spawn(move || {
                loop {
                    let mut jobs = queue.jobs.lock().unwrap();
                    let job = loop {
                        match jobs.pop_front() {
                            Some(job) => break job,
                            None => jobs = queue.more.wait(jobs).unwrap(),
                        }
                    };
                    drop(jobs);
                    match job {
                        Job::Preview(clip) => report(Done::Preview(clip.key(), previews.make(&clip, &NEVER))),
                        Job::Closer(clip, times) => {
                            for at in times {
                                if let Ok(path) = previews.make_picture(&clip, at, &NEVER) {
                                    report(Done::Closer(clip.key(), at, path));
                                }
                            }
                        }
                    }
                }
            });
        }
        Self(queue)
    }

    pub fn preview(&self, clips: Vec<Clip>) {
        self.0.jobs.lock().unwrap().extend(clips.into_iter().map(Job::Preview));
        self.0.more.notify_all();
    }

    /// Takes the place of an older wish for closer pictures, and goes first.
    pub fn closer(&self, clip: &Clip, times: Vec<u32>) {
        let mut jobs = self.0.jobs.lock().unwrap();
        jobs.retain(|job| matches!(job, Job::Preview(_)));
        // Half for each worker.
        for part in times.chunks(times.len().div_ceil(WORKERS).max(1)).rev() {
            jobs.push_front(Job::Closer(clip.clone(), part.to_vec()));
        }
        self.0.more.notify_all();
    }
}
