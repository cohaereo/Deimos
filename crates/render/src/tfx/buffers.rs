use std::sync::Arc;

use anyhow::Context;
use ash::vk;

use crate::gpu::{
    Gpu,
    render_target::{DepthBuffer, RenderTarget, StorageImage},
};

pub struct Gbuffer {
    pub albedo: RenderTarget,
    pub normal: RenderTarget,
    pub normal_read: RenderTarget,
    pub rt3: RenderTarget,
    pub rt4: RenderTarget,

    pub depth: DepthBuffer,
    pub depth_read: DepthBuffer,

    pub uber_depth_half: RenderTarget,
    pub uber_depth_quarter: RenderTarget,
    pub uber_depth_eighth: RenderTarget,
}

impl Gbuffer {
    const NORMAL_FORMAT: vk::Format = vk::Format::A2B10G10R10_UNORM_PACK32;
    // const NORMAL_FORMAT: vk::Format = vk::Format::R16G16B16A16_SFLOAT;

    pub fn new(gpu: &Arc<Gpu>, resolution: (u32, u32)) -> anyhow::Result<Self> {
        Ok(Self {
            albedo: RenderTarget::new(
                gpu,
                "deferred_albedo",
                vk::Format::R8G8B8A8_UNORM,
                vk::Format::R8G8B8A8_UNORM,
                resolution,
            )
            .context("allocating render target")?,
            normal: RenderTarget::new(
                gpu,
                "deferred_normal",
                Self::NORMAL_FORMAT,
                Self::NORMAL_FORMAT,
                resolution,
            )
            .context("allocating render target")?,
            normal_read: RenderTarget::new(
                gpu,
                "deferred_normal_read",
                Self::NORMAL_FORMAT,
                Self::NORMAL_FORMAT,
                resolution,
            )
            .context("allocating render target")?,
            rt3: RenderTarget::new(
                gpu,
                "deferred_rt3",
                vk::Format::R8G8B8A8_UNORM,
                vk::Format::R8G8B8A8_UNORM,
                resolution,
            )
            .context("allocating render target")?,
            rt4: RenderTarget::new(
                gpu,
                "deferred_horizontal_coordinates",
                vk::Format::R32G32_SFLOAT,
                vk::Format::R32G32_SFLOAT,
                resolution,
            )
            .context("allocating render target")?,
            depth: DepthBuffer::new(gpu, resolution).context("allocating depth buffer")?,
            depth_read: DepthBuffer::new(gpu, resolution).context("allocating depth buffer")?,
            uber_depth_half: RenderTarget::new_storage(
                gpu,
                "uber_depth_half",
                vk::Format::R16G16_SFLOAT,
                vk::Format::R16G16_SFLOAT,
                (resolution.0.div_ceil(2), resolution.1.div_ceil(2)),
            )
            .context("allocating render target")?,
            uber_depth_quarter: RenderTarget::new_storage(
                gpu,
                "uber_depth_quarter",
                vk::Format::R16G16_SFLOAT,
                vk::Format::R16G16_SFLOAT,
                (resolution.0.div_ceil(4), resolution.1.div_ceil(4)),
            )
            .context("allocating render target")?,
            uber_depth_eighth: RenderTarget::new_storage(
                gpu,
                "uber_depth_eighth",
                vk::Format::R16G16_SFLOAT,
                vk::Format::R16G16_SFLOAT,
                (resolution.0.div_ceil(8), resolution.1.div_ceil(8)),
            )
            .context("allocating render target")?,
        })
    }

    pub fn transition(
        &mut self,
        cmd: &vk::CommandBuffer,
        new_state: (vk::ImageLayout, vk::PipelineStageFlags, vk::AccessFlags),
    ) {
        self.albedo.transition(cmd, new_state);
        self.normal.transition(cmd, new_state);
        self.rt3.transition(cmd, new_state);
        self.rt4.transition(cmd, new_state);
    }
}

pub struct LightBuffer {
    pub light_diffuse: RenderTarget,
    pub light_specular: RenderTarget,
    pub light_specular_ibl: RenderTarget,
    pub distortion: RenderTarget,

