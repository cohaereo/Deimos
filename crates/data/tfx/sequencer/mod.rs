use glam::Vec4;
use int_enum::IntEnum;
use tiger_parse::{
    tiger_type, tiger_variant_enum, FnvHash, TigerReadable, TigerReader, VariantPointer,
};
use tiger_pkg::TagHash;

#[derive(Debug, Clone)]
#[tiger_type(id = 0x8080B7A8, size = 0x30)]
pub struct SExpression {
    pub bytecode: Vec<u8>,
    pub bytecode_constants: Vec<Vec4>,
    pub unk20: u64,
    pub unk28: u64,
}

#[derive(Debug, Clone)]
#[tiger_type(id = 0x80809F51, size = 0x3F8)]
pub struct SSequence {
    #[tiger(offset = 0x200)]
    pub m_flow_nodes: Vec<SSequenceNode>,
    pub m_work_nodes: Vec<SSequenceNode>,
    #[tiger(offset = 0x230)]
    pub m_channel_providers: Vec<SSequenceChannelProvider>,
}

#[derive(Debug, Clone)]
#[tiger_type(id = 0x80809F47, size = 0x38)]
pub struct SSequenceChannelProvider {
    pub unk0: TagHash,
    pub unk4: u32,
    pub unk8: i64,
    pub unk10: i64,
    pub unk18: TagHash,
    #[tiger(offset = 0x30)]
    pub unk30: FnvHash,
}

#[derive(Debug, Clone)]
#[tiger_type(id = 0x8080B66E, size = 0x18)]
pub struct SSequenceNode {
    #[tiger(offset = 0x10)]
    pub owner_pointer: VariantPointer<SUnk808091f1Variant>,
}

tiger_variant_enum! {
    #[derive(Debug, Clone)]
    [Unknown(true)]
    enum SUnk808091f1Variant {
        SSequenceSetChannel
    }
}

impl SUnk808091f1Variant {
    pub fn base(&self) -> Option<&SSequenceNodeBase> {
        match self {
            Self::SSequenceSetChannel(n) => Some(&n.base),
            Self::Unknown { .. } => None,
        }
    }
}

#[derive(Debug, Clone)]
#[tiger_type(id = 0x00000000)]
pub struct SSequenceNodeBase {
    pub name: FnvHash,
    pub unk4: u16,
    pub parent_index: u16,
    pub unk8: u32,

    pub unkc: f32,
    pub start_time: f32,
    pub unk14: f32,
    pub duration: f32,
    pub unk1c: u32,
}

#[derive(Debug, Clone)]
#[tiger_type(id = 0x8080B64E, size = 0x70)]
pub struct SSequenceSetChannel {
    pub base: SSequenceNodeBase,
    pub unk20: u32,
    pub unk24: u32,
    pub channel_provider: u32,
    pub unk2c: FnvHash,

    pub bytecode: Vec<u8>,
    pub bytecode_constants: Vec<Vec4>,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
#[tiger_type(id = 0x808094E9, size = 4)]
pub struct SSequenceNodeRef {
    pub kind: NodeKind,
    pub index: u16,
}

#[repr(u16)]
#[derive(Debug, Clone, Copy, IntEnum, Hash, PartialEq, Eq)]
pub enum NodeKind {
    Flow = 0,
    Work = 1,
}

impl TigerReadable for NodeKind {
    fn read_ds_endian(
        reader: &mut dyn TigerReader,
        endian: tiger_parse::Endian,
    ) -> tiger_parse::Result<Self> {
        let v = u16::read_ds_endian(reader, endian)?;
        Self::try_from(v).map_err(|_e| tiger_parse::Error::EnumVariantOutOfRange(v as usize))
    }

    const SIZE: usize = 2;
}
