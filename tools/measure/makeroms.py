"""Generate measurement cartridges (private, under NESMEASURE_DIR or /tmp/nesmeasure)."""
import os
import sys

sys.path.insert(0, os.path.dirname(__file__))
from nesasm import Asm, ines, solid_chr, write_rom

OUT = os.environ.get("NESMEASURE_DIR", "/tmp/nesmeasure")


def palette_rom():
    a = Asm(org=0x8000)
    a.label("reset")
    a.emit("sei")
    a.emit("cld")
    a.emit("ldx", "#$ff")
    a.emit("txs")
    a.emit("lda", "#$00")
    a.emit("sta", "$2000")
    a.emit("sta", "$2001")
    a.emit("bit", "$2002")
    a.label("w1")
    a.emit("bit", "$2002")
    a.emit("bpl", "w1")
    a.label("w2")
    a.emit("bit", "$2002")
    a.emit("bpl", "w2")
    # Fill nametable $2000 with tile 1 (960 bytes) then attributes 0 (64).
    a.emit("lda", "$2002")
    a.emit("lda", "#$20")
    a.emit("sta", "$2006")
    a.emit("lda", "#$00")
    a.emit("sta", "$2006")
    a.emit("ldx", "#$03")
    a.emit("ldy", "#$00")
    a.emit("lda", "#$01")
    a.label("f1")
    a.emit("sta", "$2007")
    a.emit("iny")
    a.emit("bne", "f1")
    a.emit("dex")
    a.emit("bne", "f1")
    a.emit("ldy", "#192")
    a.label("f2")
    a.emit("sta", "$2007")
    a.emit("dey")
    a.emit("bne", "f2")
    a.emit("lda", "#$00")
    a.emit("ldy", "#64")
    a.label("f3")
    a.emit("sta", "$2007")
    a.emit("dey")
    a.emit("bne", "f3")
    a.emit("lda", "#$00")
    a.emit("sta", "$00")          # current color
    a.emit("lda", "#$80")         # NMI on, background pattern table 0
    a.emit("sta", "$2000")
    a.label("loop")
    a.emit("lda", "#$00")
    a.emit("sta", "$02")
    a.label("wn")
    a.emit("lda", "$02")
    a.emit("beq", "wn")
    a.emit("lda", "$2002")
    a.emit("lda", "#$3f")
    a.emit("sta", "$2006")
    a.emit("lda", "#$00")
    a.emit("sta", "$2006")
    a.emit("lda", "$00")
    a.emit("ldx", "#32")
    a.label("wp")
    a.emit("sta", "$2007")
    a.emit("dex")
    a.emit("bne", "wp")
    a.emit("lda", "#$0a")         # background on, no left clip
    a.emit("sta", "$2001")
    a.emit("lda", "#3")
    a.emit("sta", "$01")
    a.label("hold")
    a.emit("lda", "#$00")
    a.emit("sta", "$02")
    a.label("wh")
    a.emit("lda", "$02")
    a.emit("beq", "wh")
    a.emit("dec", "$01")
    a.emit("bne", "hold")
    a.emit("inc", "$00")
    a.emit("lda", "$00")
    a.emit("cmp", "#64")
    a.emit("bne", "loop")
    a.label("done")
    a.emit("jmp", "done")
    a.label("nmi")
    a.emit("pha")
    a.emit("lda", "#$01")
    a.emit("sta", "$02")
    a.emit("pla")
    a.emit("rti")
    code = a.assemble()
    prg = bytearray(b"\xea" * 0x8000)
    prg[0:len(code)] = code
    # vectors at $FFFA
    prg[0x7FFA:0x7FFC] = a.labels["nmi"].to_bytes(2, "little")
    prg[0x7FFC:0x7FFE] = (0x8000).to_bytes(2, "little")
    prg[0x7FFE:0x8000] = (0x8000).to_bytes(2, "little")
    return ines(bytes(prg), solid_chr(), mirroring="vertical")




