// Throwaway: samples the stack each 10 ms of processor time.
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
const N: usize = 20000; const D: usize = 90;
static mut IPS: [[usize; D]; N] = [[0; D]; N];
static AT: AtomicUsize = AtomicUsize::new(0);
extern "C" fn tick(_: libc::c_int) {
    let at = AT.fetch_add(1, Relaxed);
    if at >= N { return; }
    let mut d = 0;
    unsafe { backtrace::trace_unsynchronized(|f| { IPS[at][d] = f.ip() as usize; d += 1; d < D }); }
}
pub fn start() { unsafe {
    libc::signal(libc::SIGPROF, tick as *const () as usize);
    let own = libc::timeval { tv_sec: 0, tv_usec: 10000 };
    libc::setitimer(libc::ITIMER_PROF, &libc::itimerval { it_interval: own, it_value: own }, std::ptr::null_mut());
} }
pub fn stop() { unsafe {
    let own = libc::timeval { tv_sec: 0, tv_usec: 0 };
    libc::setitimer(libc::ITIMER_PROF, &libc::itimerval { it_interval: own, it_value: own }, std::ptr::null_mut());
    let mut names: std::collections::HashMap<usize, Vec<String>> = Default::default();
    let mut incl: std::collections::HashMap<String, usize> = Default::default();
    let mut own_t: std::collections::HashMap<String, usize> = Default::default();
    let n = AT.load(Relaxed).min(N);
    for at in 0..n {
        let mut seen = std::collections::HashSet::new(); let mut first = true;
        for ip in (0..D).map(|d| IPS[at][d]).take_while(|ip| *ip != 0) {
            let all = names.entry(ip).or_insert_with(|| { let mut v = vec![]; backtrace::resolve(ip as *mut _, |s| { if let Some(n) = s.name() { v.push(format!("{n:#}")); } }); v });
            for name in all.iter() {
                if first && !name.contains("prof::") && !name.contains("backtrace") && !name.contains("restore_rt") && !name.contains("libunwind") && !name.contains("_Unwind") { *own_t.entry(name.clone()).or_default() += 1; first = false; }
                if seen.insert(name.clone()) { *incl.entry(name.clone()).or_default() += 1; }
            }
        }
    }
    eprintln!("SAMPLES {n}");
    for (what, map) in [("INCL", incl), ("SELF", own_t)] { let mut v: Vec<_> = map.into_iter().collect(); v.sort_by_key(|x| std::cmp::Reverse(x.1)); for (name, c) in v.into_iter().take(130) { eprintln!("{what} {:5.1}% {c:6} {}", c as f64 * 100.0 / n as f64, name.chars().take(170).collect::<String>()); } }
} }
