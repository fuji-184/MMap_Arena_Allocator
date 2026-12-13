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

