use std::sync::Arc;

use anyhow::Context;
use ash::vk;
use bytemuck::{Pod, Zeroable};
use deimos_data::tfx::{
    RenderStage, ShaderStage,
    features::{
        dynamic::RenderStageSubscription,
        terrain::{STerrain, TerrainDetailLevel},
    },
    geometry::AxisAlignedBBox,
};
use glam::Vec4;
use itertools::Itertools;
use tiger_parse::PackageManagerExt;
use tiger_pkg::TagHash;
use tiger_pkg::package_manager;

use crate::{
    asset::{Handle, index_buffer::IndexBuffer, texture::Texture, vertex_buffer::VertexBuffer},
    gpu::{bindless::FALLBACK_SLOT, buffer::ImmutableBuffer, command_list::CommandList},
    renderer::{
        Renderer,
        packet::{RenderPerFrameNode, RenderPerViewNode, SubmitNode, SubmitNodeContainer},
    },
    tfx::{scope::Scope, technique::Technique},
    visibility::ViewVisibility,
};

use super::{DETAIL_LOD_DISTANCE_RATIOS, FeatureRenderer, LOD_ENABLED, lod_for_sphere_with_ratios};

#[repr(C)]
#[derive(Default, Clone, Copy, Debug, Pod, Zeroable)]
pub struct TerrainPatchGroupConstants {
    offset: Vec4,
    texcoord_transform: Vec4,
    unk20: f32,
    unk24: f32,
    unk28: f32,
    ao_offset: u32,
    unk30: Vec4,
}

pub struct TerrainPatchesRenderer {
    terrain: STerrain,
    techniques: Vec<Handle<Technique>>,
    dyemaps: Vec<Handle<Texture>>,
    group_cbuffers: Vec<ImmutableBuffer>,
    terrain_scope: Arc<Scope>,

    technique_shadow: Handle<Technique>,
    technique_depth_only: Handle<Technique>,

    pub vertex0_buffer: Handle<VertexBuffer>,
    pub vertex1_buffer: Handle<VertexBuffer>,
    pub index_buffer: Handle<IndexBuffer>,

    pub thumb_vertex0_buffer: Handle<VertexBuffer>,
    pub thumb_vertex1_buffer: Handle<VertexBuffer>,
    pub thumb_index_buffer: Handle<IndexBuffer>,

    pub hash: TagHash,
    pub identifier: u64,
}

impl TerrainPatchesRenderer {
    pub fn load(renderer: &Renderer, hash: TagHash, identifier: u64) -> anyhow::Result<Box<Self>> {
        let terrain: STerrain = package_manager().read_tag_struct(hash)?;

        let assets = &renderer.asset_manager;
        let dyemaps = terrain
            .mesh_groups
            .iter()
            .map(|group| assets.load(group.dyemap))
            .collect();

        let techniques = terrain
            .mesh_parts
            .iter()
            .map(|part| assets.load(part.technique))
            .collect_vec();

        let group_cbuffers = terrain
            .mesh_groups
            .iter()
            .map(|group| {
                let offset = Vec4::new(
                    terrain.unk30.x,
                    terrain.unk30.y,
                    terrain.unk30.z,
                    terrain.unk30.w,
                );

                let texcoord_transform =
                    Vec4::new(group.unk20.x, group.unk20.y, group.unk20.z, group.unk20.w);

                // let scope_terrain = Mat4::from_cols(offset, texcoord_transform, Vec4::ZERO, Vec4::ZERO);
                let scope_terrain = TerrainPatchGroupConstants {
                    offset,
                    texcoord_transform,
                    ao_offset: 0x02000000,
                    // ao_offset: ao
                    //     .and_then(|ao| ao.get_offset_by_identifier(self.identifier))
                    //     .unwrap_or(0x02000000),
                    ..Default::default()
                };

                ImmutableBuffer::new(
                    &renderer.gpu,
                    "terrain_patch_constants",
                    vk::Format::R32G32B32A32_UINT,
                    bytemuck::cast_slice(&[scope_terrain]),
                )
            })
            .collect::<anyhow::Result<Vec<_>>>()
            .context("allocating terrain patch constant buffers")?;

        Ok(Box::new(Self {
            vertex0_buffer: assets.load(terrain.vertex0_buffer),
            vertex1_buffer: assets.load(terrain.vertex1_buffer),
            index_buffer: assets.load(terrain.index_buffer),
            thumb_vertex0_buffer: assets.load(terrain.thumb_vertex0_buffer),
            thumb_vertex1_buffer: assets.load(terrain.thumb_vertex1_buffer),
            thumb_index_buffer: assets.load(terrain.thumb_index_buffer),
            technique_depth_only: assets.load(terrain.technique_depth_only),
            technique_shadow: assets.load(terrain.technique_shadow),
            terrain,
            techniques,
            dyemaps,
            group_cbuffers,
            terrain_scope: renderer.globals.scopes.terrain.clone(),
            hash,
            identifier,
        }))
    }

