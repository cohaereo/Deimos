use std::{
    io::{Cursor, Seek, SeekFrom},
    sync::Arc,
};

use anyhow::Context;
use deimos_data::{
    hash::{FNV1_BASE, fnv1},
    map::{ComponentData, S808085E3},
    pattern::{SComponent, SInvestmentItemPickupComponent, SPattern, SPingableComponent},
    tag::{OptionalTagRef, TagRef},
    tfx::{
        TfxFeatureRenderer,
        atmosphere::S8080ACD3Variant,
        features::{
            dynamic::SDynamicModelComponent, light::SShadowingLight, statics::SUnk808082D5,
        },
        geometry::AxisAlignedBBox,
        sequencer::{SSequence, SUnk808091f1Variant},
    },
};
use deimos_ecs::{
    Icon, Label, ShadowmapMarker, object::PermutationConfig, transform::Transform,
    world::map::ComponentLoadResult,
};
use deimos_render::{
    ecs::render_objects::{DynamicRenderObject, StaticRenderObject},
    features::{
        cubemap::CubemapRenderer, decals::DecalCollectionRenderer, decorators::DecoratorRenderer,
        dynamic_model::DynamicModel, light::LightRenderer,
        static_instances::StaticInstancesRenderer, terrain_patches::TerrainPatchesRenderer,
    },
    renderer::{
        Renderer,
        atmosphere::{AtmosphereData, SunDirections},
        object::RenderObject,
    },
    tfx::sequencer_vm::global_channel::GlobalChannelExpression,
};
use glam::{Vec3, Vec4Swizzles, vec4};
use itertools::multizip;
use tiger_parse::{PackageManagerExt, TigerReadable};
use tiger_pkg::package_manager;

use crate::app::SharedData;

#[macro_export]
macro_rules! once {
    () => {{
        static RAN_ONCE: AtomicBool = AtomicBool::new(false);
        !RAN_ONCE.swap(true, Ordering::SeqCst)
    }};
}

