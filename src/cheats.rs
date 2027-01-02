//! Indexed frame-start freezes and address-specific Game Genie substitutions.
//! Format reference: FCEUmm fb919fb, src/cheat.c (see docs/quality.md).
use crate::{Core, machine::Machine, ram::SIZE};
use retroflux_sdk::{Cheats, CoreError};
use std::collections::BTreeMap;

const LIMIT: usize = 1024;
const PAGE: usize = 8192;

#[derive(Default)]
pub(crate) struct Codes(BTreeMap<u32, Vec<Code>>);

enum Code {
    Freeze(usize, u8),
    Genie(Patch),
}

#[derive(Clone, Copy, Debug)]
struct Patch {
    address: u16,
    value: u8,
    compare: Option<u8>,
}

fn parse(code: &str) -> Result<Code, CoreError> {
    if let Some((a, v)) = code.split_once(':') {
        if a.len() != 4
            || v.len() != 2
            || !a.bytes().chain(v.bytes()).all(|b| b.is_ascii_hexdigit())
        {
            return Err("expected a hexadecimal NES RAM code AAAA:VV".into());
        }
        let address = usize::from_str_radix(a, 16)?;
        if address >= 0x2000 {
            return Err("NES freezes require internal CPU RAM ($0000-$1FFF)".into());
        }
        return Ok(Code::Freeze(address % SIZE, u8::from_str_radix(v, 16)?));
    }
    if !matches!(code.len(), 6 | 8) {
        return Err("expected a six- or eight-letter NES Game Genie code".into());
    }
    let mut digits = [0u8; 8];
    for (out, letter) in digits.iter_mut().zip(code.bytes()) {
        *out = b"APZLGITYEOXUKSVN"
            .iter()
            .position(|&c| c == letter.to_ascii_uppercase())
            .ok_or("invalid NES Game Genie letter")? as u8;
    }
    // Each nibble borrows its high bit from a different letter. The third
    // letter's flag is redundant: the length determines whether to compare.
    let nibble = |lo: usize, hi: usize| digits[lo] & 7 | digits[hi] & 8;
    let address = u16::from_le_bytes([
        nibble(4, 3) | nibble(2, 1) << 4,
        nibble(5, 4) | (digits[3] | 8) << 4,
    ]);
    let value = nibble(0, code.len() - 1) | nibble(1, 0) << 4;
    let compare = (code.len() == 8).then(|| nibble(6, 5) | nibble(7, 6) << 4);
    Ok(Code::Genie(Patch {
        address,
        value,
        compare,
    }))
}

impl Codes {
    pub(crate) fn apply(&self, machine: &mut Machine) {
        for code in self.0.values().flatten() {
            if let Code::Freeze(offset, value) = *code {
                machine.write_ram(offset, value);
            }
        }
    }

    fn patches(&self) -> Option<Box<Patches>> {
        let mut patches = None;
        for code in self.0.values().flatten() {
            if let Code::Genie(patch) = *code {
                let pages = patches.get_or_insert_with(Box::<Patches>::default);
                pages.slots[usize::from(patch.address) / PAGE - 4].push(patch);
            }
        }
        patches
    }
}

impl Cheats for Core {
    fn set(&mut self, index: u32, enabled: bool, code: &str) -> Result<(), CoreError> {
        let mut entry = Vec::new();
        for part in code.split(['+', ';']) {
            if entry.len() == LIMIT || part.len() > 8 {
                return Err("oversize NES cheat entry".into());
            }
            entry.push(parse(part)?);
        }
        let slots = &mut self.codes.0;
        if enabled {
            let others: usize = slots
                .iter()
                .filter(|(i, _)| **i != index)
                .map(|(_, v)| v.len())
                .sum();
            if others + entry.len() > LIMIT {
                return Err("at most 1024 NES codes can be enabled".into());
            }
            slots.insert(index, entry);
        } else {
            slots.remove(&index);
        }
        self.machine.set_patches(self.codes.patches());
        Ok(())
    }

    fn clear(&mut self) {
        self.codes.0.clear();
        self.machine.set_patches(None);
    }
}

/// Derived CPU views, not serialized. Each CPU slot has its own shadow even
/// if two slots select the same physical bank. No per-fetch patch lookup.
#[derive(Clone, Debug, Default)]
pub(crate) struct Patches {
    slots: [Vec<Patch>; 4],
    source: [Option<usize>; 4],
}

impl Patches {
    pub(crate) fn map(&mut self, prg: &mut [u8], rom_len: usize, bases: &mut [usize; 4]) {
        let (rom, shadows) = prg.split_at_mut(rom_len);
        for (slot, base) in bases.iter_mut().enumerate() {
            if *base == usize::MAX || self.slots[slot].is_empty() {
                continue;
            }
            let start = slot * PAGE;
            if self.source[slot] != Some(*base) {
                let original = &rom[*base..*base + PAGE];
                let view = &mut shadows[start..start + PAGE];
                view.copy_from_slice(original);
                for patch in &self.slots[slot] {
                    let offset = usize::from(patch.address) % PAGE;
                    if patch.compare.is_none_or(|v| v == original[offset]) {
                        view[offset] = patch.value;
                    }
                }
                self.source[slot] = Some(*base);
            }
            *base = rom_len + start;
        }
    }
}
