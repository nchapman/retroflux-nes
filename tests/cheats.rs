//! Frame-start writes must reach CPU reads, not just the frontend's RAM view.
#[path = "support/counter.rs"]
mod counter;

use native_retroflux_nes::Core;
use retroflux_sdk::{Content, StateContext};
use retroflux_test_host::TestHost;

fn byte(host: &TestHost<Core>, addr: usize) -> u8 {
    let session = host.session();
    session
        .memory_map()
        .unwrap()
        .view(session)
        .unwrap()
        .read("", addr)
        .unwrap()
}

#[test]
fn indexed_freezes_precede_cpu_execution_and_reject_bad_replacements() {
    let rom = counter::counter_rom();
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(6).unwrap();
    let high = u32::MAX;
    host.session_mut().set_cheat(high, true, "0000:5a").unwrap();
    host.session_mut().set_cheat(2, true, "1800:10").unwrap();
    for code in [
        "0011:5G",
        "+011:55",
        "0011:+5",
        "2000:44",
        "0011:55+0012:66",
        "0011?00:66",
        "éé:55",
        "AAAAAA",
    ] {
        assert!(
            host.session_mut().set_cheat(high, true, code).is_err(),
            "{code}"
        );
    }
    host.run_frames(1).unwrap();
    assert_eq!(
        byte(&host, 0),
        0x5b,
        "INC $00 reads the highest index's byte"
    );
    host.run_frames(1).unwrap();
    assert_eq!(byte(&host, 0), 0x5b);
    host.session_mut()
        .set_cheat(high, false, "0000:5a")
        .unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(byte(&host, 0), 0x11);
    host.session_mut().clear_cheats().unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(byte(&host, 0), 0x12);
}

#[test]
fn restore_keeps_current_codes_outside_the_snapshot() {
    let rom = counter::counter_rom();
    for context in [StateContext::Normal, StateContext::Rollback] {
        let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
        let mut state = vec![0; host.session().state_bytes_for(context)];
        host.session_mut().set_cheat(5, true, "0011:42").unwrap();
        host.session().serialize_for(context, &mut state).unwrap();
        host.session_mut().set_cheat(5, true, "0011:5A").unwrap();
        let mut changed = state.clone();
        host.session().serialize_for(context, &mut changed).unwrap();
        assert!(changed == state);
        host.reset().unwrap();
        host.session_mut().unserialize_for(context, &state).unwrap();
        host.run_frames(1).unwrap();
        assert_eq!(byte(&host, 0x11), 0x5a);
        host.session_mut().clear_cheats().unwrap();
        host.session_mut().unserialize_for(context, &state).unwrap();
        host.run_frames(1).unwrap();
        assert_eq!(byte(&host, 0x11), 0xff);
    }
}
