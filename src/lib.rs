use std::alloc::{AllocError, Allocator, Layout};
use std::cell::UnsafeCell;
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::ptr::{self, NonNull};

const HUGE_PAGE_SIZE: usize = 2 * 1024 * 1024; // 2 MB

pub struct MmapArena {
    start: *mut u8,
    size: usize,
    offset: UnsafeCell<usize>,
    _not_send_sync: PhantomData<*const ()>,
}

impl MmapArena {
    pub fn new(virtual_size: usize) -> Self {
        let aligned_size = (virtual_size + HUGE_PAGE_SIZE - 1) & !(HUGE_PAGE_SIZE - 1);

        let ptr = unsafe {
            libc::mmap(
                ptr::null_mut(),
                aligned_size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            panic!("mmap failed");
        }

        unsafe {
            libc::madvise(ptr, aligned_size, libc::MADV_HUGEPAGE);
        }

        Self {
            start: ptr as *mut u8,
            size: aligned_size,
            offset: UnsafeCell::new(0),
            _not_send_sync: PhantomData,
        }
    }

    #[inline(always)]
    pub unsafe fn alloc_unchecked(&self, len: usize) -> *mut u8 {
        let offset_ptr = self.offset.get();
        let current_offset = unsafe { *offset_ptr };
        let current = unsafe { self.start.add(current_offset) };
        unsafe { *offset_ptr = current_offset + len };
        current
    }

    #[inline(always)]
    pub unsafe fn reset_unchecked(&self) {
        unsafe { *self.offset.get() = 0 };
    }
}

unsafe impl Allocator for MmapArena {
    #[inline(always)]
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        let len = layout.size();
        let align = layout.align();

        if len == 0 {
            let ptr = unsafe { NonNull::new_unchecked(align as *mut u8) };
            return Ok(NonNull::slice_from_raw_parts(ptr, 0));
        }

        let offset_ptr = self.offset.get();
        let current_offset = unsafe { *offset_ptr };
        let current_addr = (self.start as usize) + current_offset;
        let aligned_addr = (current_addr + align - 1) & !(align - 1);
        let new_offset = (aligned_addr - (self.start as usize)) + len;

        if new_offset > self.size {
            return Err(AllocError);
        }

        unsafe { *offset_ptr = new_offset };
        let ptr = unsafe { NonNull::new_unchecked(aligned_addr as *mut u8) };
        Ok(NonNull::slice_from_raw_parts(ptr, len))
    }

    #[inline(always)]
    unsafe fn deallocate(&self, _ptr: NonNull<u8>, _layout: Layout) {}

    #[inline(always)]
    unsafe fn grow(
        &self,
        ptr: NonNull<u8>,
        old_layout: Layout,
        new_layout: Layout,
    ) -> Result<NonNull<[u8]>, AllocError> {
        let old_size = old_layout.size();
        let new_size = new_layout.size();

        if old_size == 0 {
            return self.allocate(new_layout);
        }

        let new_offset = (ptr.as_ptr() as usize - self.start as usize) + new_size;
        if new_offset > self.size {
            return Err(AllocError);
        }

        unsafe { *self.offset.get() = new_offset };
        Ok(NonNull::slice_from_raw_parts(ptr, new_size))
    }

    #[inline(always)]
    unsafe fn shrink(
        &self,
        ptr: NonNull<u8>,
        _old_layout: Layout,
        new_layout: Layout,
    ) -> Result<NonNull<[u8]>, AllocError> {
        let new_size = new_layout.size();
        let new_align = new_layout.align();

        if new_size == 0 {
            let align_ptr = unsafe { NonNull::new_unchecked(new_align as *mut u8) };
            return Ok(NonNull::slice_from_raw_parts(align_ptr, 0));
        }

        let new_offset = (ptr.as_ptr() as usize - self.start as usize) + new_size;
        unsafe { *self.offset.get() = new_offset };
        Ok(NonNull::slice_from_raw_parts(ptr, new_size))
    }
}

impl Drop for MmapArena {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.start as *mut libc::c_void, self.size);
        }
    }
}

pub struct ArenaPool<const N: usize> {
    arenas: [MaybeUninit<MmapArena>; N],
    free_stack: UnsafeCell<[MaybeUninit<usize>; N]>,
    free_top: UnsafeCell<usize>,
    _not_send_sync: PhantomData<*const ()>,
}

