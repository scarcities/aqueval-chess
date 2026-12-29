//! Large memory pages for the big tables (hash, net, correction and continuation history, eval cache): the search
//! jumps around in them all the time, and with 4 KB pages many of these reads miss the CPU's address cache as well.

use std::alloc::{GlobalAlloc, Layout, System};

const PAGE: usize = 1 << 21;
/// Allocations from this size on start at a 2 MB boundary and fill whole pages.
const BIG: usize = 1 << 19;

/// The system's allocator, except that Linux is asked for 2 MB pages for big blocks (many distributions
/// only give them on request). A refusal changes nothing.
pub struct Pages;

fn whole_pages(layout: Layout) -> Option<Layout> {
    if cfg!(not(target_os = "linux")) || layout.size() < BIG {
        return None;
    }
    Layout::from_size_align(layout.size().next_multiple_of(PAGE), layout.align().max(PAGE)).ok()
}

// SAFETY: every block comes from `System` and goes back to it with the layout it was made with: `whole_pages`
// depends on the size and alignment only, and both are the same in `alloc` and `dealloc`.
unsafe impl GlobalAlloc for Pages {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(big) = whole_pages(layout) else { return System.alloc(layout) };
        let p = System.alloc(big);
        #[cfg(target_os = "linux")]
        if !p.is_null() {
            extern "C" {
                fn madvise(addr: *mut u8, len: usize, advice: i32) -> i32;
            }
            const MADV_HUGEPAGE: i32 = 14;
            madvise(p, big.size(), MADV_HUGEPAGE);
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if whole_pages(layout).is_none() {
            return System.alloc_zeroed(layout);
        }
        let p = self.alloc(layout);
        if !p.is_null() {
            p.write_bytes(0, layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        System.dealloc(p, whole_pages(layout).unwrap_or(layout));
    }

    // `realloc` keeps its default: a new block, a copy, and the old one freed.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_zeroed_writable_and_big_ones_start_on_page_boundaries() {
        // Around the threshold and around whole pages, twice: a used block comes back clean.
        for size in [100, BIG - 1, BIG, PAGE - 1, PAGE, PAGE + 1].repeat(2) {
            let layout = Layout::from_size_align(size, 64).unwrap();
            // SAFETY: the size is not zero, all accesses stay inside the block, and it is freed with its own layout.
            unsafe {
                let p = Pages.alloc_zeroed(layout);
                assert!(!p.is_null());
                let block = std::slice::from_raw_parts_mut(p, size);
                assert!(block.iter().all(|&b| b == 0), "{size}");
                assert_eq!(p as usize % if cfg!(target_os = "linux") && size >= BIG { PAGE } else { 64 }, 0, "{size}");
                block.fill(7);
                Pages.dealloc(p, layout);
            }
        }
    }
}
