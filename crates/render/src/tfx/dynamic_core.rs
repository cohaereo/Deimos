use std::{
    hash::Hasher,
    num::NonZeroU64,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

use ahash::AHashMap;
use anyhow::Context;
use ash::vk;
use deimos_data::{
    tag::WideHash,
    tfx::{ExternIndex, SBytecodeReference, SDynamicCore, ShaderStage},
};
use deimos_ecs::object::ObjectChannel;
use glam::Vec4;
use itertools::Itertools;
use parking_lot::RwLock;
use smallvec::SmallVec;
use tiger_pkg::{TagHash, package_manager};

use crate::{
    asset::{AssetManager, Handle, texture::Texture},
    gpu::{
        Gpu,
        bindless::FALLBACK_SLOT,
        command_list::{CommandList, ConstantBufferView},
    },
    tfx::{
        d3d12_sampler::D3D12SamplerDesc,
        expression_vm::{
            self,
            interpreter::InterpreterState,
            opcodes::{
                ExpressionAccess, ExpressionDataSource, Opcode, OpcodeIterator, analyze_expression,
                get_data_access_from_bytecode,
            },
        },
        externs::{ExternAccessorExt, TextureView, Uav},
    },
};

const EXPRESSION_CACHE_SLOTS: usize = 32;

type BindlessIndices = SmallVec<[(u32, u32); 8]>;

struct ExpressionCacheSlot {
    generation: u32,
    key: u64,
    address: Option<NonZeroU64>,
}

struct ExpressionCache {
    generation: u32,
    slots: [ExpressionCacheSlot; EXPRESSION_CACHE_SLOTS],
}

impl Default for ExpressionCache {
    fn default() -> Self {
        Self {
            generation: 1,
            slots: std::array::from_fn(|_| ExpressionCacheSlot {
                generation: 0,
                key: 0,
                address: None,
            }),
        }
    }
}

pub enum ResolvedTextureSource {
    Static(Handle<Texture>),
    Dynamic {
        extern_index: ExternIndex,
        offset: u32,
    },
}

pub enum UavSource {
    Dynamic {
        extern_index: ExternIndex,
        offset: u32,
    },
}

/// Shared core for dynamic textures/samplers/constants used by scopes and techniques
///
/// # D3D12 Related Notes
/// - Samplers are extracted and filtered from bytecode, and used as static samplers in the pipeline state object.
/// - Dynamic textures are also extracted, and joined together with static textures in the `textures` array.
pub struct DynamicCore {
    pub stage: ShaderStage,

    data: SDynamicCore,

    pub samplers: Vec<(u32, vk::Sampler)>,
    pub textures: Vec<(u32, ResolvedTextureSource)>,
    pub uavs: Vec<(u32, UavSource)>,
    has_dynamic_textures: bool,

    pub bindless_textures: Vec<(u32, ResolvedTextureSource)>,
    pub bindless_uavs: Vec<(u32, UavSource)>,

    pub initial_constants: Vec<Vec4>,
    pub cbuffer_size: usize,

    pub data_sources: ExpressionDataSource,

    expression_access: ExpressionAccess,
    expression_cache: RwLock<ExpressionCache>,
    cache_enabled: AtomicBool,
    cache_frame: AtomicUsize,
    constants_hash: AtomicU64,
}

impl DynamicCore {
    pub fn new(
        gpu: &Gpu,
        asset_manager: &Arc<AssetManager>,
        data: SDynamicCore,
        stage: ShaderStage,
    ) -> anyhow::Result<Self> {
        let mut core = Self {
            stage,
            data,
            samplers: Vec::new(),
            textures: Vec::new(),
            uavs: Vec::new(),
            initial_constants: Vec::new(),
            cbuffer_size: 0,
            data_sources: ExpressionDataSource::empty(),
            expression_access: ExpressionAccess::default(),
            expression_cache: RwLock::new(ExpressionCache::default()),
            cache_enabled: AtomicBool::new(true),
            cache_frame: AtomicUsize::new(usize::MAX),
            constants_hash: AtomicU64::new(0),
            has_dynamic_textures: false,
            bindless_textures: Vec::new(),
            bindless_uavs: Vec::new(),
        };

        let mut resources = DynamicCoreResources::extract(gpu, &core.data, stage)?;
        std::mem::swap(&mut resources.samplers, &mut core.samplers);
        std::mem::swap(&mut resources.uavs, &mut core.uavs);
        std::mem::swap(&mut resources.uavs_bindless, &mut core.bindless_uavs);

        let mut resolve_texture = |source| match source {
            TextureSource::Static(tag) => ResolvedTextureSource::Static(asset_manager.load(tag)),
            TextureSource::Dynamic {
                extern_index,
                offset,
            } => {
                core.has_dynamic_textures = true;
                ResolvedTextureSource::Dynamic {
                    extern_index,
                    offset,
                }
            }
        };
        let textures = resources
            .textures
            .into_iter()
            .map(|(slot, t)| (slot, resolve_texture(t)))
            .collect_vec();
        let bindless_textures = resources
            .textures_bindless
            .into_iter()
            .map(|(elem, t)| (elem, resolve_texture(t)))
            .collect_vec();
        core.textures = textures;
        core.bindless_textures = bindless_textures;

        let bindless_samplers: BindlessIndices = resources
            .samplers_bindless
            .iter()
            .map(|&(elem, sampler)| (elem, gpu.bindless().sampler_index(gpu, sampler)))
            .collect();

        core.data.bytecode =
            filter_bytecode_assignments(&core.data.bytecode).context("filtering bytecode")?;

        core.data_sources = get_data_access_from_bytecode(&core.data.bytecode)
            .context("getting data access from bytecode")?;
        core.expression_access =
            analyze_expression(&core.data.bytecode).context("analyzing expression access")?;
        core.cache_enabled
            .store(core.expression_access.cacheable, Ordering::Relaxed);

        core.initial_constants = if core.data.constant_buffer.is_some() {
            let entry = package_manager()
                .get_entry(core.data.constant_buffer)
                .context("Failed to get cbuffer tag entry")?;

            let data = package_manager().read_tag(entry.reference)?;
            let vec4s = bytemuck::cast_slice(&data);
            vec4s.to_vec()
        } else {
            let vec4s = &core.data.unk30;
            if vec4s.is_empty() {
                vec![]
            } else {
                vec4s.clone()
            }
        };

        let bindless_elements = bindless_samplers
            .iter()
            .map(|(elem, _)| *elem)
            .chain(core.bindless_textures.iter().map(|(elem, _)| *elem))
            .chain(core.bindless_uavs.iter().map(|(elem, _)| *elem));
        if let Some(max_elem) = bindless_elements.max() {
            if core.data.constant_buffer_slot < 0 {
                warn!(
                    "Dynamic core ({stage:?}) has bindless resources but no constant buffer to write their indices to"
                );
            }
            if core.initial_constants.len() <= max_elem as usize {
                core.initial_constants
                    .resize(max_elem as usize + 1, Vec4::ZERO);
            }
        }
        write_bindless_indices(&mut core.initial_constants, &bindless_samplers);

        core.cbuffer_size = core.initial_constants.len() * size_of::<Vec4>();
        core.recompute_constants_hash();

        Ok(core)
    }

    pub const fn cbuffer_slot(&self) -> i32 {
        self.data.constant_buffer_slot
    }

    pub fn recompute_constants_hash(&self) {
        let mut hasher = ahash::AHasher::default();
        hasher.write(bytemuck::cast_slice(&self.initial_constants));
        self.constants_hash
            .store(hasher.finish(), Ordering::Relaxed);
    }

    fn clear_cache_if_new_frame(&self, cmd: &CommandList) {
        let frame = cmd.gpu().frame_serial();
        if self.cache_frame.swap(frame, Ordering::Relaxed) != frame {
            let mut cache = self.expression_cache.write();
            cache.generation = cache.generation.wrapping_add(1).max(1);
        }
    }

    fn compute_cache_key(
        &self,
        cmd: &CommandList,
        object_channels: Option<&AHashMap<u32, ObjectChannel>>,
        cbuffer_size: usize,
        bindless_indices: &[(u32, u32)],
    ) -> Option<u64> {
        let mut hasher = ahash::AHasher::default();
        hasher.write_usize(cbuffer_size);
        hasher.write_u64(self.constants_hash.load(Ordering::Relaxed));
        hasher.write_u64(cmd.externs.base_generation());
        for &(elem, index) in bindless_indices {
            hasher.write_u32(elem);
            hasher.write_u32(index);
        }

        for read in &self.expression_access.local_extern_reads {
            if let Some((ptr, type_id)) = cmd
                .externs
                .get_local_value_ptr(read.index, read.byte_offset)
            {
                if type_id != read.type_id {
                    return None;
                }

                let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), read.size) };
                hasher.write(bytes);
            } else {
                if cmd.externs.has_local_override(read.index) {
                    return None;
                }
                hasher.write_u8(0);
            }
        }

        for &channel in &self.expression_access.object_channels {
            let value = object_channels
                .and_then(|channels| channels.get(&channel))
                .map_or(Vec4::ONE, |channel| channel.value);
            hasher.write(bytemuck::bytes_of(&value));
        }

        Some(hasher.finish())
    }

    fn cached_constant_address(&self, cache_key: u64) -> Option<u64> {
        let cache = self.expression_cache.read();
        let slot = &cache.slots[cache_key as usize & (EXPRESSION_CACHE_SLOTS - 1)];
        if slot.generation == cache.generation && slot.key == cache_key {
            slot.address.map(|addr| addr.get())
        } else {
            None
        }
    }

    fn store_constant_address(&self, cache_key: u64, address: u64) {
        let mut cache = self.expression_cache.write();
        let generation = cache.generation;
        let slot = &mut cache.slots[cache_key as usize & (EXPRESSION_CACHE_SLOTS - 1)];
        if slot.generation == generation && slot.key == cache_key {
            slot.address = NonZeroU64::new(address);
        } else {
            slot.generation = generation;
            slot.key = cache_key;
            slot.address = None;
        }
    }

    fn evaluate_constants(
        &self,
        cmd: &CommandList,
        object_channels: Option<&AHashMap<u32, ObjectChannel>>,
        cache_key: Option<u64>,
        cbuffer_size: usize,
        bindless_indices: &[(u32, u32)],
    ) -> anyhow::Result<u64> {
        let mut buffer = cmd
            .gpu()
            .frame()
            .upload
            .alloc_slice(cbuffer_size)
            .context("allocating cbuffer")?;
        let address = buffer.virtual_address();
        let out: &mut [Vec4] = bytemuck::cast_slice_mut(buffer.as_mut_slice());

        let (initial, extra) = out.split_at_mut(self.initial_constants.len().min(out.len()));
        initial.copy_from_slice(&self.initial_constants[..initial.len()]);
        extra.fill(Vec4::ZERO);
        let mut interpreter = InterpreterState::new(&self.data.bytecode).with_externs(&cmd.externs);
        if let Some(object_channels) = object_channels {
            interpreter = interpreter.with_object_channels(object_channels);
        }

        let result = interpreter.evaluate(&self.data.bytecode_constants, out);
        write_bindless_indices(out, bindless_indices);

        match result {
            Ok(()) => {
                if let Some(cache_key) = cache_key {
                    self.store_constant_address(cache_key, address);
                }
            }
            Err(e) => {
                error!("Failed to evaluate expression bytecode: {:?}", e);

                let bytecode_listing = match expression_vm::disassemble(&self.data.bytecode) {
                    Ok(ops) => ops.into_iter().map(|v| format!("    {v}")).join("\n"),
                    Err(e) => {
                        format!("Failed to disassemble bytecode: {e:?}")
                    }
                };
                debug!("Bytecode:\n{}", bytecode_listing);

                if interpreter.ip < self.data.bytecode.len() {
                    // Patch the bytecode to disable the expression
                    unsafe {
                        self.data
                            .bytecode
                            .as_ptr()
                            .add(interpreter.ip)
                            .cast_mut()
                            .write(expression_vm::opcodes::Opcode::ExtReturn as u8);
                    }
                }

                self.cache_enabled.store(false, Ordering::Relaxed);
                let mut cache = self.expression_cache.write();
                cache.generation = cache.generation.wrapping_add(1).max(1);
            }
        }

        Ok(address)
    }

    #[profiling::function]
    pub fn prepare(
        &self,
        cmd: &mut CommandList,
        object_channels: Option<&AHashMap<u32, ObjectChannel>>,
    ) -> anyhow::Result<()> {
        self.prepare_with_overrides(cmd, object_channels, &[])
    }

    pub fn prepare_with_overrides(
        &self,
        cmd: &mut CommandList,
        object_channels: Option<&AHashMap<u32, ObjectChannel>>,
        overrides: &[(u32, u32)],
    ) -> anyhow::Result<()> {
        if self.data.constant_buffer_slot >= 0 {
            self.clear_cache_if_new_frame(cmd);
            let varying_object_channels = object_channels.is_some_and(|channels| {
                self.expression_access
                    .object_channels
                    .iter()
                    .any(|channel| channels.contains_key(channel))
            });
            let mut bindless_indices = self.resolve_bindless_indices(cmd);
            bindless_indices.extend_from_slice(overrides);
            let cbuffer_size = overrides
                .iter()
                .map(|&(elem, _)| (elem as usize + 1) * size_of::<Vec4>())
                .fold(self.cbuffer_size, usize::max);

            let cache_key = (self.cache_enabled.load(Ordering::Relaxed)
                && !varying_object_channels)
                .then(|| {
                    self.compute_cache_key(cmd, object_channels, cbuffer_size, &bindless_indices)
                })
                .flatten();

            let gpu = cmd.gpu();
            gpu.num_cbuffer_prepares.fetch_add(1, Ordering::Relaxed);
            let cached_address = cache_key.and_then(|key| self.cached_constant_address(key));
            let address = if let Some(address) = cached_address {
                gpu.num_expression_cache_hits
                    .fetch_add(1, Ordering::Relaxed);
                address
            } else {
                if cache_key.is_some() {
                    gpu.num_expression_cache_misses
                        .fetch_add(1, Ordering::Relaxed);
                } else {
                    gpu.num_expression_cache_bypasses
                        .fetch_add(1, Ordering::Relaxed);
                }
                self.evaluate_constants(
                    cmd,
                    object_channels,
                    cache_key,
                    cbuffer_size,
                    &bindless_indices,
                )?
            };

            cmd.set_shader_constant_buffer_view(
                self.stage,
                self.data.constant_buffer_slot as u32,
                Some(ConstantBufferView {
                    addr: address,
                    size: cbuffer_size as u64,
                }),
            );
        }

        for (slot, sampler) in self.samplers.iter() {
            cmd.set_shader_sampler(self.stage, *slot, Some(*sampler));
        }

        for (slot, uav) in self.uavs.iter() {
            match uav {
                UavSource::Dynamic {
                    extern_index,
                    offset,
                } => {
                    if let Some(view) = cmd
                        .externs
                        .get_extern_value::<Uav>(*extern_index, *offset as usize)
                        .and_then(|u| u.get_uav())
                    {
                        cmd.set_unordered_access_view(self.stage, *slot, Some(view));
                    }
                }
            }
        }

        for (slot, texture) in self.textures.iter() {
            match texture {
                ResolvedTextureSource::Static(handle) => {
                    handle
                        .get_ref(|v| cmd.set_shader_resource_view(self.stage, *slot, Some(v.view)));
                }
                ResolvedTextureSource::Dynamic {
                    extern_index,
                    offset,
                } => {
                    let srv = resolve_extern_srv(cmd, *extern_index, *offset);
                    cmd.set_shader_resource_view(self.stage, *slot, srv);
                }
            }
        }

        Ok(())
    }

    fn resolve_bindless_indices(&self, cmd: &CommandList) -> BindlessIndices {
        let gpu = cmd.gpu();
        let heap = gpu.bindless();

        let textures = self.bindless_textures.iter().map(|(elem, texture)| {
            let view = match texture {
                ResolvedTextureSource::Static(handle) => handle.get_ref(|t| t.view),
                ResolvedTextureSource::Dynamic {
                    extern_index,
                    offset,
                } => resolve_extern_srv(cmd, *extern_index, *offset),
            };
            let index = view.map_or(FALLBACK_SLOT, |view| heap.sampled_image_index(gpu, view));
            (*elem, index)
        });

        let uavs = self.bindless_uavs.iter().map(|(elem, uav)| {
            let view = match uav {
                UavSource::Dynamic {
                    extern_index,
                    offset,
                } => cmd
                    .externs
                    .get_extern_value::<Uav>(*extern_index, *offset as usize)
                    .and_then(|u| u.get_uav()),
            };
            let index = view.map_or(FALLBACK_SLOT, |view| heap.storage_image_index(gpu, view));
            (*elem, index)
        });

        textures.chain(uavs).collect()
    }

    pub fn all_textures_loaded(&self) -> bool {
        self.textures
            .iter()
            .chain(&self.bindless_textures)
            .all(|(_, tex)| {
                if let ResolvedTextureSource::Static(handle) = tex {
                    handle.is_loaded()
                } else {
                    true
                }
            })
    }

    /// Does this dynamic core resolve dynamic textures?
    ///
    /// **Note: Techniques may have manually bound textures that aren't referenced by the dynamic core (eg. terrain dyemap)**
    pub const fn has_dynamic_textures(&self) -> bool {
        self.has_dynamic_textures
    }
}