    pub sky_mask: RenderTarget,
    pub sky_lookup_near: RenderTarget,
    pub sky_lookup_far: RenderTarget,

    pub volumetrics_rt0: RenderTarget,
    pub volumetrics_rt1: RenderTarget,
    pub volumetrics_rt2: RenderTarget,
    pub volumetrics_rt3: RenderTarget,

    pub volumetrics_upres: RenderTarget,
}

impl LightBuffer {
    pub fn new(gpu: &Arc<Gpu>, resolution: (u32, u32)) -> anyhow::Result<Self> {
        let [
            volumetrics_rt0,
            volumetrics_rt1,
            volumetrics_rt2,
            volumetrics_rt3,
        ] = std::array::from_fn(|i| {
            RenderTarget::new(
                gpu,
                &format!("volumetrics_{i}"),
                vk::Format::R16G16B16A16_SFLOAT,
                vk::Format::R16G16B16A16_SFLOAT,
                (resolution.0.div_ceil(8), resolution.1.div_ceil(8)),
            )
            .context("allocating render target")
        });

        Ok(Self {
            light_diffuse: RenderTarget::new(
                gpu,
                "light_diffuse",
                vk::Format::B10G11R11_UFLOAT_PACK32,
                vk::Format::B10G11R11_UFLOAT_PACK32,
                resolution,
            )
            .context("allocating render target")?,
            light_specular: RenderTarget::new(
                gpu,
                "light_specular",
                vk::Format::B10G11R11_UFLOAT_PACK32,
                vk::Format::B10G11R11_UFLOAT_PACK32,
                resolution,
            )
            .context("allocating render target")?,
            light_specular_ibl: RenderTarget::new(
                gpu,
                "light_specular_ibl",
                vk::Format::B10G11R11_UFLOAT_PACK32,
                vk::Format::B10G11R11_UFLOAT_PACK32,
                resolution,
            )
            .context("allocating render target")?,
            distortion: RenderTarget::new(
                gpu,
                "distortion",
                vk::Format::R8G8B8A8_UNORM,
                vk::Format::R8G8B8A8_UNORM,
                resolution,
            )
            .context("allocating render target")?,

            sky_mask: RenderTarget::new(
                gpu,
                "sky_mask",
                vk::Format::R8_UNORM,
                vk::Format::R8_UNORM,
                (resolution.0.div_ceil(2), resolution.1.div_ceil(2)),
            )
            .context("allocating render target")?,
            sky_lookup_near: RenderTarget::new(
                gpu,
                "sky_lookup_near",
                vk::Format::R16G16B16A16_SFLOAT,
                vk::Format::R16G16B16A16_SFLOAT,
                (resolution.0.div_ceil(2), resolution.1.div_ceil(2)),
            )
            .context("allocating render target")?,
            sky_lookup_far: RenderTarget::new(
                gpu,
                "sky_lookup_far",
                vk::Format::R16G16B16A16_SFLOAT,
                vk::Format::R16G16B16A16_SFLOAT,
                (resolution.0.div_ceil(2), resolution.1.div_ceil(2)),
            )
            .context("allocating render target")?,

            volumetrics_rt0: volumetrics_rt0?,
            volumetrics_rt1: volumetrics_rt1?,
            volumetrics_rt2: volumetrics_rt2?,
            volumetrics_rt3: volumetrics_rt3?,
            volumetrics_upres: RenderTarget::new(
                gpu,
                "volumetrics_upres",
                vk::Format::R16G16B16A16_SFLOAT,
                vk::Format::R16G16B16A16_SFLOAT,
                (resolution.0.div_ceil(2), resolution.1.div_ceil(2)),
            )
            .context("allocating render target")?,
        })
    }

    pub fn transition(
        &mut self,
        cmd: &vk::CommandBuffer,
        new_state: (vk::ImageLayout, vk::PipelineStageFlags, vk::AccessFlags),
    ) {
        self.light_diffuse.transition(cmd, new_state);
        self.light_specular.transition(cmd, new_state);
        self.light_specular_ibl.transition(cmd, new_state);
    }
}
