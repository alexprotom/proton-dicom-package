//! Running numbered jobs on several threads.
//!
//! Everything the reconstruction does in bulk - reading and unpacking the
//! blocks of a file, tracing the particles, the statistics of the cut cells -
//! is a list of jobs that do not depend on each other. They are handed out
//! in order to as many threads as asked for, and the results come back in
//! the order of the jobs, whatever thread did which: the image does not
//! depend on the number of threads.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Number of threads to use: `asked`, or when it is 0 all processors but
/// two - the computer stays usable while a long scan is reconstructed.
pub fn thread_count(asked: usize) -> usize {
    if asked > 0 {
        return asked;
    }
    let processors = std::thread::available_parallelism().map_or(1, |n| n.get());
    processors.saturating_sub(2).max(1)
}

/// Run `work(state, job)` for every job in `0..jobs` on up to `threads`
/// threads and return the results in job order. Each thread makes its own
/// `state` with `init` (a file handle, a buffer) and keeps it for all its
/// jobs.
///
/// The first error - first by job number, not by the clock - is the result,
/// and no new jobs are started once one has failed.
pub fn run<S, T, E>(
    jobs: usize,
    threads: usize,
    init: impl Fn() -> S + Sync,
    work: impl Fn(&mut S, usize) -> Result<T, E> + Sync,
) -> Result<Vec<T>, E>
where
    T: Send,
    E: Send,
{
    let threads = threads.clamp(1, jobs.max(1));
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let worker = || {
        let mut state = init();
        let mut done = Vec::new();
        while !failed.load(Ordering::Relaxed) {
            // Jobs are taken in order, so when one fails every job before
            // it has been taken by someone and will be finished: the
            // lowest failing job is always among the results.
            let job = next.fetch_add(1, Ordering::Relaxed);
            if job >= jobs {
                break;
            }
            let result = work(&mut state, job);
            if result.is_err() {
                failed.store(true, Ordering::Relaxed);
            }
            done.push((job, result));
        }
        done
    };

    let mut results: Vec<(usize, Result<T, E>)> = if threads == 1 {
        worker()
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads).map(|_| scope.spawn(worker)).collect();
            handles
                .into_iter()
                .flat_map(|h| match h.join() {
                    Ok(done) => done,
                    // A panic in a job is a bug; pass it on as it is.
                    Err(panic) => std::panic::resume_unwind(panic),
                })
                .collect()
        })
    };
    results.sort_by_key(|(job, _)| *job);
    results.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_come_back_in_job_order_whatever_the_number_of_threads() {
        let expected: Vec<usize> = (0..1000).map(|i| i * i).collect();
        for threads in [1, 2, 7, 64, 5000] {
            let got: Vec<usize> = run(1000, threads, || (), |_, i| Ok::<_, String>(i * i)).unwrap();
            assert_eq!(got, expected, "{threads} threads");
        }
        let none: Vec<usize> = run(0, 4, || (), |_, i| Ok::<_, String>(i)).unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn every_thread_keeps_its_own_state() {
        // The state counts the jobs of its thread. A count of 1 is a
        // thread's first job: there are as many of those as threads that
        // got a job, and no count is larger than the number of jobs.
        let seen: Vec<usize> = run(
            500,
            8,
            || 0usize,
            |count, _| {
                *count += 1;
                Ok::<_, String>(*count)
            },
        )
        .unwrap();
        let firsts = seen.iter().filter(|c| **c == 1).count();
        assert!((1..=8).contains(&firsts), "{firsts} threads started");
        assert_eq!(seen.len(), 500);
        assert!(seen.iter().all(|c| (1..=500).contains(c)));
    }

    #[test]
    fn the_error_of_the_lowest_job_is_reported() {
        for threads in [1, 3, 16] {
            let err = run(
                200,
                threads,
                || (),
                |_, i| {
                    if i == 17 || i == 150 {
                        Err(format!("job {i}"))
                    } else {
                        Ok(i)
                    }
                },
            )
            .unwrap_err();
            assert_eq!(err, "job 17", "{threads} threads");
        }
    }

    #[test]
    fn zero_threads_means_all_processors_but_two() {
        let processors = std::thread::available_parallelism().map_or(1, |n| n.get());
        assert_eq!(thread_count(0), processors.saturating_sub(2).max(1));
        assert_eq!(thread_count(3), 3);
    }
}
