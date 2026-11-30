use std::collections::HashMap;
use std::sync::Mutex;

use crate::error::Error;
use crate::ffi::{Curl, curl_easy_cleanup, curl_easy_init, curl_easy_reset, global_init};

const MAX_IDLE_HANDLES: usize = 64;

#[derive(Debug)]
struct IdleHandle(*mut Curl);

// An easy handle is used by only one transfer thread at a time. Returning it to
// the mutex-protected pool transfers ownership to the next borrower.
unsafe impl Send for IdleHandle {}

/// Retains easy handles so sequential requests can reuse their TLS and HTTP
/// connections. Handles are grouped by transport identity (preset or explicit
/// fingerprint): a connection established under one profile must not be reused
/// by another. The pool itself belongs to one client, which also keeps proxies
/// separate.
#[derive(Debug, Default)]
pub(crate) struct CurlHandlePool {
    idle: Mutex<HashMap<String, Vec<IdleHandle>>>,
}

impl CurlHandlePool {
    pub(crate) fn acquire(&self, target: &str) -> Result<*mut Curl, Error> {
        global_init();
        let mut idle = self.idle.lock().expect("curl handle pool poisoned");
        let reused = idle.get_mut(target).and_then(Vec::pop);
        let was_reused = reused.is_some();
        let handle = reused
            .map(|handle| handle.0)
            .unwrap_or_else(|| unsafe { curl_easy_init() });
        let idle_remaining = idle.get(target).map_or(0, Vec::len);
        drop(idle);
        if handle.is_null() {
            return Err(Error::Initialization(
                "failed to initialize libcurl".to_string(),
            ));
        }
        unsafe {
            curl_easy_reset(handle);
        }
        if trace_enabled() {
            eprintln!(
                "brimp-net pool={:p} target={target} acquire handle={handle:p} reused={} idle_remaining={idle_remaining}",
                self, was_reused
            );
        }
        Ok(handle)
    }

    pub(crate) fn release(&self, handle: *mut Curl, target: &str) {
        let mut idle = self.idle.lock().expect("curl handle pool poisoned");
        // Clear pointers into the completed transfer before retaining a handle.
        unsafe {
            curl_easy_reset(handle);
        }
        let total = idle.values().map(Vec::len).sum::<usize>();
        if total >= MAX_IDLE_HANDLES {
            unsafe {
                curl_easy_cleanup(handle);
            }
            return;
        }
        let handles = idle.entry(target.to_owned()).or_default();
        handles.push(IdleHandle(handle));
        let retained = handles.len();
        if trace_enabled() {
            eprintln!(
                "brimp-net pool={:p} target={target} release handle={handle:p} idle={retained}",
                self
            );
        }
    }
}

pub(crate) fn trace_enabled() -> bool {
    std::env::var_os("BRIMP_NET_TRACE").is_some()
}

impl Drop for CurlHandlePool {
    fn drop(&mut self) {
        let handles = self.idle.get_mut().expect("curl handle pool poisoned");
        for handle in handles.values_mut().flat_map(|handles| handles.drain(..)) {
            unsafe {
                curl_easy_cleanup(handle.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CurlHandlePool;

    #[test]
    fn reuses_released_easy_handle_for_the_same_target() {
        let pool = CurlHandlePool::default();
        let first = pool.acquire("chrome150").unwrap();
        pool.release(first, "chrome150");

        let second = pool.acquire("chrome150").unwrap();

        assert_eq!(second, first);
        pool.release(second, "chrome150");
    }

    #[test]
    fn keeps_targets_in_separate_idle_pools() {
        let pool = CurlHandlePool::default();
        let chrome = pool.acquire("chrome150").unwrap();
        pool.release(chrome, "chrome150");

        let safari = pool.acquire("safari270").unwrap();

        assert_ne!(safari, chrome);
        pool.release(safari, "safari270");
    }
}
