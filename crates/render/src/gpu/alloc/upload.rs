use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use ash::vk;
use gpu_allocator::MemoryLocation;

use crate::gpu::alloc::{AllocCategory, AllocContext, BufferAllocDesc, buffer::MappedBuffer};

/// Lock-free thread-safe ring buffer for uploading data to the GPU.
pub struct UploadHeap {
    memory: MappedBuffer,
    mapped_ptr: *mut u8,
    buffer: vk::Buffer,

    gpu_base: vk::DeviceAddress,
    head: AtomicUsize,
    capacity: usize,
    num_allocations: AtomicUsize,
}

impl UploadHeap {
    const BLOCK_ALIGNMENT: usize = 256;

    /// Extra padding applied as workaround to a `VK_ERROR_OUT_OF_DEVICE_MEMORY` issue with renderdoc
    const ALLOCATION_PADDING: u64 = 64 * 1024;

    pub fn new(ctx: &Arc<AllocContext>, capacity: u64) -> anyhow::Result<Self> {
        let memory = MappedBuffer::new(
            ctx,
            &BufferAllocDesc {
                name: "upload_heap",
                size: capacity + Self::ALLOCATION_PADDING,
                usage: vk::BufferUsageFlags::TRANSFER_SRC
                    | vk::BufferUsageFlags::TRANSFER_DST
                    | vk::BufferUsageFlags::UNIFORM_BUFFER
                    | vk::BufferUsageFlags::UNIFORM_TEXEL_BUFFER
                    | vk::BufferUsageFlags::VERTEX_BUFFER
                    | vk::BufferUsageFlags::INDEX_BUFFER,
                flags: vk::BufferCreateFlags::empty(),
                location: MemoryLocation::CpuToGpu,
                category: AllocCategory::FrameHeaps,
            },
        )?;
        let mapped_ptr = memory.mapped_ptr().as_ptr();

        unsafe {
            mapped_ptr.write_bytes(0xCC, Self::BLOCK_ALIGNMENT);
        }

        Ok(Self {
            mapped_ptr,
            buffer: memory.vk_buffer(),
            gpu_base: memory.device_address(),
            memory,
            // First block is reserved for null pointer
            head: AtomicUsize::new(Self::BLOCK_ALIGNMENT),
            capacity: capacity as usize,
            num_allocations: AtomicUsize::new(0),
        })
    }

    pub fn memory_properties(&self) -> vk::MemoryPropertyFlags {
        self.memory.memory_properties()
    }

    pub fn reset(&self) {
        self.head.store(Self::BLOCK_ALIGNMENT, Ordering::Relaxed);
        self.num_allocations.store(0, Ordering::Relaxed);
    }

    pub fn alloc_slice(&self, size: usize) -> Option<RingSlice> {
        let size_aligned = size.next_multiple_of(Self::BLOCK_ALIGNMENT);
        let start = self.head.fetch_add(size_aligned, Ordering::Relaxed);
        self.num_allocations.fetch_add(1, Ordering::Relaxed);

        debug_assert!(
            start.is_multiple_of(Self::BLOCK_ALIGNMENT),
            "Misaligned ring buffer"
        );
        if start + size_aligned > self.capacity {
            None
        } else {
            let slice = RingSlice {
                ptr: unsafe { self.mapped_ptr.add(start) },
                len: size,
                capacity: size_aligned,
                buffer: self.buffer,
                offset: start,
                gpu_va: self.gpu_base + start as u64,
            };

            unsafe {
                slice.ptr.write_bytes(0x00, slice.capacity());
            }

            Some(slice)
        }
    }

    pub fn alloc<T: Sized>(&self) -> Option<TypedRingAllocation<T>> {
        let slice = self.alloc_slice(std::mem::size_of::<T>())?;
        Some(TypedRingAllocation {
            ptr: slice.ptr.cast::<T>(),
            gpu_va: slice.gpu_va,
        })
    }

    pub fn upload_bytes(&self, data: &[u8]) -> Option<RingSlice> {
        let slice = self.alloc_slice(data.len())?;
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), slice.ptr, data.len());
        }
        Some(slice)
    }

    pub const fn null(&self) -> vk::DeviceAddress {
        self.gpu_base
    }

    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn used(&self) -> usize {
        self.head.load(Ordering::Relaxed)
    }

    pub fn num_allocations(&self) -> usize {
        self.num_allocations.load(Ordering::Relaxed)
    }
}

pub struct RingSlice {
    ptr: *mut u8,
    len: usize,
    capacity: usize,

    buffer: vk::Buffer,
    offset: usize,
    gpu_va: vk::DeviceAddress,
}

impl RingSlice {
    pub const fn ptr(&self) -> *mut u8 {
        self.ptr
    }

    /// Returns the total capacity of the ring slice.
    ///
    /// This is the allocated length aligned up to 256 bytes
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the length of the ring slice.
    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn buffer(&self) -> vk::Buffer {
        self.buffer
    }

    /// Returns the offset relative to the buffer
    pub const fn offset(&self) -> usize {
        self.offset
    }

    pub const fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    pub const fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    pub const fn virtual_address(&self) -> vk::DeviceAddress {
        self.gpu_va
    }
}

pub struct TypedRingAllocation<T: Sized> {
    ptr: *mut T,
    gpu_va: vk::DeviceAddress,
}

impl<T: Sized> TypedRingAllocation<T> {
    pub const fn ptr(&self) -> *mut T {
        self.ptr
    }

    pub const fn write(&self, data: &T) {
        unsafe {
            self.ptr().copy_from(data as *const T, 1);
        }
    }

    pub const fn virtual_address(&self) -> vk::DeviceAddress {
        self.gpu_va
    }
}
