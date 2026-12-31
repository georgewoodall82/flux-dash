#!/usr/bin/env python3
"""Works out what a title passes to VdInitializeScalerCommandBuffer for each
output mode, with frames of 1280x720 and, on a 1080p output, of 1920x1080, by running the routine in the console's own dashboard,
and writes it as console/src/scaler_data.rs.

Usage: gen_scaler.py <dash.pe> <dash.s>

`dash.pe` is the unpacked image of the console's dash.xex and `dash.s` its
disassembly. Neither, nor the numbers made from them, is for publishing."""

import math
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from ppcrun import BASE, Machine, single

SCALER_ROUTINE = BASE + 0x1BEE58
SOURCE = (1280, 720)
# Frames as large as a 1080p output, which are shown as they are.
FULL_SOURCE = (1920, 1080)
# The size of the picture the console draws its menus into, seen at 1080p.
MENU_SOURCE = (852, 480)
# Output width, height, refresh rate, video standard and pixel clock in MHz,
# as VdQueryVideoMode gives them. All widescreen and progressive.
MODES = [(1920, 1080, 59.94, 3, 148), (1280, 720, 59.94, 1, 74)]
GPU_CLOCK_MHZ = 500


def run(image, listing, mode, source):
    width, height, refresh, standard, pixel_clock = mode
    machine = Machine(image, listing)
    stack = 0x70000000
    machine.map(stack, 0x20000)
    device = 0x50000000
    machine.map(device, 0x8000)
    ring = 0x60000000
    machine.map(ring, 0x10000)
    scratch = 0x40000000
    machine.map(scratch, 0x1000)
    machine.gpr[1] = stack + 0x1F000
    for offset, value in ((21952, width), (21956, height), (21960, width)):
        machine.write(device + offset, 4, value)

    # The imported variable holding the GPU clock.
    machine.write(scratch, 4, GPU_CLOCK_MHZ)
    machine.write(BASE + 0xEC0, 4, scratch)

    def query_mode(m):
        block = struct.pack('>IIIIIfIII', width, height, 0, 1, 1, refresh, standard, pixel_clock, 1)
        m.fill(m.gpr[3], block.ljust(0x30, b'\0'))

    def query_flags(m):
        m.gpr[3] = 7

    captured = {}

    def initialize(m):
        registers = [m.gpr[i] & 0xFFFFFFFF for i in range(3, 11)]
        stacked = [m.read(m.gpr[1] + at, 4) for at in (84, 92, 100, 108)]
        captured['source_origin'] = registers[0]
        captured['source_size'] = registers[1]
        captured['destination_origin'] = registers[2]
        captured['destination_size'] = registers[3]
        captured['front_buffer_size'] = registers[4]
        captured['vertical_filter'] = registers[5]
        captured['vertical'] = m.bytes(registers[6], 16)
        captured['horizontal_filter'] = registers[7]
        captured['horizontal'] = m.bytes(stacked[0], 16)
        captured['parameters'] = m.bytes(stacked[1], 1408)
        captured['capacity'] = stacked[3]
        m.gpr[3] = 0

    def copy(m):
        if m.gpr[5]:
            m.fill(m.gpr[3], m.bytes(m.gpr[4], m.gpr[5]))

    def clear(m):
        if m.gpr[5]:
            m.fill(m.gpr[3], bytes([m.gpr[4] & 0xFF]) * m.gpr[5])

    def reserve(m):
        m.gpr[3] = ring

    # The library's vectorised sine and power, known by their series
    # coefficients. Anything else it calls must really run: skipping a helper
    # that saves registers silently loses values the caller still needs.
    def sine(m):
        m.fpr[1] = single(math.sin(m.fpr[1]))

    def power(m):
        x, y = m.fpr[1], m.fpr[2]
        m.fpr[1] = single(math.pow(x, y)) if x or y >= 0 else 0.0

    # RtlFillMemoryUlong, which fills the command buffer with no-op packets.
    def fill_words(m):
        m.fill(m.gpr[3] & 0xFFFFFFFF, (m.gpr[5] & 0xFFFFFFFF).to_bytes(4, 'big') * (m.gpr[4] // 4))

    machine.hooks = {
        BASE + 0x93A72C: fill_words,
        BASE + 0x1BD5B8: sine,
        BASE + 0x1BD6A0: power,
        BASE + 0x93BCCC: query_mode,
        BASE + 0x93BD2C: query_flags,
        BASE + 0x93BD3C: initialize,
        BASE + 0x93BC9C: lambda m: None,
        BASE + 0x199020: copy,
        BASE + 0x198CA0: clear,
        BASE + 0x1B1678: reserve,
        BASE + 0x1B1438: reserve,
    }
    machine.call(SCALER_ROUTINE, device, source[0], source[1], scratch + 0x100, 0)
    return captured


def check(got, mode, source_size):
    """The two scale steps, 8.24 fixed point, must be source over output."""
    word = lambda at: int.from_bytes(got['parameters'][at:at + 4], 'big')
    for axis, at, source, output in (('horizontal', 0x560, source_size[0], mode[0]), ('vertical', 0x570, source_size[1], mode[1])):
        expected = source / output * (1 << 24)
        if abs(word(at) - expected) > 64:
            sys.exit(f'{mode[0]}x{mode[1]}: {axis} scale step is {word(at):#x}, not about {round(expected):#x}')


def main():
    image = Path(sys.argv[1]).read_bytes()
    listing = sys.argv[2]
    lines = [
        '//! Made by tools/gen_scaler.py from the console\'s own dashboard. Not for',
        '//! publishing.',
        '',
        'use xbox360_video::Scaler;',
        '',
    ]
    names = []
    wanted = [(mode, kind, source) for mode in MODES for kind, source in (('OUTPUT', SOURCE), ('MENU', MENU_SOURCE))]
    wanted += [(mode, 'FULL', FULL_SOURCE) for mode in MODES if mode[:2] == FULL_SOURCE]
    for mode, kind, source in wanted:
        got = run(image, listing, mode, source)
        check(got, mode, source)
        name = f'{kind}_{mode[0]}X{mode[1]}'
        if kind == 'OUTPUT':
            names.append(((mode[0], mode[1]), name))
        print(name, {k: (hex(v) if isinstance(v, int) else v[:16].hex()) for k, v in got.items()})
        words = lambda b: ', '.join(f'0x{int.from_bytes(b[i:i + 4], "big"):08x}' for i in range(0, len(b), 4))
        lines.append(f'static {name}: Scaler = Scaler {{')
        for key in ('source_origin', 'source_size', 'destination_origin', 'destination_size', 'front_buffer_size', 'vertical_filter', 'horizontal_filter', 'capacity'):
            lines.append(f'    {key}: {got[key]:#x},')
        for key in ('vertical', 'horizontal', 'parameters'):
            lines.append(f'    {key}: [{words(got[key])}],')
        lines.append('};')
        lines.append('')
    w, h = FULL_SOURCE
    lines.append('/// The set-up for an output of `width` x `height`, if there is one. With')
    lines.append('/// `full`, frames are the size of the output where there is a set-up for that.')
    lines.append('pub fn for_output(width: u32, height: u32, full: bool) -> Option<&\'static Scaler> {')
    lines.append('    match (width, height) {')
    lines.append(f'        ({w}, {h}) if full => Some(&FULL_{w}X{h}),')
    for (width, height), name in names:
        lines.append(f'        ({width}, {height}) => Some(&{name}),')
    lines.append('        _ => None,')
    lines.append('    }')
    lines.append('}')
    lines.append('')
    for (width, height), _ in names:
        lines.append(f'static MENUS_{width}X{height}: [&Scaler; 1] = [&MENU_{width}X{height}];')
    lines.append('/// With full frames the system may also draw a picture of the usual size.')
    lines.append(f'static FULL_MENUS_{w}X{h}: [&Scaler; 2] = [&MENU_{w}X{h}, &OUTPUT_{w}X{h}];')
    lines.append('')
    lines.append('/// The set-ups for the pictures of the console\'s menus on that output.')
    lines.append('pub fn for_menus(width: u32, height: u32, full: bool) -> &\'static [&\'static Scaler] {')
    lines.append('    match (width, height) {')
    lines.append(f'        ({w}, {h}) if full => &FULL_MENUS_{w}X{h},')
    for (width, height), _ in names:
        lines.append(f'        ({width}, {height}) => &MENUS_{width}X{height},')
    lines.append('        _ => &[],')
    lines.append('    }')
    lines.append('}')
    out = Path(__file__).resolve().parent.parent / 'console/src/scaler_data.rs'
    out.write_text('\n'.join(lines) + '\n')
    print('wrote', out)


if __name__ == '__main__':
    main()
