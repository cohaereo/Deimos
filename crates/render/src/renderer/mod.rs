pub mod atmosphere;
pub mod cascades;
mod fullscreen_pass;
pub mod globals;
pub mod gtao;
pub mod hdri;
// pub mod immediate;
pub mod internal;
pub mod object;
pub mod overdraw;
pub mod packet;
pub mod scene;
pub mod shadow_mask;
pub mod ssr;
mod volumetrics;

use std::sync::{Arc, atomic::AtomicU32};

use deimos_data::tfx::PrimitiveType;
use lazy_static::lazy_static;
use parking_lot::RwLock;
use slotmap::SlotMap;
use tiger_pkg::TagHash;

use crate::{
    asset::AssetManager,
    gpu::{Gpu, command_list::CommandList},
    renderer::{
        globals::RenderGlobals,
        internal::InternalResources,
        object::{RenderObject, RenderObjectHandle},
    },
    tfx::{
        externs::{BaseExternSource, ExternContainer},
        technique::Technique,
    },
    util::thread_cell::ThreadMutCell,
};

lazy_static! {
    static ref NEXT_BUILTIN_SHADER_ID: AtomicU32 = AtomicU32::new(0x87000000);
}

pub fn next_builtin_shader_handle() -> TagHash {
    TagHash(NEXT_BUILTIN_SHADER_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

pub struct Renderer {
    pub gpu: Arc<Gpu>,
    pub objects: RwLock<SlotMap<RenderObjectHandle, RenderObject>>,
    pub asset_manager: Arc<AssetManager>,
    pub globals: RenderGlobals,
    pub externs: ThreadMutCell<ExternContainer>,
    pub internal: InternalResources,
    // pub immediate: ImmediateRenderer,
}

impl Renderer {
    pub fn new(gpu: Arc<Gpu>) -> Arc<Self> {
        let asset_manager = Arc::new(AssetManager::new(&gpu));
        let renderer = Arc::new(Self {
            internal: InternalResources::new(&gpu).expect("Failed to create internal resources"),
            globals: RenderGlobals::load(&asset_manager, &gpu)
                .expect("Failed to load render globals"),
            asset_manager,
            // immediate: ImmediateRenderer::new(&gpu).expect("Failed to create immediate renderer"),
            gpu: gpu.clone(),
            objects: RwLock::new(SlotMap::with_key()),
            externs: ThreadMutCell::new(ExternContainer::default()),
        });
        *gpu.extern_source.write() = BaseExternSource::Renderer(renderer.clone());
        renderer
    }

    pub fn shutdown(&self) {
        self.objects.write().clear();
        self.asset_manager.shutdown();
    }

    pub fn execute_global_pipeline(&self, cmd: &mut CommandList, pipeline: &Technique, name: &str) {
        let _span = cmd.event_scope(name, [0.0, 0.3, 1.0]);

        cmd.set_input_topology(PrimitiveType::TriangleStrip);
        cmd.set_input_layout(0);
        cmd.flush_states();

        pipeline.bind(cmd);

        cmd.draw(0..4, 0..1);
    }
}

impl Renderer {
    pub fn add_object(&self, object: RenderObject) -> RenderObjectHandle {
        self.objects.write().insert(object)
    }

    pub fn remove_object(&self, handle: RenderObjectHandle) {
        self.objects.write().remove(handle);
    }

    pub fn is_object_loaded(&self, handle: RenderObjectHandle) -> bool {
        self.objects
            .read()
            .get(handle)
            .is_some_and(|o| o.renderer.is_loaded())
    }
}
