use tiger_parse::FnvHash;

pub const FNV1_BASE: u32 = 0x811c9dc5;
pub const FNV1_PRIME: u32 = 0x01000193;

pub const fn fnv1(s: &str) -> FnvHash {
    let bytes = s.as_bytes();
    let mut acc = FNV1_BASE;
    let mut i = 0;
    while i < bytes.len() {
        acc = acc.wrapping_mul(FNV1_PRIME) ^ (bytes[i] as u32);
        i += 1;
    }
    acc
}