fn write_bindless_indices(constants: &mut [Vec4], indices: &[(u32, u32)]) {
    let words: &mut [u32] = bytemuck::cast_slice_mut(constants);
    for &(elem, index) in indices {
        if let Some(x) = words.get_mut(elem as usize * 4) {
            *x = index;
        }
    }
}
fn resolve_extern_srv(
    cmd: &CommandList,
    extern_index: ExternIndex,
    offset: u32,
) -> Option<vk::ImageView> {
    let value = cmd
        .externs
        .get_extern_value::<TextureView>(extern_index, offset as usize);
    if let Some(view) = value.and_then(|v| v.get_srv()) {
        return Some(view);
    }

    match cmd.gpu().magic_textures.get_texture(
        cmd.gpu(),
        (extern_index, offset),
        extern_filler(extern_index, offset),
    ) {
        Ok(srv) => Some(srv),
        Err(e) => {
            error!("Failed to create magic texture for {extern_index:?}+0x{offset:X}: {e:?}");
            None
        }
    }
}

#[rustfmt::skip]
const fn extern_filler(index: ExternIndex, offset: u32) -> Option<([u8; 4], u32, u32, u32)> {
    match (index, offset) {
        //                                          fill color               w  h  d
        (ExternIndex::ShadowMask, _)      => Some(([0xFF, 0xFF, 0xFF, 0xFF], 4, 4, 1)),
        (ExternIndex::Atmosphere, 0x80)   => Some(([0xFF, 0xFF, 0xFF, 0xFF], 4, 4, 1)),
        (ExternIndex::Atmosphere, 0xC0)   => Some(([0xFF, 0xFF, 0xFF, 0xFF], 4, 4, 1)), // Sky cloud hemisphere mask/map
        (ExternIndex::Atmosphere, 0xF0)   => Some(([0x00, 0x00, 0x00, 0xFF], 4, 4, 1)),
        (ExternIndex::Atmosphere, 0x108)   => Some(([0xFF, 0xFF, 0xFF, 0xFF], 4, 4, 4)),
        (ExternIndex::Atmosphere, _)      => Some(([0x00, 0x00, 0x00, 0xFF], 4, 4, 1)),

        (ExternIndex::Water, 0x08)        => Some(([0x00, 0x00, 0x00, 0x00], 4, 4, 1)),
        (ExternIndex::Water, 0x18)        => Some(([0xFF, 0x00, 0x00, 0x00], 4, 4, 1)), // only the red channel seems to be significant
        (ExternIndex::Water, 0x28)        => Some(([0x7F, 0x7F, 0x00, 0x00], 4, 4, 1)), // RG texture, some UV offset, 0.5 is neutral
        // // (ExternIndex::Water, 0x18)        => Some(([0x7F, 0x7F, 0x00, 0x00], 4, 4, 1)),
        // // (ExternIndex::Water, 0x28)        => Some(([0x7F, 0x7F, 0x00, 0x00], 4, 4, 1)),

        // (ExternIndex::SoftDeform, 0x08)   => Some(([0xFF, 0xFF, 0xFF, 0xFF], 4, 4, 1)),

        // // 0x18-0x38 are Light probes
        // (ExternIndex::Transparent, 0x18)  => Some(([0x00, 0x00, 0x00, 0xFF], 4, 4, 4)),
        // (ExternIndex::Transparent, 0x28)  => Some(([0x00, 0x00, 0x00, 0xFF], 4, 4, 4)),
        // (ExternIndex::Transparent, 0x30)  => Some(([0x00, 0x00, 0x00, 0xFF], 4, 4, 4)),
        // (ExternIndex::Transparent, 0x38)  => Some(([0x00, 0x00, 0x00, 0xFF], 4, 4, 4)),

        // (ExternIndex::Transparent, 0x40)  => Some(([0xFF, 0x00, 0x00, 0xFF], 4, 4, 4)),
        // (ExternIndex::Transparent, 0x78)  => Some(([0x00, 0x00, 0x00, 0x00], 4, 4, 4)),
        // (ExternIndex::Transparent, 0x48)  => Some(([0x00, 0x00, 0x00, 0x00], 4, 4, 1)),
        // // might be depth/angle lookup?
        // (ExternIndex::Transparent, 0x00)  => Some(([0x00, 0x00, 0x00, 0x00], 4, 4, 1)),
        // (ExternIndex::Transparent, 0x20)  => Some(([0x1F, 0xFF, 0xFF, 0xFF], 4, 4, 1)),
        // (ExternIndex::Transparent, 0x50)  => Some(([0xFF, 0x1F, 0xFF, 0xFF], 4, 4, 1)),
        // (ExternIndex::Transparent, _)     => Some(([0x00, 0x00, 0x00, 0xFF], 4, 4, 1)),

        (ExternIndex::Transparent, 0) => Some(([0x00, 0x00, 0x00, 0x00], 4, 4, 1)),
        (ExternIndex::Transparent, 0x28) => Some(([0xFF, 0x00, 0x00, 0xFF], 4, 4, 1)),
        (ExternIndex::Transparent, 0x30) => Some(([0x00, 0xFF, 0x00, 0xFF], 4, 4, 1)),
        (ExternIndex::Transparent, 0x38) => Some(([0x00, 0x00, 0xFF, 0xFF], 4, 4, 1)),
        (ExternIndex::Transparent, 0x40) => Some(([0xFF, 0xFF, 0xFF, 0xFF], 4, 4, 1)),
        (ExternIndex::Transparent, 0x50) => Some(([0x00, 0x00, 0x00, 0x00], 4, 4, 1)),
        (ExternIndex::Transparent, _) => Some(([0x00, 0x00, 0x00, 0xFF], 4, 4, 1)),

        (ExternIndex::VolumetricsPass, _) => Some(([0x00, 0x00, 0x00, 0xFF], 4, 4, 1)),
        _ => None,
    }
}

