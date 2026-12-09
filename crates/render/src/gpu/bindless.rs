use std::{collections::VecDeque, sync::Arc};

use ahash::{AHashMap, AHashSet};
use anyhow::Context;
use ash::vk;
use dxil2spirv::HeapBinding;
use gpu_allocator::MemoryLocation;
use parking_lot::RwLock;

use crate::gpu::{
    Gpu,
    alloc::{AllocCategory, BufferAllocDesc, ImageAllocDesc, buffer::MappedBuffer, image::Image},
    command_buffer::IMAGE_STATE_TRANSFER_DST,
    command_list::BufferResource,
};

pub const SAMPLER_HEAP_CAPACITY: u32 = 2048;
pub const FALLBACK_SLOT: u32 = 0;
const MAX_DESCRIPTOR_SIZE: usize = 256;

const SAMPLED_IMAGE_LAYOUT: vk::ImageLayout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
const STORAGE_IMAGE_LAYOUT: vk::ImageLayout = vk::ImageLayout::GENERAL;

const FALLBACK_IMAGE_STATE: (vk::ImageLayout, vk::PipelineStageFlags, vk::AccessFlags) = (
    vk::ImageLayout::GENERAL,
    vk::PipelineStageFlags::ALL_COMMANDS,
    vk::AccessFlags::from_raw(
        vk::AccessFlags::SHADER_READ.as_raw() | vk::AccessFlags::SHADER_WRITE.as_raw(),
    ),
);

const FALLBACK_FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;
const FALLBACK_TEXEL_BUFFER_FORMAT: vk::Format = vk::Format::R32G32B32A32_SFLOAT;
const FALLBACK_TEXEL_BUFFER_SIZE: u64 = 64;

const fn heap_binding_layout(binding: HeapBinding) -> (vk::DescriptorType, u32) {
    match binding {
        HeapBinding::SampledImage2D => (vk::DescriptorType::SAMPLED_IMAGE, 65536),
        HeapBinding::SampledImage2DArray
        | HeapBinding::SampledImage3D
        | HeapBinding::SampledImageCube => (vk::DescriptorType::SAMPLED_IMAGE, 4096),
        HeapBinding::SampledImage1D
        | HeapBinding::SampledImage1DArray
        | HeapBinding::SampledImageCubeArray
        | HeapBinding::SampledImage2DMS
        | HeapBinding::SampledImage2DMSArray => (vk::DescriptorType::SAMPLED_IMAGE, 1024),
        HeapBinding::UniformTexelBuffer => (vk::DescriptorType::UNIFORM_TEXEL_BUFFER, 32768),
        HeapBinding::StorageImage2D | HeapBinding::StorageImage3D => {
            (vk::DescriptorType::STORAGE_IMAGE, 4096)
        }
        HeapBinding::StorageImage1D
        | HeapBinding::StorageImage1DArray
        | HeapBinding::StorageImage2DArray => (vk::DescriptorType::STORAGE_IMAGE, 1024),
        HeapBinding::StorageTexelBuffer => (vk::DescriptorType::STORAGE_TEXEL_BUFFER, 16384),
    }
}

pub fn create_heap_set_layouts(
    device: &ash::Device,
) -> anyhow::Result<[vk::DescriptorSetLayout; 2]> {
    let create = |bindings: &[vk::DescriptorSetLayoutBinding<'_>]| unsafe {
        device
            .create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default()
                    .flags(vk::DescriptorSetLayoutCreateFlags::DESCRIPTOR_BUFFER_EXT)
                    .bindings(bindings),
                None,
            )
            .context("failed to create heap descriptor set layout")
    };

    let resource_bindings = HeapBinding::ALL.map(|binding| {
        let (descriptor_type, capacity) = heap_binding_layout(binding);
        vk::DescriptorSetLayoutBinding::default()
            .binding(binding as u32)
            .descriptor_type(descriptor_type)
            .descriptor_count(capacity)
            .stage_flags(vk::ShaderStageFlags::ALL)
    });
    let sampler_binding = vk::DescriptorSetLayoutBinding::default()
        .binding(dxil2spirv::SAMPLER_HEAP_BINDING)
        .descriptor_type(vk::DescriptorType::SAMPLER)
        .descriptor_count(SAMPLER_HEAP_CAPACITY)
        .stage_flags(vk::ShaderStageFlags::ALL);

    Ok([
        create(&resource_bindings)?,
        create(std::slice::from_ref(&sampler_binding))?,
    ])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeapViewDesc {
    pub view_type: vk::ImageViewType,
    pub multisampled: bool,
    pub storage: bool,
}