def mask_rom():
    """Phases of (palette color, PPUMASK): emphasis and grayscale behavior."""
    phases = []
    for e in range(8):
        for c in range(64):
            phases.append((c, 0x0A | (e << 5)))
    for c in range(64):
        phases.append((c, 0x0B))  # grayscale
    a = Asm(org=0x8000)
    a.label("reset")
    a.emit("sei")
    a.emit("cld")
    a.emit("ldx", "#$ff")
    a.emit("txs")
    a.emit("lda", "#$00")
    a.emit("sta", "$2000")
    a.emit("sta", "$2001")
    a.emit("bit", "$2002")
    a.label("w1")
    a.emit("bit", "$2002")
    a.emit("bpl", "w1")
    a.label("w2")
    a.emit("bit", "$2002")
    a.emit("bpl", "w2")
    a.emit("lda", "$2002")
    a.emit("lda", "#$20")
    a.emit("sta", "$2006")
    a.emit("lda", "#$00")
    a.emit("sta", "$2006")
    a.emit("ldx", "#$03")
    a.emit("ldy", "#$00")
    a.emit("lda", "#$01")
    a.label("f1")
    a.emit("sta", "$2007")
    a.emit("iny")
    a.emit("bne", "f1")
    a.emit("dex")
    a.emit("bne", "f1")
    a.emit("ldy", "#192")
    a.label("f2")
    a.emit("sta", "$2007")
    a.emit("dey")
    a.emit("bne", "f2")
    a.emit("lda", "#$00")
    a.emit("ldy", "#64")
    a.label("f3")
    a.emit("sta", "$2007")
    a.emit("dey")
    a.emit("bne", "f3")
    a.emit("lda", "#<table")
    a.emit("sta", "$07")
    a.emit("lda", "#>table")
    a.emit("sta", "$08")
    a.emit("lda", "#$80")
    a.emit("sta", "$2000")
    a.label("loop")
    a.emit("lda", "#$00")
    a.emit("sta", "$02")
    a.label("wn")
    a.emit("lda", "$02")
    a.emit("beq", "wn")
    # phase table at 'table': (color, mask) pairs, walked by pointer
    a.emit("ldy", "#$00")
    a.emit("lda", "($07),y")      # color
    a.emit("sta", "$04")
    a.emit("iny")
    a.emit("lda", "($07),y")      # mask
    a.emit("sta", "$05")
    a.emit("lda", "$2002")
    a.emit("lda", "#$3f")
    a.emit("sta", "$2006")
    a.emit("lda", "#$00")
    a.emit("sta", "$2006")
    a.emit("lda", "$04")
    a.emit("ldx", "#32")
    a.label("wp")
    a.emit("sta", "$2007")
    a.emit("dex")
    a.emit("bne", "wp")
    a.emit("lda", "$05")
    a.emit("sta", "$2001")
    a.emit("lda", "#$00")
    a.emit("sta", "$02")
    a.label("wh")
    a.emit("lda", "$02")
    a.emit("beq", "wh")
    a.emit("clc")
    a.emit("lda", "$07")
    a.emit("adc", "#2")
    a.emit("sta", "$07")
    a.emit("lda", "$08")
    a.emit("adc", "#0")
    a.emit("sta", "$08")
    a.emit("cmp", "#>table_end")
    a.emit("bcc", "loop")
    a.emit("bne", "done")
    a.emit("lda", "$07")
    a.emit("cmp", "#<table_end")
    a.emit("bcc", "loop")
    a.label("done")
    a.emit("jmp", "done")
    a.label("nmi")
    a.emit("pha")
    a.emit("lda", "#$01")
    a.emit("sta", "$02")
    a.emit("pla")
    a.emit("rti")
    a.label("table")
    for c, mask in phases:
        a.byte(c, mask)
    a.label("table_end")
    code = a.assemble()
    prg = bytearray(b"\xea" * 0x8000)
    prg[0:len(code)] = code
    prg[0x7FFA:0x7FFC] = a.labels["nmi"].to_bytes(2, "little")
    prg[0x7FFC:0x7FFE] = (0x8000).to_bytes(2, "little")
    prg[0x7FFE:0x8000] = (0x8000).to_bytes(2, "little")
    return ines(bytes(prg), solid_chr(), mirroring="vertical"), phases



