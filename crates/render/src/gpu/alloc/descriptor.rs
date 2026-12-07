use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use ash::vk;
use gpu_allocator::MemoryLocation;

use crate::gpu::alloc::{AllocCategory, AllocContext, BufferAllocDesc, buffer::MappedBuffer};

pub struct DescriptorHeap {
    memory: MappedBuffer,
    mapped_ptr: *mut u8,
    buffer: vk::Buffer,

    gpu_base: vk::DeviceAddress,
    head: AtomicUsize,
    capacity: usize,
    alignment: usize,
    num_allocations: AtomicUsize,
}

impl DescriptorHeap {
    /// Extra padding applied as workaround to a `VK_ERROR_OUT_OF_DEVICE_MEMORY` issue with renderdoc
    const ALLOCATION_PADDING: u64 = 64 * 1024;

    pub fn new(ctx: &Arc<AllocContext>, capacity: u64, alignment: usize) -> anyhow::Result<Self> {
        let memory = MappedBuffer::new(
            ctx,
            &BufferAllocDesc {
                name: "descriptor_heap",
                size: capacity + Self::ALLOCATION_PADDING,
                usage: vk::BufferUsageFlags::RESOURCE_DESCRIPTOR_BUFFER_EXT
                    | vk::BufferUsageFlags::SAMPLER_DESCRIPTOR_BUFFER_EXT,
                flags: vk::BufferCreateFlags::empty(),
                location: MemoryLocation::CpuToGpu,
                category: AllocCategory::FrameHeaps,
            },
        )?;
        let mapped_ptr = memory.mapped_ptr().as_ptr();

        unsafe {
            mapped_ptr.write_bytes(0x00, alignment);
        }

        Ok(Self {
            mapped_ptr,
            buffer: memory.vk_buffer(),
            gpu_base: memory.device_address(),
            memory,
            head: AtomicUsize::new(alignment),
            capacity: capacity as usize,
            alignment,
            num_allocations: AtomicUsize::new(0),
        })
    }

    pub fn memory_properties(&self) -> vk::MemoryPropertyFlags {
        self.memory.memory_properties()
    }

    pub fn reset(&self) {
        self.head.store(self.alignment, Ordering::Relaxed);
        self.num_allocations.store(0, Ordering::Relaxed);
    }

    pub fn alloc(&self, size: u64) -> anyhow::Result<usize> {
        let size = (size as usize).next_multiple_of(self.alignment);
        let start = self.head.fetch_add(size, Ordering::Relaxed);
        self.num_allocations.fetch_add(1, Ordering::Relaxed);

        if start + size > self.capacity {
            Err(anyhow::anyhow!("Descriptor ring out of memory"))
        } else {
            Ok(start)
        }
    }

    pub const fn ptr_at(&self, offset: usize) -> *mut u8 {
        unsafe { self.mapped_ptr.add(offset) }
    }

    pub const fn buffer(&self) -> vk::Buffer {
        self.buffer
    }

    pub const fn device_address(&self) -> vk::DeviceAddress {
        self.gpu_base
    }

    pub fn binding_info(&self) -> vk::DescriptorBufferBindingInfoEXT<'static> {
        vk::DescriptorBufferBindingInfoEXT::default()
            .address(self.gpu_base)
            .usage(
                vk::BufferUsageFlags::RESOURCE_DESCRIPTOR_BUFFER_EXT
                    | vk::BufferUsageFlags::SAMPLER_DESCRIPTOR_BUFFER_EXT,
            )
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
