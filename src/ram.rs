//! The console's two 2 KiB chips. Standalone PPU users keep their byte array;
//! the loaded machine uses SDK cells on the same fetch and write paths.
use crate::snapshot::{Pack, Reader, Result, Writer};
use retroflux_sdk::LiveMemory;

pub(crate) const SIZE: usize = 0x800;

pub trait Ram {
    fn capacity(&self) -> usize {
        SIZE
    }
    fn load(&self, index: usize) -> u8;
    fn store(&mut self, index: usize, value: u8);
    fn block<const N: usize>(&self, start: usize) -> [u8; N] {
        std::array::from_fn(|i| self.load(start + i))
    }
}

impl Ram for [u8; SIZE] {
    fn load(&self, index: usize) -> u8 {
        self[index]
    }
    fn store(&mut self, index: usize, value: u8) {
        self[index] = value;
    }
}

impl Ram for [u8] {
    fn capacity(&self) -> usize {
        self.len()
    }
    fn load(&self, index: usize) -> u8 {
        self[index]
    }
    fn store(&mut self, index: usize, value: u8) {
        self[index] = value;
    }
}

pub(crate) struct Chip(LiveMemory);

impl std::fmt::Debug for Chip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.0.cells().iter().map(std::cell::Cell::get))
            .finish()
    }
}

impl Chip {
    pub fn new(value: u8) -> Self {
        let chip = Self(LiveMemory::new(SIZE));
        for cell in chip.0.cells() {
            cell.set(value);
        }
        chip
    }

    pub fn live(&self) -> &LiveMemory {
        &self.0
    }

    // Only after all checks pass: publish the decoded bytes through the old
    // allocation and keep that allocation in the machine being installed.
    pub fn commit(&mut self, decoded: &mut Self) {
        for (dst, src) in self.0.cells().iter().zip(decoded.0.cells()) {
            dst.set(src.get());
        }
        std::mem::swap(self, decoded);
    }

    #[cfg(test)]
    pub fn fill(&mut self, range: std::ops::Range<usize>, value: u8) {
        for cell in &self.0.cells()[range] {
            cell.set(value);
        }
    }
}

// Machine clones (including the restore candidate) must be independent.
impl Clone for Chip {
    fn clone(&self) -> Self {
        Self(self.0.detached_copy())
    }
}

impl Ram for Chip {
    fn load(&self, index: usize) -> u8 {
        self.0.cells()[index].get()
    }
    fn store(&mut self, index: usize, value: u8) {
        self.0.cells()[index].set(value);
    }
    fn block<const N: usize>(&self, start: usize) -> [u8; N] {
        // Check the whole span once, so row fetches and DMA can vectorize.
        let src = &self.0.cells()[start..start + N];
        std::array::from_fn(|i| src[i].get())
    }
}

impl Pack for Chip {
    fn size(&self) -> usize {
        SIZE
    }
    fn put(&self, w: &mut Writer) -> Result<()> {
        let bytes = self.block::<SIZE>(0);
        Ok(w.bytes(&bytes)?)
    }
    fn get(&mut self, r: &mut Reader) -> Result<()> {
        for (cell, &byte) in self.0.cells().iter().zip(r.bytes(SIZE)?) {
            cell.set(byte);
        }
        Ok(())
    }
}
