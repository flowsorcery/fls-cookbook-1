//! Chapter 3's hand-written twin: a future, a waker and an executor, with no
//! Embassy and no hardware. An `async fn` compiles to a type like `Sleep`,
//! and an executor is a loop like `run`. Book 1's Appendix E reads this file.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

/// A future that answers on its second poll, as a driver that is still busy
/// does on the first.
pub struct Sleep {
    polls: u32,
}

impl Future for Sleep {
    type Output = u32;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<u32> {
        self.polls += 1;
        if self.polls < 2 {
            // Paused. A driver would keep this waker and call it from its
            // interrupt; here the future calls it itself.
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            Poll::Ready(self.polls)
        }
    }
}

/// The one thing this waker carries: a flag that says the task may run.
type Ready = Arc<AtomicBool>;

/// A waker whose four functions all act on one `Arc<AtomicBool>`.
pub fn waker(ready: Ready) -> Waker {
    unsafe fn flag(data: *const ()) -> &'static AtomicBool {
        &*(data as *const AtomicBool)
    }

    unsafe fn clone(data: *const ()) -> RawWaker {
        let ready = Arc::from_raw(data as *const AtomicBool);
        let copy = Arc::clone(&ready);
        std::mem::forget(ready);
        RawWaker::new(Arc::into_raw(copy).cast(), &VT)
    }

    unsafe fn wake(data: *const ()) {
        flag(data).store(true, Ordering::Relaxed);
    }

    /// The last waker lets its `Arc` go.
    unsafe fn release(data: *const ()) {
        drop(Arc::from_raw(data as *const AtomicBool));
    }

    static VT: RawWakerVTable = RawWakerVTable::new(clone, wake, wake, release);
    let data = Arc::into_raw(ready).cast();
    // SAFETY: `data` is the `Arc<AtomicBool>` made above, and the four
    // functions in `VT` are the only ones that take it back.
    unsafe { Waker::from_raw(RawWaker::new(data, &VT)) }
}

/// The executor: one task, polled until it is ready and "asleep" between its
/// wakes.
pub fn run<F: Future>(future: F) -> F::Output {
    let ready: Ready = Arc::new(AtomicBool::new(false));
    let waker = waker(Arc::clone(&ready));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        ready.store(false, Ordering::Relaxed);
        if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
            return value;
        }
        // Pending. A real executor parks the core here until an interrupt
        // calls the task's waker.
        while !ready.load(Ordering::Relaxed) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_future_is_polled_until_it_is_ready() {
        assert_eq!(run(Sleep { polls: 0 }), 2);
    }

    #[test]
    fn an_async_fn_is_a_future() {
        async fn sample() -> u32 {
            42
        }
        assert_eq!(run(sample()), 42);
    }

    #[test]
    fn the_waker_says_the_task_may_run() {
        let ready: Ready = Arc::new(AtomicBool::new(false));
        let waker = waker(Arc::clone(&ready));
        assert!(!ready.load(Ordering::Relaxed));
        waker.wake_by_ref();
        assert!(ready.load(Ordering::Relaxed));
        let clone = waker.clone();
        assert_eq!(Arc::strong_count(&ready), 3);
        drop(clone);
        drop(waker);
        assert_eq!(Arc::strong_count(&ready), 1);
    }
}
