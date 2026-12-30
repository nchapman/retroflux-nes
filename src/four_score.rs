//! Which cartridges are played through a Four Score.
//!
//! The adapter plugs into the console, so no cartridge can report it, and NES
//! 2.0 headers name it for more dumps than the reference does. To match the
//! reference, this is its own list by ROM checksum: FCEUmm fb919fb,
//! drivers/libretro/libretro.c (GPL-2.0-or-later). It is the one place where
//! behavior depends on the game. Keep it identical to the reference's active
//! entries, omissions included.

/// CRC-32 of PRG ROM followed by CHR ROM.
const CARTRIDGES: &[u32] = &[
    0x1ebb_5b42, // Bomberman II (USA)
    0xf99e_37eb, // Chris Evert & Ivan Lendl in Top Players' Tennis (USA)
    0x48b8_ee58, // Four Players' Tennis (Europe)
    0x27ca_0679, // Danny Sullivan's Indy Heat (Europe)
    0x79f6_88bc, // Gauntlet II (Europe)
    0x1b71_ccdb, // Gauntlet II (USA)
    0x1352_f1b9, // Greg Norman's Golf Power (USA)
    0x2e6e_e98d, // Harlem Globetrotters (USA)
    0x0510_4517, // Ivan 'Ironman' Stewart's Super Off Road (Europe)
    0x4b04_1b6b, // Ivan 'Ironman' Stewart's Super Off Road (USA)
    0xf54b_34bd, // Kings of the Beach - Professional Beach Volleyball (USA)
    0xc6c2_edb5, // Magic Johnson's Fast Break (USA)
    0x0939_852f, // M.U.L.E. (USA)
    0x4e6b_9078, // Micro Mages
    0x2f69_8c4d, // Monster Truck Rally (USA)
    0xb9b4_d9e0, // NES Play Action Football (USA)
    0xda2c_b59a, // Nightmare on Elm Street, A (USA)
    0x8da6_667d, // Nintendo World Cup (Europe)
    0x7c16_f819, // Nintendo World Cup (Europe) (Rev A)
    0x7f08_d0d9, // Nintendo World Cup (Europe) (Rev B)
    0xa226_57fa, // Nintendo World Cup (USA)
    0x308d_a987, // R.C. Pro-Am II (Europe)
    0x9edd_2159, // R.C. Pro-Am II (USA)
    0x8fa6_e92c, // Rackets & Rivals (Europe)
    0xad03_94f0, // Roundball - 2-on-2 Challenge (Europe)
    0x6e4d_cfd2, // Roundball - 2-on-2 Challenge (USA)
    0x0abd_d5ca, // Spot - The Video Game (Japan)
    0xcfae_9dfa, // Spot - The Video Game (USA)
    0x0b8f_8128, // Smash T.V. (Europe)
    0x6ee9_4d32, // Smash T.V. (USA)
    0xcf44_87a2, // Super Jeopardy! (USA)
    0xc05a_63b2, // Super Spike V'Ball (Europe)
    0xe840_fd21, // Super Spike V'Ball (USA)
    0x407d_6ffd, // Super Spike V'Ball + Nintendo World Cup (USA)
    0xd153_caf6, // Swords and Serpents (Europe)
    0x4613_5141, // Swords and Serpents (France)
    0x3417_ec46, // Swords and Serpents (USA)
    0x6997_7c9e, // Battle City (Japan) (4 Players Hack)
    0x2da5_ece0, // Bomberman 3 (Homebrew)
    0x90d2_e9f0, // K.Y.F.F. (Homebrew)
    0x1394_ded0, // Super PakPak (Homebrew)
    0x7329_8c87, // Super Mario Bros. + Tetris + Nintendo World Cup (Europe)
    0xf46e_f39a, // Super Mario Bros. + Tetris + Nintendo World Cup (Europe) (Rev A)
];

/// Whether the reference connects a Four Score for this cartridge.
pub(crate) fn connected(prg: &[u8], chr: &[u8]) -> bool {
    CARTRIDGES.contains(&crc32(prg.iter().chain(chr)))
}

fn crc32<'a>(bytes: impl Iterator<Item = &'a u8>) -> u32 {
    !bytes.fold(!0, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 * (crc & 1))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_spans_both_roms() {
        // The standard CRC-32 check value.
        assert_eq!(crc32(b"1234".iter().chain(b"56789")), 0xcbf4_3926);
    }

    #[test]
    fn unlisted_cartridges_have_none() {
        assert!(!connected(&[0; 0x4000], &[0; 0x2000]));
    }
}
