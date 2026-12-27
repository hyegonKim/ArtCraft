//! Hopper-Style BasicBlock Control Flow Graph, CFG Minimap, Tags/Colors, and
//! 4-Mode Unified Renderer (`[ASM | CFG | Pseudocode | Hex]`).

use crate::pcode_sleigh::{
    decode_and_lift_arm64, decompile_instructions_to_pseudocode, DecodedInstruction,
    SwitchHintTable,
};
use crate::segment::{Segment, Tag};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub struct BasicBlock {
    pub index: usize,
    pub start_address: u64,
    pub end_address: u64,
    pub instructions: Vec<DecodedInstruction>,
    pub successors: Vec<u64>,
    pub tags: BTreeSet<Tag>,
}

#[derive(Debug, Clone)]
pub struct Procedure {
    pub name: String,
    pub entry_address: u64,
    pub basic_blocks: Vec<BasicBlock>,
    pub tags: BTreeSet<Tag>,
    pub register_renames: BTreeMap<u64, String>,
}

impl Procedure {
    /// Builds a Procedure and its BasicBlock Control Flow Graph starting at `entry_address`
    /// while updating Hopper byte states (`TYPE_PROCEDURE`, `TYPE_CODE`, `TYPE_NEXT`) in `seg`.
    pub fn analyze_arm64(
        name: impl Into<String>,
        entry_address: u64,
        max_instructions: usize,
        seg: &mut Segment,
        objc_stubs: &BTreeMap<u64, String>,
        switch_hints: &SwitchHintTable,
    ) -> Self {
        let proc_name = name.into();
        seg.set_name_at_address(entry_address, proc_name.clone());

        let mut decoded = Vec::new();
        let mut block_leaders: BTreeSet<u64> = BTreeSet::new();
        block_leaders.insert(entry_address);

        let mut cursor = entry_address;
        for idx in 0..max_instructions {
            let Some(word) = seg.read_u32_le(cursor) else {
                break;
            };
            let insn = decode_and_lift_arm64(cursor, word, seg, objc_stubs, switch_hints);

            if idx == 0 {
                seg.mark_as_procedure(cursor, 4);
            } else {
                seg.mark_as_code(cursor, 4);
            }

            if let Some(target) = insn.branch_target {
                seg.add_reference(cursor, target);
                if !insn.is_call {
                    block_leaders.insert(target);
                    block_leaders.insert(cursor + 4);
                }
            }

            let is_ret = insn.is_ret;
            decoded.push(insn);
            cursor += 4;
            if is_ret {
                break;
            }
        }

        // Partition instructions into Hopper BasicBlocks
        let mut basic_blocks = Vec::new();
        let mut current_insns = Vec::new();
        let mut current_start = entry_address;

        for insn in decoded {
            if !current_insns.is_empty() && block_leaders.contains(&insn.address) {
                let last_addr = insn.address;
                let succs = compute_successors(&current_insns, Some(last_addr));
                basic_blocks.push(BasicBlock {
                    index: basic_blocks.len(),
                    start_address: current_start,
                    end_address: last_addr,
                    instructions: std::mem::take(&mut current_insns),
                    successors: succs,
                    tags: BTreeSet::new(),
                });
                current_start = insn.address;
            }
            current_insns.push(insn);
        }

        if !current_insns.is_empty() {
            let end_addr = current_insns
                .last()
                .map(|i| i.address + 4)
                .unwrap_or(current_start);
            let succs = compute_successors(&current_insns, None);
            basic_blocks.push(BasicBlock {
                index: basic_blocks.len(),
                start_address: current_start,
                end_address: end_addr,
                instructions: current_insns,
                successors: succs,
                tags: BTreeSet::new(),
            });
        }

        Self {
            name: proc_name,
            entry_address,
            basic_blocks,
            tags: BTreeSet::new(),
            register_renames: BTreeMap::new(),
        }
    }

