use std::sync::Arc;

use ash::vk;
use deimos_data::tfx::{FixedFunctionState, ShaderStage};
use glam::{Vec4, vec4};

use crate::{
    asset::{Handle, texture::Texture},
    gpu::{
        command_buffer::{IMAGE_STATE_COLOR_ATTACHMENT, IMAGE_STATE_SHADER_READ},
        command_list::{ColorLoadOp, CommandList, StoreOp},
    },
    renderer::{Renderer, packet::FramePacket},
    tfx::view::ShadedView,
};

#[derive(Default, Clone)]
pub struct AtmosphereData {
    pub atmosphere_lookup_near_0: Handle<Texture>,
    pub atmosphere_lookup_far_0: Handle<Texture>,
    pub atmosphere_lookup_near_1: Handle<Texture>,
    pub atmosphere_lookup_far_1: Handle<Texture>,

    pub atmosphere_lookup_vertical: Handle<Texture>,
}

pub struct SunDirections {
    pub sun_directions: Vec<Vec4>,
    pub atmosphere_directions: Vec<Vec4>,
}

impl Renderer {
    pub(crate) fn submit_atmosphere(
        self: &Arc<Self>,
        cmd: &mut CommandList,
        view: &mut ShadedView,
        frame_packet: &FramePacket,
    ) {
        let _event = cmd.event_scope("atmosphere", [0.3, 0.3, 1.0]);

        self.generate_sky_mask(cmd, view);

        self.generate_sky_lookup(cmd, view, frame_packet);
    }

    // TODO(cohae): This currently uses a custom shader since we don't have uber depth, it should use the builtin pipeline in the future
    fn generate_sky_mask(self: &Arc<Self>, cmd: &mut CommandList, view: &mut ShadedView) {
        view.light
            .sky_mask
            .transition(cmd, IMAGE_STATE_COLOR_ATTACHMENT);

        #[rustfmt::skip]
        cmd.begin_rendering_rt(
            &[
                Some((&view.light.sky_mask, ColorLoadOp::DontCare, StoreOp::Store)),
            ],
            None,
            vk::RenderingFlags::empty()
        );

        cmd.set_ffstate(FixedFunctionState::new(Some(0), Some(0), Some(0), Some(0)));
        cmd.flush_states();

        cmd.set_shader_resource_view(ShaderStage::Pixel, 0, Some(view.gbuffer.depth.depth_view()));

        let pass = &self.internal.generate_sky_mask;
        let pipeline = pass
            .get_pipeline(
                cmd,
                FixedFunctionState::new(Some(0), Some(0), Some(0), Some(0)),
            )
            .unwrap();
        pass.bind(cmd, pipeline).unwrap();

        cmd.draw(0..4, 0..1);

        cmd.end_rendering();

        view.light.sky_mask.transition(cmd, IMAGE_STATE_SHADER_READ);
    }

    fn generate_sky_lookup(
        self: &Arc<Self>,
        cmd: &mut CommandList,
        view: &mut ShadedView,
        frame_packet: &FramePacket,
    ) {
        view.light
            .sky_lookup_near
            .transition(cmd, IMAGE_STATE_COLOR_ATTACHMENT);
        view.light
            .sky_lookup_far
            .transition(cmd, IMAGE_STATE_COLOR_ATTACHMENT);

        {
            let atm = &frame_packet.atmosphere;
            let ext = self.externs.get_mut();
            ext.atmosphere.unka0 = view.light.sky_mask.view().into();

            ext.atmosphere.unk40 = atm.atmosphere_lookup_near_0.clone().into();
            ext.atmosphere.unk58 = atm.atmosphere_lookup_near_1.clone().into();

            // Several angles(?) used to sample sky hemisphere
            ext.postprocess.unkc0 = vec4(-0.08323, 0.00, -0.99653, 1.0);
            ext.postprocess.unkd0 = vec4(-0.03088, 0.99952, 0.00258, 1.0);
            ext.postprocess.unke0 = vec4(0.99605, 0.03098, -0.08319, 1.0);
        }

        {
            #[rustfmt::skip]
            cmd.begin_rendering_rt(
                &[
                    Some((&view.light.sky_lookup_near, ColorLoadOp::Clear([0.0; 4]), StoreOp::Store)),
                ],
                None,
                vk::RenderingFlags::empty()
            );
            cmd.set_ffstate(FixedFunctionState::new(Some(8), Some(0), Some(0), Some(0)));
            self.execute_global_pipeline(
                cmd,
                &self.globals.pipelines.sky_lookup_generate_near,
                "sky_lookup_generate_near",
            );
            cmd.end_rendering();
        }

        {
            let atm = &frame_packet.atmosphere;
            let ext = self.externs.get_mut();
            ext.atmosphere.unk40 = atm.atmosphere_lookup_far_0.clone().into();
            ext.atmosphere.unk58 = atm.atmosphere_lookup_far_1.clone().into();
        }

        {
            #[rustfmt::skip]
            cmd.begin_rendering_rt(
                &[
                    Some((&view.light.sky_lookup_far, ColorLoadOp::Clear([0.0; 4]), StoreOp::Store)),
                ],
                None,
                vk::RenderingFlags::empty()
            );
            cmd.set_ffstate(FixedFunctionState::new(Some(8), Some(0), Some(0), Some(0)));
            self.execute_global_pipeline(
                cmd,
                &self.globals.pipelines.sky_lookup_generate_far,
                "sky_lookup_generate_far",
            );
            cmd.end_rendering();
        }

        view.light
            .sky_lookup_near
            .transition(cmd, IMAGE_STATE_SHADER_READ);
        view.light
            .sky_lookup_far
            .transition(cmd, IMAGE_STATE_SHADER_READ);
    }
}
