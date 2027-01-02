//! Probe the built cdylib directly: the general-purpose LibretroSession
//! stops after a rejected restore because arbitrary cores may mutate on error.

#[path = "../../../tests/support/counter.rs"]
mod counter;
#[path = "../../../tests/support/export.rs"]
mod export;

use retroflux_libretro_export::sys;
use std::ffi::c_void;
use std::ptr;

extern "C" fn environment(command: u32, _: *mut c_void) -> bool {
    command == sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT
}

extern "C" fn poll() {}
extern "C" fn input(_: u32, _: u32, _: u32, _: u32) -> i16 {
    0
}
extern "C" fn video(_: *const c_void, _: u32, _: u32, _: usize) {}
extern "C" fn audio(_: *const i16, frames: usize) -> usize {
    frames
}

#[test]
fn export_preserves_live_memory_and_cheats_across_restores() {
    let rom = counter::counter_rom();
    let game = sys::retro_game_info {
        path: ptr::null(),
        data: rom.as_ptr().cast(),
        size: rom.len(),
        meta: ptr::null(),
    };
    // SAFETY: This test alone owns the workspace-built library on this thread.
    // Signatures follow the pinned libretro ABI. The callbacks and game bytes
    // outlive all calls; state buffers are disjoint from the core. Access the
    // checked RAM windows only between calls, before unload.
    unsafe {
        let library = libloading::Library::new(export::build_export()).unwrap();
        macro_rules! bind {
            ($($name:ident($($arg:ty),*) $(-> $result:ty)?;)+) => {$(
                let $name = library.get::<unsafe extern "C" fn($($arg),*) $(-> $result)?>(
                    stringify!($name).as_bytes(),
                ).unwrap();
            )+};
        }
        bind! {
            retro_set_environment(sys::retro_environment_t);
            retro_set_input_poll(sys::retro_input_poll_t);
            retro_set_input_state(sys::retro_input_state_t);
            retro_set_video_refresh(sys::retro_video_refresh_t);
            retro_set_audio_sample_batch(sys::retro_audio_sample_batch_t);
            retro_init();
            retro_load_game(*const sys::retro_game_info) -> bool;
            retro_run();
            retro_reset();
            retro_cheat_set(u32, bool, *const std::ffi::c_char);
            retro_cheat_reset();
            retro_serialize_size() -> usize;
            retro_serialize(*mut c_void, usize) -> bool;
            retro_unserialize(*const c_void, usize) -> bool;
            retro_get_memory_size(u32) -> usize;
            retro_get_memory_data(u32) -> *mut c_void;
            retro_unload_game();
            retro_deinit();
        }
        retro_set_environment(Some(environment));
        retro_set_input_poll(Some(poll));
        retro_set_input_state(Some(input));
        retro_set_video_refresh(Some(video));
        retro_set_audio_sample_batch(Some(audio));
        retro_init();
        assert!(retro_load_game(&game));
        let capture = || {
            let mut bytes = vec![0u8; retro_serialize_size()];
            assert!(!bytes.is_empty());
            assert!(retro_serialize(bytes.as_mut_ptr().cast(), bytes.len()));
            bytes
        };
        let mut bad = capture();
        // NROM v1 ends in frame_done: reject after decoding RAM from power-on.
        let machine = export::normal_machine(&bad, 8192);
        *bad[machine].last_mut().unwrap() = 2;
        for _ in 0..6 {
            retro_run();
        }
        let live = capture();
        assert_eq!(retro_get_memory_size(sys::RETRO_MEMORY_SAVE_RAM), 8192);
        let save = retro_get_memory_data(sys::RETRO_MEMORY_SAVE_RAM).cast::<u8>();
        assert!(!save.is_null());
        assert_eq!(*save, 2);
        *save = 41; // frontend save newer than either snapshot
        assert!(!retro_unserialize(bad.as_ptr().cast(), bad.len()));
        assert!(capture() == live);
        assert_eq!(*save, 41);
        retro_run();
        assert_eq!(
            *save, 42,
            "the running cartridge increments live battery RAM"
        );
        assert!(capture() != live);

        // The cartridge increments $00 each frame. A freeze writes before INC.
        let ram = || {
            assert_eq!(retro_get_memory_size(sys::RETRO_MEMORY_SYSTEM_RAM), 2048);
            let data = retro_get_memory_data(sys::RETRO_MEMORY_SYSTEM_RAM).cast::<u8>();
            assert!(!data.is_null());
            data
        };
        retro_cheat_set(u32::MAX, true, c"0000:20".as_ptr());
        retro_cheat_set(7, true, c"0011:5A".as_ptr());
        retro_cheat_set(7, true, c"0011:00+bad".as_ptr());
        assert!(retro_unserialize(live.as_ptr().cast(), live.len()));
        retro_run();
        assert_eq!(*ram(), 0x21);
        assert_eq!(*ram().add(0x11), 0x5a);
        retro_cheat_set(u32::MAX, false, c"0000:20".as_ptr());
        retro_run();
        assert_eq!(*ram(), 0x22);
        // Patch INC's operand at $80C7 from $00 to $11 and freeze $11.
        retro_cheat_set(7, true, c"0011:5A+POGAYA".as_ptr());
        assert!(retro_unserialize(live.as_ptr().cast(), live.len()));
        let count = *ram();
        assert_eq!(*ram().add(0x11), 0xff);
        retro_run();
        assert_eq!(*ram(), count);
        assert_eq!(*ram().add(0x11), 0x5b);
        retro_cheat_reset();
        retro_run();
        assert_eq!(*ram(), count.wrapping_add(1));
        assert_eq!(*ram().add(0x11), 0x5b);
        retro_cheat_set(7, true, c"0011:5A".as_ptr());
        retro_reset();
        *ram().add(0x11) = 0;
        retro_run();
        assert_eq!(*ram().add(0x11), 0x5a);
        retro_cheat_reset();
        *ram().add(0x11) = 0;
        retro_run();
        assert_eq!(*ram().add(0x11), 0);
        retro_cheat_set(7, true, c"0011:5A".as_ptr());
        retro_unload_game();
        assert!(retro_load_game(&game));
        retro_run();
        assert_eq!(*ram().add(0x11), 0xff);
        retro_unload_game();
        retro_deinit();
    }
}
