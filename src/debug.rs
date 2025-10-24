// debug.rs
use std::sync::atomic::{AtomicBool, Ordering};

pub static DEBUG_LOGS: AtomicBool = AtomicBool::new(false);

pub fn set_debug_logs(on: bool) {
    DEBUG_LOGS.store(on, Ordering::Relaxed);
}

#[macro_export]
macro_rules! dbglog {
    ($($arg:tt)*) => {
        if $crate::DEBUG_LOGS.load(std::sync::atomic::Ordering::Relaxed) {
            eprintln!("--DEBUG: {} --", format!($($arg)*));
        }
    };
}
