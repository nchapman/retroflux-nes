"""Tiny two-pass 6502 assembler and iNES builder for measurement cartridges.

Not an emulator component: generates private test ROMs under /tmp.
"""
import re
import struct

# opcode table: mnemonic -> {mode: (opcode, size)}
# modes: imp, acc, imm, zp, zpx, zpy, abs, abx, aby, ind, indx, indy, rel
OPS = {}


def _op(m, **modes):
    OPS[m] = modes


_op("adc", imm=0x69, zp=0x65, zpx=0x75, abs=0x6D, abx=0x7D, aby=0x79, indx=0x61, indy=0x71)
_op("and", imm=0x29, zp=0x25, zpx=0x35, abs=0x2D, abx=0x3D, aby=0x39, indx=0x21, indy=0x31)
_op("asl", acc=0x0A, zp=0x06, zpx=0x16, abs=0x0E, abx=0x1E)
_op("bcc", rel=0x90)
_op("bcs", rel=0xB0)
_op("beq", rel=0xF0)
_op("bit", zp=0x24, abs=0x2C)
_op("bmi", rel=0x30)
_op("bne", rel=0xD0)
_op("bpl", rel=0x10)
_op("brk", imp=0x00)
_op("bvc", rel=0x50)
_op("bvs", rel=0x70)
_op("clc", imp=0x18)
_op("cld", imp=0xD8)
_op("cli", imp=0x58)
_op("clv", imp=0xB8)
_op("cmp", imm=0xC9, zp=0xC5, zpx=0xD5, abs=0xCD, abx=0xDD, aby=0xD9, indx=0xC1, indy=0xD1)
_op("cpx", imm=0xE0, zp=0xE4, abs=0xEC)
_op("cpy", imm=0xC0, zp=0xC4, abs=0xCC)
_op("dec", zp=0xC6, zpx=0xD6, abs=0xCE, abx=0xDE)
_op("dex", imp=0xCA)
_op("dey", imp=0x88)
_op("eor", imm=0x49, zp=0x45, zpx=0x55, abs=0x4D, abx=0x5D, aby=0x59, indx=0x41, indy=0x51)
_op("inc", zp=0xE6, zpx=0xF6, abs=0xEE, abx=0xFE)
_op("inx", imp=0xE8)
_op("iny", imp=0xC8)
_op("jmp", abs=0x4C, ind=0x6C)
_op("jsr", abs=0x20)
_op("lda", imm=0xA9, zp=0xA5, zpx=0xB5, abs=0xAD, abx=0xBD, aby=0xB9, indx=0xA1, indy=0xB1)
_op("ldx", imm=0xA2, zp=0xA6, zpy=0xB6, abs=0xAE, aby=0xBE)
_op("ldy", imm=0xA0, zp=0xA4, zpx=0xB4, abs=0xAC, abx=0xBC)
_op("lsr", acc=0x4A, zp=0x46, zpx=0x56, abs=0x4E, abx=0x5E)
_op("nop", imp=0xEA)
_op("ora", imm=0x09, zp=0x05, zpx=0x15, abs=0x0D, abx=0x1D, aby=0x19, indx=0x01, indy=0x11)
_op("pha", imp=0x48)
_op("php", imp=0x08)
_op("pla", imp=0x68)
_op("plp", imp=0x28)
_op("rol", acc=0x2A, zp=0x26, zpx=0x36, abs=0x2E, abx=0x3E)
_op("ror", acc=0x6A, zp=0x66, zpx=0x76, abs=0x6E, abx=0x7E)
_op("rti", imp=0x40)
_op("rts", imp=0x60)
_op("sbc", imm=0xE9, zp=0xE5, zpx=0xF5, abs=0xED, abx=0xFD, aby=0xF9, indx=0xE1, indy=0xF1)
_op("sec", imp=0x38)
_op("sed", imp=0xF8)
_op("sei", imp=0x78)
_op("sta", zp=0x85, zpx=0x95, abs=0x8D, abx=0x9D, aby=0x99, indx=0x81, indy=0x91)
_op("stx", zp=0x86, zpy=0x96, abs=0x8E)
_op("sty", zp=0x84, zpx=0x94, abs=0x8C)
_op("tax", imp=0xAA)
_op("tay", imp=0xA8)
_op("tsx", imp=0xBA)
_op("txa", imp=0x8A)
_op("txs", imp=0x9A)
_op("tya", imp=0x98)

MODE_SIZE = {"imp": 1, "acc": 1, "imm": 2, "zp": 2, "zpx": 2, "zpy": 2,
             "abs": 3, "abx": 3, "aby": 3, "ind": 3, "indx": 2, "indy": 2, "rel": 2}


