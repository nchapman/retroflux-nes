//! Host-owned frame-start writes. Only the resulting RAM bytes enter snapshots.
use crate::machine::Machine;
use crate::ram::SIZE;
use retroflux_sdk::{Cheats, CoreError};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Freezes {
    // Ascending indices give the last entry priority, even across RAM mirrors.
    enabled: BTreeMap<u32, (usize, u8)>,
}

impl Freezes {
    pub fn apply(&self, machine: &mut Machine) {
        for &(offset, value) in self.enabled.values() {
            machine.write_ram(offset, value);
        }
    }
}

impl Cheats for Freezes {
    fn set(&mut self, index: u32, enabled: bool, code: &str) -> Result<(), CoreError> {
        let (address, value) = code
            .split_once(':')
            .filter(|(a, v)| a.len() == 4 && v.len() == 2)
            .filter(|(a, v)| a.bytes().chain(v.bytes()).all(|b| b.is_ascii_hexdigit()))
            .ok_or("expected a hexadecimal NES RAM code AAAA:VV")?;
        let address = usize::from_str_radix(address, 16)?;
        let value = u8::from_str_radix(value, 16)?;
        if address >= 0x2000 {
            return Err("NES freezes require internal CPU RAM ($0000-$1FFF)".into());
        }
        if enabled {
            self.enabled.insert(index, (address % SIZE, value));
        } else {
            self.enabled.remove(&index);
        }
        Ok(())
    }

    fn clear(&mut self) {
        self.enabled.clear();
    }
}
