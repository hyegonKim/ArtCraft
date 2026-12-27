//! HopperSDK 6.7.0 Type System (`HPTypeDesc`, `HPMethodSignature`), LEB128 Readers,
//! Hopper 6.6.2+ BinDiff Procedure Similarity Engine (`compare_procedures`), and
//! REA 7.2.0 Deterministic `ev_<sha256>` Evidence Digest Builder in pure zero-dependency Rust.

use crate::cfg_tags::Procedure;
use crate::pcode_sleigh::PcodeOp;
use std::collections::{BTreeMap, BTreeSet};

// ============================================================================
// Pure Safe-Rust SHA-256 & REA 7.2.0 `ev_<sha256>` Evidence Identifier
// ============================================================================

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Computes standard FIPS 180-4 SHA-256 over `data` in pure Safe Rust with zero dependencies.
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            let b = &chunk[i * 4..i * 4 + 4];
            w[i] = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (idx, word) in h.iter().enumerate() {
        out[idx * 4..idx * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = sha256_bytes(data);
    let mut s = String::with_capacity(64);
    for b in digest {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Builds an REA 7.2.0 deterministic Evidence ID (`ev_<sha256>`) over `(tool_domain, payload)`.
pub fn rea_evidence_id(tool_domain: &str, payload: &[u8]) -> String {
    let mut combined = Vec::with_capacity(tool_domain.len() + 1 + payload.len());
    combined.extend_from_slice(tool_domain.as_bytes());
    combined.push(b':');
    combined.extend_from_slice(payload);
    format!("ev_{}", sha256_hex(&combined))
}

// ============================================================================
// HopperSDK 6.7.0 `CommonTypes.h` + LEB128 Readers
// ============================================================================

/// Overflow-safe port of `AddressRange` (`HPAddressRangeIntersects`, `HPAddressRangeContains`)
/// from HopperSDK 6.7.0 `CommonTypes.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddressRange {
    pub from: u64,
    pub len: usize,
}

impl AddressRange {
    pub const fn new(from: u64, len: usize) -> Self {
        Self { from, len }
    }

    pub fn intersects(self, other: Self) -> bool {
        if self.from <= other.from {
            (other.from - self.from) < (self.len as u64)
        } else {
            (self.from - other.from) < (other.len as u64)
        }
    }

    pub fn contains(self, other: Self) -> bool {
        if other.from < self.from {
            return false;
        }
        let offset = other.from - self.from;
        if offset > self.len as u64 {
            return false;
        }
        (other.len as u64) <= (self.len as u64) - offset
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CommentCreationReason {
    None = 0,
    Unknown = 1,
    User = 2,
    Script = 3,
    Automatic = 4,
    Dynamic = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NameCreationReason {
    None = 0,
    Unknown = 1,
    User = 2,
    Script = 3,
    Import = 4,
    Metadata = 5,
    Automatic = 6,
}

/// Port of `HPDisassembledFile.readULEB128`: returns `(value, bytes_consumed)`.
pub fn read_uleb128(bytes: &[u8]) -> Option<(u64, usize)> {
    let mut result = 0u64;
    let mut shift = 0u32;
    for (idx, &byte) in bytes.iter().take(10).enumerate() {
        let low = u64::from(byte & 0x7f);
        if shift >= 64 || (shift == 63 && low > 1) {
            return None;
        }
        result |= low << shift;
        if (byte & 0x80) == 0 {
            return Some((result, idx + 1));
        }
        shift += 7;
    }
    None
}

/// Port of `HPDisassembledFile.readSLEB128`: returns `(value, bytes_consumed)`.
pub fn read_sleb128(bytes: &[u8]) -> Option<(i64, usize)> {
    let mut result = 0i64;
    let mut shift = 0u32;
    for (idx, &byte) in bytes.iter().take(10).enumerate() {
        if shift < 64 {
            result |= i64::from(byte & 0x7f) << shift;
        }
        shift += 7;
        if (byte & 0x80) == 0 {
            if shift < 64 && (byte & 0x40) != 0 {
                result |= !0i64 << shift;
            }
            return Some((result, idx + 1));
        }
    }
    None
}

// ============================================================================
// HopperSDK 6.7.0 `HPTypeDesc` & `HPMethodSignature`
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HPTypeStructField {
    pub name: String,
    pub field_type: HPTypeDesc,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HPTypeEnumField {
    pub name: String,
    pub value: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HPTypeDesc {
    Void,
    Int8,
    UInt8,
    Int16,
    UInt16,
    Int32,
    UInt32,
    Int64,
    UInt64,
    Float32,
    Float64,
    Pointer(Box<HPTypeDesc>),
    Array {
        element: Box<HPTypeDesc>,
        count: usize,
    },
    Struct {
        name: String,
        fields: Vec<HPTypeStructField>,
        single_line: bool,
    },
    Enum {
        name: String,
        byte_size: usize,
        fields: Vec<HPTypeEnumField>,
    },
    FunctionPointer(Box<HPMethodSignature>),
}

impl HPTypeDesc {
    pub fn size_of(&self) -> usize {
        match self {
            HPTypeDesc::Void => 0,
            HPTypeDesc::Int8 | HPTypeDesc::UInt8 => 1,
            HPTypeDesc::Int16 | HPTypeDesc::UInt16 => 2,
            HPTypeDesc::Int32 | HPTypeDesc::UInt32 | HPTypeDesc::Float32 => 4,
            HPTypeDesc::Int64
            | HPTypeDesc::UInt64
            | HPTypeDesc::Float64
            | HPTypeDesc::Pointer(_)
            | HPTypeDesc::FunctionPointer(_) => 8,
            HPTypeDesc::Array { element, count } => element.size_of().saturating_mul(*count),
            HPTypeDesc::Struct { fields, .. } => {
                fields.iter().map(|f| f.field_type.size_of()).sum()
            }
            HPTypeDesc::Enum { byte_size, .. } => (*byte_size).max(1),
        }
    }

    pub fn is_primitive(&self) -> bool {
        matches!(
            self,
            HPTypeDesc::Void
                | HPTypeDesc::Int8
                | HPTypeDesc::UInt8
                | HPTypeDesc::Int16
                | HPTypeDesc::UInt16
                | HPTypeDesc::Int32
                | HPTypeDesc::UInt32
                | HPTypeDesc::Int64
                | HPTypeDesc::UInt64
                | HPTypeDesc::Float32
                | HPTypeDesc::Float64
        )
    }

    pub fn is_structured(&self) -> bool {
        matches!(self, HPTypeDesc::Struct { .. })
    }

    pub fn is_enum(&self) -> bool {
        matches!(self, HPTypeDesc::Enum { .. })
    }

    pub fn short_string(&self) -> String {
        match self {
            HPTypeDesc::Void => "void".into(),
            HPTypeDesc::Int8 => "int8_t".into(),
            HPTypeDesc::UInt8 => "uint8_t".into(),
            HPTypeDesc::Int16 => "int16_t".into(),
            HPTypeDesc::UInt16 => "uint16_t".into(),
            HPTypeDesc::Int32 => "int32_t".into(),
            HPTypeDesc::UInt32 => "uint32_t".into(),
            HPTypeDesc::Int64 => "int64_t".into(),
            HPTypeDesc::UInt64 => "uint64_t".into(),
            HPTypeDesc::Float32 => "float".into(),
            HPTypeDesc::Float64 => "double".into(),
            HPTypeDesc::Pointer(inner) => format!("{} *", inner.short_string()),
            HPTypeDesc::Array { element, count } => format!("{}[{count}]", element.short_string()),
            HPTypeDesc::Struct { name, .. } => format!("struct {name}"),
            HPTypeDesc::Enum { name, .. } => format!("enum {name}"),
            HPTypeDesc::FunctionPointer(sig) => sig.string_with_method_name(Some("(*fn)")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HPMethodArgument {
    pub name: Option<String>,
    pub arg_type: HPTypeDesc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HPMethodSignature {
    pub return_type: HPTypeDesc,
    pub arguments: Vec<HPMethodArgument>,
}

impl HPMethodSignature {
    pub fn new(return_type: HPTypeDesc) -> Self {
        Self {
            return_type,
            arguments: Vec::new(),
        }
    }

    pub fn add_argument(&mut self, arg_type: HPTypeDesc, name: Option<impl Into<String>>) {
        self.arguments.push(HPMethodArgument {
            name: name.map(Into::into),
            arg_type,
        });
    }

    pub fn string_with_method_name(&self, method_name: Option<&str>) -> String {
        self.string_with_method_name_and_basename(method_name, "arg")
    }

    pub fn string_with_method_name_and_basename(
        &self,
        method_name: Option<&str>,
        default_basename: &str,
    ) -> String {
        let fn_name = method_name.unwrap_or("sub");
        if self.arguments.is_empty() {
            return format!("{} {fn_name}(void)", self.return_type.short_string());
        }
        let params: Vec<String> = self
            .arguments
            .iter()
            .enumerate()
            .map(|(idx, arg)| {
                let name = arg
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("{default_basename}{idx}"));
                let ty = arg.arg_type.short_string();
                if ty.ends_with('*') {
                    format!("{ty}{name}")
                } else {
                    format!("{ty} {name}")
                }
            })
            .collect();
        format!(
            "{} {fn_name}({})",
            self.return_type.short_string(),
            params.join(", ")
        )
    }
}

// ============================================================================
// Hopper 6.6.2 / 6.7.0 BinDiff Procedure Comparison (`compare_procedures`)
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureDiffReport {
    pub lhs_name: String,
    pub rhs_name: String,
    pub lhs_basic_blocks: usize,
    pub rhs_basic_blocks: usize,
    pub lhs_instructions: usize,
    pub rhs_instructions: usize,
    pub cfg_similarity: f64,
    pub mnemonic_jaccard: f64,
    pub pcode_similarity: f64,
    pub overall_similarity: f64,
    pub matched_blocks: Vec<(usize, usize)>,
    pub shared_objc_selectors: Vec<String>,
}

fn pcode_tag(op: &PcodeOp) -> &'static str {
    match op {
        PcodeOp::Copy { .. } => "COPY",
        PcodeOp::IntAdd { .. } => "INT_ADD",
        PcodeOp::IntSub { .. } => "INT_SUB",
        PcodeOp::IntAnd { .. } => "INT_AND",
        PcodeOp::IntEqual { .. } => "INT_EQUAL",
        PcodeOp::Load { .. } => "LOAD",
        PcodeOp::Store { .. } => "STORE",
        PcodeOp::Branch { .. } => "BRANCH",
        PcodeOp::CBranch { .. } => "CBRANCH",
        PcodeOp::BranchInd { .. } => "BRANCHIND",
        PcodeOp::Call { .. } => "CALL",
        PcodeOp::CallObjC { .. } => "CALL_OBJC",
        PcodeOp::Return { .. } => "RETURN",
        PcodeOp::Nop => "NOP",
    }
}

/// Compares two lifted `Procedure` CFGs using basic-block out-degree signatures, mnemonic bigrams,
/// P-Code opcode multiset cosine/L1 overlap, and Objective-C selector call sets (Hopper 6.6.2 BinDiff parity).
pub fn compare_procedures(lhs: &Procedure, rhs: &Procedure) -> ProcedureDiffReport {
    let lhs_insns: Vec<&str> = lhs
        .basic_blocks
        .iter()
        .flat_map(|b| b.instructions.iter().map(|i| i.mnemonic.as_str()))
        .collect();
    let rhs_insns: Vec<&str> = rhs
        .basic_blocks
        .iter()
        .flat_map(|b| b.instructions.iter().map(|i| i.mnemonic.as_str()))
        .collect();

    // 1. Mnemonic bigram/unigram Jaccard similarity
    let to_ngrams = |seq: &[&str]| -> BTreeSet<String> {
        let mut s = BTreeSet::new();
        for (idx, m) in seq.iter().enumerate() {
            s.insert(format!("1:{m}"));
            if let Some(next) = seq.get(idx + 1) {
                s.insert(format!("2:{m}->{next}"));
            }
        }
        s
    };
    let lg = to_ngrams(&lhs_insns);
    let rg = to_ngrams(&rhs_insns);
    let union_n = lg.union(&rg).count();
    let mnemonic_jaccard = if union_n == 0 {
        1.0
    } else {
        lg.intersection(&rg).count() as f64 / union_n as f64
    };

    // 2. P-Code opcode multiset overlap
    let mut lp: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut rp: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut l_sel = BTreeSet::new();
    let mut r_sel = BTreeSet::new();
    for b in &lhs.basic_blocks {
        for insn in &b.instructions {
            for op in &insn.pcode {
                *lp.entry(pcode_tag(op)).or_insert(0) += 1;
                if let PcodeOp::CallObjC { selector, .. } = op {
                    l_sel.insert(selector.clone());
                }
            }
        }
    }
    for b in &rhs.basic_blocks {
        for insn in &b.instructions {
            for op in &insn.pcode {
                *rp.entry(pcode_tag(op)).or_insert(0) += 1;
                if let PcodeOp::CallObjC { selector, .. } = op {
                    r_sel.insert(selector.clone());
                }
            }
        }
    }
    let all_ops: BTreeSet<&'static str> = lp.keys().chain(rp.keys()).copied().collect();
    let (mut min_sum, mut max_sum) = (0usize, 0usize);
    for k in all_ops {
        let a = lp.get(k).copied().unwrap_or(0);
        let b = rp.get(k).copied().unwrap_or(0);
        min_sum += a.min(b);
        max_sum += a.max(b);
    }
    let pcode_similarity = if max_sum == 0 {
        1.0
    } else {
        min_sum as f64 / max_sum as f64
    };

    // 3. CFG BasicBlock structural matching (out-degree + instruction-count signature)
    let mut matched_blocks = Vec::new();
    let mut used_rhs = BTreeSet::new();
    for lb in &lhs.basic_blocks {
        let l_sig: Vec<&str> = lb.instructions.iter().map(|i| i.mnemonic.as_str()).collect();
        let best = rhs
            .basic_blocks
            .iter()
            .filter(|rb| !used_rhs.contains(&rb.index))
            .find(|rb| {
                rb.successors.len() == lb.successors.len()
                    && rb
                        .instructions
                        .iter()
                        .map(|i| i.mnemonic.as_str())
                        .eq(l_sig.iter().copied())
            })
            .or_else(|| {
                rhs.basic_blocks
                    .iter()
                    .filter(|rb| !used_rhs.contains(&rb.index))
                    .find(|rb| rb.successors.len() == lb.successors.len())
            });
        if let Some(rb) = best {
            used_rhs.insert(rb.index);
            matched_blocks.push((lb.index, rb.index));
        }
    }
    let max_bb = lhs.basic_blocks.len().max(rhs.basic_blocks.len());
    let cfg_similarity = if max_bb == 0 {
        1.0
    } else {
        matched_blocks.len() as f64 / max_bb as f64
    };

    let overall_similarity =
        (0.35 * cfg_similarity + 0.35 * pcode_similarity + 0.30 * mnemonic_jaccard).clamp(0.0, 1.0);
    let shared_objc_selectors = l_sel.intersection(&r_sel).cloned().collect();

    ProcedureDiffReport {
        lhs_name: lhs.name.clone(),
        rhs_name: rhs.name.clone(),
        lhs_basic_blocks: lhs.basic_blocks.len(),
        rhs_basic_blocks: rhs.basic_blocks.len(),
        lhs_instructions: lhs_insns.len(),
        rhs_instructions: rhs_insns.len(),
        cfg_similarity,
        mnemonic_jaccard,
        pcode_similarity,
        overall_similarity,
        matched_blocks,
        shared_objc_selectors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pure_rust_sha256_and_rea_evidence_id() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let ev = rea_evidence_id("inspect_native_load_image", b"hopper-6.7.0");
        assert!(ev.starts_with("ev_"));
        assert_eq!(ev.len(), 67);
    }

    #[test]
    fn test_hopper_sdk_6_7_types_and_leb128() {
        assert_eq!(read_uleb128(&[0xe5, 0x8e, 0x26]), Some((624485, 3)));
        assert_eq!(read_sleb128(&[0xc0, 0xbb, 0x78]), Some((-123456, 3)));

        let r1 = AddressRange::new(0x1000, 0x40);
        let r2 = AddressRange::new(0x1010, 0x10);
        assert!(r1.contains(r2));
        assert!(r1.intersects(r2));
        assert!(!r2.contains(r1));

        let mut sig = HPMethodSignature::new(HPTypeDesc::Int32);
        sig.add_argument(
            HPTypeDesc::Pointer(Box::new(HPTypeDesc::UInt8)),
            Some("buf"),
        );
        sig.add_argument(HPTypeDesc::UInt64, Some("len"));
        assert_eq!(
            sig.string_with_method_name(Some("decode_packet")),
            "int32_t decode_packet(uint8_t *buf, uint64_t len)"
        );
    }
}
