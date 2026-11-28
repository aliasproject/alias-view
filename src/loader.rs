//! Decoding off the main thread. One worker takes pictures to show and their
//! neighbours, newest request first; two more make grid thumbnails in the order the
//! grid asks, visible tiles first. Each worker sleeps on a condition variable when there's
//! nothing to do, and wakes the main loop when something is done.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use crate::decode::{self, Decoded, Want};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The copy that fits the window, for the picture shown or one either side.
    Screen,
    /// A bigger copy for zooming past the screen-size one.
    Zoom,
    Thumb,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub path: PathBuf,
    pub kind: Kind,
    pub want: Want,
}

pub struct Done {
    pub job: Job,
    pub result: Result<Decoded, String>,
}

type Queue = Arc<(Mutex<VecDeque<Job>>, Condvar)>;

pub struct Loader {
    main: Queue,
    thumbs: Queue,
    pub done: Receiver<Done>,
    tx: Sender<Done>,
    threads: usize,
    thumb_workers: usize,
}

fn worker(q: Queue, tx: Sender<Done>, threads: usize) {
    loop {
        let job = {
            let (lock, cv) = &*q;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(j) = g.pop_front() {
                    break j;
                }
                g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
            }
        };
        let result = decode::decode(&job.path, job.want, threads);
        if tx.send(Done { job, result }).is_err() {
            return;
        }
        crate::wake::wake();
    }
}

impl Loader {
    pub fn new(threads: usize) -> Self {
        let (tx, done) = channel();
        let main: Queue = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        let thumbs: Queue = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        let (q, t) = (main.clone(), tx.clone());
        let _ = std::thread::Builder::new().name("alias-view-load".into()).spawn(move || worker(q, t, threads));
        Loader { main, thumbs, done, tx, threads, thumb_workers: 0 }
    }

    /// A sender for decodes started elsewhere, like the very first one.
    pub fn sender(&self) -> Sender<Done> {
        self.tx.clone()
    }

    /// Asks for a picture to show: ahead of everything queued.
    pub fn urgent(&self, job: Job) {
        let (lock, cv) = &*self.main;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|j| !(j.path == job.path && j.kind == job.kind));
        g.push_front(job);
        cv.notify_one();
    }

    /// Asks for a neighbour, after anything already waiting.
    pub fn later(&self, job: Job) {
        let (lock, cv) = &*self.main;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !g.iter().any(|j| j.path == job.path && j.kind == job.kind) {
            g.push_back(job);
        }
        cv.notify_one();
    }

    /// Drops queued work that's no longer wanted.
    pub fn forget(&self, keep: impl Fn(&Job) -> bool) {
        let (lock, _) = &*self.main;
        lock.lock().unwrap_or_else(|e| e.into_inner()).retain(keep);
    }

    /// Replaces the thumbnail queue: the grid knows best what's on screen now.
    pub fn thumbnails(&mut self, jobs: Vec<Job>) {
        if self.thumb_workers == 0 && !jobs.is_empty() {
            // Started on first use, so a window that never shows the grid never has them.
            self.thumb_workers = 2;
            for _ in 0..self.thumb_workers {
                let (q, t, n) = (self.thumbs.clone(), self.tx.clone(), (self.threads / 4).max(1));
                let _ = std::thread::Builder::new().name("alias-view-thumb".into()).spawn(move || worker(q, t, n));
            }
        }
        let (lock, cv) = &*self.thumbs;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        *g = jobs.into();
        cv.notify_all();
    }
}