    pub const fn bounds(&self) -> AxisAlignedBBox {
        self.terrain.bounds
    }

    #[profiling::function]
    pub fn render_group(
        &self,
        cmd: &mut CommandList,
        render_stage: RenderStage,
        group_index: usize,
    ) {
        // cmd.enable_smart_technique_binding();
        // gpu_event!(renderer.gpu, format!("terrain_patch {}", self.hash));
        // gpu_span!();

        // Layout 22(tfs/goliath)/60(sk)
        //  - int4 v0 : POSITION0, // Format DXGI_FORMAT_R16G16B16A16_SINT size 8
        //  - float4 v1 : NORMAL0, // Format DXGI_FORMAT_R16G16B16A16_SNORM size 8
        //  - float2 v2 : TEXCOORD1, // Format DXGI_FORMAT_R16G16_FLOAT size 4
        cmd.set_input_layout(22);
        cmd.set_input_topology(deimos_data::tfx::PrimitiveType::TriangleStrip);

        let Some(part) = self.terrain.mesh_parts.get(group_index) else {
            return;
        };

        let (vertex0, vertex1, index) = if part.detail_level == TerrainDetailLevel::Thumbnail {
            (
                self.thumb_vertex0_buffer.get(),
                self.thumb_vertex1_buffer.get(),
                self.thumb_index_buffer.get(),
            )
        } else {
            (
                self.vertex0_buffer.get(),
                self.vertex1_buffer.get(),
                self.index_buffer.get(),
            )
        };

        if let (Some(vertex0), Some(vertex1), Some(index)) = (vertex0, vertex1, index) {
            index.bind(cmd);
            cmd.set_vertex_buffers(
                0,
                &[vertex0.buffer().vk_buffer(), vertex1.buffer().vk_buffer()],
                &[0, 0],
            );
        } else {
            return;
        }

        let constants = &self.group_cbuffers[part.group_index as usize];
        constants.bind_cbv(cmd, ShaderStage::Vertex, 11);

        let dyemap_view = self.dyemaps[part.group_index as usize].get_ref(|dyemap| {
            dyemap.bind(cmd, 14, ShaderStage::Pixel);
            dyemap.view
        });
        let dyemap_index = dyemap_view.map_or(FALLBACK_SLOT, |view| {
            cmd.gpu().bindless().sampled_image_index(cmd.gpu(), view)
        });
        self.terrain_scope
            .bind_stage_with_overrides(cmd, ShaderStage::Pixel, &[(1, dyemap_index)]);

        let technique = match render_stage {
            RenderStage::ShadowGenerate => &self.technique_shadow,
            RenderStage::DepthPrepass => &self.technique_depth_only,
            RenderStage::GenerateGbuffer => &self.techniques[group_index],
            _ => return,
        };

        if technique.get_ref(|technique| technique.bind(cmd)).is_none() {
            return;
        }

        cmd.draw_indexed(part.index_range(), 0..1, 0);
    }
}

impl FeatureRenderer for TerrainPatchesRenderer {
    fn submit(
        &self,
        cmd: &mut CommandList,
        stage: RenderStage,
        _frame_node: &RenderPerFrameNode,
        _view_node: &RenderPerViewNode,
        submit_key: u64,
    ) {
        self.render_group(cmd, stage, submit_key as usize);
    }

    #[profiling::function]
    fn populate_submit_node_blocks(
        &self,
        _renderer: &Renderer,
        (view_node, _): (usize, &RenderPerViewNode),
        _frame_node: &RenderPerFrameNode,
        visibility: &ViewVisibility,
        submit_node_blocks: &mut SubmitNodeContainer,
    ) {
        let detail_level = if LOD_ENABLED.load(std::sync::atomic::Ordering::Relaxed) {
            match lod_for_sphere_with_ratios(
                self.terrain.bounds.centroid(),
                self.terrain.bounds.radius(),
                visibility.position,
                &DETAIL_LOD_DISTANCE_RATIOS,
                3,
            ) {
                0 => TerrainDetailLevel::High,
                1 => TerrainDetailLevel::Medium,
                2 => TerrainDetailLevel::Low,
                _ => TerrainDetailLevel::Thumbnail,
            }
        } else {
            TerrainDetailLevel::High
        };

        for (i, _part) in self
            .terrain
            .mesh_parts
            .iter()
            .enumerate()
            .filter(|(_, part)| part.detail_level == detail_level)
        {
            submit_node_blocks.broadcast(
                self.subscribed_stages() & visibility.render_stages,
                SubmitNode {
                    view_node,
                    key: i as u64,
                },
            );
        }
    }

    fn subscribed_stages(&self) -> RenderStageSubscription {
        RenderStageSubscription::GENERATE_GBUFFER
            | RenderStageSubscription::SHADOW_GENERATE
            | RenderStageSubscription::DEPTH_PREPASS
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}
