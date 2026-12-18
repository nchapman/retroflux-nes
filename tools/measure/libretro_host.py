#!/usr/bin/env python3
"""Minimal libretro host for measuring a pinned reference core.

Loads a core and a ROM, runs frames with scripted input, and captures raw
video/audio plus AV info. Measurement only: no saves, no cheats, no frontend.

Usage:
  python3 libretro_host.py CORE ROM --frames N [--press FIRST[-LAST]:BUTTONS]
      [--option KEY=VALUE]... [--out DIR] [--reset-at N] [--state-at N]
      [--dump-state FILE] [--load-state FILE] [--quiet]

Buttons: a b select start up down left right (comma separated).
Writes DIR/video.raw (u32 XRGB8888 rows, cropped height), DIR/audio.raw
(i16 LE stereo), DIR/meta.json (av info, per-frame sample counts, options).
"""
import argparse
import ctypes as C
import json
import os
import struct
import sys
import tempfile

# libretro constants (from libretro.h)
ENV_SET_ROTATION = 1
ENV_GET_OVERSCAN = 2
ENV_GET_CAN_DUPE = 3
ENV_SET_MESSAGE = 6
ENV_GET_SYSTEM_DIRECTORY = 9
ENV_SET_PIXEL_FORMAT = 10
ENV_SET_INPUT_DESCRIPTORS = 11
ENV_GET_VARIABLE = 15
ENV_SET_VARIABLES = 16
ENV_GET_VARIABLE_UPDATE = 17
ENV_SET_SUPPORT_NO_GAME = 18
ENV_GET_LOG_INTERFACE = 27
ENV_GET_SAVE_DIRECTORY = 31
ENV_SET_SYSTEM_AV_INFO = 32
ENV_SET_CONTROLLER_INFO = 35
ENV_SET_GEOMETRY = 37
ENV_GET_USERNAME = 38
ENV_GET_LANGUAGE = 39
ENV_SET_SERIALIZATION_QUIRKS = 44
ENV_GET_INPUT_BITMASKS = 51  # queried with the EXPERIMENTAL flag; base is compared
ENV_GET_CORE_OPTIONS_VERSION = 52
ENV_SET_CORE_OPTIONS = 53
ENV_SET_CORE_OPTIONS_V2 = 67
ENV_GET_INPUT_MAX_USERS = 61
ENV_SET_AUDIO_BUFFER_STATUS_CALLBACK = 62
ENV_SET_FASTFORWARDING_OVERRIDE = 64
ENV_SET_CONTENT_INFO_OVERRIDE = 65

DEVICE_JOYPAD = 1
ID_B, ID_SELECT, ID_START, ID_UP, ID_DOWN, ID_LEFT, ID_RIGHT, ID_A = 0, 2, 3, 4, 5, 6, 7, 8
ID_MASK = 256
BUTTON_IDS = {
    "b": ID_B, "a": ID_A, "select": ID_SELECT, "start": ID_START,
    "up": ID_UP, "down": ID_DOWN, "left": ID_LEFT, "right": ID_RIGHT,
}
PIXEL_FORMATS = {0: "0rgb1555", 1: "xrgb8888", 2: "rgb565"}


class SystemInfo(C.Structure):
    _fields_ = [("library_name", C.c_char_p), ("library_version", C.c_char_p),
                ("valid_extensions", C.c_char_p), ("need_fullpath", C.c_bool),
                ("block_extract", C.c_bool)]


class GameInfo(C.Structure):
    _fields_ = [("path", C.c_char_p), ("data", C.c_void_p),
                ("size", C.c_size_t), ("meta", C.c_char_p)]


class Geometry(C.Structure):
    _fields_ = [("base_width", C.c_uint), ("base_height", C.c_uint),
                ("max_width", C.c_uint), ("max_height", C.c_uint),
                ("aspect_ratio", C.c_float)]


class Timing(C.Structure):
    _fields_ = [("fps", C.c_double), ("sample_rate", C.c_double)]


class AvInfo(C.Structure):
    _fields_ = [("geometry", Geometry), ("timing", Timing)]


class Variable(C.Structure):
    _fields_ = [("key", C.c_char_p), ("value", C.c_char_p)]


class Message(C.Structure):
    _fields_ = [("msg", C.c_char_p), ("frames", C.c_uint)]


ENV_CB = C.CFUNCTYPE(C.c_bool, C.c_uint, C.c_void_p)
VIDEO_CB = C.CFUNCTYPE(None, C.c_void_p, C.c_uint, C.c_uint, C.c_size_t)
AUDIO_CB = C.CFUNCTYPE(None, C.c_int16, C.c_int16)
BATCH_CB = C.CFUNCTYPE(C.c_size_t, C.POINTER(C.c_int16), C.c_size_t)
POLL_CB = C.CFUNCTYPE(None)
INPUT_CB = C.CFUNCTYPE(C.c_int16, C.c_uint, C.c_uint, C.c_uint, C.c_uint)
LOG_CB = C.CFUNCTYPE(None, C.c_int, C.c_char_p)