pub enum TextureSource {
    Static(WideHash),
    Dynamic {
        extern_index: ExternIndex,
        offset: u32,
    },
}

/// Resources extracted from dynamic core
pub struct DynamicCoreResources {
    pub samplers: Vec<(u32, vk::Sampler)>,
    pub samplers_bindless: Vec<(u32, vk::Sampler)>,
    pub textures: Vec<(u32, TextureSource)>,
    pub uavs: Vec<(u32, UavSource)>,
    pub textures_bindless: Vec<(u32, TextureSource)>,
    pub uavs_bindless: Vec<(u32, UavSource)>,
}

impl DynamicCoreResources {
    pub fn extract(gpu: &Gpu, core: &SDynamicCore, _stage: ShaderStage) -> anyhow::Result<Self> {
        let mut res = Self {
            samplers: Vec::new(),
            textures: Vec::new(),
            uavs: Vec::new(),
            samplers_bindless: Vec::new(),
            textures_bindless: Vec::new(),
            uavs_bindless: Vec::new(),
        };

        res.textures.extend(
            core.textures
                .iter()
                .filter(|t| t.slot <= 32)
                .map(|t| (t.slot, TextureSource::Static(t.texture))),
        );

        let mut sampler_tags_bindless = Vec::new();

        extract_textures_and_samplers(
            &core.bytecode,
            &core.samplers,
            &mut sampler_tags_bindless,
            &mut res,
        )?;

        let mut sampler_cache = gpu.sampler_cache.lock();
        for (slot, tag) in sampler_tags_bindless {
            let sampler_entry = package_manager()
                .get_entry(tag)
                .context("missing entry for sampler")?;
            let data = package_manager()
                .read_tag(sampler_entry.reference)
                .context("reading sampler")?;
            let desc: D3D12SamplerDesc = unsafe { data.as_ptr().cast::<D3D12SamplerDesc>().read() };
            let sampler = sampler_cache
                .entry(desc.clone())
                .or_insert_with(|| unsafe { gpu.create_sampler(&desc.to_vk(), None).unwrap() });

            res.samplers_bindless.push((slot, *sampler));
        }

        Ok(res)
    }
}

