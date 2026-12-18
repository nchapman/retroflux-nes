//! Synthetic machine. Keep host APIs and wall time out of this module.

pub(crate) const WIDTH: usize = 16;
pub(crate) const HEIGHT: usize = 8;

#[derive(Default)]
pub(crate) struct Machine {
    column: usize,
}

impl Machine {
    pub(crate) fn step(&mut self, reverse: bool) -> [[u16; WIDTH]; HEIGHT] {
        let mut row = [0; WIDTH];
        row[self.column] = if reverse { 0xf800 } else { 0x07e0 };
        let stride = if reverse { WIDTH - 1 } else { 1 };
        self.column = (self.column + stride) % WIDTH;
        [row; HEIGHT]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversing_at_the_left_edge_wraps() {
        let mut machine = Machine::default();
        assert_eq!(machine.step(true)[0][0], 0xf800);
        assert_eq!(machine.step(false)[0][WIDTH - 1], 0x07e0);
        assert_eq!(machine.step(false)[0][0], 0x07e0);
    }
}
