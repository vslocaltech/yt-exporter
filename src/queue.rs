use crate::models::DownloadTask;
use crate::ytdlp::{
    YtDlpEvent, build_download_args, command_hidden, kill_process_tree, parse_ytdlp_line,
    resolve_output_dir,
};
use eframe::egui;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;

#[derive(Debug)]
pub enum QueueEvent {
    Started {
        id: u64,
    },
    Title {
        id: u64,
        title: String,
    },
    Progress {
        id: u64,
        percent: f32,
        speed: String,
        eta: String,
    },
    PostProcessing {
        id: u64,
        stage: String,
    },
    Finished {
        id: u64,
        result: Result<Option<PathBuf>, String>,
        cancelled: bool,
    },
}

struct SharedState {
    pending: Mutex<VecDeque<DownloadTask>>,
    condvar: Condvar,
    active_count: AtomicUsize,
    max_concurrent: AtomicUsize,
    active_pids: Mutex<HashMap<u64, u32>>,
    cancelled: Mutex<HashSet<u64>>,
    repaint_ctx: Mutex<Option<egui::Context>>,
}

impl SharedState {
    fn request_repaint(&self) {
        if let Ok(guard) = self.repaint_ctx.lock()
            && let Some(ctx) = guard.as_ref()
        {
            ctx.request_repaint();
        }
    }
}

pub struct DownloadManager {
    state: Arc<SharedState>,
    events_rx: mpsc::Receiver<QueueEvent>,
}

impl DownloadManager {
    pub fn new(max_concurrent: usize) -> Self {
        let (tx, rx) = mpsc::channel();
        let state = Arc::new(SharedState {
            pending: Mutex::new(VecDeque::new()),
            condvar: Condvar::new(),
            active_count: AtomicUsize::new(0),
            max_concurrent: AtomicUsize::new(max_concurrent.clamp(1, 5)),
            active_pids: Mutex::new(HashMap::new()),
            cancelled: Mutex::new(HashSet::new()),
            repaint_ctx: Mutex::new(None),
        });

        let dispatcher_state = Arc::clone(&state);
        thread::spawn(move || dispatcher_loop(dispatcher_state, tx));

        Self {
            state,
            events_rx: rx,
        }
    }

    pub fn set_repaint_ctx(&self, ctx: egui::Context) {
        if let Ok(mut guard) = self.state.repaint_ctx.lock() {
            *guard = Some(ctx);
        }
    }

    pub fn set_max_concurrent(&self, value: usize) {
        self.state
            .max_concurrent
            .store(value.clamp(1, 5), Ordering::SeqCst);
        self.state.condvar.notify_all();
    }

    pub fn enqueue(&self, task: DownloadTask) {
        if let Ok(mut cancelled) = self.state.cancelled.lock() {
            cancelled.remove(&task.id);
        }
        if let Ok(mut pending) = self.state.pending.lock() {
            pending.push_back(task);
        }
        self.state.condvar.notify_all();
    }

    pub fn cancel(&self, id: u64) {
        if let Ok(mut cancelled) = self.state.cancelled.lock() {
            cancelled.insert(id);
        }
        if let Ok(mut pending) = self.state.pending.lock() {
            pending.retain(|t| t.id != id);
        }
        if let Ok(pids) = self.state.active_pids.lock()
            && let Some(&pid) = pids.get(&id)
        {
            kill_process_tree(pid);
        }
    }

    pub fn cancel_all(&self) {
        let mut ids_to_kill = Vec::new();
        if let Ok(mut pending) = self.state.pending.lock() {
            if let Ok(mut cancelled) = self.state.cancelled.lock() {
                for task in pending.drain(..) {
                    cancelled.insert(task.id);
                }
            } else {
                pending.clear();
            }
        }
        if let Ok(pids) = self.state.active_pids.lock() {
            if let Ok(mut cancelled) = self.state.cancelled.lock() {
                for (&id, &pid) in pids.iter() {
                    cancelled.insert(id);
                    ids_to_kill.push(pid);
                }
            }
        }
        for pid in ids_to_kill {
            kill_process_tree(pid);
        }
    }

