use ahash::HashSet;
use deimos_render::tfx::{
    externs::ExternContainer, sequencer_vm::global_channel::GlobalChannelExpression,
};

pub fn s_evaluate_global_channel_expressions(world: &hecs::World, externs: &mut ExternContainer) {
    for (_entity, gce) in world.query::<&mut GlobalChannelExpression>().iter() {
        gce.evaluate(externs);
    }
}

pub fn s_get_all_global_channel_ids(world: &hecs::World) -> HashSet<u32> {
    let mut ids = HashSet::default();
    for (_entity, gce) in world.query::<&GlobalChannelExpression>().iter() {
        ids.insert(gce.channel_id);
    }

    ids
}