class Asm:
    def __init__(self, org=0x8000):
        self.org = org
        self.lines = []          # (label, mnemonic, operand)
        self.labels = {}
        self.data = {}           # address -> bytes from .byte/.word

    def label(self, name):
        self.lines.append((name, None, None))

    def emit(self, mnemonic, operand=None):
        self.lines.append((None, mnemonic.lower(), operand))

    def byte(self, *values):
        self.lines.append((None, ".byte", list(values)))

    def word(self, *values):
        self.lines.append((None, ".word", list(values)))

    def _parse_operand(self, op):
        """Return (mode, value_expr)."""
        if op is None:
            return "imp", None
        op = op.strip()
        if op.upper() == "A":
            return "acc", None
        if op.startswith("#"):
            return "imm", op[1:]
        m = re.fullmatch(r"\(\s*(.+?)\s*,\s*[xX]\s*\)", op)
        if m:
            return "indx", m.group(1)
        m = re.fullmatch(r"\(\s*(.+?)\s*\)\s*,\s*[yY]", op)
        if m:
            return "indy", m.group(1)
        m = re.fullmatch(r"\(\s*(.+?)\s*\)", op)
        if m:
            return "ind", m.group(1)
        m = re.fullmatch(r"(.+?)\s*,\s*[xX]", op)
        if m:
            return "abx_or_zpx", m.group(1)
        m = re.fullmatch(r"(.+?)\s*,\s*[yY]", op)
        if m:
            return "aby_or_zpy", m.group(1)
        return "abs_or_zp", op

    def _value(self, expr, pc):
        if isinstance(expr, int):
            return expr
        expr = expr.strip()
        if expr.startswith("<") or expr.startswith(">"):
            val = self._value(expr[1:], pc)
            return (val & 0xFF) if expr[0] == "<" else ((val >> 8) & 0xFF)
        if expr.startswith("$"):
            return int(expr[1:], 16)
        if expr.startswith("%"):
            return int(expr[1:], 2)
        if expr.lstrip("-").isdigit():
            return int(expr)
        if expr in self.labels:
            return self.labels[expr]
        # label+offset / label-offset
        m = re.fullmatch(r"(\w+)\s*([+-])\s*(\d+)", expr)
        if m and m.group(1) in self.labels:
            base = self.labels[m.group(1)]
            return base + int(m.group(3)) * (1 if m.group(2) == "+" else -1)
        raise ValueError(f"unknown expression {expr!r}")

    def assemble(self):
        # Pass 1: sizes and labels.
        pc = self.org
        sized = []
        for label, mn, op in self.lines:
            if label:
                self.labels[label] = pc
            if mn is None:
                continue
            if mn == ".byte":
                sized.append((pc, mn, op, len(op)))
                pc += len(op)
                continue
            if mn == ".word":
                sized.append((pc, mn, op, 2 * len(op)))
                pc += 2 * len(op)
                continue
            mode, expr = self._parse_operand(op)
            if "rel" in OPS.get(mn, {}):
                mode = "rel"
            if mode in ("abx_or_zpx", "aby_or_zpy", "abs_or_zp"):
                # Resolve to decide zp vs abs; labels default to abs.
                try:
                    val = self._value(expr, pc)
                    small = 0 <= val < 0x100
                except ValueError:
                    small = False
                if mode == "abx_or_zpx":
                    mode = "zpx" if small else "abx"
                elif mode == "aby_or_zpy":
                    mode = "zpy" if small else "aby"
                else:
                    mode = "zp" if small else "abs"
            if mn not in OPS or mode not in OPS[mn]:
                # acc fallback for shift mnemonics written without operand
                if mode == "imp" and mn in ("asl", "lsr", "rol", "ror") and "acc" in OPS[mn]:
                    mode = "acc"
                else:
                    raise ValueError(f"bad addressing {mn} {mode} at {pc:#06x}")
            size = MODE_SIZE[mode]
            sized.append((pc, mn, (mode, expr), size))
            pc += size
        # Pass 2: encode.
        out = bytearray(pc - self.org)
        for pc, mn, payload, size in sized:
            off = pc - self.org
            if mn == ".byte":
                for i, v in enumerate(payload):
                    out[off + i] = self._value(v, pc) & 0xFF
                continue
            if mn == ".word":
                for i, v in enumerate(payload):
                    struct.pack_into("<H", out, off + 2 * i, self._value(v, pc) & 0xFFFF)
                continue
            mode, expr = payload
            opcode = OPS[mn][mode]
            out[off] = opcode
            if size == 1:
                continue
            val = self._value(expr, pc)
            if mode == "rel":
                delta = val - (pc + 2)
                if not -128 <= delta <= 127:
                    raise ValueError(f"branch out of range at {pc:#06x}")
                out[off + 1] = delta & 0xFF
            elif size == 2:
                out[off + 1] = val & 0xFF
            else:
                struct.pack_into("<H", out, off + 1, val & 0xFFFF)
        return bytes(out)


def ines(prg, chr_, mapper=0, mirroring="vertical", battery=False, nes2=False,
         prg_ram_shift=0, chr_ram_shift=0):
    """Build an iNES image. prg/chr_ are bytes; PRG padded to 16K units."""
    prg_units = (len(prg) + 0x3FFF) // 0x4000
    chr_units = (len(chr_) + 0x1FFF) // 0x2000
    prg = prg + b"\xff" * (prg_units * 0x4000 - len(prg))
    chr_ = chr_ + b"\x00" * (chr_units * 0x2000 - len(chr_))
    flags6 = (mapper & 0x0F) << 4
    flags6 |= {"horizontal": 0, "vertical": 1, "four": 8}[mirroring]
    if battery:
        flags6 |= 2
    flags7 = (mapper & 0xF0)
    if nes2:
        flags7 |= 0x08
    header = bytearray(b"NES\x1a")
    header += bytes([prg_units, chr_units, flags6, flags7])
    if nes2:
        header += bytes([0, 0, (prg_ram_shift & 0xF), (chr_ram_shift & 0xF), 0, 0, 0, 0])
    else:
        header += b"\x00" * 8
    return bytes(header) + prg + chr_


def solid_chr():
    """Tile 0 = color 0 everywhere; tile 1 = color 3 everywhere."""
    return b"\x00" * 16 + b"\xff" * 16


def write_rom(path, image):
    with open(path, "wb") as f:
        f.write(image)
    return path
