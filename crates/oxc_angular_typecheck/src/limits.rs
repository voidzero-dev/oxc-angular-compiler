//! What tsrs needs of the system. It ends the process if it does not get that, with a message for
//! its own developers, so somebody has to ask first.

use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::thread::{Builder, available_parallelism, scope};

use tsrs_compiler::checkerpool::default_checkers_for_parallelism;

use crate::compile::unknown_error;
use crate::diagnostic::Diagnostic;
use crate::session::STACK_SIZE;

/// The address space that tsrs reserves for all its data, of which it uses what it needs.
const RESERVED: u64 = 32 << 30;

/// What the allocator has besides for a small project: the address space, and how much of it counts
/// as data. A larger project needs more, and ends the process if it does not get it.
const ALLOCATED: [u64; 2] = [3 << 30, 1 << 30];

/// The most threads that tsrs parses with, and the stack of each.
const WORKERS: usize = 32;
const WORKER_STACK_SIZE: usize = 256 << 20;

/// The stacks of one worker, one checker and what waits for it.
const LEAST_STACKS: u64 = (WORKER_STACK_SIZE + 2 * STACK_SIZE) as u64;

/// Whether the system gives tsrs its address space and its threads. Ask before tsrs reads anything,
/// also a tsconfig. `checkers` is the number of checkers, if somebody says it.
///
/// Only the first call asks the system. Later ones return the same.
///
/// # Errors
/// What is missing, as an error for which a command ends with 2.
pub fn check_limits(checkers: Option<usize>) -> Result<(), Diagnostic> {
    static CHECKED: OnceLock<Option<String>> = OnceLock::new();
    let message = CHECKED.get_or_init(|| {
        let cores = available_parallelism().map_or(1, std::num::NonZero::get);
        let count = std::env::var("RAYON_NUM_THREADS").ok().and_then(|count| count.parse().ok());
        let workers = count.filter(|&count| count > 0).unwrap_or(cores.min(WORKERS));
        // One more waits for the checkers.
        let checkers = 1 + checkers.unwrap_or_else(|| {
            usize::try_from(default_checkers_for_parallelism(cores as i64)).unwrap_or_default()
        });
        let threads = [(workers, WORKER_STACK_SIZE), (checkers, STACK_SIZE)];
        let stacks: usize = threads.iter().map(|(count, size)| count * size).sum();
        // There is no such limit on other systems, or nobody sets it.
        let limits = std::fs::read_to_string("/proc/self/limits").unwrap_or_default();
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        lacks_memory(&limits, &status, stacks as u64).or_else(|| {
            let sizes = threads.iter().flat_map(|&(count, size)| std::iter::repeat_n(size, count));
            let error = start_all(sizes).err()?;
            Some(format!(
                "Error: the system does not start the {} threads that the type check needs, with \
                 {} MiB for their stacks: {error}. Raise the limit (`ulimit -u`), or use fewer \
                 threads, with `--checkers 1` and `RAYON_NUM_THREADS=1` in the environment.",
                workers + checkers,
                stacks >> 20,
            ))
        })
    });
    message.as_ref().map_or(Ok(()), |message| Err(unknown_error(message)))
}

/// Has threads with stacks of these sizes at the same time.
fn start_all(stacks: impl Iterator<Item = usize>) -> std::io::Result<()> {
    let (is_done, done) = (Mutex::new(false), Condvar::new());
    scope(|scope| {
        let wait = || {
            let guard = is_done.lock().unwrap_or_else(PoisonError::into_inner);
            drop(done.wait_while(guard, |is_done| !*is_done));
        };
        let start = |size| Builder::new().stack_size(size).spawn_scoped(scope, wait).map(drop);
        let result = stacks.into_iter().try_for_each(start);
        *is_done.lock().unwrap_or_else(PoisonError::into_inner) = true;
        done.notify_all();
        result
    })
}

/// The message if `/proc/self/limits` and `/proc/self/status` leave too little. `stacks` is the size
/// of those of all threads.
fn lacks_memory(limits: &str, status: &str, stacks: u64) -> Option<String> {
    let first_number = |text: &str, name: &str| {
        let line = text.lines().find_map(|line| line.strip_prefix(name))?;
        line.split_ascii_whitespace().next()?.parse::<u64>().ok()
    };
    let lacks = |limit: &str, used: &str, more: u64, what: &str, option: &str| {
        // The first number is the limit in effect. It is `unlimited` if there is none.
        let limit = first_number(limits, limit)?;
        let used = first_number(status, used)? << 10;
        let needed = used + stacks + more;
        (limit < needed).then(|| {
            format!(
                "Error: the type check needs {:.1} GiB of {what}, and this process can only have \
                 {:.1} GiB. It does not use that much memory, but the system counts it. Raise the \
                 limit (`ulimit {option}`){}.",
                needed as f64 / f64::from(1 << 30),
                limit as f64 / f64::from(1 << 30),
                if stacks > LEAST_STACKS && limit >= needed - stacks + LEAST_STACKS {
                    ", or use fewer threads, with `--checkers 1` and `RAYON_NUM_THREADS=1` in the \
                     environment"
                } else {
                    ""
                },
            )
        })
    };
    let [space, data] = ALLOCATED;
    let space = RESERVED + space;
    lacks("Max address space", "VmSize:", space, "address space", "-v")
        .or_else(|| lacks("Max data size", "VmData:", data, "data", "-d"))
}

#[cfg(test)]
mod tests {
    use super::{lacks_memory, start_all};

    #[test]
    fn knows_the_limits_of_the_memory() {
        let status =
            "Name:\tnode\nVmPeak:\t 2097152 kB\nVmSize:\t 1048576 kB\nVmData:\t 524288 kB\n";
        let lacks = |data: &str, space: &str| {
            let limits = format!(
                "Limit                     Soft Limit           Hard Limit           Units     \n\
                 Max data size             {data:<20} unlimited            bytes     \n\
                 Max address space         {space:<20} unlimited            bytes     \n"
            );
            let message = lacks_memory(&limits, status, 4 << 30);
            message.map(|message| message.split(". ").next().unwrap_or_default().to_owned())
        };
        let gib = |count: u64| (count << 30).to_string();
        assert_eq!(lacks("unlimited", "unlimited"), None);
        assert_eq!(lacks(&gib(6), &gib(40)), None);
        assert_eq!(
            lacks("unlimited", &gib(20)).as_deref(),
            Some(
                "Error: the type check needs 40.0 GiB of address space, and this process can only \
                 have 20.0 GiB"
            )
        );
        assert_eq!(
            lacks(&gib(3), &gib(50)).as_deref(),
            Some(
                "Error: the type check needs 5.5 GiB of data, and this process can only have 3.0 \
                 GiB"
            )
        );
        assert_eq!(lacks_memory("", status, 1), None);
        assert_eq!(lacks_memory("Max address space 1 1 bytes", "", 1), None);
    }

    #[test]
    fn starts_threads_and_ends_them() {
        assert!(start_all([1 << 20; 3].into_iter()).is_ok());
        assert!(start_all([1 << 20, usize::MAX / 2].into_iter()).is_err());
    }
}