class Host:
    def __init__(self, core_path, options, quiet=False):
        self.lib = C.CDLL(core_path)
        self.quiet = quiet
        self.options = dict(options)
        self.declared = {}          # key -> (description, [values], default)
        self.pixel_format = 0
        self.geometry = None
        self.timing = None
        self.frames_video = []
        self.frames_audio = []
        self.cur_audio = bytearray()
        self.cur_video = None
        self.input_frames = []      # per-frame set of button names, port 0
        self.input_frames_p1 = []
        self.frame_index = 0
        self.messages = []
        self._keepalive = []
        self._tmp = tempfile.mkdtemp(prefix="rfmeasure-")
        self._bind()

    def _bind(self):
        lib = self.lib
        lib.retro_set_environment.argtypes = [ENV_CB]
        lib.retro_set_video_refresh.argtypes = [VIDEO_CB]
        lib.retro_set_audio_sample.argtypes = [AUDIO_CB]
        lib.retro_set_audio_sample_batch.argtypes = [BATCH_CB]
        lib.retro_set_input_poll.argtypes = [POLL_CB]
        lib.retro_set_input_state.argtypes = [INPUT_CB]
        lib.retro_init.argtypes = []
        lib.retro_load_game.argtypes = [C.POINTER(GameInfo)]
        lib.retro_load_game.restype = C.c_bool
        lib.retro_get_system_av_info.argtypes = [C.POINTER(AvInfo)]
        lib.retro_get_system_info.argtypes = [C.POINTER(SystemInfo)]
        lib.retro_run.argtypes = []
        lib.retro_reset.argtypes = []
        lib.retro_serialize_size.restype = C.c_size_t
        lib.retro_serialize.argtypes = [C.c_void_p, C.c_size_t]
        lib.retro_serialize.restype = C.c_bool
        lib.retro_unserialize.argtypes = [C.c_void_p, C.c_size_t]
        lib.retro_unserialize.restype = C.c_bool
        lib.retro_unload_game.argtypes = []
        lib.retro_deinit.argtypes = []
        lib.retro_api_version.restype = C.c_uint

        self._env = ENV_CB(self._environment)
        self._video = VIDEO_CB(self._video_refresh)
        self._audio = AUDIO_CB(self._audio_sample)
        self._batch = BATCH_CB(self._audio_batch)
        self._poll = POLL_CB(self._input_poll)
        self._input = INPUT_CB(self._input_state)
        self._log = LOG_CB(self._log_printf)
        lib.retro_set_environment(self._env)
        lib.retro_set_video_refresh(self._video)
        lib.retro_set_audio_sample(self._audio)
        lib.retro_set_audio_sample_batch(self._batch)
        lib.retro_set_input_poll(self._poll)
        lib.retro_set_input_state(self._input)

    def _log_printf(self, level, fmt):
        if not self.quiet and level <= 2:  # warn/error/info
            sys.stderr.write("[core] " + (fmt or b"").decode(errors="replace") + "\n")

    def _option_value(self, key):
        if key in self.options:
            return self.options[key]
        if key in self.declared:
            return self.declared[key][2]
        return None

    def _environment(self, cmd, data):
        base = cmd & ~0x10000 & ~0x20000
        if base == ENV_GET_VARIABLE:
            var = C.cast(data, C.POINTER(Variable)).contents
            key = var.key.decode()
            value = self._option_value(key)
            if value is None:
                return False
            buf = C.create_string_buffer(value.encode())
            self._keepalive.append(buf)
            var.value = C.cast(buf, C.c_char_p)
            return True
        if base == ENV_SET_VARIABLES:
            arr = C.cast(data, C.POINTER(Variable))
            i = 0
            while arr[i].key:
                key = arr[i].key.decode()
                desc = (arr[i].value or b"").decode()
                if ";" in desc:
                    text, values = desc.split(";", 1)
                    vals = [v.strip() for v in values.split("|")]
                    self.declared[key] = (text.strip(), vals, vals[0])
                i += 1
            return True
        if base in (ENV_SET_CORE_OPTIONS, ENV_SET_CORE_OPTIONS_V2):
            # Accept but do not parse; defaults come from GET_VARIABLE fallback.
            return True
        if base == ENV_GET_CORE_OPTIONS_VERSION:
            return False  # fall back to SET_VARIABLES
        if base == ENV_SET_PIXEL_FORMAT:
            self.pixel_format = C.cast(data, C.POINTER(C.c_uint)).contents.value
            return True
        if base == ENV_GET_OVERSCAN:
            # Match the lab host: cropping is driven by the core's own options.
            if data:
                C.cast(data, C.POINTER(C.c_bool)).contents.value = False
            return True
        if base == ENV_GET_CAN_DUPE:
            if data:
                C.cast(data, C.POINTER(C.c_bool)).contents.value = True
            return True
        if base == ENV_GET_SYSTEM_DIRECTORY or base == ENV_GET_SAVE_DIRECTORY:
            buf = C.create_string_buffer(self._tmp.encode())
            self._keepalive.append(buf)
            C.cast(data, C.POINTER(C.c_char_p)).contents.value = C.addressof(buf)
            return True
        if base == ENV_GET_LANGUAGE:
            C.cast(data, C.POINTER(C.c_uint)).contents.value = 0
            return True
        if base == ENV_GET_USERNAME:
            buf = C.create_string_buffer(b"measure")
            self._keepalive.append(buf)
            C.cast(data, C.POINTER(C.c_char_p)).contents.value = C.addressof(buf)
            return True
        if base == ENV_GET_INPUT_BITMASKS:
            if data:
                C.cast(data, C.POINTER(C.c_bool)).contents.value = True
            return True
        if base == ENV_GET_INPUT_MAX_USERS:
            C.cast(data, C.POINTER(C.c_uint)).contents.value = 2
            return True
        if base == ENV_SET_MESSAGE:
            msg = C.cast(data, C.POINTER(Message)).contents
            self.messages.append((msg.msg or b"").decode(errors="replace"))
            return True
        if base == ENV_GET_LOG_INTERFACE:
            # struct retro_log_callback { retro_log_printf_t log; }
            C.cast(data, C.POINTER(LOG_CB)).contents.value = self._log
            return True
        if base in (ENV_SET_SYSTEM_AV_INFO, ENV_SET_GEOMETRY):
            if base == ENV_SET_SYSTEM_AV_INFO:
                av = C.cast(data, C.POINTER(AvInfo)).contents
                self.geometry = (av.geometry.base_width, av.geometry.base_height,
                                 av.geometry.aspect_ratio)
                self.timing = (av.timing.fps, av.timing.sample_rate)
            else:
                g = C.cast(data, C.POINTER(Geometry)).contents
                self.geometry = (g.base_width, g.base_height, g.aspect_ratio)
            return True
        if base in (ENV_SET_SUPPORT_NO_GAME, ENV_SET_INPUT_DESCRIPTORS,
                    ENV_SET_CONTROLLER_INFO, ENV_SET_SERIALIZATION_QUIRKS,
                    ENV_SET_ROTATION, ENV_SET_CONTENT_INFO_OVERRIDE):
            return True
        if base in (ENV_SET_AUDIO_BUFFER_STATUS_CALLBACK, ENV_SET_FASTFORWARDING_OVERRIDE):
            return False
        if base == ENV_GET_VARIABLE_UPDATE:
            C.cast(data, C.POINTER(C.c_bool)).contents.value = False
            return True
        return False

    def _video_refresh(self, data, width, height, pitch):
        if data is None:
            self.cur_video = None
            return
        size = pitch * height
        raw = C.string_at(data, size)
        self.cur_video = (width, height, pitch, raw)

    def _audio_sample(self, left, right):
        self.cur_audio += struct.pack("<hh", left, right)

    def _audio_batch(self, data, frames):
        self.cur_audio += C.string_at(data, frames * 4)
        return frames

    def _input_poll(self):
        pass

    def _buttons_for(self, port):
        table = self.input_frames if port == 0 else self.input_frames_p1
        if self.frame_index < len(table):
            return table[self.frame_index]
        return set()

    def _input_state(self, port, device, index, id_):
        if device != DEVICE_JOYPAD:
            return 0
        buttons = self._buttons_for(port)
        if id_ == ID_MASK:
            mask = 0
            for name in buttons:
                mask |= 1 << BUTTON_IDS[name]
            return mask
        for name, bid in BUTTON_IDS.items():
            if bid == id_:
                return 1 if name in buttons else 0
        return 0

    def load(self, rom_path):
        info = SystemInfo()
        self.lib.retro_get_system_info(C.byref(info))
        self.core_info = {
            "name": info.library_name.decode(), "version": info.library_version.decode(),
            "extensions": info.valid_extensions.decode(),
            "need_fullpath": bool(info.need_fullpath),
        }
        self.lib.retro_init()
        with open(rom_path, "rb") as f:
            self._rom = f.read()
        buf = C.create_string_buffer(self._rom)
        self._keepalive.append(buf)
        game = GameInfo(path=os.path.abspath(rom_path).encode(),
                        data=C.cast(buf, C.c_void_p), size=len(self._rom), meta=None)
        if not self.lib.retro_load_game(C.byref(game)):
            raise RuntimeError("retro_load_game failed")
        av = AvInfo()
        self.lib.retro_get_system_av_info(C.byref(av))
        self.geometry = (av.geometry.base_width, av.geometry.base_height,
                         av.geometry.aspect_ratio)
        self.timing = (av.timing.fps, av.timing.sample_rate)

    def run(self, frames):
        for _ in range(frames):
            self.cur_audio = bytearray()
            self.cur_video = None
            self.lib.retro_run()
            self.frames_audio.append(bytes(self.cur_audio))
            self.frames_video.append(self.cur_video)
            self.frame_index += 1

    def reset(self):
        self.lib.retro_reset()

    def serialize(self):
        size = self.lib.retro_serialize_size()
        buf = C.create_string_buffer(size)
        if not self.lib.retro_serialize(buf, size):
            raise RuntimeError("serialize failed")
        return buf.raw

    def unserialize(self, blob):
        buf = C.create_string_buffer(blob)
        if not self.lib.retro_unserialize(buf, len(blob)):
            raise RuntimeError("unserialize failed")

    def close(self):
        self.lib.retro_unload_game()
        self.lib.retro_deinit()


