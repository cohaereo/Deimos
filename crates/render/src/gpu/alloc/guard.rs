use std::{ffi::CString, mem::ManuallyDrop, sync::Arc};

use ash::vk;

use crate::gpu::alloc::{AllocCategory, AllocContext};

pub enum ResourceKind {
    Image(vk::Image),
    Buffer(vk::Buffer),
}

pub struct Resource {
    pub(super) ctx: Arc<AllocContext>,
    pub(super) kind: ResourceKind,
    pub(super) allocation: ManuallyDrop<gpu_allocator::vulkan::Allocation>,
    pub(super) category: AllocCategory,
    pub(super) size: u64,
}

impl Resource {
    pub fn device(&self) -> &ash::Device {
        &self.ctx.device
    }

    pub fn memory_properties(&self) -> vk::MemoryPropertyFlags {
        self.allocation.memory_properties()
    }

    pub fn set_debug_name<A: AsRef<str>>(&self, name: A) {
        let name_cstr = CString::new(name.as_ref()).unwrap();
        let mut info = vk::DebugUtilsObjectNameInfoEXT::default().object_name(&name_cstr);

        match &self.kind {
            ResourceKind::Image(image) => info = info.object_handle(*image),
            ResourceKind::Buffer(buffer) => info = info.object_handle(*buffer),
        }

        #[cfg(debug_assertions)]
        unsafe {
            if let Err(e) = self.ctx.debug_loader.set_debug_utils_object_name(&info) {
                error!("Failed to set object name: {e}");
            }
        };
    }
}

impl Drop for Resource {
    fn drop(&mut self) {
        unsafe {
            self.ctx
                .allocator
                .lock()
                .free(ManuallyDrop::take(&mut self.allocation))
                .unwrap();
            match &self.kind {
                ResourceKind::Image(image) => self.ctx.device.destroy_image(*image, None),
                ResourceKind::Buffer(buffer) => self.ctx.device.destroy_buffer(*buffer, None),
            }
        }

        self.ctx.stats.unrecord(self.category, self.size);
    }
}