fn extract_textures_and_samplers(
    bytecode: &[u8],
    resources: &[SBytecodeReference],
    samplers_bindless: &mut Vec<(u32, TagHash)>,
    out: &mut DynamicCoreResources,
) -> anyhow::Result<()> {
    let mut last_sampler = None;
    let mut last_texture = None;
    let mut last_uav = None;

    let bytecode = OpcodeIterator::new(bytecode);
    for op in bytecode {
        let (op, ptr) = op?;

        match op {
            Opcode::PushSamplerStateResource => {
                let index = u16::from_le_bytes([ptr[0], ptr[1]]) as usize;
                let res = resources.get(index).context("Invalid resource index")?;
                let WideHash::Hash32(sampler) = res.resource else {
                    anyhow::bail!("Resource {index} is not a sampler")
                };
                last_sampler = Some(sampler);
            }
            Opcode::PopSamplerStateBindless => {
                let bindless_index_slot = u16::from_le_bytes([ptr[0], ptr[1]]);
                let sampler = last_sampler
                    .take()
                    .context("Sampler state was not pushed")?;
                samplers_bindless.push((bindless_index_slot as u32, sampler));
            }
            Opcode::PushExternInputTextureView => {
                let extern_id = ExternIndex::try_from(ptr[0])
                    .ok()
                    .context("Invalid extern index")?;
                let offset = ptr[1] as u32 * 8;
                last_texture = Some(TextureSource::Dynamic {
                    extern_index: extern_id,
                    offset,
                });
            }
            Opcode::PushTextureResource => {
                let index = u16::from_le_bytes([ptr[0], ptr[1]]) as usize;
                let res = resources.get(index).context("Invalid resource index")?;
                let WideHash::Hash64(texture) = res.resource else {
                    anyhow::bail!("Resource {index} is not a texture")
                };
                last_texture = Some(TextureSource::Static(WideHash::Hash64(texture)));
            }
            Opcode::PopTextureView => {
                let slot = ptr[0] & 0x1F;
                let texture = last_texture.take().context("Texture view was not pushed")?;
                out.textures.push((slot as u32, texture));
            }
            Opcode::PopBufferBindless => {
                let texture = last_texture.take().context("Texture view was not pushed")?;
                let _unk0 = ptr[0];
                let bindless_index_slot = u16::from_le_bytes([ptr[1], ptr[2]]);
                out.textures_bindless
                    .push((bindless_index_slot as u32, texture));
            }
            Opcode::PopTextureViewBindless => {
                let texture = last_texture.take().context("Texture view was not pushed")?;
                let _unk0 = ptr[0];
                let bindless_index_slot = u16::from_le_bytes([ptr[1], ptr[2]]);
                out.textures_bindless
                    .push((bindless_index_slot as u32, texture));
            }
            Opcode::Unknown0x67 => {
                let _texture = last_texture.take().context("Texture view was not pushed")?;
                // ???
                warn!("Stubbed: Unknown0x67. (input=texture output=nothing/???)");
            }
            Opcode::PushExternInputUav => {
                let extern_id = ExternIndex::try_from(ptr[0])
                    .ok()
                    .context("Invalid extern index")?;
                let offset = ptr[1] as u32 * 8;
                last_uav = Some(UavSource::Dynamic {
                    extern_index: extern_id,
                    offset,
                });
            }
            Opcode::PopUav => {
                let slot = ptr[0] & 0x1F;
                let uav = last_uav.take().context("UAV was not pushed")?;
                out.uavs.push((slot as u32, uav));
            }
            Opcode::PopUavBindless => {
                let uav = last_uav.take().context("UAV was not pushed")?;
                let _unk0 = ptr[0];
                let bindless_index_slot = u16::from_le_bytes([ptr[1], ptr[2]]);
                out.uavs_bindless.push((bindless_index_slot as u32, uav));
            }
            _ => {
                anyhow::ensure!(
                    last_sampler.is_none() && last_texture.is_none() && last_uav.is_none(),
                    "Malformed bytecode. Sampler/texture/uav was acquired but not assigned"
                );
            }
        }
    }

    Ok(())
}

fn filter_bytecode_assignments(original: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut new = Vec::with_capacity(original.len());

    let mut offset = 0;
    let bytecode = OpcodeIterator::new(original);
    for op in bytecode {
        let (op, _) = op?;

        if matches!(
            op,
            Opcode::PushSamplerStateResource
                | Opcode::PushTextureResource
                | Opcode::PopSamplerStateBindless
                | Opcode::PushExternInputTextureView
                | Opcode::PopTextureView
                | Opcode::PushExternInputUav
                | Opcode::PopUav
                | Opcode::PopUavBindless
                | Opcode::PopTextureViewBindless
                | Opcode::PopBufferBindless
                | Opcode::Unknown0x67
        ) {
            offset += op.size();
            continue;
        }

        new.extend_from_slice(&original[offset..offset + op.size()]);

        offset += op.size();
    }

    Ok(new)
}