    /// Renders Hopper's 4-Mode Unified View (`ASM`, `CFG` + Minimap, `Pseudocode`, `Hex`).
    pub fn render_four_modes(&self, seg: &Segment) -> String {
        let mut out = String::new();

        // MODE 1: Assembly View (with ByteType, XREFs, ObjC selectors, and inline comments)
        out.push_str("=== [Mode 1: Hopper Assembly + Byte-State View] ===\n");
        for bb in &self.basic_blocks {
            out.push_str(&format!(
                "; BasicBlock #{} (0x{:x} .. 0x{:x}) succs={:?}\n",
                bb.index, bb.start_address, bb.end_address, bb.successors
            ));
            for insn in &bb.instructions {
                let btype = seg.get_type_at_address(insn.address).as_str();
                let args = insn.formatted_args.join(", ");
                let xrefs: Vec<String> = seg
                    .refs_to
                    .get(&insn.address)
                    .map(|set| set.iter().map(|a| format!("0x{:x}", a)).collect())
                    .unwrap_or_default();
                let xref_note = if xrefs.is_empty() {
                    String::new()
                } else {
                    format!(" ; XREF: {}", xrefs.join(", "))
                };
                out.push_str(&format!(
                    "0x{:09x} [{:<9}]  {:02x} {:02x} {:02x} {:02x}   {:<8} {:<28}{}\n",
                    insn.address,
                    btype,
                    insn.bytes[0],
                    insn.bytes[1],
                    insn.bytes[2],
                    insn.bytes[3],
                    insn.mnemonic,
                    args,
                    xref_note
                ));
            }
        }

        // MODE 2: Control Flow Graph (CFG) + Minimap (`ICCFGMiniMapViewController` equivalent)
        out.push_str("\n=== [Mode 2: Control Flow Graph (CFG) & Minimap] ===\n");
        for bb in &self.basic_blocks {
            let tag_list: Vec<&str> = bb.tags.iter().map(|t| t.name.as_str()).collect();
            out.push_str(&format!(
                "┌── [BB#{} @ 0x{:x}] tags={:?} ──┐\n",
                bb.index, bb.start_address, tag_list
            ));
            for insn in &bb.instructions {
                out.push_str(&format!(
                    "│ 0x{:x}: {} {}\n",
                    insn.address,
                    insn.mnemonic,
                    insn.formatted_args.join(", ")
                ));
            }
            let edges: Vec<String> = bb
                .successors
                .iter()
                .map(|s| format!("-> 0x{:x}", s))
                .collect();
            out.push_str(&format!("└── Edges: {} ──┘\n", edges.join(" | ")));
        }

        // MODE 3: Hybrid P-Code + ObjC Decompiler Pseudocode
        out.push_str("\n=== [Mode 3: Ghidra P-Code + Hopper ObjC Decompiler] ===\n");
        let all_insns: Vec<DecodedInstruction> = self
            .basic_blocks
            .iter()
            .flat_map(|b| b.instructions.iter().cloned())
            .collect();
        out.push_str(&decompile_instructions_to_pseudocode(
            &self.name,
            self.entry_address,
            &all_insns,
            seg,
        ));

        // MODE 4: Synchronized Hex + Byte-Type Inspector View
        out.push_str("\n=== [Mode 4: Synchronized Hex & ByteType Inspector] ===\n");
        let total_len = self
            .basic_blocks
            .last()
            .map(|b| (b.end_address - self.entry_address) as usize)
            .unwrap_or(16)
            .min(64);
        if let Some(raw) = seg.read_bytes(self.entry_address, total_len) {
            for (chunk_idx, chunk) in raw.chunks(16).enumerate() {
                let row_addr = self.entry_address + (chunk_idx * 16) as u64;
                let hex_cols: Vec<String> = chunk.iter().map(|b| format!("{:02x}", b)).collect();
                let ascii_cols: String = chunk
                    .iter()
                    .map(|&b| if (0x20..=0x7e).contains(&b) { b as char } else { '.' })
                    .collect();
                out.push_str(&format!(
                    "0x{:09x}  {:<47}  |{}|\n",
                    row_addr,
                    hex_cols.join(" "),
                    ascii_cols
                ));
            }
        }

        out
    }