pub fn load_component(
    renderer: &Arc<Renderer>,
    shared: &SharedData,
    world: &mut hecs::World,
    entity: hecs::Entity,
    _pattern: &SPattern,
    data: &ComponentData,
    component: &TagRef<SComponent>,
) -> anyhow::Result<ComponentLoadResult> {
    macro_rules! get_component_data {
        ($type:ident) => {
            if let ComponentData::$type(c) = data {
                c
            } else {
                error!(
                    "Expected component data type {} for component type 0x{:08X}, found \
                         {}/0x{:08X}",
                    stringify!($type),
                    component.default_instance.resource_type,
                    data.class_name(),
                    data.class_id()
                );
                return Ok(ComponentLoadResult::Skipped);
            }
        };
    }

    match component.default_instance.resource_type {
        0x80808673 => {
            let mut cur = Cursor::new(package_manager().read_tag(component.taghash())?);
            cur.seek(SeekFrom::Start(component.definition.offset))?;
            let model: SDynamicModelComponent = TigerReadable::read_ds(&mut cur)
                .context("while reading dynamic model component")?;

            if let Some(permutations) = PermutationConfig::from_model(&model) {
                world.insert_one(entity, permutations)?;
            }

            let model = DynamicModel::load(
                renderer,
                model.model_hash,
                model.technique_map,
                model.techniques,
            )
            .context("while loading dynamic model")?;
            world.insert_one(
                entity,
                AxisAlignedBBox::from_center_extents(
                    model.model.model_offset.xyz(),
                    model.model.model_scale.xyz() * 2.0,
                ),
            )?;

            let default_permutation = model.default_permutation;
            let obj = renderer.add_object(RenderObject::new(
                format!("dynamic_model {}", model.hash),
                TfxFeatureRenderer::RigidObject,
                model,
            ));
            let mut obj_component = DynamicRenderObject::new(renderer, obj);
            obj_component.permutation = default_permutation;
            world.insert_one(entity, obj_component)?;
        }
        0x808081A1 => {
            let data = get_component_data!(SWaterPlaneComponent);

            if data.model.is_some() {
                let model = DynamicModel::load(renderer, data.model, vec![], vec![])?;
                // TODO(cohae): Water planes are being over-culled?
                // world.insert_one(entity, data.bounds)?;

                let obj = renderer.add_object(RenderObject::new(
                    format!("water_plane {}", data.model),
                    TfxFeatureRenderer::Water,
                    model,
                ));
                let obj_component = DynamicRenderObject::new(renderer, obj);
                world.insert_one(entity, obj_component)?;
            }
        }
        0x8080849E => {
            let data = get_component_data!(SAtmosphereDataComponent);

            let am = &renderer.asset_manager;
            let atmosphere = AtmosphereData {
                atmosphere_lookup_near_0: am.load(data.sky_near_0),
                atmosphere_lookup_far_0: am.load(data.sky_near_1),
                atmosphere_lookup_near_1: am.load(data.sky_far_0),
                atmosphere_lookup_far_1: am.load(data.sky_far_1),
                atmosphere_lookup_vertical: am.load(data.vertical),
            };

            world.insert_one(entity, atmosphere)?;
        }
        0x80808344 => {
            if let Some(ref sun) = *get_component_data!(SSunDataComponent).unk0 {
                let S8080ACD3Variant::SSunAngles(a0) = &*sun.unk10.unk10;
                // let SUnk80808ac8Variant::SSunAngles(_a1) = &*sun.unk14.unk10;
                let atmosphere_directions = if let Some(a2_parent) = &*sun.unk18 {
                    let S8080ACD3Variant::SSunAngles(a2) = &*a2_parent.unk10;
                    a2.angles.clone()
                } else {
                    vec![vec4(-1.0, -1.0, -1.0, 0.0).normalize(); 3600]
                };

                world.insert_one(
                    entity,
                    SunDirections {
                        sun_directions: a0.angles.clone(),
                        atmosphere_directions,
                    },
                )?;
            }
        }
        // 0x80808412 => {
        //     let mut cur = Cursor::new(package_manager().read_tag(component.taghash())?);
        //     cur.seek(SeekFrom::Start(component.unk18.offset + 0x88))?;
        //     let array: Vec<S8080841B> = TigerReadable::read_ds(&mut cur)?;

        //     for v1 in array {
        //         for v2 in v1.unk30 {
        //             if let Err(e) =
        //                 spawn_pattern(renderer, world, v2.entity.hash32(), None, None)
        //             {
        //                 error!(
        //                     "Failed to spawn nested pattern {:?}/{} in pattern component {}: \
        //                      {:?}",
        //                     v2.entity,
        //                     v2.entity.hash32(),
        //                     component.taghash(),
        //                     e
        //                 );
        //             }
        //         }
        //     }
        // }
        0x80804030 => {
            let data = get_component_data!(SMaterialPermutationsComponent);

            if let Ok(mut config) = world.get::<&mut PermutationConfig>(entity) {
                let mut cur = Cursor::new(package_manager().read_tag(component.taghash())?);
                cur.seek(SeekFrom::Start(component.definition.offset + 0xD8))?;
                let default_keys_order: Vec<S808085E3> = TigerReadable::read_ds(&mut cur)?;

                for (key, value) in &data.config {
                    let value = if *value == FNV1_BASE
                        && let Some(defaults) =
                            default_keys_order.iter().find(|item| item.key == *key)
                    {
                        *defaults
                            .values
                            .iter()
                            .find(|v| config.is_valid_value(*key, **v))
                            .unwrap_or(value)
                    } else {
                        *value
                    };

                    // if let Some(values) = config.get_available_values(*key)
                    //     && !values.contains(&value)
                    // {
                    //     value = *values.iter().next().unwrap_or(&value);
                    // }

                    config.configuration.insert(*key, value);
                }
            } else {
                debug!(
                    "Material permutations component found in component {}, but entity does not \
                             have a permutation config set?",
                    component.taghash()
                );
            }
        }
        0x80808562 => {
            let data = get_component_data!(SStaticTerrainPatchesComponent);

            if data.terrain.is_some() {
                let feature_renderer =
                    TerrainPatchesRenderer::load(renderer, data.terrain, data.identifier)?;
                let bounds = feature_renderer.bounds();

                world.insert(
                    entity,
                    (
                        StaticRenderObject::new(
                            renderer,
                            renderer.add_object(RenderObject::new(
                                format!("terrain_patch_set {}", data.terrain),
                                TfxFeatureRenderer::TerrainPatch,
                                feature_renderer,
                            )),
                        ),
                        bounds,
                    ),
                )?;
            }
        }
        0x808085AF => {
            let data = get_component_data!(SStaticInstancesCollectionComponent);
            let instances: SUnk808082D5 = package_manager().read_tag_struct(data.instances)?;
            world.insert_one(
                entity,
                StaticRenderObject::new(
                    renderer,
                    renderer.add_object(RenderObject::new(
                        format!("instance_collection {}", data.instances),
                        TfxFeatureRenderer::ChunkedInstanceObjects,
                        Box::new(StaticInstancesRenderer::load_from_tag(
                            renderer,
                            instances.instances,
                        )?),
                    )),
                ),
            )?;
        }
        0x80808220 => {
            let data = get_component_data!(SDecalCollectionComponent);
            if let Some(collection) = &*data.decals {
                let decal_renderer = DecalCollectionRenderer::load(renderer, collection.clone())
                    .with_context(|| {
                        format!("loading decal collection {}", data.decals.taghash())
                    })?;
                world.insert_one(
                    entity,
                    StaticRenderObject::new(
                        renderer,
                        renderer.add_object(RenderObject::new(
                            format!("decal_collection {}", data.decals.taghash()),
                            TfxFeatureRenderer::DynamicDecals,
                            decal_renderer,
                        )),
                    ),
                )?;
            }
        }
        0x808085A9 => {
            let data = get_component_data!(SDecoratorsComponent);
            if let Some(decorators) = data.decorators.0.as_ref() {
                let decorator_renderer = DecoratorRenderer::load(
                    renderer,
                    data.decorators.taghash(),
                    decorators.clone(),
                )?;
                world.insert_one(
                    entity,
                    StaticRenderObject::new(
                        renderer,
                        renderer.add_object(RenderObject::new(
                            format!("decorator_collection {}", data.decorators.taghash()),
                            TfxFeatureRenderer::SpeedtreeTrees,
                            Box::new(decorator_renderer),
                        )),
                    ),
                )?;
            }
        }
        0x80808377 => {
            let data = get_component_data!(SSkyObjectCollectionComponent);
            let Some(objects) = &*data.objects else {
                return Ok(ComponentLoadResult::Skipped);
            };
            for obj in &objects.unk8 {
                // cohae: Objects with unk70 set to 5 are a solid red? These don't show up in-game
                if obj.unk70 > 5 {
                    continue;
                }

                let (scale, rotation, translation) = obj.transform.to_scale_rotation_translation();

                let mut model =
                    DynamicModel::load(renderer, obj.model_ref.entity_model, vec![], vec![])?;
                model.order = Some(obj.order);
                let render_obj = RenderObject::new(
                    format!(
                        "sky_object {} (order={}, 74={}, 78={})",
                        obj.model_ref.entity_model, obj.order, obj.unk74, obj.unk78,
                    ),
                    TfxFeatureRenderer::SkyTransparent,
                    model,
                );

                // TODO(cohae): Again, spawning new entities for each object is kinda dumb
                world.spawn((
                    Transform::new(translation, rotation, scale),
                    DynamicRenderObject::new(renderer, renderer.add_object(render_obj)),
                ));
            }
        }
        0x80808543 => {
            let data = get_component_data!(SShadowingLightComponent);
            let light = if let Some(light) = data.light.0.as_ref() {
                light.clone()
            } else {
                let mut cur = Cursor::new(package_manager().read_tag(component.taghash())?);
                cur.seek(SeekFrom::Start(component.definition.offset + 0x130))?;
                let light = OptionalTagRef::<SShadowingLight>::read_ds(&mut cur)?;

                let Some(light) = light.0 else {
                    return Ok(ComponentLoadResult::Loaded);
                };
                light
            };

            let transform = world
                .get::<&Transform>(entity)
                .clone()
                .map_or_default(|c| *c);
            // let shadowmap = ShadowMap::create(
            //     transform,
            //     (light.half_fov * 2.0).to_degrees(),
            //     0.5,
            //     light.far_plane,
            // );

            let mut light_renderer = LightRenderer::new_shadowing(renderer, &light, transform)
                .context("reading shadowing light")?;
            let bb = light_renderer.calculate_bounds();

            // let mut view = View::new_shadow(
            //     format!("shadow_{}", data.light.taghash()),
            //     &renderer.gpu,
            //     (
            //         ShadowView::SHADOWMAP_RESOLUTION,
            //         ShadowView::SHADOWMAP_RESOLUTION,
            //     ),
            // )
            // .expect("Failed to create shadowmap view");

            // if once!() {
            //     warn!("Culling is disabled for shadow views");
            // }
            // view.disable_culling = true;

            // let ViewKind::Shadow(v) = &view.kind else {
            //     unreachable!("view is not a shadow view even though we just created it");
            // };

            // let surf = &v.shadow_map;
            // light_renderer.shadow_view =
            //     Some((surf.texture.clone(), surf.srv(0).unwrap().clone()));

            let render_obj = RenderObject::new(
                format!("deferred_light {}", data.light.taghash()),
                TfxFeatureRenderer::DeferredLights,
                light_renderer,
            );

            world.insert(
                entity,
                (
                    DynamicRenderObject::new(renderer, renderer.add_object(render_obj)),
                    bb,
                    // shadowmap,
                    Icon("light"),
                    ShadowmapMarker,
                    // Label(format!("Deferred Light {}", data.light.taghash())),
                ),
            )?;
        }
        0x80808334 => {
            let data = get_component_data!(SLightCollectionComponent);
            let Some(lights) = data.lights.0.as_ref() else {
                return Ok(ComponentLoadResult::Skipped);
            };

            for (idx, (light, transform, bounds)) in multizip((
                &lights.lights,
                &lights.transforms,
                &lights.occlusion_bounds.bounds,
            ))
            .enumerate()
            {
                let mut light_renderer = LightRenderer::new(renderer, light, bounds.bb)
                    .context("Failed to load light")?;
                let bb = light_renderer.calculate_bounds();
                let render_obj = renderer.add_object(RenderObject::new(
                    format!("chunked_light {}+{}", data.lights.taghash(), idx),
                    TfxFeatureRenderer::ChunkedLights,
                    light_renderer,
                ));

                // TODO(cohae): ChunkedLights need to be chunked like static geometry
                world.spawn((
                    Transform::new(transform.translation.xyz(), transform.rotation, Vec3::ONE),
                    DynamicRenderObject::new(renderer, render_obj),
                    bb,
                ));
            }
        }
        0x80807F3B => {
            let data = get_component_data!(SCubemapComponent);

            let render_obj = RenderObject::new(
                format!("cubemap {}", data.texture_cube_specular_ibl),
                TfxFeatureRenderer::Cubemaps,
                CubemapRenderer::load(renderer, data)?,
            );

            world.insert_one(
                entity,
                DynamicRenderObject::new(renderer, renderer.add_object(render_obj)),
            )?;
        }
        0x808085DD => {
            let data = get_component_data!(SUmbraTomeComponent);
            let Some(tomes) = &*data.tag else {
                tracing::warn!("Missing tag for SUmbraTomeComponent");
                return Ok(ComponentLoadResult::Skipped);
            };

            if tomes.tome0.is_none() {
                // Orbit has a tome component with no tomes(?)
                return Ok(ComponentLoadResult::Loaded);
            }

            let tome0_data = package_manager()
                .read_tag(tomes.tome0)
                .context("failed to read tome0 data")?;
            let tome = umbra::Tome::load_from_buffer(&tome0_data);

            world.insert_one(entity, tome)?;
        }
        0x80802976 => {
            let mut cur = Cursor::new(package_manager().read_tag(component.taghash())?);
            cur.seek(SeekFrom::Start(component.definition.offset))?;
            let ping: SPingableComponent =
                TigerReadable::read_ds(&mut cur).context("while reading pingable component")?;

            let label = shared.get_string_by_reference(&ping.label);
            match label.to_lowercase().as_str() {
                "claymore mine" => world.insert_one(entity, Icon("claymore"))?,
                "door" => world.insert_one(entity, Icon("door"))?,
                "locked door" => world.insert_one(entity, Icon("door_locked"))?,
                "vent" => world.insert_one(entity, Icon("vent"))?,
                "tad" => world.insert_one(entity, Icon("radar"))?,
                "exfil site" => world.insert_one(entity, Icon("exfil"))?,
                "skrac flock" => world.insert_one(entity, Icon("skrac"))?,
                "felini unit" => world.insert_one(entity, Icon("felini"))?,
                "uesc dropship" => world.insert_one(entity, Icon("uesc_ship"))?,
                "uesc teleporter" => world.insert_one(entity, Icon("uesc_teleporter"))?,
                "contract objective" => world.insert_one(entity, Icon("goal"))?,
                "tick nest" => world.insert_one(entity, Icon("tick"))?,
                "panel" => world.insert_one(entity, Icon("panel"))?,
                "proximity drone" => world.insert_one(entity, Icon("proximity_drone"))?,
                "security interface" => world.insert_one(entity, Icon("lock"))?,
                "scan station" => world.insert_one(entity, Icon("scan_terminal"))?,
                "security clearance monitor" => {
                    world.insert_one(entity, Icon("security_clearance_monitor"))?;
                }
                "folio" | "trunk" | "high-end strongbox" | "crash cart" | "foot locker"
                | "arms locker" | "core storage" | "coffer" | "bioprinter" | "cache duffel"
                | "cache case" | "cache" | "uesc crate" | "munitions crate" | "medical cabinet"
                | "tool cart" | "pinnacle strongbox" | "wall safe" | "strongbox"
                | "resupply chest" | "resupply locker" => {
                    world.insert_one(entity, Icon("treasure_chest"))?;
                }
                _ => {}
            }
            world.insert_one(entity, Label(label))?;
            world.insert_one(entity, ping)?;
        }
        0x808035BF => {
            let mut cur = Cursor::new(package_manager().read_tag(component.taghash())?);
            cur.seek(SeekFrom::Start(component.definition.offset))?;
            let item: SInvestmentItemPickupComponent = TigerReadable::read_ds(&mut cur)
                .context("while reading investment item pickup component")?;

            let item_str = if let Some(item) = shared.investment.get_item(item.item_id) {
                shared
                    .investment
                    .get_string(item.definition.display_properties.name)
            } else {
                None
            };

            world.insert_one(
                entity,
                Label(item_str.unwrap_or_else(|| format!("Unknown Item {:08X}", item.item_id))),
            )?;
            match item.item_id {
                // quest.dynamic_events.outpost.v100.scavenger_hunt_key_a
                0xAC2AD1E5 => world.insert_one(entity, Icon("outpost_key_1"))?,
                // quest.dynamic_events.outpost.v100.scavenger_hunt_key_b
                0xAC2AD1E6 => world.insert_one(entity, Icon("outpost_key_2"))?,
                // quest.dynamic_events.outpost.v100.scavenger_hunt_key_c
                0xAC2AD1E7 => world.insert_one(entity, Icon("outpost_key_3"))?,
                // quest.run_objectives.cryo.vault_objectives.security_item0
                0x0EB57CAD => world.insert_one(entity, Icon("cryo_clearance_key"))?,
                0x792d2837 => world.insert_one(entity, Icon("battery"))?,
                0xFAD39BB3 => world.insert_one(entity, Icon("conveyance_request"))?,
                4032075807 => world.insert_one(entity, Icon("cryo_coolant"))?,
                1670810097 => world.insert_one(entity, Icon("cryo_coolant"))?,
                _ => {}
            }
            world.insert_one(entity, item)?;
        }
        0x8080B69A => {
            let mut cur = Cursor::new(package_manager().read_tag(component.taghash())?);
            cur.seek(SeekFrom::Start(component.definition.offset))?;

            let seq = SSequence::read_ds(&mut cur)?;
            for g in seq.m_flow_nodes.iter().chain(seq.m_work_nodes.iter()) {
                match &*g.owner_pointer {
                    // TODO(cohae): Not all channels in a sequence are global channels, but we have no way of determining which/how these channels are assigned to global channels
                    SUnk808091f1Variant::SSequenceSetChannel(c) => {
                        let r = &seq.m_channel_providers[c.channel_provider as usize];
                        // TODO: Global ambient intensity set by the sequencer causes shadows to be blown out
                        // TODO: Sequencer currently sets fog decay color tends to zero for most maps, which causes volumetric lights not to render
                        if r.unk30 == fnv1("global_ambient_intensity")
                            || r.unk30 == fnv1("fog_decay_color")
                        {
                            warn!(
                                "TODO: Skipping global_ambient_intensity/fog_decay_color channel"
                            );
                            continue;
                        }
                        world.spawn((GlobalChannelExpression {
                            channel_id: r.unk30,
                            bytecode: c.bytecode.clone(),
                            bytecode_constants: c.bytecode_constants.clone(),
                        },));
                    }
                    SUnk808091f1Variant::Unknown {
                        class: _,
                        offset: _,
                    } => {
                        // warn!(
                        //     "Unknown sequence class: {:08X} at offset: {:#X} in {}",
                        //     class,
                        //     offset,
                        //     entity_data.component
                        // );
                    }
                    _ => {
                        debug!("Unimplemented SUnk808091f1Variant: {g:?}");
                    }
                }
            }

            // for (i, v) in globals.unk1f8.iter().enumerate() {
            //     println!(
            //         "{i}: 0x{:08X} ({:?})",
            //         v.unk30,
            //         get_global_channel_name(v.unk30)
            //     );
            // }
        }
        _u => return Ok(ComponentLoadResult::Skipped),
    }

    Ok(ComponentLoadResult::Loaded)
}
