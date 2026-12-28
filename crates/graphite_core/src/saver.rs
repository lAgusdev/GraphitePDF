use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::JoinHandle,
};

use crate::{
    model::NotebookSnapshot,
    paths::path_key,
    storage::{SavedState, save_notebook_incremental},
};

/// Pedido de guardado (la foto del cuaderno es barata de clonar: los puntos se comparten con `Arc`).
pub struct SaveJob {
    /// Identificador del documento/pestaña que pidió el guardado.
    pub key: u64,
    pub path: PathBuf,
    pub snapshot: NotebookSnapshot,
    /// Número creciente: permite saber si el resultado corresponde al último cambio.
    pub generation: u64,
    /// Reescritura completa (Guardar como, primer guardado).
    pub full: bool,
}

#[derive(Debug, Clone)]
pub struct SaveOutcome {
    pub key: u64,
    pub path: PathBuf,
    pub generation: u64,
    pub result: Result<(), String>,
}

enum Msg {
    Save(Box<SaveJob>),
    Seed(PathBuf, SavedState),
    Forget(PathBuf),
    Flush(Sender<()>),
    Stop,
}

/// Hilo de guardado: la UI nunca espera a SQLite.
pub struct SaveWorker {
    tx: Sender<Msg>,
    results: Arc<Mutex<Vec<SaveOutcome>>>,
    in_flight: Arc<AtomicUsize>,
    handle: Option<JoinHandle<()>>,
}

impl SaveWorker {
    /// `notify` se llama (desde el hilo de guardado) cada vez que hay resultados nuevos.
    pub fn new(notify: impl Fn() + Send + 'static) -> Self {
        Self::with_thread_setup(|| {}, notify)
    }

    /// Igual que [`SaveWorker::new`], pero corre `setup` al arrancar el hilo de guardado
    /// (la app lo usa para bajarle la prioridad y que no compita con el lápiz).
    pub fn with_thread_setup(
        setup: impl FnOnce() + Send + 'static,
        notify: impl Fn() + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<Msg>();
        let results = Arc::new(Mutex::new(Vec::new()));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let r = results.clone();
        let f = in_flight.clone();
        let handle = std::thread::Builder::new()
            .name("graphite-save".into())
            .spawn(move || {
                setup();
                worker_loop(rx, r, f, notify)
            })
            .ok();
        Self {
            tx,
            results,
            in_flight,
            handle,
        }
    }

    pub fn submit(&self, job: SaveJob) {
        self.in_flight.fetch_add(1, Ordering::AcqRel);
        if self.tx.send(Msg::Save(Box::new(job))).is_err() {
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Informa lo que hay en disco tras abrir un archivo (el primer guardado ya es incremental).
    pub fn seed_state(&self, path: &Path, state: SavedState) {
        let _ = self.tx.send(Msg::Seed(path.to_path_buf(), state));
    }

    /// Olvida lo que se sabe del archivo (pestaña cerrada). Si se vuelve a guardar sin abrirlo de
    /// nuevo, se reescribe completo.
    pub fn forget(&self, path: &Path) {
        let _ = self.tx.send(Msg::Forget(path.to_path_buf()));
    }

    pub fn take_results(&self) -> Vec<SaveOutcome> {
        self.results
            .lock()
            .map(|mut r| std::mem::take(&mut *r))
            .unwrap_or_default()
    }

    /// `true` si no queda ningún guardado pendiente o en curso.
    pub fn is_idle(&self) -> bool {
        self.in_flight.load(Ordering::Acquire) == 0
    }

    /// Bloquea hasta que se escriban todos los pedidos encolados (al cerrar la app).
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Msg::Flush(tx)).is_ok() {
            let _ = rx.recv();
        }
    }
}

impl Drop for SaveWorker {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn worker_loop(
    rx: Receiver<Msg>,
    results: Arc<Mutex<Vec<SaveOutcome>>>,
    in_flight: Arc<AtomicUsize>,
    notify: impl Fn(),
) {
    let mut states: HashMap<String, SavedState> = HashMap::new();
    let mut stop = false;
    while !stop {
        let Ok(first) = rx.recv() else { break };
        // Juntamos todo lo encolado: por archivo solo importa el pedido más nuevo
        let mut batch = vec![first];
        while let Ok(m) = rx.try_recv() {
            batch.push(m);
        }
        let mut jobs: Vec<SaveJob> = Vec::new();
        let mut flushes = Vec::new();
        let mut superseded = 0usize;
        for m in batch {
            match m {
                Msg::Save(job) => {
                    let key = path_key(&job.path);
                    if let Some(existing) = jobs.iter_mut().find(|j| path_key(&j.path) == key) {
                        let full = existing.full || job.full;
                        *existing = *job;
                        existing.full = full;
                        superseded += 1;
                    } else {
                        jobs.push(*job);
                    }
                }
                Msg::Seed(path, state) => {
                    states.insert(path_key(&path), state);
                }
                Msg::Forget(path) => {
                    states.remove(&path_key(&path));
                }
                Msg::Flush(reply) => flushes.push(reply),
                Msg::Stop => stop = true,
            }
        }

        let mut outcomes = Vec::with_capacity(jobs.len());
        for job in jobs {
            let key = path_key(&job.path);
            let prev = if job.full { None } else { states.get(&key) };
            let result = save_notebook_incremental(&job.path, &job.snapshot, prev);
            let result = match result {
                Ok(state) => {
                    states.insert(key, state);
                    Ok(())
                }
                Err(e) => {
                    states.remove(&key);
                    Err(e)
                }
            };
            outcomes.push(SaveOutcome {
                key: job.key,
                path: job.path,
                generation: job.generation,
                result,
            });
        }
        let done = outcomes.len() + superseded;
        if !outcomes.is_empty() {
            if let Ok(mut r) = results.lock() {
                r.extend(outcomes);
            }
            in_flight.fetch_sub(done, Ordering::AcqRel);
            notify();
        }
        for f in flushes {
            let _ = f.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{load_notebook, model::NotebookSnapshot};

    #[test]
    fn worker_saves_and_coalesces() {
        let dir = std::env::temp_dir().join("graphite_core_tests");
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join(format!("worker-{}.notebook", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let worker = SaveWorker::new(|| {});
        for g in 0..5u64 {
            worker.submit(SaveJob {
                key: 1,
                path: p.clone(),
                snapshot: NotebookSnapshot {
                    title: format!("gen {g}"),
                    page_count: 1,
                    ..Default::default()
                },
                generation: g,
                full: false,
            });
        }
        worker.flush();
        assert!(worker.is_idle());
        let results = worker.take_results();
        assert!(results.iter().all(|r| r.result.is_ok()));
        assert_eq!(results.iter().map(|r| r.generation).max(), Some(4));
        assert_eq!(load_notebook(&p).unwrap().title, "gen 4");
        let _ = std::fs::remove_file(&p);
    }
}