def parse_press(specs):
    """FIRST[-LAST]:BUTTONS -> list of per-frame sets (frame numbers 1-based)."""
    events = []
    for spec in specs:
        frames, buttons = spec.split(":")
        names = set(b.strip().lower() for b in buttons.split(",") if b.strip())
        for n in names:
            if n not in BUTTON_IDS:
                raise SystemExit(f"unknown button {n}")
        if "-" in frames:
            first, last = frames.split("-")
            first, last = int(first), int(last)
        else:
            first = last = int(frames)
        events.append((first, last, names))
    if not events:
        return []
    end = max(last for _, last, _ in events)
    table = [set() for _ in range(end)]
    for first, last, names in events:
        for i in range(first - 1, last):
            table[i] |= names
    return table


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("core")
    ap.add_argument("rom")
    ap.add_argument("--frames", type=int, default=60)
    ap.add_argument("--press", action="append", default=[])
    ap.add_argument("--option", action="append", default=[])
    ap.add_argument("--out")
    ap.add_argument("--reset-at", type=int)
    ap.add_argument("--serialize-at", type=int, help="serialize after this frame")
    ap.add_argument("--dump-state")
    ap.add_argument("--load-state")
    ap.add_argument("--quiet", action="store_true")
    args = ap.parse_args()

    options = dict(kv.split("=", 1) for kv in args.option)
    host = Host(args.core, options, quiet=args.quiet)
    host.input_frames = parse_press(args.press)
    host.load(args.rom)
    if args.load_state:
        with open(args.load_state, "rb") as f:
            host.unserialize(f.read())
    state = None
    for frame in range(1, args.frames + 1):
        host.run(1)
        if args.reset_at == frame:
            host.reset()
        if args.serialize_at == frame:
            state = host.serialize()
    if args.dump_state:
        blob = state if state is not None else host.serialize()
        with open(args.dump_state, "wb") as f:
            f.write(blob)

    meta = {
        "core": host.core_info,
        "geometry": host.geometry,
        "timing": host.timing,
        "pixel_format": PIXEL_FORMATS.get(host.pixel_format, host.pixel_format),
        "declared_options": {k: {"values": v[1], "default": v[2]}
                             for k, v in sorted(host.declared.items())},
        "effective_options": {k: host._option_value(k) for k in sorted(host.declared)},
        "audio_counts": [len(a) // 4 for a in host.frames_audio],
        "video_shapes": sorted({(v[0], v[1]) for v in host.frames_video if v}),
        "messages": host.messages,
    }
    if args.out:
        os.makedirs(args.out, exist_ok=True)
        with open(os.path.join(args.out, "meta.json"), "w") as f:
            json.dump(meta, f, indent=1)
        with open(os.path.join(args.out, "audio.raw"), "wb") as f:
            for a in host.frames_audio:
                f.write(a)
        fmt = host.pixel_format
        with open(os.path.join(args.out, "video.raw"), "wb") as f:
            for v in host.frames_video:
                if v is None:
                    continue
                width, height, pitch, raw = v
                row = width * (4 if fmt == 1 else 2)
                for y in range(height):
                    f.write(raw[y * pitch:y * pitch + row])
    else:
        print(json.dumps(meta, indent=1))
    host.close()


if __name__ == "__main__":
    main()
