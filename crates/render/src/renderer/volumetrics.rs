use std::sync::Arc;

use ash::vk;
use deimos_data::tfx::{FixedFunctionState, RenderStage};

use crate::{
    gpu::{
        command_buffer::{IMAGE_STATE_COLOR_ATTACHMENT, IMAGE_STATE_SHADER_READ},
        command_list::{ColorLoadOp, CommandList, StoreOp},
    },
    renderer::scene::SceneRenderer,
    tfx::{externs, view::ShadedView},
};

impl SceneRenderer {
    pub(super) fn submit_volumetrics(&mut self, cmd: &mut CommandList) {
        profiling::scope!("submit_volumetrics");
        let _scope = self.parent.gpu.profiler_scope(cmd, "submit_volumetrics");
        let _event = cmd.event_scope("volumetrics", [0.3, 0.3, 1.0]);

        let view_packet = &self.frame_packet.views[ShadedView::MAIN_VIEW_ID];

        let renderer = &self.parent;

        self.parent.externs.bump_generation();
        {
            let view = &mut self.main_view;
            let ext = renderer.externs.get_mut();
            // ext.deferred.depth_constants = Vec4::new(0.0, 1. / 0.01, 0.0, 0.0);
            ext.deferred.deferred_depth = view.gbuffer.uber_depth_eighth.view().into();
            let volumetrics = &view.light.volumetrics_rt0;
            ext.view.derive_matrices(volumetrics.resolution());

            renderer.globals.scopes.view.bind(cmd);
            renderer.globals.scopes.transparent.bind(cmd);

            view.light
                .volumetrics_rt0
                .transition(cmd, IMAGE_STATE_COLOR_ATTACHMENT);
            view.light
                .volumetrics_rt1
                .transition(cmd, IMAGE_STATE_COLOR_ATTACHMENT);
            view.light
                .volumetrics_rt2
                .transition(cmd, IMAGE_STATE_COLOR_ATTACHMENT);
            view.light
                .volumetrics_rt3
                .transition(cmd, IMAGE_STATE_COLOR_ATTACHMENT);
        }

        cmd.set_ffstate(FixedFunctionState::new(Some(8), None, Some(2), Some(2)));
        {
            let _event = cmd.event_scope("volumetric lights", [0.3, 0.3, 1.0]);

            #[rustfmt::skip]
            cmd.begin_rendering_rt(
                &[
                    Some((&self.main_view.light.volumetrics_rt0, ColorLoadOp::Clear([0.0, 0.0, 0.0, 1.0]), StoreOp::Store)),
                    Some((&self.main_view.light.volumetrics_rt1, ColorLoadOp::Clear([0.0, 0.0, 0.0, 1.0]), StoreOp::Store)),
                    Some((&self.main_view.light.volumetrics_rt2, ColorLoadOp::Clear([0.0, 0.0, 0.0, 1.0]), StoreOp::Store)),
                    Some((&self.main_view.light.volumetrics_rt3, ColorLoadOp::Clear([0.0, 0.0, 0.0, 1.0]), StoreOp::Store)),
                ],
                None,
                vk::RenderingFlags::CONTENTS_SECONDARY_COMMAND_BUFFERS
            );

            self.submit_stage(cmd, view_packet, RenderStage::Volumetrics);

            cmd.end_rendering();
        }

        {
            let view = &mut self.main_view;
            view.light
                .volumetrics_rt0
                .transition(cmd, IMAGE_STATE_SHADER_READ);
            view.light
                .volumetrics_rt1
                .transition(cmd, IMAGE_STATE_SHADER_READ);
            view.light
                .volumetrics_rt2
                .transition(cmd, IMAGE_STATE_SHADER_READ);
            view.light
                .volumetrics_rt3
                .transition(cmd, IMAGE_STATE_SHADER_READ);

            let volumetrics_upres = &view.light.volumetrics_upres;
            let ext = renderer.externs.get_mut();
            ext.view.derive_matrices(volumetrics_upres.resolution());

            ext.deferred.deferred_depth = view.gbuffer.uber_depth_half.view().into();
            ext.postprocess = externs::Postprocess {
                input0: view.light.volumetrics_rt0.view().into(),
                input1: view.light.volumetrics_rt1.view().into(),
                unk18: view.gbuffer.uber_depth_eighth.view().into(),
                res_for_input: view.light.volumetrics_rt0.resolution_with_recip(),
                output_res: volumetrics_upres.resolution_with_recip(),
                ..Default::default()
            }
            .into();
        }
        renderer.globals.scopes.view.bind(cmd);

        self.main_view
            .light
            .volumetrics_upres
            .transition(cmd, IMAGE_STATE_COLOR_ATTACHMENT);

        #[rustfmt::skip]
        cmd.begin_rendering_rt(
            &[
                Some((&self.main_view.light.volumetrics_upres, ColorLoadOp::Clear([0.0, 0.0, 0.0, 1.0]), StoreOp::Store)),
            ],
            None,
            vk::RenderingFlags::empty()
        );
        cmd.set_ffstate(FixedFunctionState::ZERO);
        renderer.execute_global_pipeline(
            cmd,
            &renderer.globals.pipelines.volumetrics_upres_1,
            "volumetrics_upres_1",
        );
        cmd.end_rendering();

        self.main_view
            .light
            .volumetrics_upres
            .transition(cmd, IMAGE_STATE_SHADER_READ);

        // Rebind full resolution depth buffer
        {
            let ext = renderer.externs.get_mut();
            ext.deferred.deferred_depth = self.main_view.gbuffer.depth_read.depth_view().into();
            ext.view.derive_matrices(self.main_view.output.resolution());
        }
        renderer.externs.bump_generation();
        renderer.globals.scopes.view.bind(cmd);
    }

    pub(super) fn apply_volume_fog(&self, cmd: &mut CommandList) {
        profiling::scope!("apply_volume_fog");

        let renderer = &self.parent;
        let view = &self.main_view;

        {
            let ext = renderer.externs.get_mut();
            ext.deferred.deferred_depth = view.gbuffer.depth_read.depth_view().into();
            ext.view.derive_matrices(view.output.resolution());

            ext.postprocess = externs::Postprocess {
                input0: view.light.volumetrics_upres.view().into(),
                res_for_input: view.light.volumetrics_upres.resolution_with_recip(),
                output_res: view.output.resolution_with_recip(),
                ..Default::default()
            }
            .into();
        }

        renderer.globals.scopes.view.bind(cmd);

        #[rustfmt::skip]
        cmd.begin_rendering_rt(
            &[
                Some((&view.postprocess, ColorLoadOp::Load, StoreOp::Store)),
            ],
            None,
            vk::RenderingFlags::empty()
        );
        cmd.set_ffstate(FixedFunctionState::new(Some(5), Some(0), Some(0), Some(0)));
        renderer.execute_global_pipeline(
            cmd,
            &renderer.globals.pipelines.copy_texture_bilinear,
            "copy_texture_bilinear (apply volumetrics)",
        );
        cmd.end_rendering();

        // Rebind full resolution depth buffer
        {
            let ext = renderer.externs.get_mut();
            ext.deferred.deferred_depth = self.main_view.gbuffer.depth_read.depth_view().into();
            ext.view.derive_matrices(self.main_view.output.resolution());
        }
        renderer.externs.bump_generation();
        renderer.globals.scopes.view.bind(cmd);
    }
}
