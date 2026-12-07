use std::{mem::ManuallyDrop, ptr::NonNull, sync::Arc};

use ash::vk;
use gpu_allocator::vulkan::{AllocationCreateDesc, AllocationScheme};

use crate::gpu::{
    alloc::{
        AllocContext, BufferAllocDesc,
        guard::{Resource, ResourceKind},
    },
    command_list::ConstantBufferView,
};

pub struct MappedBuffer {
    pub(super) buffer: vk::Buffer,
    pub(super) addr: vk::DeviceAddress,
    pub(super) size: u64,
    pub(super) resource: ManuallyDrop<Resource>,
}

impl MappedBuffer {
    pub fn new(ctx: &Arc<AllocContext>, desc: &BufferAllocDesc<'_>) -> anyhow::Result<Self> {
        let device = &ctx.device;
        unsafe {
            let buffer = device.create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(desc.size)
                    .flags(desc.flags)
                    .usage(desc.usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS),
                None,
            )?;
            let requirements = device.get_buffer_memory_requirements(buffer);

            let allocation = match ctx.allocator.lock().allocate(&AllocationCreateDesc {
                name: desc.name,
                requirements,
                location: desc.location,
                linear: true,
                allocation_scheme: AllocationScheme::GpuAllocatorManaged,
            }) {
                Ok(allocation) => allocation,
                Err(e) => {
                    device.destroy_buffer(buffer, None);
                    return Err(e.into());
                }
            };

            let size = allocation.size();
            ctx.stats.record(desc.category, size);

            let mut buffer = Self {
                buffer,
                addr: 0,
                size: desc.size,
                resource: ManuallyDrop::new(Resource {
                    ctx: Arc::clone(ctx),
                    kind: ResourceKind::Buffer(buffer),
                    allocation: ManuallyDrop::new(allocation),
                    category: desc.category,
                    size,
                }),
            };

            device.bind_buffer_memory(
                buffer.buffer,
                buffer.resource.allocation.memory(),
                buffer.resource.allocation.offset(),
            )?;
            buffer.addr = device.get_buffer_device_address(
                &vk::BufferDeviceAddressInfo::default().buffer(buffer.buffer),
            );

            Ok(buffer)
        }
    }

    pub fn memory_properties(&self) -> vk::MemoryPropertyFlags {
        self.resource.memory_properties()
    }
    pub fn mapped_ptr(&self) -> NonNull<u8> {
        self.resource
            .allocation
            .mapped_ptr()
            .expect("Buffer is not host-visible")
            .cast()
    }

    pub fn mapped_slice(&self) -> &[u8] {
        self.resource
            .allocation
            .mapped_slice()
            .expect("Buffer is not host-visible")
    }

    pub const fn cbv(&self) -> ConstantBufferView {
        ConstantBufferView {
            addr: self.addr,
            size: self.size,
        }
    }

    pub const fn vk_buffer(&self) -> vk::Buffer {
        self.buffer
    }

    pub const fn device_address(&self) -> vk::DeviceAddress {
        self.addr
    }

    pub const fn size(&self) -> u64 {
        self.size
    }

    pub fn resource(&self) -> &Resource {
        &self.resource
    }
}

impl Drop for MappedBuffer {
    fn drop(&mut self) {
        let ctx = self.resource.ctx.clone();
        unsafe {
            ctx.bin_resource(ManuallyDrop::take(&mut self.resource));
        }
    }
}
