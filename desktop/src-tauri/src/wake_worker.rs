//! The Windows CPAL backend keeps an STA apartment until its thread exits.
//! Run each complete check/dispatch once on a fresh thread, including manual
//! checks from the shared blocking pool. No COM object crosses the boundary.
use std::thread;

pub(crate) fn run<T: Send>(job: impl FnOnce() -> T + Send) -> Result<T, ()> {
    thread::scope(|scope| {
        thread::Builder::new()
            .name("sotto-skydive".into())
            .spawn_scoped(scope, job)
            .map_err(|_| ())?
            .join()
            .map_err(|_| ())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
    };

    #[test]
    fn dispatch_and_recheck_can_use_mta_after_sta_capture() {
        thread::spawn(|| {
            // SAFETY: simulate CPAL's STA without accessing any audio hardware.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                .ok()
                .unwrap();
            let caller = thread::current().id();
            for _ in 0..2 {
                run(|| {
                    assert_ne!(caller, thread::current().id());
                    // SAFETY: on this fresh worker each successful call is balanced.
                    for _ in 0..3 {
                        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
                            .ok()
                            .unwrap();
                        unsafe { CoUninitialize() };
                    }
                })
                .unwrap();
            }
            // SAFETY: balances this thread's successful STA initialization.
            unsafe { CoUninitialize() };
        })
        .join()
        .unwrap();
    }

    #[test]
    fn failed_job_is_not_retried() {
        let mut calls = 0;
        let result = run(|| {
            calls += 1;
            panic!("mock activation failure");
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }
}
