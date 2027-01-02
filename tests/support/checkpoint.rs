use native_retroflux_nes::Core;
use retroflux_compare::parity::Parity;
use retroflux_libretro::LibretroSession;
use retroflux_sdk::host::{Host, SaveState};
use retroflux_test_host::{AudioRecorder, AvHistory, FrameRecorder, ScriptedInput};

/// Parity::checkpoint assumes identical containers. Compare the payload
/// instead, returning the raw state for cross-restore through both adapters.
pub fn capture(pair: &mut Parity<Core, LibretroSession>) -> Vec<u8> {
    let mut host = Host {
        video: &mut FrameRecorder::default(),
        audio: &mut AudioRecorder::default(),
        input: &mut ScriptedInput::default(),
        av: &mut AvHistory::default(),
    };
    let machine = pair.native.capture_state(&mut host).unwrap();
    let exported = pair.export.capture_state(&mut host).unwrap();
    let payload = super::export::normal_machine(&exported, pair.native.battery().len());
    assert!(exported[payload] == machine);
    machine
}
