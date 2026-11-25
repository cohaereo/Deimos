use glam::Vec4;
use tiger_parse::{tiger_type, tiger_variant_enum, VariantPointer};
use tiger_pkg::TagHash;

use crate::tag::{OptionalTagRef, TagRef, WideHash};

#[derive(Debug)]
#[tiger_type(id = 0x808084A0, size = 0x114)]
pub struct SAtmosphereDataComponent {
    #[tiger(offset = 0x80)]
    pub sky_near_0: WideHash,
    pub sky_near_1: WideHash,
    pub sky_far_0: WideHash,
    pub sky_far_1: WideHash,
    pub vertical: TagHash,
    pub unkc4: TagHash,

    pub unkc8: [f32; 4 * 4],
}

#[derive(Debug)]
#[tiger_type(id = 0x80808349)]
pub struct S80808349 {
    pub unk0: Vec4,
    pub unk10: TagRef<S8080ACD3>, // Sun direction
    pub unk14: OptionalTagRef<S8080ACD3>,
    pub unk18: OptionalTagRef<S8080ACD3>, // Atmosphere direction
    pub unk1c: OptionalTagRef<S8080ACD3>,
}

#[derive(Debug)]
#[tiger_type(id = 0x8080ACD3)]
pub struct S8080ACD3 {
    pub file_size: u64,
    pub unk8: u32,
    pub unkc: f32,
    pub unk10: VariantPointer<S8080ACD3Variant>,
}

tiger_variant_enum! {
    #[derive(Debug)]
    [offset = 0x10]
    enum S8080ACD3Variant {
        SSunAngles
    }
}

#[derive(Clone, Debug)]
#[tiger_type(id = 0x8080B147)]
pub struct SSunAngles {
    pub angles: Vec<Vec4>,
}