    /// Exports the `Procedure` Control Flow Graph in Graphviz `.dot` format.
    pub fn render_cfg_dot(&self) -> String {
        let mut dot = String::from(
            "digraph ProcedureCFG {\n  rankdir=TB;\n  node [shape=box, fontname=\" monospace\", style=\"filled,rounded\", fillcolor=\"#1e293b\", fontcolor=\"#f8fafc\", color=\"#38bdf8\"];\n  edge [color=\"#94a3b8\", penwidth=1.4];\n",
        );
        let addr_to_idx: BTreeMap<u64, usize> = self
            .basic_blocks
            .iter()
            .map(|b| (b.start_address, b.index))
            .collect();
        for bb in &self.basic_blocks {
            let mut label = format!("BB#{} @ 0x{:x}\\l", bb.index, bb.start_address);
            for insn in &bb.instructions {
                let text = format!(
                    "0x{:x}: {} {}",
                    insn.address,
                    insn.mnemonic,
                    insn.formatted_args.join(", ")
                );
                label.push_str(&text.replace('"', "\\\""));
                label.push_str("\\l");
            }
            let border = bb
                .tags
                .iter()
                .next()
                .map(|t| t.color_hex.as_str())
                .unwrap_or("#38bdf8");
            dot.push_str(&format!(
                "  bb{} [label=\"{}\", color=\"{}\"];\n",
                bb.index, label, border
            ));
            for (s_idx, succ) in bb.successors.iter().enumerate() {
                let edge_color = match (bb.successors.len(), s_idx) {
                    (2, 0) => "#22c55e", // taken branch
                    (2, 1) => "#ef4444", // fallthrough
                    (n, _) if n > 2 => "#eab308", // switch case
                    _ => "#38bdf8",
                };
                if let Some(&dst_bb) = addr_to_idx.get(succ) {
                    dot.push_str(&format!(
                        "  bb{} -> bb{} [color=\"{}\"];\n",
                        bb.index, dst_bb, edge_color
                    ));
                } else {
                    dot.push_str(&format!(
                        "  ext_{succ:x} [label=\"0x{succ:x}\", shape=ellipse];\n  bb{} -> ext_{succ:x} [color=\"{}\", style=dashed];\n",
                        bb.index, edge_color
                    ));
                }
            }
        }
        dot.push_str("}\n");
        dot
    }

    /// Exports a self-contained dark-mode SVG diagram of the BasicBlock Control Flow Graph
    /// (Hopper 6.7 CFG + Minimap vector export parity).
    pub fn render_cfg_svg(&self) -> String {
        let node_w = 420usize;
        let pad_x = 48usize;
        let gap_y = 44usize;
        let mut y_cursor = 64usize;
        let mut boxes: Vec<(usize, u64, usize, usize, String)> = Vec::new();
        let mut addr_to_idx = BTreeMap::new();

        for bb in &self.basic_blocks {
            addr_to_idx.insert(bb.start_address, bb.index);
            let h = 42 + bb.instructions.len() * 20;
            let stroke = bb
                .tags
                .iter()
                .next()
                .map(|t| t.color_hex.clone())
                .unwrap_or_else(|| "#38bdf8".to_string());
            boxes.push((bb.index, bb.start_address, y_cursor, h, stroke));
            y_cursor += h + gap_y;
        }

        let width = node_w + pad_x * 2 + 80;
        let height = y_cursor.max(160) + 32;
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">\n\
             <rect width=\"100%\" height=\"100%\" fill=\"#0f172a\"/>\n\
             <text x=\"{pad_x}\" y=\"34\" fill=\"#e2e8f0\" font-family=\"monospace\" font-size=\"15\" font-weight=\"bold\">CFG: {} @ 0x{:x}</text>\n",
            xml_escape(&self.name),
            self.entry_address
        );

