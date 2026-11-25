use std::sync::Arc;

use ash::vk;
use deimos_data::tfx::{FixedFunctionState, ShaderStage};
use glam::Vec4;

use crate::{
    gpu::{
        Gpu,
        alloc::{AllocCategory, ImageAllocDesc, image::Image},
        command_buffer::{IMAGE_STATE_COMPUTE_READ, IMAGE_STATE_COMPUTE_STORAGE},
        command_list::CommandList,
    },
    renderer::{Renderer, fullscreen_pass::FullscreenPass, next_builtin_shader_handle},
};
use lazy_static::lazy_static;
use tiger_pkg::TagHash;

lazy_static! {
    static ref APPLY_VERTEX_SHADER: TagHash = next_builtin_shader_handle();
    static ref APPLY_PIXEL_SHADER: TagHash = next_builtin_shader_handle();
}

const APPLY_VERTEX_BYTECODE: &[u8] = include_bytes!("../../builtin/shaders/gtao_apply.vs.dxil");
const APPLY_PIXEL_BYTECODE: &[u8] = include_bytes!("../../builtin/shaders/gtao_apply.ps.dxil");

const DEPTH_MIP_LEVELS: u32 = 5;

#[derive(Clone, Copy, Debug)]
pub struct GtaoSettings {
    pub enabled: bool,
    pub radius: f32,
    pub intensity: f32,
}

impl Default for GtaoSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            radius: 0.5,
            intensity: 1.0,
        }
    }
}

struct StorageImage {
    image: Image,
    view: vk::ImageView,
}

impl StorageImage {
    fn new(
        gpu: &Arc<Gpu>,
        name: &str,
        format: vk::Format,
        (width, height): (u32, u32),
    ) -> anyhow::Result<Self> {
        let image = gpu.alloc_image(&ImageAllocDesc {
            name,
            image_type: vk::ImageType::TYPE_2D,
            format,
            extent: vk::Extent3D {
                width,
                height,
                depth: 1,
            },
            mip_levels: 1,
            array_layers: 1,
            samples: vk::SampleCountFlags::TYPE_1,
            tiling: vk::ImageTiling::OPTIMAL,
            usage: vk::ImageUsageFlags::STORAGE
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_DST,
            sharing_mode: vk::SharingMode::EXCLUSIVE,
            initial_layout: vk::ImageLayout::UNDEFINED,
            location: gpu_allocator::MemoryLocation::GpuOnly,
            category: AllocCategory::RenderTarget,
        })?;

        let view = unsafe {
            gpu.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image.vk_image())
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(format)
                    .subresource_range(
                        vk::ImageSubresourceRange::default()
                            .aspect_mask(vk::ImageAspectFlags::COLOR)
                            .layer_count(1)
                            .level_count(1),
                    ),
                None,
            )
        }?;

        Ok(Self { image, view })
    }
}

fn create_view(
    gpu: &Arc<Gpu>,
    image: vk::Image,
    format: vk::Format,
    base_mip: u32,
    level_count: u32,
) -> anyhow::Result<vk::ImageView> {
    unsafe {
        Ok(gpu.create_image_view(
            &vk::ImageViewCreateInfo::default()
                .image(image)
                .view_type(vk::ImageViewType::TYPE_2D)
                .format(format)
                .subresource_range(
                    vk::ImageSubresourceRange::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .base_mip_level(base_mip)
                        .level_count(level_count)
                        .layer_count(1),
                ),
            None,
        )?)
    }
}

pub struct GtaoRenderer {
    pub settings: GtaoSettings,

    parent: Arc<Renderer>,
    resolution: (u32, u32),

    apply: FullscreenPass,

    working_depth: Image,
    depth_mip_views: [vk::ImageView; DEPTH_MIP_LEVELS as usize],
    depth_full_view: vk::ImageView,

    working_edges: StorageImage,
    working_ao: Image,
    working_ao_uav: vk::ImageView,
    final_ao: StorageImage,

    stencil_dummy: StorageImage,
}

