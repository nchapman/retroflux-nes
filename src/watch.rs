//! Only internal CPU RAM has a stable physical mapping in this pilot.
use crate::Core;
use retroflux_sdk::{
    BankWindow, CoreError, Emulator, FrameContext, InspectMemory, Location, LogicalAddress,
    MemoryRegion, ObservedEmulator, Step,
};
use retroflux_trace::watch::Watch;

pub(crate) const RAM: MemoryRegion = MemoryRegion {
    name: "cpu-ram",
    len: 0x800,
};

impl InspectMemory for Core {
    fn regions(&self) -> &[MemoryRegion] {
        &[RAM]
    }

    fn resolve(&self, address: LogicalAddress<'_>) -> Option<Location> {
        BankWindow::mirrored(
            LogicalAddress {
                space: "cpu",
                address: 0,
            },
            0x2000,
            RAM.len,
        )
        .resolve(address, RAM, 0)
    }

    fn peek(&self, location: Location) -> Option<u8> {
        if location.region != RAM.name {
            return None;
        }
        self.system_ram()
            .get(usize::try_from(location.offset).ok()?)
            .copied()
    }
}

impl ObservedEmulator<Watch> for Core {
    fn run_observed(
        &mut self,
        frame: &mut FrameContext<'_>,
        watch: &mut Watch,
    ) -> Result<Step, CoreError> {
        if self.peek(watch.target()).is_none() {
            return Err("expected an internal CPU RAM byte".into());
        }
        watch.begin_frame();
        self.run(frame, |machine| machine.run_observed(watch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_compare::capture::Capture;
    use retroflux_core::Session;
    use retroflux_recording::Frame;
    use retroflux_sdk::{Content, NativeSession};

    fn probe() -> Vec<u8> {
        let mut rom = vec![0; 16 + 0x4000];
        rom[..5].copy_from_slice(b"NES\x1a\x01");
        let code = [
            0xa9, 0x53, 0x85, 0x12, // STA $12
            0x8d, 0x12, 0x18, // same value via mirror
            0x8d, 0x12, 0x60, // cartridge RAM: not an alias
            0xa9, 0x80, 0x8d, 0, 0x20, // enable NMI
            0x4c, 0x0f, 0x80, // idle
            0x40, // RTI
        ];
        rom[16..16 + code.len()].copy_from_slice(&code);
        rom[16 + 0x3ffa..16 + 0x3ffe].copy_from_slice(&[0x12, 0x80, 0, 0x80]);
        rom
    }

    fn snapshot(session: &NativeSession<Core>) -> Vec<u8> {
        let mut bytes = vec![0; session.state_bytes()];
        session.serialize(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn physical_inspection_is_bounded_and_inert() {
        let session = NativeSession::<Core>::load(Content::Bytes(&probe())).unwrap();
        let before = snapshot(&session);
        let logical = |address| LogicalAddress {
            space: "cpu",
            address,
        };
        for address in 0..0x2000 {
            assert_eq!(
                session.resolve(logical(address)),
                RAM.location(address & 0x7ff)
            );
            assert_eq!(
                session.peek_logical(logical(address)),
                Some(session.system_ram()[address as usize & 0x7ff])
            );
        }
        for address in [0x2000, 0x2002, 0x4016, 0x6000, u64::MAX] {
            assert_eq!(session.peek_logical(logical(address)), None);
        }
        assert_eq!(
            session.resolve(LogicalAddress {
                space: "ppu",
                address: 0
            }),
            None
        );
        assert_eq!(
            session.peek(Location {
                region: "ppu",
                offset: 0
            }),
            None
        );
        assert_eq!(
            session.peek(Location {
                region: RAM.name,
                offset: RAM.len
            }),
            None
        );
        assert!(before == snapshot(&session));
    }

    #[test]
    fn aliases_preserve_logical_writer_and_noop_without_changing_execution() {
        let rom = probe();
        let load = || NativeSession::<Core>::load(Content::Bytes(&rom)).unwrap();
        let (mut plain, mut observed) = (load(), load());
        let (mut a, mut b) = (Capture::default(), Capture::default());
        let mut watch = Watch::new(RAM.location(0x12).unwrap());
        for _ in 0..7 {
            a.begin();
            b.begin();
            assert_eq!(
                plain.step(&mut a.host(&mut Frame::default())).unwrap(),
                Step::Continue
            );
            assert_eq!(
                observed
                    .step_observed(&mut b.host(&mut Frame::default()), &mut watch)
                    .unwrap(),
                Step::Continue
            );
            let left = a.finish().unwrap();
            let right = b.finish().unwrap();
            assert_eq!(left.video, right.video);
            assert_eq!(left.audio, right.audio);
            assert_eq!(left.av, right.av);
            assert!(snapshot(&plain) == snapshot(&observed));
        }
        let change = watch.last_change().unwrap();
        assert_eq!(
            (
                change.frame,
                change.index,
                change.pc,
                change.address,
                change.after
            ),
            (1, 1, Some(0x8002), 0x12, 0x53)
        );
        let store = watch.last_store().unwrap();
        assert_eq!(
            (
                store.index,
                store.pc,
                store.address,
                store.before,
                store.after
            ),
            (2, Some(0x8004), 0x1812, 0x53, 0x53)
        );
    }

    #[test]
    fn read_modify_write_commits_both_stores_but_invalid_targets_never_start() {
        let mut rom = probe();
        // INC $0812; JMP $8003. RAM powers on at $ff.
        rom[16..22].copy_from_slice(&[0xee, 0x12, 0x08, 0x4c, 3, 0x80]);
        let step = |watch: &mut Watch| {
            let mut session = NativeSession::<Core>::load(Content::Bytes(&rom)).unwrap();
            let mut host = Capture::default();
            session.step_observed(&mut host.host(&mut Frame::default()), watch)
        };
        let mut watch = Watch::new(RAM.location(0x12).unwrap());
        assert_eq!(step(&mut watch).unwrap(), Step::Continue);
        let store = watch.last_change().unwrap();
        assert_eq!(
            (store.index, store.pc, store.address),
            (2, Some(0x8000), 0x812)
        );
        assert_eq!((store.before, store.after), (0xff, 0));
        let mut invalid = Watch::new(Location {
            region: RAM.name,
            offset: RAM.len,
        });
        assert!(step(&mut invalid).is_err());
        assert_eq!(invalid.report()["frames"], 0);
    }

    #[test]
    fn hardware_interrupt_stack_stores_do_not_inherit_a_pc() {
        let mut session = NativeSession::<Core>::load(Content::Bytes(&probe())).unwrap();
        let mut host = Capture::default();
        let mut watch = Watch::new(RAM.location(0x1fd).unwrap());
        for _ in 0..7 {
            session
                .step_observed(&mut host.host(&mut Frame::default()), &mut watch)
                .unwrap();
        }
        assert_eq!(watch.last_store().unwrap().pc, None);
    }
}
