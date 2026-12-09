use int_enum::IntEnum;

#[repr(u8)]
#[derive(Debug, Copy, Clone, PartialEq, Eq, IntEnum)]
pub enum Opcode {
    Add = 0x1,
    Subtract,
    Multiply,
    Divide,
    Multiply_,
    Add_,
    IsZero,
    Min,
    Max,
    LessThan,
    Dot,
    Merge1_3,
    Merge2_2,
    Merge3_1,

    Cubic = 0x0F,
    Unknown0x10,
    Unknown0x11,
    Unknown0x12,
    Lerp,
    LerpSaturated,

    MultiplyAdd = 0x15,
    Clamp,
    Unknown0x17,
    Abs,
    Signum,
    Floor,
    Ceil,
    Round,
    Frac,
    Unknown0x1E,
    Unknown0x1F,
    Negate,
    VectorRotationsSin,
    VectorRotationsCos,
    VectorRotationsSinCos,

    Splat = 0x28,
    Permute,
    Saturate,
    Unknown0x24,
    Unknown0x25,
    Unknown0x26,
    Triangle,
    Jitter,
    Wander,
    Rand,
    RandSmooth,
    Unknown0x2C,
    Unknown0x2D,
    TransformVec4,

    CompareLessThan = 0x3b,
    CompareLessEqual,
    CompareGreaterThan,
    CompareGreaterEqual,
    CompareEqual,
    CompareNotEqual,
    CompareNotZeroTernary,

    PushConstVec4 = 0x42,
    LerpConstant,
    LerpConstantSaturated,

    Spline4Const = 0x45,
    Spline8Const,
    Spline8ChainConst,
    Gradient4Const,
    Unknown0x49,

    Unknown0x4A = 0x4a,
    PopOutput = 0x4c,

    // Extended instruction set (only used internally by the interpreter)
    ExtReturn = 0x80,
}

impl Opcode {
    /// Returns the size of the opcode in bytes, including the opcode itself.
    pub const fn size(&self) -> usize {
        match self {
            Self::Add
            | Self::Add_
            | Self::Subtract
            | Self::Multiply
            | Self::Multiply_
            | Self::Divide
            | Self::IsZero
            | Self::Min
            | Self::Max
            | Self::LessThan
            | Self::Dot
            | Self::Merge1_3
            | Self::Merge2_2
            | Self::Merge3_1
            | Self::Cubic
            | Self::Unknown0x10
            | Self::Unknown0x11
            | Self::Unknown0x12
            | Self::Lerp
            | Self::LerpSaturated
            | Self::MultiplyAdd
            | Self::Clamp
            | Self::Unknown0x17
            | Self::Abs
            | Self::Signum
            | Self::Floor
            | Self::Ceil
            | Self::Round
            | Self::Frac
            | Self::Unknown0x1E
            | Self::Unknown0x1F
            | Self::Negate
            | Self::VectorRotationsSin
            | Self::VectorRotationsCos
            | Self::VectorRotationsSinCos
            | Self::Splat
            | Self::Saturate
            | Self::Triangle
            | Self::Jitter
            | Self::Wander
            | Self::Rand
            | Self::RandSmooth
            | Self::Unknown0x25
            | Self::Unknown0x26
            | Self::TransformVec4
            | Self::Unknown0x24
            | Self::Unknown0x2C
            | Self::Unknown0x2D
            | Self::CompareLessThan
            | Self::CompareLessEqual
            | Self::CompareGreaterThan
            | Self::CompareGreaterEqual
            | Self::CompareEqual
            | Self::CompareNotEqual
            | Self::CompareNotZeroTernary => 1,

            Self::PopOutput | Self::Permute => 2,

            Self::PushConstVec4
            | Self::LerpConstant
            | Self::LerpConstantSaturated
            | Self::Spline4Const
            | Self::Spline8ChainConst
            | Self::Gradient4Const
            | Self::Spline8Const
            | Self::Unknown0x49 => 3,

            Self::ExtReturn => 1,

            // Unknowns
            Self::Unknown0x4A => 2,
        }
    }
}
pub fn disassemble(bytes: &[u8]) -> anyhow::Result<Vec<String>> {
    let mut result = Vec::new();

    let mut offset = 0;
    while offset < bytes.len() {
        let ptr = &bytes[offset..];
        let Ok(opcode) = Opcode::try_from(ptr[0]) else {
            return Err(anyhow::anyhow!(
                "Unknown opcode 0x{:02X} (remaining bytes {:02X?})",
                ptr[0],
                ptr
            ));
        };
        result.push(format!(
            "{:02X}: {:?} {:02X?}",
            offset,
            opcode,
            &ptr[1..opcode.size()]
        ));
        offset += opcode.size();
    }

    Ok(result)
}