impl GtaoRenderer {
    pub fn new(parent: &Arc<Renderer>, resolution: (u32, u32)) -> anyhow::Result<Self> {
        let gpu = &parent.gpu;

        let mut cache = gpu.pipeline_cache.write();
        cache.register_builtin_shader_module(*APPLY_VERTEX_SHADER, APPLY_VERTEX_BYTECODE);
        cache.register_builtin_shader_module(*APPLY_PIXEL_SHADER, APPLY_PIXEL_BYTECODE);
        drop(cache);

        let apply = FullscreenPass::new(
            gpu,
            *APPLY_VERTEX_SHADER,
            *APPLY_PIXEL_SHADER,
            APPLY_VERTEX_BYTECODE,
            APPLY_PIXEL_BYTECODE,
        )?;

        let (width, height) = resolution;
        let working_depth = gpu.alloc_image(&ImageAllocDesc {
            name: "gtao_working_depth",
            image_type: vk::ImageType::TYPE_2D,
            format: vk::Format::R32_SFLOAT,
            extent: vk::Extent3D {
                width,
                height,
                depth: 1,
            },
            mip_levels: DEPTH_MIP_LEVELS,
            array_layers: 1,
            samples: vk::SampleCountFlags::TYPE_1,
            tiling: vk::ImageTiling::OPTIMAL,
            usage: vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::SAMPLED,
            sharing_mode: vk::SharingMode::EXCLUSIVE,
            initial_layout: vk::ImageLayout::UNDEFINED,
            location: gpu_allocator::MemoryLocation::GpuOnly,
            category: AllocCategory::RenderTarget,
        })?;

        let mut depth_mip_views = [vk::ImageView::null(); DEPTH_MIP_LEVELS as usize];
        for (mip, view) in depth_mip_views.iter_mut().enumerate() {
            *view = create_view(
                gpu,
                working_depth.vk_image(),
                vk::Format::R32_SFLOAT,
                mip as u32,
                1,
            )?;
        }
        let depth_full_view = create_view(
            gpu,
            working_depth.vk_image(),
            vk::Format::R32_SFLOAT,
            0,
            DEPTH_MIP_LEVELS,
        )?;

        let working_ao = gpu.alloc_image(&ImageAllocDesc {
            name: "gtao_working_ao",
            image_type: vk::ImageType::TYPE_2D,
            format: vk::Format::R16G16B16A16_SFLOAT,
            extent: vk::Extent3D {
                width,
                height,
                depth: 1,
            },
            mip_levels: 1,
            array_layers: 1,
            samples: vk::SampleCountFlags::TYPE_1,
            tiling: vk::ImageTiling::OPTIMAL,
            usage: vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::SAMPLED,
            sharing_mode: vk::SharingMode::EXCLUSIVE,
            initial_layout: vk::ImageLayout::UNDEFINED,
            location: gpu_allocator::MemoryLocation::GpuOnly,
            category: AllocCategory::RenderTarget,
        })?;
        let working_ao_uav = create_view(
            gpu,
            working_ao.vk_image(),
            vk::Format::R16G16B16A16_SFLOAT,
            0,
            1,
        )?;
        let stencil_dummy = StorageImage::new(
            gpu,
            "gtao_stencil_dummy",
            vk::Format::R32G32B32A32_UINT,
            (1, 1),
        )?;

        Ok(Self {
            settings: GtaoSettings::default(),
            parent: parent.clone(),
            resolution,
            apply,
            working_depth,
            depth_mip_views,
            depth_full_view,
            working_edges: StorageImage::new(
                gpu,
                "gtao_working_edges",
                vk::Format::R8_UINT,
                resolution,
            )?,
            working_ao,
            working_ao_uav,
            final_ao: StorageImage::new(
                gpu,
                "gtao_final_ao",
                vk::Format::R32G32_SFLOAT,
                resolution,
            )?,
            stencil_dummy,
        })
    }

    pub const fn resolution(&self) -> (u32, u32) {
        self.resolution
    }