        // Draw directed edges first
        for bb in &self.basic_blocks {
            let (_, _, src_y, src_h, _) = boxes[bb.index];
            let x_mid = pad_x + node_w / 2;
            for (s_idx, succ) in bb.successors.iter().enumerate() {
                if let Some(&dst_idx) = addr_to_idx.get(succ) {
                    let (_, _, dst_y, _, _) = boxes[dst_idx];
                    let color = match (bb.successors.len(), s_idx) {
                        (2, 0) => "#22c55e",
                        (2, 1) => "#ef4444",
                        (n, _) if n > 2 => "#eab308",
                        _ => "#38bdf8",
                    };
                    let x_off = (s_idx as isize - 1) * 18;
                    let sx = (x_mid as isize + x_off) as usize;
                    let sy = src_y + src_h;
                    if dst_y >= sy {
                        svg.push_str(&format!(
                            "  <path d=\"M {sx} {sy} C {sx} {}, {sx} {}, {sx} {dst_y}\" stroke=\"{color}\" stroke-width=\"2\" fill=\"none\"/>\n",
                            sy + 18,
                            dst_y.saturating_sub(18)
                        ));
                    } else {
                        let rail = pad_x + node_w + 28 + (s_idx * 10);
                        svg.push_str(&format!(
                            "  <path d=\"M {sx} {sy} L {rail} {sy} L {rail} {dst_y} L {} {dst_y}\" stroke=\"{color}\" stroke-width=\"2\" stroke-dasharray=\"4,3\" fill=\"none\"/>\n",
                            pad_x + node_w
                        ));
                    }
                }
            }
        }

        // Draw BasicBlock cards
        for bb in &self.basic_blocks {
            let (_, start_addr, top_y, h, ref stroke) = boxes[bb.index];
            svg.push_str(&format!(
                "  <rect x=\"{pad_x}\" y=\"{top_y}\" width=\"{node_w}\" height=\"{h}\" rx=\"8\" fill=\"#1e293b\" stroke=\"{stroke}\" stroke-width=\"1.8\"/>\n\
                 <text x=\"{}\" y=\"{}\" fill=\"#38bdf8\" font-family=\"monospace\" font-size=\"13\" font-weight=\"bold\">BB#{} [0x{:x}..0x{:x}]</text>\n",
                pad_x + 12,
                top_y + 22,
                bb.index,
                start_addr,
                bb.end_address
            ));
            for (line_idx, insn) in bb.instructions.iter().enumerate() {
                let iy = top_y + 42 + line_idx * 20;
                let line = format!(
                    "0x{:09x}  {:<6} {}",
                    insn.address,
                    insn.mnemonic,
                    insn.formatted_args.join(", ")
                );
                svg.push_str(&format!(
                    "  <text x=\"{}\" y=\"{iy}\" fill=\"#f1f5f9\" font-family=\"monospace\" font-size=\"12\">{}</text>\n",
                    pad_x + 12,
                    xml_escape(&line)
                ));
            }
        }

        svg.push_str("</svg>\n");
        svg
    }

    /// Synchronized Address<->Assembly<->P-Code<->ByteType table for side-by-side Hopper/Ghidra UI views.
    pub fn synchronized_address_map(&self, seg: &Segment) -> Vec<SyncedViewRow> {
        let mut rows = Vec::new();
        for bb in &self.basic_blocks {
            for insn in &bb.instructions {
                rows.push(SyncedViewRow {
                    address: insn.address,
                    basic_block: bb.index,
                    byte_type: seg.get_type_at_address(insn.address).as_str(),
                    assembly: format!("{} {}", insn.mnemonic, insn.formatted_args.join(", "))
                        .trim()
                        .to_string(),
                    pcode_ops: insn.pcode.len(),
                    inline_comment: seg.inline_comments.get(&insn.address).cloned(),
                });
            }
        }
        rows
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedViewRow {
    pub address: u64,
    pub basic_block: usize,
    pub byte_type: &'static str,
    pub assembly: String,
    pub pcode_ops: usize,
    pub inline_comment: Option<String>,
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn compute_successors(insns: &[DecodedInstruction], fallthrough: Option<u64>) -> Vec<u64> {
    let Some(last) = insns.last() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if last.is_ret {
        return out;
    }
    if let Some(crate::pcode_sleigh::PcodeOp::BranchInd { switch_targets, .. }) = last.pcode.first()
    {
        return switch_targets.clone();
    }
    if let Some(target) = last.branch_target {
        if !last.is_call {
            out.push(target);
        }
    }
    if !last.is_unconditional_jump {
        if let Some(ft) = fallthrough {
            if !out.contains(&ft) {
                out.push(ft);
            }
        }
    }
    out
}
