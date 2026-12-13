Example usage :

```rust
use mmap_arena_pool::GlobalArenaPool;

static POOL: GlobalArenaPool<8> = GlobalArenaPool::uninit();

fn main() {
    unsafe { POOL.init(1024 * 1024) };

    {
        let lease = unsafe { POOL.acquire() };
        let mut v = Vec::with_capacity_in(64, &lease);
        v.extend_from_slice(&[10, 20, 30, 40]);
        println!("{:?}", v);
    }

    {
        let lease = unsafe { POOL.acquire() };
        let b = Box::new_in(999_u64, &lease);
        println!("{}", b);
    }
}
```

This library is designed for use in my optimizing Rust transpiler. If you still want to use this library, read this details :


1. Pool Initialization & Lifetime

• Initialize once before use: GlobalArenaPool::init(arena_virtual_size) must be called before any call to get() or acquire(), and must only be called once (calling it again leaks the previously mapped virtual memory).
• Valid non zero virtual size: arena_virtual_size must be greater than 0 and page aligned (or valid for libc::mmap on the target OS).
• No active leases on drop: If ArenaPool<N> is dropped manually, all ArenaLease<N> instances and any allocations referencing it must already be dropped.

2. Threading & Concurrency

• Single thread access only: All operations (init, get, acquire, allocate, alloc_unchecked, reset_unchecked, and dropping ArenaLease) must execute on the exact same thread. Concurrent access from multiple threads causes data races on offset, free_top, and free_stack.

3. Pool Capacity & Acquisition

• Do not exceed pool capacity (N): acquire() must only be called when at least one arena is available (available() > 0). Acquiring more than N concurrent leases causes an integer underflow on free_top and out-of-bounds reads on free_stack.

4. Arena Allocation & Memory Bounds

• Do not retain raw pointers past lease drop: Any raw pointer obtained from alloc_unchecked or Allocator::allocate becomes invalid once the owning ArenaLease is dropped or reset_unchecked() is called.


5. In-Place grow and shrink (Tip-Only Mutation)

• Only resize the most recent allocation: Allocator::grow and Allocator::shrink must only be called on the allocation currently at the very tip (end) of the arena. Calling grow or shrink on an earlier allocation overwrites subsequent allocations in the arena and corrupts offset.
• Strict alignment preservation: When calling grow or shrink with old_size > 0 and new_size > 0, new_layout.align() must be less than or equal to old_layout.align() (or ptr must already satisfy new_layout.align()), as the pointer address is reused in-place without re-aligning.
• Do not interleave allocations during growth: No other allocations may occur in the same arena while a collection (such as a Vec) is growing or shrinking in-place.

6. std::alloc::Allocator Trait Implementation

• Valid Layout alignment: Allocator::allocate assumes layout.align() is a non-zero power of two (guaranteed by std::alloc::Layout).
• No cross allocator deallocation: Although deallocate is a no op, callers must still pass pointers and layouts that originally belonged to that specific arena instance per Rust's Allocator trait contract.
 