    pub fn run(
        &mut self,
        cmd: &mut CommandList,
        depth: vk::ImageView,
        normal: vk::ImageView,
        near: f32,
    ) -> anyhow::Result<()> {
        let gpu = cmd.gpu().clone();
        let (width, height) = self.resolution;
        let pixel_size = Vec4::new(
            width as f32,
            height as f32,
            1.0 / width as f32,
            1.0 / height as f32,
        );

        {
            let _scope = gpu.profiler_scope(cmd, "gtao_prefilter");
            let ext = &mut self.parent.externs.get_mut().xegtao_prefilter;
            ext.depth = depth.into();
            ext.stencil = self.stencil_dummy.view.into();
            ext.out_depth_mip0 = self.depth_mip_views[0].into();
            ext.out_depth_mip1 = self.depth_mip_views[1].into();
            ext.out_depth_mip2 = self.depth_mip_views[2].into();
            ext.out_depth_mip3 = self.depth_mip_views[3].into();
            ext.out_depth_mip4 = self.depth_mip_views[4].into();
            ext.packed_edges = self.working_edges.view.into();
            ext.viewport = pixel_size;
            ext.depth_linearize = Vec4::new(0.0, 0.325 / near, 0.0, 0.0);
            ext.effect_radius = self.settings.radius;
            ext.falloff_range = 0.615;

            self.working_depth.layout_barrier(
                cmd.native(),
                vk::ImageAspectFlags::COLOR,
                IMAGE_STATE_COMPUTE_STORAGE,
            );
            self.working_edges.image.layout_barrier(
                cmd.native(),
                vk::ImageAspectFlags::COLOR,
                IMAGE_STATE_COMPUTE_STORAGE,
            );

            self.parent
                .globals
                .compute
                .xegtao_prefilter
                .dispatch(cmd, [width.div_ceil(8), height.div_ceil(8), 1])?;

            self.working_depth.layout_barrier(
                cmd.native(),
                vk::ImageAspectFlags::COLOR,
                IMAGE_STATE_COMPUTE_READ,
            );
            self.working_edges.image.layout_barrier(
                cmd.native(),
                vk::ImageAspectFlags::COLOR,
                IMAGE_STATE_COMPUTE_READ,
            );
        }

        {
            let _scope = gpu.profiler_scope(cmd, "gtao_main");
            let ext = &mut self.parent.externs.get_mut().xegtao_main;
            ext.depth_mips = self.depth_full_view.into();
            ext.normals = normal.into();
            ext.out_ao = self.working_ao_uav.into();
            ext.viewport = pixel_size;
            ext.effect_radius = self.settings.radius;
            ext.falloff_range = 0.615;
            ext.thin_occluder_scale = 2.0;
            ext.sample_distribution_power = 2.0;
            ext.noise_index = 0.0;
            ext.intensity = self.settings.intensity;

            self.working_ao.layout_barrier(
                cmd.native(),
                vk::ImageAspectFlags::COLOR,
                IMAGE_STATE_COMPUTE_STORAGE,
            );

            self.parent
                .globals
                .compute
                .xegtao_main_high_quality
                .dispatch(cmd, [width.div_ceil(8), height.div_ceil(8), 1])?;

            self.working_ao.layout_barrier(
                cmd.native(),
                vk::ImageAspectFlags::COLOR,
                IMAGE_STATE_COMPUTE_READ,
            );
        }

        {
            let _scope = gpu.profiler_scope(cmd, "gtao_denoise");
            let ext = &mut self.parent.externs.get_mut().xegtao_denoise;
            ext.packed_edges = self.working_edges.view.into();
            ext.src_ao = self.working_ao_uav.into();
            ext.out_final = self.final_ao.view.into();
            ext.viewport = pixel_size;
            ext.denoise_blur_beta = 1.2;
            ext.intensity = self.settings.intensity;

            self.final_ao.image.layout_barrier(
                cmd.native(),
                vk::ImageAspectFlags::COLOR,
                IMAGE_STATE_COMPUTE_STORAGE,
            );

            self.parent
                .globals
                .compute
                .xegtao_denoise
                .dispatch(cmd, [width.div_ceil(8), height.div_ceil(8), 1])?;

            self.final_ao.image.layout_barrier(
                cmd.native(),
                vk::ImageAspectFlags::COLOR,
                IMAGE_STATE_COMPUTE_READ,
            );
        }

        Ok(())
    }

    pub const fn occlusion_view(&self) -> vk::ImageView {
        self.final_ao.view
    }

    pub fn apply(&self, cmd: &mut CommandList, scene_color: vk::ImageView) -> anyhow::Result<()> {
        cmd.set_shader_resource_view(ShaderStage::Pixel, 0, Some(scene_color));
        cmd.set_shader_resource_view(ShaderStage::Pixel, 1, Some(self.final_ao.view));

        let pipeline = self.apply.get_pipeline(cmd, FixedFunctionState::ZERO)?;
        self.apply.bind(cmd, pipeline)?;
        cmd.draw(0..4, 0..1);

        Ok(())
    }
}
