//! Time and memory of this process, from the kernel.

use std::io;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Instant;

use serde::Serialize;

use crate::Meter;
use crate::parts::Spent;

#[derive(Debug, thiserror::Error)]
pub enum TimeError {
    #[error("{what}: {source}")]
    System {
        what: &'static str,
        source: io::Error,
    },
    #[error("no `{0}` in /proc/self/status")]
    Status(&'static str),
}

#[derive(Debug, Clone, Serialize)]
pub struct Times {
    pub wall_ns: u64,
    /// Of all threads together.
    pub cpu_ns: u64,
    /// The most memory that the process held during the action, what it held before included.
    pub peak_bytes: u64,
    /// The memory it holds afterwards, once the allocator has given back what is free.
    pub resting_bytes: u64,
}

pub struct Clock {
    start: Spent,
}

impl Meter for Clock {
    type Reading = Times;
    type Error = TimeError;
    /// A lookup takes a millisecond, so one alone says little.
    const REPEATS: usize = 21;

    fn start(_: &Path) -> Result<Self, TimeError> {
        // 5 sets the peak back to what the process holds now.
        std::fs::write("/proc/self/clear_refs", "5").map_err(system("/proc/self/clear_refs"))?;
        Ok(Self { start: spent() })
    }

    fn stop(self) -> Result<Times, TimeError> {
        let spent = spent() - self.start;
        let peak_bytes = held("VmHWM:")?;
        unsafe { libc::malloc_trim(0) };
        Ok(Times {
            wall_ns: spent.wall_ns,
            cpu_ns: spent.cpu_ns,
            peak_bytes,
            resting_bytes: held("VmRSS:")?,
        })
    }

    fn spent() -> Spent {
        spent()
    }

    fn middle(mut readings: Vec<Times>) -> Times {
        readings.sort_by_key(|times| times.cpu_ns);
        readings.swap_remove(readings.len() / 2)
    }
}

/// Since the start of the process.
fn spent() -> Spent {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    let wall_ns = START.elapsed().as_nanos() as u64;
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is valid for writing. The call fails only for a clock that does not exist.
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut time) };
    Spent {
        wall_ns,
        cpu_ns: time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64,
        ..Spent::default()
    }
}

/// A line of /proc/self/status that gives an amount of memory, in bytes.
fn held(name: &'static str) -> Result<u64, TimeError> {
    let path = "/proc/self/status";
    let status = std::fs::read_to_string(path).map_err(system(path))?;
    let line = status.lines().find_map(|line| line.strip_prefix(name));
    let kilobytes = line.and_then(|line| line.trim().strip_suffix(" kB")?.parse::<u64>().ok());
    Ok(kilobytes.ok_or(TimeError::Status(name))? * 1024)
}

fn system(what: &'static str) -> impl Fn(io::Error) -> TimeError {
    move |source| TimeError::System { what, source }
}
