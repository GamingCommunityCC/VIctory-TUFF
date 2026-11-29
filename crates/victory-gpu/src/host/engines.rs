//! The host's compute queue beside its direct queue (`VICTORY_ASYNC_QUEUE=1`,
//! [`super::two_queues::real`]): the title's compute queues' submissions run
//! there, beside its drawing, as they do on the console.
//!
//! Every submission is still numbered by the one count behind the submission
//! lock (`Host::submitted`), and each queue signals its own fence with those
//! numbers: the direct queue the host's fence, the compute queue
//! [`Compute::fence`]. Each fence only grows (a queue's numbers are a rising
//! part of the count), but the two queues finish in any order. What the rest
//! of the host asks is "has the card run everything up to this number"
//! (flights land in order, `landable`): [`completed`] answers it from the
//! numbers each queue was given and has not been seen to finish, and
//! [`wait_until`] waits for it.
//!
//! Every signal of either fence goes through [`signaled`]; one that did not
//! would be taken as run before it is.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Fence};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};

/// The direct queue's place in [`PENDING`].
pub(crate) const DIRECT: usize = 0;
/// The compute queue's.
pub(crate) const COMPUTE: usize = 1;

/// The compute queue and its fence.
pub(crate) struct Compute {
    pub(crate) queue: ID3D12CommandQueue,
    pub(crate) fence: ID3D12Fence,
}

/// Per queue, the numbers signalled on its fence that it has not been seen
/// to reach, in order; and the highest number signalled on either.
static PENDING: Mutex<[VecDeque<u64>; 2]> = Mutex::new([VecDeque::new(), VecDeque::new()]);
static TOP: AtomicU64 = AtomicU64::new(0);
/// Per queue, the last number signalled on its fence.
static LAST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Number `value` was just signalled on queue `engine`'s fence.
pub(crate) fn signaled(engine: usize, value: u64) {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let queue = &mut pending[engine];
    debug_assert!(queue.back().is_none_or(|&v| v < value), "a fence's numbers rise");
    queue.push_back(value);
    TOP.fetch_max(value, Relaxed);
    LAST[engine].store(value, Relaxed);
}

/// The last number signalled on queue `engine`'s fence (0: none).
pub(crate) fn last(engine: usize) -> u64 {
    LAST[engine].load(Relaxed)
}

// The layer's own uploads between the two queues.
//
// The layer brings textures and title buffers up to date on the card when a
// submission needs them (prelude uploads, refreshes at their place in a
// list, the bytes sent to copies in the card's memory), not when the title
// wrote the memory; and shaders read textures and buffers through views they
// pick from the heap, which no plan sees. On the one queue every upload ran
// after all that was sent before it and before all that was sent after it.
// With two queues that is kept for uploads:
//
// - an upload waits for all the other queue was given, whose lists in the
//   air may be reading what it overwrites (`last`);
// - a submission waits for the other queue's last submission with uploads,
//   whose results it may read through such views (`last_uploads`).
//
// Submissions without uploads on both sides run beside each other: the
// title's own order between them is the title's (its fences are set when
// what they wait for has landed; the memory values a flight in the air
// writes are waited for by the plan, `two_queues::Plan`).

/// Per queue, the number signalled behind its last submission with uploads
/// of the layer's.
static UPLOADS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Queue `engine`'s submission signalled `value` had uploads of the layer's.
pub(crate) fn uploaded(engine: usize, value: u64) {
    UPLOADS[engine].fetch_max(value, Relaxed);
}

/// The number signalled behind queue `engine`'s last submission with uploads
/// of the layer's (0: none).
pub(crate) fn last_uploads(engine: usize) -> u64 {
    UPLOADS[engine].load(Relaxed)
}