impl HeapViewDesc {
    pub const fn new(view_type: vk::ImageViewType) -> Self {
        Self {
            view_type,
            multisampled: false,
            storage: false,
        }
    }

    pub const fn with_storage(mut self, storage: bool) -> Self {
        self.storage = storage;
        self
    }

    pub const fn with_multisampled(mut self, multisampled: bool) -> Self {
        self.multisampled = multisampled;
        self
    }

    const fn binding(&self, usage: HeapViewUsage) -> Option<HeapBinding> {
        use vk::ImageViewType as T;
        Some(match (usage, self.view_type, self.multisampled) {
            (HeapViewUsage::Sampled, T::TYPE_1D, false) => HeapBinding::SampledImage1D,
            (HeapViewUsage::Sampled, T::TYPE_1D_ARRAY, false) => HeapBinding::SampledImage1DArray,
            (HeapViewUsage::Sampled, T::TYPE_2D, false) => HeapBinding::SampledImage2D,
            (HeapViewUsage::Sampled, T::TYPE_2D_ARRAY, false) => HeapBinding::SampledImage2DArray,
            (HeapViewUsage::Sampled, T::TYPE_3D, false) => HeapBinding::SampledImage3D,
            (HeapViewUsage::Sampled, T::CUBE, false) => HeapBinding::SampledImageCube,
            (HeapViewUsage::Sampled, T::CUBE_ARRAY, false) => HeapBinding::SampledImageCubeArray,
            (HeapViewUsage::Sampled, T::TYPE_2D, true) => HeapBinding::SampledImage2DMS,
            (HeapViewUsage::Sampled, T::TYPE_2D_ARRAY, true) => HeapBinding::SampledImage2DMSArray,
            (HeapViewUsage::Storage, _, _) if !self.storage => return None,
            (HeapViewUsage::Storage, T::TYPE_1D, false) => HeapBinding::StorageImage1D,
            (HeapViewUsage::Storage, T::TYPE_1D_ARRAY, false) => HeapBinding::StorageImage1DArray,
            (HeapViewUsage::Storage, T::TYPE_2D, false) => HeapBinding::StorageImage2D,
            (HeapViewUsage::Storage, T::TYPE_2D_ARRAY, false) => HeapBinding::StorageImage2DArray,
            (HeapViewUsage::Storage, T::TYPE_3D, false) => HeapBinding::StorageImage3D,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeapViewUsage {
    Sampled,
    Storage,
}

impl HeapViewUsage {
    const fn layout(self) -> vk::ImageLayout {
        match self {
            Self::Sampled => SAMPLED_IMAGE_LAYOUT,
            Self::Storage => STORAGE_IMAGE_LAYOUT,
        }
    }
}

struct SlotAllocator {
    next: u32,
    capacity: u32,
    free: Vec<u32>,
}

impl SlotAllocator {
    const fn new(capacity: u32) -> Self {
        Self {
            next: FALLBACK_SLOT + 1,
            capacity,
            free: Vec::new(),
        }
    }

    fn alloc(&mut self) -> Option<u32> {
        self.free.pop().or_else(|| {
            (self.next < self.capacity).then(|| {
                self.next += 1;
                self.next - 1
            })
        })
    }

    fn free(&mut self, slot: u32) {
        debug_assert!(slot != FALLBACK_SLOT && slot < self.next);
        self.free.push(slot);
    }

    const fn used(&self) -> u32 {
        self.next - (FALLBACK_SLOT + 1) - self.free.len() as u32
    }
}

struct ViewEntry {
    desc: HeapViewDesc,
    sampled: Option<u32>,
    storage: Option<u32>,
}

impl ViewEntry {
    const fn slot_mut(&mut self, usage: HeapViewUsage) -> &mut Option<u32> {
        match usage {
            HeapViewUsage::Sampled => &mut self.sampled,
            HeapViewUsage::Storage => &mut self.storage,
        }
    }

    const fn slot(&self, usage: HeapViewUsage) -> Option<u32> {
        match usage {
            HeapViewUsage::Sampled => self.sampled,
            HeapViewUsage::Storage => self.storage,
        }
    }
}

struct PendingFree {
    released_at: usize,
    binding: HeapBinding,
    slot: u32,
}

struct HeapState {
    allocators: [SlotAllocator; HeapBinding::ALL.len()],
    sampler_allocator: SlotAllocator,

    views: AHashMap<vk::ImageView, ViewEntry>,
    samplers: AHashMap<vk::Sampler, u32>,
    pending_free: VecDeque<PendingFree>,

    warned_views: AHashSet<vk::ImageView>,
}

impl HeapState {
    fn release_entry(&mut self, entry: &ViewEntry, released_at: usize) {
        for usage in [HeapViewUsage::Sampled, HeapViewUsage::Storage] {
            if let Some(slot) = entry.slot(usage)
                && let Some(binding) = entry.desc.binding(usage)
            {
                self.pending_free.push_back(PendingFree {
                    released_at,
                    binding,
                    slot,
                });
            }
        }
    }

    fn warn_once(&mut self, view: vk::ImageView, message: impl FnOnce() -> String) {
        if self.warned_views.insert(view) {
            warn!("{}", message());
        }
    }
}

pub struct BindlessHeapStats {
    pub resources: Vec<(HeapBinding, u32, u32)>,
    pub samplers: (u32, u32),
    pub pending_free: usize,
}

pub struct BindlessHeap {
    buffer: MappedBuffer,
    set_offsets: [vk::DeviceSize; 2],

    binding_offsets: [vk::DeviceSize; HeapBinding::ALL.len()],
    sampler_binding_offset: vk::DeviceSize,
    descriptor_sizes: [usize; HeapBinding::ALL.len()],
    sampler_descriptor_size: usize,
    fallback_descriptors: [Vec<u8>; HeapBinding::ALL.len()],

    state: RwLock<HeapState>,

    _fallback_images: Vec<Image>,
    fallback_views: Vec<vk::ImageView>,
    _fallback_texel_buffer: MappedBuffer,
}

impl BindlessHeap {
    pub fn new(gpu: &Arc<Gpu>) -> anyhow::Result<Self> {
        let [resource_layout, sampler_layout] = gpu.pipeline_cache.read().heap_layouts();

        let alignment = {
            let mut db_props = vk::PhysicalDeviceDescriptorBufferPropertiesEXT::default();
            let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut db_props);
            unsafe {
                gpu.instance
                    .get_physical_device_properties2(gpu.physical_device, &mut properties);
            }
            db_props.descriptor_buffer_offset_alignment
        };

        let (resource_size, sampler_size) = unsafe {
            (
                gpu.descriptor_buffer
                    .get_descriptor_set_layout_size(resource_layout),
                gpu.descriptor_buffer
                    .get_descriptor_set_layout_size(sampler_layout),
            )
        };
        let sampler_offset = resource_size.next_multiple_of(alignment);

        let buffer = gpu.alloc_buffer(&BufferAllocDesc {
            name: "bindless_heap",
            size: sampler_offset + sampler_size,
            usage: vk::BufferUsageFlags::RESOURCE_DESCRIPTOR_BUFFER_EXT
                | vk::BufferUsageFlags::SAMPLER_DESCRIPTOR_BUFFER_EXT,
            flags: vk::BufferCreateFlags::empty(),
            location: MemoryLocation::CpuToGpu,
            category: AllocCategory::Miscellaneous,
        })?;

        let fallback_texel_buffer = gpu.alloc_buffer(&BufferAllocDesc {
            name: "bindless_fallback_texel_buffer",
            size: FALLBACK_TEXEL_BUFFER_SIZE,
            usage: vk::BufferUsageFlags::UNIFORM_TEXEL_BUFFER
                | vk::BufferUsageFlags::STORAGE_TEXEL_BUFFER,
            flags: vk::BufferCreateFlags::empty(),
            location: MemoryLocation::CpuToGpu,
            category: AllocCategory::Miscellaneous,
        })?;
        unsafe {
            fallback_texel_buffer
                .mapped_ptr()
                .as_ptr()
                .write_bytes(0, FALLBACK_TEXEL_BUFFER_SIZE as usize);
        }

        let binding_offset = |layout, binding| unsafe {
            gpu.descriptor_buffer
                .get_descriptor_set_layout_binding_offset(layout, binding)
        };

        let mut heap = Self {
            buffer,
            set_offsets: [0, sampler_offset],
            binding_offsets: HeapBinding::ALL
                .map(|binding| binding_offset(resource_layout, binding as u32)),
            sampler_binding_offset: sampler_offset
                + binding_offset(sampler_layout, dxil2spirv::SAMPLER_HEAP_BINDING),
            descriptor_sizes: HeapBinding::ALL.map(|binding| {
                let (descriptor_type, _) = heap_binding_layout(binding);
                descriptor_size(gpu, descriptor_type)
            }),
            sampler_descriptor_size: gpu.descriptor_sizes.sampler,
            fallback_descriptors: Default::default(),
            state: RwLock::new(HeapState {
                allocators: HeapBinding::ALL
                    .map(|binding| SlotAllocator::new(heap_binding_layout(binding).1)),
                sampler_allocator: SlotAllocator::new(SAMPLER_HEAP_CAPACITY),
                views: AHashMap::default(),
                samplers: AHashMap::default(),
                pending_free: VecDeque::new(),
                warned_views: AHashSet::default(),
            }),
            _fallback_images: Vec::new(),
            fallback_views: Vec::new(),
            _fallback_texel_buffer: fallback_texel_buffer,
        };

        anyhow::ensure!(
            heap.descriptor_sizes
                .iter()
                .chain([&heap.sampler_descriptor_size])
                .all(|&size| size <= MAX_DESCRIPTOR_SIZE),
            "descriptor sizes exceed {MAX_DESCRIPTOR_SIZE} bytes"
        );

        let fallback_views = heap.create_fallback_images(gpu)?;
        let texel_buffer_address = heap._fallback_texel_buffer.device_address();

        for binding in HeapBinding::ALL {
            let (descriptor_type, capacity) = heap_binding_layout(binding);
            let image_info = vk::DescriptorImageInfo::default()
                .image_view(fallback_views.for_binding(binding))
                .image_layout(FALLBACK_IMAGE_STATE.0);
            let address_info = vk::DescriptorAddressInfoEXT::default()
                .address(texel_buffer_address)
                .range(FALLBACK_TEXEL_BUFFER_SIZE)
                .format(FALLBACK_TEXEL_BUFFER_FORMAT);

            let data = match descriptor_type {
                vk::DescriptorType::SAMPLED_IMAGE => vk::DescriptorDataEXT {
                    p_sampled_image: &raw const image_info,
                },
                vk::DescriptorType::STORAGE_IMAGE => vk::DescriptorDataEXT {
                    p_storage_image: &raw const image_info,
                },
                vk::DescriptorType::UNIFORM_TEXEL_BUFFER => vk::DescriptorDataEXT {
                    p_uniform_texel_buffer: &raw const address_info,
                },
                vk::DescriptorType::STORAGE_TEXEL_BUFFER => vk::DescriptorDataEXT {
                    p_storage_texel_buffer: &raw const address_info,
                },
                _ => unreachable!("unexpected heap descriptor type {descriptor_type:?}"),
            };

            let descriptor = Self::get_descriptor(
                gpu,
                &vk::DescriptorGetInfoEXT::default()
                    .ty(descriptor_type)
                    .data(data),
                heap.descriptor_sizes[binding as usize],
            );
            heap.fill(
                heap.binding_offsets[binding as usize],
                capacity,
                &descriptor,
            );
            heap.fallback_descriptors[binding as usize] = descriptor;
        }

        let sampler_descriptor = Self::get_descriptor(
            gpu,
            &vk::DescriptorGetInfoEXT::default()
                .ty(vk::DescriptorType::SAMPLER)
                .data(vk::DescriptorDataEXT {
                    p_sampler: &raw const gpu.default_sampler,
                }),
            heap.sampler_descriptor_size,
        );
        heap.fill(
            heap.sampler_binding_offset,
            SAMPLER_HEAP_CAPACITY,
            &sampler_descriptor,
        );

        info!(
            "Created bindless heap ({} KiB resources, {} KiB samplers)",
            resource_size / 1024,
            sampler_size / 1024
        );

        Ok(heap)
    }

    fn get_descriptor(
        gpu: &Gpu,
        info: &vk::DescriptorGetInfoEXT<'_>,
        descriptor_size: usize,
    ) -> Vec<u8> {
        let mut descriptor = vec![0u8; descriptor_size];
        unsafe {
            gpu.descriptor_buffer.get_descriptor(info, &mut descriptor);
        }
        descriptor
    }

    fn fill(&self, offset: vk::DeviceSize, count: u32, descriptor: &[u8]) {
        let len = descriptor.len() * count as usize;
        assert!(offset as usize + len <= self.buffer.size() as usize);
        let dst = unsafe {
            std::slice::from_raw_parts_mut(
                self.buffer.mapped_ptr().as_ptr().add(offset as usize),
                len,
            )
        };
        for slot in dst.chunks_exact_mut(descriptor.len()) {
            slot.copy_from_slice(descriptor);
        }
    }

    fn resource_slot_offset(&self, binding: HeapBinding, slot: u32) -> vk::DeviceSize {
        self.binding_offsets[binding as usize]
            + self.descriptor_sizes[binding as usize] as vk::DeviceSize * vk::DeviceSize::from(slot)
    }

    pub fn register_view(&self, gpu: &Gpu, view: vk::ImageView, desc: HeapViewDesc) {
        let mut state = self.state.write();
        state.warned_views.remove(&view);
        let entry = ViewEntry {
            desc,
            sampled: None,
            storage: None,
        };
        if let Some(old) = state.views.insert(view, entry) {
            warn!("Bindless view {view:?} was registered twice without being released");
            state.release_entry(&old, gpu.frame_serial());
        }
    }

    pub fn release_view(&self, gpu: &Gpu, view: vk::ImageView) {
        let mut state = self.state.write();
        state.warned_views.remove(&view);
        if let Some(entry) = state.views.remove(&view) {
            state.release_entry(&entry, gpu.frame_serial());
        }
    }

    pub fn sampled_image_index(&self, gpu: &Gpu, view: vk::ImageView) -> u32 {
        self.view_index(gpu, view, HeapViewUsage::Sampled)
    }

    pub fn storage_image_index(&self, gpu: &Gpu, view: vk::ImageView) -> u32 {
        self.view_index(gpu, view, HeapViewUsage::Storage)
    }

    fn view_index(&self, gpu: &Gpu, view: vk::ImageView, usage: HeapViewUsage) -> u32 {
        if view == vk::ImageView::null() {
            return FALLBACK_SLOT;
        }

        if let Some(slot) = self
            .state
            .read()
            .views
            .get(&view)
            .and_then(|entry| entry.slot(usage))
        {
            return slot;
        }

        let mut state = self.state.write();
        let state = &mut *state;
        let Some(entry) = state.views.get_mut(&view) else {
            state.warn_once(view, || {
                format!(
                    "Image view {view:?} was used in the bindless heap without being registered"
                )
            });
            return FALLBACK_SLOT;
        };

        // Another thread may have allocated it in the meantime
        if let Some(slot) = entry.slot(usage) {
            return slot;
        }

        let desc = entry.desc;
        let Some(binding) = desc.binding(usage) else {
            state.warn_once(view, || {
                format!("Image view {view:?} ({desc:?}) can't be used as a {usage:?} heap image")
            });
            return FALLBACK_SLOT;
        };

        let Some(slot) = state.allocators[binding as usize].alloc() else {
            state.warn_once(view, || {
                format!("Bindless heap binding {binding:?} is full")
            });
            return FALLBACK_SLOT;
        };
        *entry.slot_mut(usage) = Some(slot);

        let image_info = vk::DescriptorImageInfo::default()
            .image_view(view)
            .image_layout(usage.layout());
        let data = match usage {
            HeapViewUsage::Sampled => vk::DescriptorDataEXT {
                p_sampled_image: &raw const image_info,
            },
            HeapViewUsage::Storage => vk::DescriptorDataEXT {
                p_storage_image: &raw const image_info,
            },
        };
        let (descriptor_type, _) = heap_binding_layout(binding);
        let size = self.descriptor_sizes[binding as usize];
        let mut descriptor = [0u8; MAX_DESCRIPTOR_SIZE];
        unsafe {
            gpu.descriptor_buffer.get_descriptor(
                &vk::DescriptorGetInfoEXT::default()
                    .ty(descriptor_type)
                    .data(data),
                &mut descriptor[..size],
            );
        }
        self.fill(
            self.resource_slot_offset(binding, slot),
            1,
            &descriptor[..size],
        );

        slot
    }

    pub fn allocate_buffer(&self, gpu: &Gpu, binding: HeapBinding, buffer: &BufferResource) -> u32 {
        let (descriptor_type, _) = heap_binding_layout(binding);
        assert!(
            matches!(
                descriptor_type,
                vk::DescriptorType::UNIFORM_TEXEL_BUFFER | vk::DescriptorType::STORAGE_TEXEL_BUFFER
            ),
            "{binding:?} is not a buffer binding"
        );

        let Some(slot) = self.state.write().allocators[binding as usize].alloc() else {
            error!("Bindless heap binding {binding:?} is full");
            return FALLBACK_SLOT;
        };

        let address_info = vk::DescriptorAddressInfoEXT::default()
            .address(buffer.addr)
            .range(buffer.size)
            .format(buffer.format);
        let data = if descriptor_type == vk::DescriptorType::UNIFORM_TEXEL_BUFFER {
            vk::DescriptorDataEXT {
                p_uniform_texel_buffer: &raw const address_info,
            }
        } else {
            vk::DescriptorDataEXT {
                p_storage_texel_buffer: &raw const address_info,
            }
        };

        let size = self.descriptor_sizes[binding as usize];
        let mut descriptor = [0u8; MAX_DESCRIPTOR_SIZE];
        unsafe {
            gpu.descriptor_buffer.get_descriptor(
                &vk::DescriptorGetInfoEXT::default()
                    .ty(descriptor_type)
                    .data(data),
                &mut descriptor[..size],
            );
        }
        self.fill(
            self.resource_slot_offset(binding, slot),
            1,
            &descriptor[..size],
        );

        slot
    }

    pub fn release_buffer(&self, gpu: &Gpu, binding: HeapBinding, slot: u32) {
        if slot == FALLBACK_SLOT {
            return;
        }

        self.state.write().pending_free.push_back(PendingFree {
            released_at: gpu.frame_serial(),
            binding,
            slot,
        });
    }

    pub fn sampler_index(&self, gpu: &Gpu, sampler: vk::Sampler) -> u32 {
        if let Some(&slot) = self.state.read().samplers.get(&sampler) {
            return slot;
        }

        let mut state = self.state.write();
        if let Some(&slot) = state.samplers.get(&sampler) {
            return slot;
        }

        let Some(slot) = state.sampler_allocator.alloc() else {
            error!("Bindless sampler heap is full");
            return FALLBACK_SLOT;
        };
        state.samplers.insert(sampler, slot);

        let size = self.sampler_descriptor_size;
        let mut descriptor = [0u8; MAX_DESCRIPTOR_SIZE];
        unsafe {
            gpu.descriptor_buffer.get_descriptor(
                &vk::DescriptorGetInfoEXT::default()
                    .ty(vk::DescriptorType::SAMPLER)
                    .data(vk::DescriptorDataEXT {
                        p_sampler: &raw const sampler,
                    }),
                &mut descriptor[..size],
            );
        }
        self.fill(
            self.sampler_binding_offset + (size as vk::DeviceSize) * vk::DeviceSize::from(slot),
            1,
            &descriptor[..size],
        );

        slot
    }

    pub fn collect_garbage(&self, gpu: &Gpu) {
        let serial = gpu.frame_serial();
        let mut state = self.state.write();
        while let Some(pending) = state.pending_free.front()
            && pending.released_at + Gpu::MAX_FRAMES_IN_FLIGHT <= serial
        {
            let PendingFree { binding, slot, .. } =
                state.pending_free.pop_front().expect("front was Some");
            self.fill(
                self.resource_slot_offset(binding, slot),
                1,
                &self.fallback_descriptors[binding as usize],
            );
            state.allocators[binding as usize].free(slot);
        }
    }

    pub fn stats(&self) -> BindlessHeapStats {
        let state = self.state.read();
        BindlessHeapStats {
            resources: HeapBinding::ALL
                .iter()
                .map(|&binding| {
                    (
                        binding,
                        state.allocators[binding as usize].used(),
                        heap_binding_layout(binding).1 - 1,
                    )
                })
                .collect(),
            samplers: (state.sampler_allocator.used(), SAMPLER_HEAP_CAPACITY - 1),
            pending_free: state.pending_free.len(),
        }
    }

    fn create_fallback_images(&mut self, gpu: &Arc<Gpu>) -> anyhow::Result<FallbackViews> {
        let storage_usage = vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::STORAGE
            | vk::ImageUsageFlags::TRANSFER_DST;
        let image_1d =
            self.create_fallback_image(gpu, vk::ImageType::TYPE_1D, 1, 1, storage_usage)?;
        let image_2d =
            self.create_fallback_image(gpu, vk::ImageType::TYPE_2D, 6, 1, storage_usage)?;
        let image_3d =
            self.create_fallback_image(gpu, vk::ImageType::TYPE_3D, 1, 1, storage_usage)?;
        let image_ms = self.create_fallback_image(
            gpu,
            vk::ImageType::TYPE_2D,
            1,
            4,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
        )?;

        Ok(FallbackViews {
            view_1d: self.create_view(gpu, image_1d, vk::ImageViewType::TYPE_1D, 1)?,
            view_1d_array: self.create_view(gpu, image_1d, vk::ImageViewType::TYPE_1D_ARRAY, 1)?,
            view_2d: self.create_view(gpu, image_2d, vk::ImageViewType::TYPE_2D, 1)?,
            view_2d_array: self.create_view(gpu, image_2d, vk::ImageViewType::TYPE_2D_ARRAY, 6)?,
            view_cube: self.create_view(gpu, image_2d, vk::ImageViewType::CUBE, 6)?,
            view_cube_array: self.create_view(gpu, image_2d, vk::ImageViewType::CUBE_ARRAY, 6)?,
            view_3d: self.create_view(gpu, image_3d, vk::ImageViewType::TYPE_3D, 1)?,
            view_2d_ms: self.create_view(gpu, image_ms, vk::ImageViewType::TYPE_2D, 1)?,
            view_2d_ms_array: self.create_view(
                gpu,
                image_ms,
                vk::ImageViewType::TYPE_2D_ARRAY,
                1,
            )?,
        })
    }

    fn create_fallback_image(
        &mut self,
        gpu: &Arc<Gpu>,
        image_type: vk::ImageType,
        array_layers: u32,
        samples: u32,
        usage: vk::ImageUsageFlags,
    ) -> anyhow::Result<vk::Image> {
        let mut image = gpu.alloc_image(&ImageAllocDesc {
            name: "bindless_fallback",
            image_type,
            format: FALLBACK_FORMAT,
            extent: vk::Extent3D {
                width: 1,
                height: 1,
                depth: 1,
            },
            mip_levels: 1,
            array_layers,
            samples: vk::SampleCountFlags::from_raw(samples),
            tiling: vk::ImageTiling::OPTIMAL,
            usage,
            sharing_mode: vk::SharingMode::EXCLUSIVE,
            initial_layout: vk::ImageLayout::UNDEFINED,
            location: MemoryLocation::GpuOnly,
            category: AllocCategory::Miscellaneous,
        })?;

        let cmd = gpu.upload_command_buffer();
        image.layout_barrier(*cmd, vk::ImageAspectFlags::COLOR, IMAGE_STATE_TRANSFER_DST);
        unsafe {
            gpu.cmd_clear_color_image(
                *cmd,
                image.vk_image(),
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &vk::ClearColorValue::default(),
                &[vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .level_count(1)
                    .layer_count(array_layers)],
            );
        }
        image.layout_barrier(*cmd, vk::ImageAspectFlags::COLOR, FALLBACK_IMAGE_STATE);
        drop(cmd);

        let vk_image = image.vk_image();
        self._fallback_images.push(image);
        Ok(vk_image)
    }

    fn create_view(
        &mut self,
        gpu: &Gpu,
        image: vk::Image,
        view_type: vk::ImageViewType,
        layer_count: u32,
    ) -> anyhow::Result<vk::ImageView> {
        let view = unsafe {
            gpu.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(view_type)
                    .format(FALLBACK_FORMAT)
                    .subresource_range(
                        vk::ImageSubresourceRange::default()
                            .aspect_mask(vk::ImageAspectFlags::COLOR)
                            .level_count(1)
                            .layer_count(layer_count),
                    ),
                None,
            )
        }
        .context("failed to create bindless fallback view")?;

        self.fallback_views.push(view);
        Ok(view)
    }

    pub fn binding_info(&self) -> vk::DescriptorBufferBindingInfoEXT<'static> {
        vk::DescriptorBufferBindingInfoEXT::default()
            .address(self.buffer.device_address())
            .usage(
                vk::BufferUsageFlags::RESOURCE_DESCRIPTOR_BUFFER_EXT
                    | vk::BufferUsageFlags::SAMPLER_DESCRIPTOR_BUFFER_EXT,
            )
    }

    pub const fn set_offsets(&self) -> [vk::DeviceSize; 2] {
        self.set_offsets
    }
}

const fn descriptor_size(gpu: &Gpu, descriptor_type: vk::DescriptorType) -> usize {
    match descriptor_type {
        vk::DescriptorType::SAMPLED_IMAGE => gpu.descriptor_sizes.sampled_image,
        vk::DescriptorType::STORAGE_IMAGE => gpu.descriptor_sizes.storage_image,
        vk::DescriptorType::UNIFORM_TEXEL_BUFFER => gpu.descriptor_sizes.uniform_texel_buffer,
        vk::DescriptorType::STORAGE_TEXEL_BUFFER => gpu.descriptor_sizes.storage_texel_buffer,
        vk::DescriptorType::SAMPLER => gpu.descriptor_sizes.sampler,
        _ => unreachable!(),
    }
}

struct FallbackViews {
    view_1d: vk::ImageView,
    view_1d_array: vk::ImageView,
    view_2d: vk::ImageView,
    view_2d_array: vk::ImageView,
    view_cube: vk::ImageView,
    view_cube_array: vk::ImageView,
    view_3d: vk::ImageView,
    view_2d_ms: vk::ImageView,
    view_2d_ms_array: vk::ImageView,
}

impl FallbackViews {
    const fn for_binding(&self, binding: HeapBinding) -> vk::ImageView {
        match binding {
            HeapBinding::SampledImage1D | HeapBinding::StorageImage1D => self.view_1d,
            HeapBinding::SampledImage1DArray | HeapBinding::StorageImage1DArray => {
                self.view_1d_array
            }
            HeapBinding::SampledImage2D | HeapBinding::StorageImage2D => self.view_2d,
            HeapBinding::SampledImage2DArray | HeapBinding::StorageImage2DArray => {
                self.view_2d_array
            }
            HeapBinding::SampledImage3D | HeapBinding::StorageImage3D => self.view_3d,
            HeapBinding::SampledImageCube => self.view_cube,
            HeapBinding::SampledImageCubeArray => self.view_cube_array,
            HeapBinding::SampledImage2DMS => self.view_2d_ms,
            HeapBinding::SampledImage2DMSArray => self.view_2d_ms_array,
            HeapBinding::UniformTexelBuffer | HeapBinding::StorageTexelBuffer => {
                vk::ImageView::null()
            }
        }
    }
}
