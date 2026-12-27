//! Bandai serial saves. Reference: FCEUmm fb919fb boards/bandai.c and
//! eeprom_24C0x.c (CaH4e3, FCEUX team, GPL-2.0-or-later). The 24C01
//! embeds its address in the command; the 24C02 sends a separate byte.

use crate::snapshot::snapshot_record;

#[derive(Debug, Clone, Default)]
pub(super) struct Serial {
    pins: u8,
    phase: u8,
    bits: u8,
    shift: u8,
    address: u8,
    pub(super) output: bool,
}
snapshot_record!(Serial {
    pins,
    phase,
    bits,
    shift,
    address,
    output
});

const IDLE: u8 = 0;
const COMMAND: u8 = 1;
const ADDRESS: u8 = 2;
const WRITE: u8 = 3;
const READ: u8 = 4;

impl Serial {
    pub(super) fn valid(&self) -> bool {
        self.phase <= READ && self.bits <= 8
    }

    pub(super) fn drive(&mut self, pins: u8, memory: &mut [u8], separate_address: bool) {
        let old = std::mem::replace(&mut self.pins, pins);
        if pins & 32 == 0 {
            return;
        }
        let data = pins & 64 != 0;
        if old & 32 != 0 {
            if (old ^ pins) & 64 != 0 {
                self.phase = if data { IDLE } else { COMMAND };
                self.bits = 0;
                self.shift = 0;
            }
            return;
        }
        if self.phase == IDLE {
            return;
        }
        let index = usize::from(self.address);
        if self.bits == 8 {
            // Ninth clock acknowledges and primes the next byte.
            self.bits = 0;
            self.output = false;
            self.shift = if self.phase == READ { memory[index] } else { 0 };
            return;
        }
        if self.phase == READ {
            self.output = self.shift & 128 != 0;
        }
        self.shift = (self.shift << 1) | u8::from(data);
        self.bits += 1;
        if self.bits != 8 {
            return;
        }
        match self.phase {
            COMMAND => {
                if !separate_address {
                    self.address = self.shift >> 1;
                }
                self.phase = if data {
                    READ
                } else if separate_address {
                    ADDRESS
                } else {
                    WRITE
                };
            }
            ADDRESS => {
                self.address = self.shift;
                self.phase = WRITE;
            }
            WRITE | READ => {
                if self.phase == WRITE {
                    memory[index] = self.shift;
                }
                self.address = self.address.wrapping_add(1);
            }
            _ => {}
        }
    }
}