    pub fn drain_events(&self) -> Vec<QueueEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.events_rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

fn dispatcher_loop(state: Arc<SharedState>, tx: mpsc::Sender<QueueEvent>) {
    loop {
        let task = {
            let mut pending = state.pending.lock().expect("pending lock poisoned");
            loop {
                let active = state.active_count.load(Ordering::SeqCst);
                let max = state.max_concurrent.load(Ordering::SeqCst).max(1);
                if active < max
                    && let Some(next) = pending.pop_front()
                {
                    break next;
                }
                pending = state.condvar.wait(pending).expect("condvar wait poisoned");
            }
        };

        let is_cancelled = state
            .cancelled
            .lock()
            .map(|c| c.contains(&task.id))
            .unwrap_or(false);
        if is_cancelled {
            let _ = tx.send(QueueEvent::Finished {
                id: task.id,
                result: Ok(None),
                cancelled: true,
            });
            state.request_repaint();
            continue;
        }

        state.active_count.fetch_add(1, Ordering::SeqCst);
        let worker_state = Arc::clone(&state);
        let worker_tx = tx.clone();

        thread::spawn(move || {
            run_download_task(task, &worker_state, &worker_tx);
            worker_state.active_count.fetch_sub(1, Ordering::SeqCst);
            worker_state.condvar.notify_all();
        });
    }
}

fn run_download_task(task: DownloadTask, state: &SharedState, tx: &mpsc::Sender<QueueEvent>) {
    let id = task.id;
    let _ = tx.send(QueueEvent::Started { id });
    state.request_repaint();

    let output_dir = resolve_output_dir(&task);
    if let Err(e) = fs::create_dir_all(&output_dir) {
        let _ = tx.send(QueueEvent::Finished {
            id,
            result: Err(format!("No se pudo crear la carpeta destino: {e}")),
            cancelled: false,
        });
        state.request_repaint();
        return;
    }

    let args = build_download_args(&task, &output_dir);
    let mut child = match command_hidden("yt-dlp")
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(QueueEvent::Finished {
                id,
                result: Err(format!("Error al iniciar yt-dlp: {e}")),
                cancelled: false,
            });
            state.request_repaint();
            return;
        }
    };

    let pid = child.id();
    if let Ok(mut pids) = state.active_pids.lock() {
        pids.insert(id, pid);
    }

    // Check if cancelled right after spawn
    if state
        .cancelled
        .lock()
        .map(|c| c.contains(&id))
        .unwrap_or(false)
    {
        kill_process_tree(pid);
    }

    let stderr_handle = child.stderr.take().map(|stderr| {
        thread::spawn(move || {
            let reader = BufReader::new(stderr);
            reader
                .lines()
                .map_while(Result::ok)
                .filter(|l| !l.trim().is_empty())
                .collect::<Vec<String>>()
        })
    });

    let mut final_file: Option<PathBuf> = None;

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if let Some(event) = parse_ytdlp_line(&line) {
                match event {
                    YtDlpEvent::Title(title) => {
                        let _ = tx.send(QueueEvent::Title { id, title });
                    }
                    YtDlpEvent::Progress {
                        percent,
                        speed,
                        eta,
                    } => {
                        let _ = tx.send(QueueEvent::Progress {
                            id,
                            percent,
                            speed,
                            eta,
                        });
                    }
                    YtDlpEvent::PostProcessing(stage) => {
                        let _ = tx.send(QueueEvent::PostProcessing { id, stage });
                    }
                    YtDlpEvent::FinalFile(path) => {
                        final_file = Some(path);
                    }
                }
                state.request_repaint();
            }
        }
    }

    let exit_status = child.wait();
    let stderr_lines = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    if let Ok(mut pids) = state.active_pids.lock() {
        pids.remove(&id);
    }

    let cancelled = state
        .cancelled
        .lock()
        .map(|mut c| c.remove(&id))
        .unwrap_or(false);

    if cancelled {
        let _ = tx.send(QueueEvent::Finished {
            id,
            result: Ok(None),
            cancelled: true,
        });
        state.request_repaint();
        return;
    }

    let result = match exit_status {
        Ok(status) if status.success() => Ok(final_file),
        Ok(status) => {
            let err = stderr_lines
                .iter()
                .rev()
                .find(|l| l.contains("ERROR:"))
                .or_else(|| stderr_lines.last())
                .cloned()
                .unwrap_or_else(|| format!("yt-dlp terminó con código {status}"));
            Err(err)
        }
        Err(e) => Err(format!("Error esperando a yt-dlp: {e}")),
    };

    let _ = tx.send(QueueEvent::Finished {
        id,
        result,
        cancelled: false,
    });
    state.request_repaint();
}