/// Per queue, the highest number of the other queue's fence it waits behind.
static WAITED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Makes `queue` (queue `waiter`'s) wait for `fence` (the other queue's) to
/// reach `value`, unless it waits behind that already; whether it was made to.
///
/// # Safety
/// Under the submission lock: the queues' order is the calls' order.
pub(crate) unsafe fn wait(queue: &ID3D12CommandQueue, waiter: usize, fence: &ID3D12Fence, value: u64) -> windows::core::Result<bool> {
    if value == 0 || value <= WAITED[waiter].load(Relaxed) {
        return Ok(false);
    }
    // SAFETY: a queue and a fence of ours.
    unsafe { queue.Wait(fence, value)? };
    WAITED[waiter].store(value, Relaxed);
    Ok(true)
}

/// What [`completed`] decides from the fences' values `done` (direct,
/// compute): drops what they reached from `pending`, and gives the highest
/// number up to which every signalled number has been reached.
fn reached(pending: &mut [VecDeque<u64>; 2], done: [u64; 2], top: u64) -> u64 {
    for (queue, done) in pending.iter_mut().zip(done) {
        while queue.front().is_some_and(|&v| v <= done) {
            queue.pop_front();
        }
    }
    match (pending[DIRECT].front(), pending[COMPUTE].front()) {
        (None, None) => top,
        (a, b) => a.into_iter().chain(b).copied().min().unwrap_or(1).saturating_sub(1),
    }
}

/// The highest number up to which the card has run everything signalled.
pub(crate) fn completed(direct: &ID3D12Fence, compute: &ID3D12Fence) -> u64 {
    // SAFETY: plain queries.
    let done = unsafe { [direct.GetCompletedValue(), compute.GetCompletedValue()] };
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    reached(&mut pending, done, TOP.load(Relaxed))
}

/// Waits with `event` until [`completed`] has reached `target`.
pub(crate) fn wait_until(direct: &ID3D12Fence, compute: &ID3D12Fence, target: u64, event: HANDLE) {
    loop {
        if completed(direct, compute) >= target {
            return;
        }
        // The first number not reached, on whichever queue holds it.
        let next = {
            let pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            match (pending[DIRECT].front(), pending[COMPUTE].front()) {
                (Some(&d), Some(&c)) if c < d => Some((compute, c)),
                (Some(&d), _) => Some((direct, d)),
                (None, Some(&c)) => Some((compute, c)),
                (None, None) => None,
            }
        };
        let (fence, value) = next.unwrap_or((direct, target));
        // SAFETY: our fence and the caller's event.
        unsafe {
            if fence.SetEventOnCompletion(value, event).is_err() {
                std::thread::sleep(std::time::Duration::from_millis(1));
                continue;
            }
            WaitForSingleObject(event, INFINITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(direct: &[u64], compute: &[u64]) -> [VecDeque<u64>; 2] {
        [direct.iter().copied().collect(), compute.iter().copied().collect()]
    }

    /// Numbers given to both queues are run up to the first one either
    /// queue has not reached, whichever queue finished more.
    #[test]
    fn everything_up_to_the_first_number_not_reached() {
        // Direct 1, 2, 5; compute 3, 4.
        let mut p = pending(&[1, 2, 5], &[3, 4]);
        assert_eq!(reached(&mut p, [0, 0], 5), 0);
        // The compute queue ran ahead: nothing past the direct queue's 2.
        assert_eq!(reached(&mut p, [2, 4], 5), 4);
        let mut p = pending(&[1, 2, 5], &[3, 4]);
        assert_eq!(reached(&mut p, [5, 3], 5), 3);
        assert_eq!(reached(&mut p, [5, 4], 5), 5);
        // Nothing left: everything signalled.
        assert!(p.iter().all(VecDeque::is_empty));
        assert_eq!(reached(&mut p, [5, 4], 7), 7);
    }

    /// The direct queue ahead of a compute number it does not hold stops
    /// at that number.
    #[test]
    fn a_queue_that_is_behind_holds_the_count() {
        let mut p = pending(&[1, 3, 4], &[2]);
        assert_eq!(reached(&mut p, [4, 1], 4), 1);
        assert_eq!(reached(&mut p, [4, 2], 4), 4);
    }
}