def apu_rom(writes, nmi_loop=True):
    """Write APU registers at reset, then idle. writes = [(addr, value), ...]."""
    a = Asm(org=0x8000)
    a.label("reset")
    a.emit("sei")
    a.emit("cld")
    a.emit("ldx", "#$ff")
    a.emit("txs")
    for addr, value in writes:
        a.emit("lda", f"#{value}")
        a.emit("sta", f"${addr:04x}")
    if nmi_loop:
        a.emit("lda", "#$80")
        a.emit("sta", "$2000")
    a.label("idle")
    a.emit("jmp", "idle")
    a.label("nmi")
    a.emit("rti")
    code = a.assemble()
    prg = bytearray(b"\xea" * 0x8000)
    prg[0:len(code)] = code
    prg[0x7FFA:0x7FFC] = a.labels["nmi"].to_bytes(2, "little")
    prg[0x7FFC:0x7FFE] = (0x8000).to_bytes(2, "little")
    prg[0x7FFE:0x8000] = (0x8000).to_bytes(2, "little")
    return ines(bytes(prg), solid_chr(), mirroring="vertical")


PULSE_SETUP = [
    (0x4015, 0x01),          # enable pulse 1
    (0x4000, 0x3F),          # duty 0, halt, constant vol 15
    (0x4001, 0x08),          # sweep off
    (0x4002, 0xFD),          # period low  (253 -> ~440 Hz)
    (0x4003, 0x00),          # period high 0, length load
]


def audio_roms():
    roms = {}
    roms["silence"] = apu_rom([(0x4015, 0x00)])
    for duty in range(4):
        w = list(PULSE_SETUP)
        w[1] = (0x4000, (duty << 6) | 0x3F)
        roms[f"pulse_d{duty}"] = apu_rom(w)
    w = list(PULSE_SETUP); w[1] = (0x4000, 0x31)  # vol 1
    roms["pulse_v1"] = apu_rom(w)
    w = list(PULSE_SETUP); w[1] = (0x4000, 0x38)  # vol 8
    roms["pulse_v8"] = apu_rom(w)
    roms["triangle"] = apu_rom([
        (0x4015, 0x04),
        (0x4008, 0xFF),       # linear counter max, halt
        (0x400A, 0xFD),
        (0x400B, 0x00),
    ])
    roms["noise"] = apu_rom([
        (0x4015, 0x08),
        (0x400C, 0x1F),       # halt, constant vol 15
        (0x400E, 0x00),       # period 0, long mode
        (0x400F, 0x01),
    ])
    roms["noise_short"] = apu_rom([
        (0x4015, 0x08),
        (0x400C, 0x1F),
        (0x400E, 0x80),       # period 0, short mode
        (0x400F, 0x01),
    ])
    roms["two_pulse"] = apu_rom([
        (0x4015, 0x03),
        (0x4000, 0x3F), (0x4001, 0x08), (0x4002, 0xFD), (0x4003, 0x00),
        (0x4004, 0x3F), (0x4005, 0x08), (0x4006, 0xFD), (0x4007, 0x00),
    ])
    roms["pulse_tri"] = apu_rom([
        (0x4015, 0x05),
        (0x4000, 0x3F), (0x4001, 0x08), (0x4002, 0xFD), (0x4003, 0x00),
        (0x4008, 0xFF), (0x400A, 0xFD), (0x400B, 0x00),
    ])
    roms["all"] = apu_rom([
        (0x4015, 0x0F),
        (0x4000, 0x3F), (0x4001, 0x08), (0x4002, 0xFD), (0x4003, 0x00),
        (0x4004, 0x7F), (0x4005, 0x08), (0x4006, 0xFD), (0x4007, 0x00),
        (0x4008, 0xFF), (0x400A, 0xFD), (0x400B, 0x00),
        (0x400C, 0x1F), (0x400E, 0x00), (0x400F, 0x01),
    ])
    return roms


if __name__ == "__main__":
    os.makedirs(OUT, exist_ok=True)
    write_rom(os.path.join(OUT, "palette.nes"), palette_rom())
    image, phases = mask_rom()
    write_rom(os.path.join(OUT, "mask.nes"), image)
    import json
    json.dump(phases, open(os.path.join(OUT, "mask_phases.json"), "w"))
    for name, image in audio_roms().items():
        write_rom(os.path.join(OUT, f"apu_{name}.nes"), image)
    print("wrote measurement ROMs")
