use tiger_parse::tiger_type;
use tiger_pkg::TagHash;

use crate::tag::WideHash;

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