impl<const N: usize> ArenaPool<N> {
    pub fn new(arena_virtual_size: usize) -> Self {
        let mut arenas: [MaybeUninit<MmapArena>; N] = unsafe { MaybeUninit::uninit().assume_init() };
        let mut free_stack: [MaybeUninit<usize>; N] = unsafe { MaybeUninit::uninit().assume_init() };

        for i in 0..N {
            arenas[i].write(MmapArena::new(arena_virtual_size));
            free_stack[i].write(i);
        }

        Self {
            arenas,
            free_stack: UnsafeCell::new(free_stack),
            free_top: UnsafeCell::new(N),
            _not_send_sync: PhantomData,
        }
    }

    #[inline(always)]
    pub unsafe fn acquire(&'static self) -> ArenaLease<N> {
        let top_ptr = self.free_top.get();
        let new_top = unsafe { *top_ptr } - 1;
        unsafe { *top_ptr = new_top };

        let stack_ptr = self.free_stack.get() as *const usize;
        let index = unsafe { *stack_ptr.add(new_top) };

        let arena_base = self.arenas.as_ptr() as *const MmapArena;
        let arena = unsafe { &*arena_base.add(index) };

        ArenaLease {
            pool: self,
            arena,
            _not_send_sync: PhantomData,
        }
    }

    #[inline(always)]
    unsafe fn release(&self, arena: &MmapArena) {
        unsafe {
            arena.reset_unchecked();
            let arena_base = self.arenas.as_ptr() as *const MmapArena;
            let index = (arena as *const MmapArena).offset_from(arena_base) as usize;

            let top_ptr = self.free_top.get();
            let top = *top_ptr;
            let stack_ptr = self.free_stack.get() as *mut usize;
            *stack_ptr.add(top) = index;
            *top_ptr = top + 1;
        }
    }
}

impl<const N: usize> Drop for ArenaPool<N> {
    fn drop(&mut self) {
        for i in 0..N {
            unsafe {
                self.arenas[i].assume_init_drop();
            }
        }
    }
}

pub struct GlobalArenaPool<const N: usize>(UnsafeCell<MaybeUninit<ArenaPool<N>>>);

unsafe impl<const N: usize> Sync for GlobalArenaPool<N> {}

impl<const N: usize> GlobalArenaPool<N> {
    pub const fn uninit() -> Self {
        Self(UnsafeCell::new(MaybeUninit::uninit()))
    }

    #[inline(always)]
    pub unsafe fn init(&self, arena_virtual_size: usize) {
        unsafe {
            (*self.0.get()).write(ArenaPool::new(arena_virtual_size));
        }
    }

    #[inline(always)]
    pub unsafe fn get(&'static self) -> &'static ArenaPool<N> {
        unsafe { (*self.0.get()).assume_init_ref() }
    }

    #[inline(always)]
    pub unsafe fn acquire(&'static self) -> ArenaLease<N> {
        unsafe { self.get().acquire() }
    }
}

pub struct ArenaLease<const N: usize> {
    pool: &'static ArenaPool<N>,
    arena: &'static MmapArena,
    _not_send_sync: PhantomData<*const ()>,
}

impl<const N: usize> ArenaLease<N> {
    #[inline(always)]
    pub fn arena(&self) -> &'static MmapArena {
        self.arena
    }
}

unsafe impl<const N: usize> Allocator for ArenaLease<N> {
    #[inline(always)]
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        self.arena.allocate(layout)
    }

    #[inline(always)]
    unsafe fn deallocate(&self, ptr: NonNull<u8>, layout: Layout) {
        unsafe { self.arena.deallocate(ptr, layout) }
    }

    #[inline(always)]
    unsafe fn grow(
        &self,
        ptr: NonNull<u8>,
        old_layout: Layout,
        new_layout: Layout,
    ) -> Result<NonNull<[u8]>, AllocError> {
        unsafe { self.arena.grow(ptr, old_layout, new_layout) }
    }

    #[inline(always)]
    unsafe fn shrink(
        &self,
        ptr: NonNull<u8>,
        old_layout: Layout,
        new_layout: Layout,
    ) -> Result<NonNull<[u8]>, AllocError> {
        unsafe { self.arena.shrink(ptr, old_layout, new_layout) }
    }
}

impl<const N: usize> Drop for ArenaLease<N> {
    #[inline(always)]
    fn drop(&mut self) {
        unsafe {
            self.pool.release(self.arena);
        }
    }
}

