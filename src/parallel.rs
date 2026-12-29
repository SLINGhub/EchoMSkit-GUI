use std::thread;

// share one budget between files and scan chunks
pub fn workers() -> usize {
    thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
}

// callers supply one bounded batch. keep the first job on the calling thread
// and fall back to it for any worker the os couldn't start
pub fn map<T: Sync, U: Send>(batch: &[T], work: impl Fn(&T) -> U + Sync) -> Vec<U> {
    if let [item] = batch {
        return vec![work(item)];
    }
    thread::scope(|scope| {
        let jobs: Vec<_> = batch
            .iter()
            .enumerate()
            .map(|(index, item)| {
                if index == 0 {
                    None
                } else {
                    thread::Builder::new()
                        .spawn_scoped(scope, || work(item))
                        .ok()
                }
            })
            .collect();
        batch
            .iter()
            .zip(jobs)
            .map(|(item, job)| match job {
                Some(job) => job
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                None => work(item),
            })
            .collect()
    })
}
