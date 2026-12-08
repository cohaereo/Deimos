pub mod buffer;
pub mod descriptor;
mod guard;
pub mod image;
pub mod staging;
pub mod upload;

use std::{
    any::Any,
    ffi::CString,
    mem::ManuallyDrop,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

#[cfg(debug_assertions)]
use ash::ext::debug_utils;
use ash::vk;
use gpu_allocator::{
    MemoryLocation,
    vulkan::{AllocationCreateDesc, Allocator},
};
use parking_lot::Mutex;

use crate::gpu::{
    Gpu,
    alloc::{
        buffer::MappedBuffer,
        guard::{Resource, ResourceKind},
        image::Image,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocCategory {
    VertexBuffer,
    IndexBuffer,
    Texture,
    RenderTarget,
    Shadowmap,
    FrameHeaps,
    Miscellaneous,
}

impl AllocCategory {
    pub const COUNT: usize = 7;

    pub const ALL: [Self; Self::COUNT] = [
        Self::VertexBuffer,
        Self::IndexBuffer,
        Self::Texture,
        Self::RenderTarget,
        Self::Shadowmap,
        Self::FrameHeaps,
        Self::Miscellaneous,
    ];

    pub const fn name(&self) -> &'static str {
        match self {
            Self::VertexBuffer => "Vertex buffers",
            Self::IndexBuffer => "Index buffers",
            Self::Texture => "Textures",
            Self::RenderTarget => "Render targets",
            Self::Shadowmap => "Shadowmaps",
            Self::FrameHeaps => "Frame heaps",
            Self::Miscellaneous => "Miscellaneous",
        }
    }
}

#[derive(Default)]
struct AllocCounter {
    count: AtomicUsize,
    bytes: AtomicU64,
}

#[derive(Default)]
pub struct AllocStats {
    counters: [AllocCounter; AllocCategory::COUNT],
}

impl AllocStats {
    fn record(&self, category: AllocCategory, bytes: u64) {
        let counter = &self.counters[category as usize];
        counter.count.fetch_add(1, Ordering::Relaxed);
        counter.bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    fn unrecord(&self, category: AllocCategory, bytes: u64) {
        let counter = &self.counters[category as usize];
        counter.count.fetch_sub(1, Ordering::Relaxed);
        counter.bytes.fetch_sub(bytes, Ordering::Relaxed);
    }

    fn category(&self, category: AllocCategory) -> AllocCategoryStats {
        let counter = &self.counters[category as usize];
        AllocCategoryStats {
            category,
            count: counter.count.load(Ordering::Relaxed),
            bytes: counter.bytes.load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AllocCategoryStats {
    pub category: AllocCategory,
    pub count: usize,
    pub bytes: u64,
}

pub struct BufferAllocDesc<'a> {
    pub name: &'a str,
    pub size: u64,
    pub usage: vk::BufferUsageFlags,
    pub flags: vk::BufferCreateFlags,
    pub location: MemoryLocation,
    pub category: AllocCategory,
}

pub struct ImageAllocDesc<'a> {
    pub name: &'a str,
    pub image_type: vk::ImageType,
    pub format: vk::Format,
    pub extent: vk::Extent3D,
    pub mip_levels: u32,
    pub array_layers: u32,
    pub samples: vk::SampleCountFlags,
    pub tiling: vk::ImageTiling,
    pub usage: vk::ImageUsageFlags,
    pub sharing_mode: vk::SharingMode,
    pub initial_layout: vk::ImageLayout,
    pub location: MemoryLocation,
    pub category: AllocCategory,
}

pub struct AllocContext {
    pub device: ash::Device,
    pub(crate) allocator: Mutex<Allocator>,
    pub stats: AllocStats,
    bin: Mutex<Vec<(Box<dyn Any + Send>, u8)>>,
    #[cfg(debug_assertions)]
    pub debug_loader: debug_utils::Device,
}

impl AllocContext {
    const BIN_LIFETIME: u8 = 4;

    pub fn new(
        device: ash::Device,
        allocator: Allocator,
        #[cfg(debug_assertions)] debug_loader: debug_utils::Device,
    ) -> Self {
        Self {
            device,
            allocator: Mutex::new(allocator),
            stats: AllocStats::default(),
            bin: Mutex::new(Vec::new()),
            #[cfg(debug_assertions)]
            debug_loader,
        }
    }

    pub fn bin_resource<T: 'static + Send>(&self, resource: T) {
        self.bin
            .try_lock_for(Duration::from_secs(5))
            .expect("Failed to acquire bin lock")
            .push((Box::new(resource), Self::BIN_LIFETIME));
    }

    pub(crate) fn collect_garbage(&self) {
        let _expired = self
            .bin
            .lock()
            .extract_if(.., |(_res, lifetime)| {
                if *lifetime == 0 {
                    true
                } else {
                    *lifetime -= 1;
                    false
                }
            })
            .collect::<Vec<_>>();
    }
}

impl Gpu {
    pub fn alloc_buffer(&self, desc: &BufferAllocDesc<'_>) -> anyhow::Result<MappedBuffer> {
        MappedBuffer::new(&self.alloc, desc)
    }

    pub fn alloc_upload_buffer(&self, size: u64) -> anyhow::Result<MappedBuffer> {
        self.alloc_buffer(&BufferAllocDesc {
            name: "generic_upload_buffer",
            size,
            usage: vk::BufferUsageFlags::TRANSFER_SRC,
            flags: vk::BufferCreateFlags::empty(),
            location: MemoryLocation::CpuToGpu,
            category: AllocCategory::Miscellaneous,
        })
    }

    pub fn alloc_image(&self, desc: &ImageAllocDesc<'_>) -> anyhow::Result<Image> {
        unsafe {
            let image = self.create_image(
                &vk::ImageCreateInfo::default()
                    .image_type(desc.image_type)
                    .format(desc.format)
                    .extent(desc.extent)
                    .mip_levels(desc.mip_levels)
                    .array_layers(desc.array_layers)
                    .samples(desc.samples)
                    .flags(if desc.array_layers == 6 {
                        vk::ImageCreateFlags::CUBE_COMPATIBLE
                    } else {
                        vk::ImageCreateFlags::empty()
                    })
                    .tiling(desc.tiling)
                    .usage(desc.usage)
                    .sharing_mode(desc.sharing_mode)
                    .initial_layout(desc.initial_layout),
                None,
            )?;

            #[cfg(debug_assertions)]
            {
                let name_cstr = CString::new(desc.name)?;
                self.debug_loader.set_debug_utils_object_name(
                    &vk::DebugUtilsObjectNameInfoEXT::default()
                        .object_handle(image)
                        .object_name(&name_cstr),
                )?;
            }

            let requirements = self.get_image_memory_requirements(image);

            let allocation = self
                .alloc
                .allocator
                .lock()
                .allocate(&AllocationCreateDesc {
                    name: desc.name,
                    requirements,
                    location: desc.location,
                    linear: true,
                    allocation_scheme: gpu_allocator::vulkan::AllocationScheme::GpuAllocatorManaged,
                })?;
            self.bind_image_memory(image, allocation.memory(), allocation.offset())?;

            let size = allocation.size();
            self.alloc.stats.record(desc.category, size);

            Ok(Image {
                image,
                resource: ManuallyDrop::new(Resource {
                    ctx: Arc::clone(&self.alloc),
                    kind: ResourceKind::Image(image),
                    allocation: ManuallyDrop::new(allocation),
                    category: desc.category,
                    size,
                }),
                mip_levels: desc.mip_levels,
                array_layers: desc.array_layers,
                current_state: (
                    desc.initial_layout,
                    vk::PipelineStageFlags::ALL_GRAPHICS,
                    vk::AccessFlags::empty(),
                ),
            })
        }
    }
}

impl Gpu {
    pub fn memory_stats(&self) -> MemoryStats {
        let mut heap_budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let mut properties =
            vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut heap_budget);
        unsafe {
            self.instance
                .get_physical_device_memory_properties2(self.physical_device, &mut properties);
        }

        // let total_bytes_used = heap_budget.heap_usage.iter().sum();
        // let total_bytes_budget: u64 = heap_budget.heap_budget.iter().sum();
        let mut device_local_used = 0u64;
        let mut device_local_available = 0u64;
        let mut device_local_capacity = 0u64;
        for (i, heap) in properties.memory_properties.memory_heaps.iter().enumerate() {
            if !heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL) {
                continue;
            }

            device_local_used += heap_budget.heap_usage[i];
            device_local_available += heap_budget.heap_budget[i];
            device_local_capacity += heap.size;
        }

        let mut r = MemoryStats {
            device_local_used,
            device_local_available,
            device_local_capacity,
            allocations: std::array::from_fn(|i| self.alloc.stats.category(AllocCategory::ALL[i])),
            num_descriptor_ring_allocations: self.previous_frame().descriptors.num_allocations(),
            descriptor_ring_used: self.previous_frame().descriptors.used(),
            descriptor_ring_capacity: self.previous_frame().descriptors.capacity(),
            num_upload_ring_allocations: self.previous_frame().upload.num_allocations(),
            upload_ring_used: self.previous_frame().upload.used(),
            upload_ring_capacity: self.previous_frame().upload.capacity(),
            errors: MemoryReportCategories::empty(),
            warnings: MemoryReportCategories::empty(),
            high_water: false,
        };

        let gb = 1024 * 1024 * 1024;
        if device_local_available < 2 * gb {
            r.high_water = true;
        }

        let descriptor_ring_used_ratio =
            r.descriptor_ring_used as f64 / r.descriptor_ring_capacity as f64;
        let upload_ring_used_ratio = r.upload_ring_used as f64 / r.upload_ring_capacity as f64;

        if descriptor_ring_used_ratio >= 1.0 {
            r.errors |= MemoryReportCategories::DESCRIPTOR_RING;
        } else if descriptor_ring_used_ratio >= 0.8 {
            r.warnings |= MemoryReportCategories::DESCRIPTOR_RING;
        }

        if descriptor_ring_used_ratio >= 0.9 {
            r.high_water = true;
        }

        if upload_ring_used_ratio >= 1.0 {
            r.errors |= MemoryReportCategories::UPLOAD_RING;
        } else if upload_ring_used_ratio >= 0.8 {
            r.warnings |= MemoryReportCategories::UPLOAD_RING;
        }

        if upload_ring_used_ratio >= 0.9 {
            r.high_water = true;
        }

        r
    }
}

pub struct MemoryStats {
    pub device_local_used: u64,
    pub device_local_available: u64,
    pub device_local_capacity: u64,

    pub allocations: [AllocCategoryStats; AllocCategory::COUNT],

    // pub descriptor_heap_used: usize,
    // pub descriptor_heap_capacity: usize,
    pub num_descriptor_ring_allocations: usize,
    pub descriptor_ring_used: usize,
    pub descriptor_ring_capacity: usize,

    pub num_upload_ring_allocations: usize,
    pub upload_ring_used: usize,
    pub upload_ring_capacity: usize,

    pub warnings: MemoryReportCategories,
    pub errors: MemoryReportCategories,
    pub high_water: bool,
}

bitflags::bitflags! {
    #[derive(Debug, Clone, Copy)]
    pub struct MemoryReportCategories: u8 {
        const ALLOCATOR = 1 << 0;
        const DESCRIPTOR_HEAP = 1 << 1;

        const DESCRIPTOR_RING = 1 << 2;
        const UPLOAD_RING = 1 << 3;
    }
}
