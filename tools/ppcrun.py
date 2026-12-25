"""A small interpreter for the scalar PowerPC that a few dashboard routines use,
run from their disassembly. Only what those routines need is implemented; an
unknown instruction stops it."""

import math
import re
import struct

M64 = (1 << 64) - 1
M32 = 0xFFFFFFFF
BASE = 0x92000000
RETURN = 0xDEAD0000


def signed(value, bits=64):
    value &= (1 << bits) - 1
    return value - (1 << bits) if value >> (bits - 1) else value


def single(value):
    return struct.unpack('>f', struct.pack('>f', value))[0]


def mask(mb, me):
    """The 32-bit rotate mask from bit `mb` to bit `me`, counted from the top."""
    first = M32 >> mb
    last = (M32 << (31 - me)) & M32
    return first & last if mb <= me else first | last


def rotate(value, by):
    value &= M32
    return ((value << by) | (value >> (32 - by))) & M32 if by else value


class Machine:
    def __init__(self, image, listing, ranges=((0x180000, 0x200000), (0x800000, 0x940000))):
        self.code = {}
        for line in open(listing):
            found = re.match(r'\s*([0-9a-f]+):\s+(\S+)\s*(.*)', line)
            if not found:
                continue
            at = int(found.group(1), 16)
            if at >= ranges[-1][1]:
                break
            if not any(first <= at < end for first, end in ranges):
                continue
            operands = re.sub(r' <.*>', '', found.group(3)).strip()
            self.code[BASE + at] = (found.group(2), operands)
        self.gpr = [0] * 32
        self.fpr = [0.0] * 32
        self.cr = [0] * 32
        self.lr = 0
        self.ctr = 0
        self.ca = 0
        self.hooks = {}
        self.regions = [(BASE, bytearray(image))]

    def map(self, address, size):
        data = bytearray(size)
        self.regions.append((address, data))
        return data

    def at(self, address, size):
        for start, data in self.regions:
            if start <= address and address + size <= start + len(data):
                return data, address - start
        raise RuntimeError(f'no memory at {address:#x}')

    def read(self, address, size):
        data, offset = self.at(address & M32, size)
        return int.from_bytes(data[offset:offset + size], 'big')

    def write(self, address, size, value):
        data, offset = self.at(address & M32, size)
        data[offset:offset + size] = (value & ((1 << (8 * size)) - 1)).to_bytes(size, 'big')

    def bytes(self, address, size):
        data, offset = self.at(address & M32, size)
        return bytes(data[offset:offset + size])

    def fill(self, address, content):
        data, offset = self.at(address & M32, len(content))
        data[offset:offset + len(content)] = content

    def compare(self, field, a, b):
        self.cr[4 * field:4 * field + 3] = [int(a < b), int(a > b), int(a == b)]

    def call(self, address, *arguments):
        self.gpr[3:3 + len(arguments)] = arguments
        self.lr = RETURN
        pc = address
        for _ in range(3_000_000):
            if pc == RETURN:
                return self.gpr[3]
            if pc in self.hooks:
                self.hooks[pc](self)
                pc = self.lr
                continue
            if pc not in self.code:
                raise RuntimeError(f'no code at {pc:#x}')
            pc = self.step(pc)
        raise RuntimeError('ran too long')

    def step(self, pc):
        op, text = self.code[pc]
        args = [a.strip() for a in text.split(',')] if text else []
        g, f = self.gpr, self.fpr
        number = lambda s: int(s, 0)
        following = pc + 4

        def address(spec):
            offset, register = re.match(r'(-?\d+)\((\d+)\)', spec).groups()
            base = g[int(register)] if register != '0' else 0
            return (base + int(offset)) & M32, int(register)

        def indexed():
            return ((g[number(args[1])] if args[1] != '0' else 0) + g[number(args[2])]) & M32

        def target(s):
            return BASE + (int(s, 16) & 0xFFFFFF)


        recording = op.endswith('.')
        op = op.rstrip('.')
        d = number(args[0]) if args and re.fullmatch(r'-?\d+', args[0]) else None
        r = lambda i: g[number(args[i])]

        if op in ('lwz', 'lbz', 'lhz', 'ld'):
            g[d] = self.read(address(args[1])[0], {'lbz': 1, 'lhz': 2, 'lwz': 4, 'ld': 8}[op])
        elif op in ('lwzu', 'lbzu', 'lhzu'):
            where, base = address(args[1])
            g[d] = self.read(where, {'lbzu': 1, 'lhzu': 2, 'lwzu': 4}[op])
            g[base] = where
        elif op in ('lwzx', 'lbzx', 'lhzx'):
            g[d] = self.read(indexed(), {'lbzx': 1, 'lhzx': 2, 'lwzx': 4}[op])
        elif op in ('stw', 'stb', 'sth', 'std'):
            self.write(address(args[1])[0], {'stb': 1, 'sth': 2, 'stw': 4, 'std': 8}[op], g[d])
        elif op in ('stwu', 'stbu', 'sthu', 'stdu'):
            where, base = address(args[1])
            self.write(where, {'stbu': 1, 'sthu': 2, 'stwu': 4, 'stdu': 8}[op], g[d])
            g[base] = where
        elif op in ('stwx', 'stbx', 'sthx'):
            self.write(indexed(), {'stbx': 1, 'sthx': 2, 'stwx': 4}[op], g[d])
        elif op in ('lfs', 'lfsx'):
            where = address(args[1])[0] if op == 'lfs' else indexed()
            f[d] = struct.unpack('>f', self.bytes(where, 4))[0]
        elif op == 'lfd':
            f[d] = struct.unpack('>d', self.bytes(address(args[1])[0], 8))[0]
        elif op in ('stfs', 'stfsx'):
            where = address(args[1])[0] if op == 'stfs' else indexed()
            self.fill(where, struct.pack('>f', f[d]))
        elif op in ('stfsu', 'stfdu'):
            where, base = address(args[1])
            self.fill(where, struct.pack('>f' if op == 'stfsu' else '>d', f[d]))
            g[base] = where
        elif op in ('lfsu', 'lfdu'):
            where, base = address(args[1])
            f[d] = struct.unpack('>f' if op == 'lfsu' else '>d', self.bytes(where, 4 if op == 'lfsu' else 8))[0]
            g[base] = where
        elif op in ('lfsux', 'stfsux'):
            where = indexed()
            if op == 'lfsux':
                f[d] = struct.unpack('>f', self.bytes(where, 4))[0]
            else:
                self.fill(where, struct.pack('>f', f[d]))
            g[number(args[1])] = where
        elif op == 'lwax':
            g[d] = signed(self.read(indexed(), 4), 32) & M64
        elif op == 'lwa':
            g[d] = signed(self.read(address(args[1])[0], 4), 32) & M64
        elif op in ('stwux', 'stbux', 'sthux', 'stdux'):
            where = indexed()
            self.write(where, {'stbux': 1, 'sthux': 2, 'stwux': 4, 'stdux': 8}[op], g[d])
            g[number(args[1])] = where
        elif op in ('lwzux', 'lbzux', 'lhzux'):
            where = indexed()
            g[d] = self.read(where, {'lbzux': 1, 'lhzux': 2, 'lwzux': 4}[op])
            g[number(args[1])] = where
        elif op == 'stfd':
            self.fill(address(args[1])[0], struct.pack('>d', f[d]))
        elif op == 'li':
            g[d] = number(args[1]) & M64
        elif op == 'lis':
            g[d] = (number(args[1]) << 16) & M64
        elif op == 'mr':
            g[d] = r(1)
        elif op == 'fmr':
            f[d] = f[number(args[1])]
        elif op == 'addi':
            g[d] = ((r(1) if args[1] != '0' else 0) + number(args[2])) & M64
        elif op == 'addis':
            g[d] = ((r(1) if args[1] != '0' else 0) + (number(args[2]) << 16)) & M64
        elif op in ('addic',):
            total = (r(1) & M32) + (number(args[2]) & M32)
            self.ca = total >> 32
            g[d] = (r(1) + number(args[2])) & M64
        elif op == 'add':
            g[d] = (r(1) + r(2)) & M64
        elif op == 'sub':
            g[d] = (r(1) - r(2)) & M64
        elif op == 'neg':
            g[d] = (-r(1)) & M64
        elif op == 'subc':
            self.ca = int((r(1) & M32) >= (r(2) & M32))
            g[d] = (r(1) - r(2)) & M64
        elif op == 'subfic':
            self.ca = int((number(args[2]) & M32) >= (r(1) & M32))
            g[d] = (number(args[2]) - r(1)) & M64
        elif op == 'subfe':
            total = (~r(1) & M32) + (r(2) & M32) + self.ca
            g[d] = ((~r(1) + r(2) + self.ca)) & M64
            self.ca = total >> 32
        elif op == 'addze':
            total = (r(1) & M32) + self.ca
            g[d] = (r(1) + self.ca) & M64
            self.ca = total >> 32
        elif op in ('mullw',):
            g[d] = (signed(r(1), 32) * signed(r(2), 32)) & M64
        elif op == 'mulli':
            g[d] = (signed(r(1)) * number(args[2])) & M64
        elif op == 'mulhwu':
            g[d] = ((r(1) & M32) * (r(2) & M32)) >> 32
        elif op == 'divwu':
            g[d] = (r(1) & M32) // (r(2) & M32) if r(2) & M32 else 0
        elif op == 'divw':
            a, b = signed(r(1), 32), signed(r(2), 32)
            g[d] = int(a / b) & M32 if b else 0
        elif op in ('or',):
            g[d] = r(1) | r(2)
        elif op == 'oris':
            g[d] = r(1) | (number(args[2]) << 16)
        elif op == 'ori':
            g[d] = r(1) | number(args[2])
        elif op == 'xori':
            g[d] = r(1) ^ number(args[2])
        elif op == 'xor':
            g[d] = r(1) ^ r(2)
        elif op == 'and':
            g[d] = r(1) & r(2)
        elif op == 'andi':
            g[d] = r(1) & number(args[2])
        elif op == 'cntlzw':
            g[d] = 32 - (r(1) & M32).bit_length()
        elif op == 'extsw':
            g[d] = signed(r(1), 32) & M64
        elif op == 'extsh':
            g[d] = signed(r(1), 16) & M64
        elif op in ('rlwinm', 'rotlwi'):
            if op == 'rotlwi':
                g[d] = rotate(r(1), number(args[2]))
            else:
                g[d] = rotate(r(1), number(args[2])) & mask(number(args[3]), number(args[4]))
        elif op == 'rlwimi':
            m = mask(number(args[3]), number(args[4]))
            g[d] = (g[d] & ~m & M64) | (rotate(r(1), number(args[2])) & m)
        elif op in ('clrlwi',):
            g[d] = r(1) & (M32 >> number(args[2]))
        elif op == 'clrldi':
            g[d] = r(1) & (M64 >> number(args[2]))
        elif op == 'slwi':
            g[d] = (r(1) << number(args[2])) & M32
        elif op == 'srwi':
            g[d] = (r(1) & M32) >> number(args[2])
        elif op == 'srawi':
            value, by = signed(r(1), 32), number(args[2])
            self.ca = int(value < 0 and value & ((1 << by) - 1) != 0)
            g[d] = (value >> by) & M64
        elif op == 'sraw':
            value, by = signed(r(1), 32), r(2) & 63
            self.ca = int(value < 0 and value & ((1 << by) - 1) != 0)
            g[d] = (value >> min(by, 63)) & M64
        elif op == 'sldi':
            g[d] = (r(1) << number(args[2])) & M64
        elif op in ('slw', 'srw'):
            by = r(2) & 63
            value = r(1) & M32
            g[d] = ((value << by) & M32 if op == 'slw' else value >> by) if by < 32 else 0
        elif op in ('cmpwi', 'cmplwi', 'cmpw', 'cmplw', 'cmpd', 'cmpld', 'cmpdi', 'cmpldi'):
            field, rest = (number(args[0]), args[1:]) if len(args) == 3 else (0, args)
            bits = 64 if 'd' in op[3:] and op not in ('cmpwi',) else 32
            a = g[number(rest[0])]
            b = number(rest[1]) if op.endswith('i') else g[number(rest[1])]
            if op.startswith('cmpl'):
                self.compare(field, a & ((1 << bits) - 1), b & ((1 << bits) - 1))
            else:
                self.compare(field, signed(a, bits), signed(b, bits))
        elif op == 'fcmpu':
            a, b = f[number(args[1])], f[number(args[2])]
            self.compare(number(args[0]), a, b)
        elif op in ('fadd', 'fadds', 'fsub', 'fsubs', 'fmul', 'fmuls', 'fdiv', 'fdivs'):
            a, b = f[number(args[1])], f[number(args[2])]
            kind = op[1:4]
            value = a + b if kind == 'add' else a - b if kind == 'sub' else a * b if kind == 'mul' else (a / b if b else math.inf)
            f[d] = single(value) if op.endswith('s') else value
        elif op in ('fmadd', 'fmadds', 'fmsub', 'fmsubs', 'fnmsub', 'fnmsubs', 'fnmadd', 'fnmadds'):
            a, c, b = (f[number(x)] for x in args[1:4])
            value = a * c + b if 'add' in op else a * c - b
            if op.startswith('fn'):
                value = -value
            f[d] = single(value) if op.endswith('s') else value
        elif op == 'fabs':
            f[d] = abs(f[number(args[1])])
        elif op == 'fneg':
            f[d] = -f[number(args[1])]
        elif op == 'fsqrt':
            f[d] = math.sqrt(f[number(args[1])])
        elif op == 'fsqrts':
            f[d] = single(math.sqrt(f[number(args[1])]))
        elif op == 'fsel':
            a, c, b = (f[number(x)] for x in args[1:4])
            f[d] = c if a >= 0 else b
        elif op == 'frsp':
            f[d] = single(f[number(args[1])])
        elif op in ('fctidz', 'fctiwz'):
            whole = int(f[number(args[1])])
            f[d] = struct.unpack('>d', struct.pack('>q', whole if op == 'fctidz' else whole & M32))[0]
        elif op == 'fcfid':
            f[d] = float(struct.unpack('>q', struct.pack('>d', f[number(args[1])]))[0])
        elif op in ('b', 'bl'):
            if op == 'bl':
                self.lr = following
            return target(args[0])
        elif op in ('bt', 'bf'):
            if self.cr[number(args[0])] == (1 if op == 'bt' else 0):
                return target(args[1])
        elif op == 'bdnz':
            self.ctr -= 1
            if self.ctr:
                return target(args[0])
        elif op == 'blr':
            return self.lr
        elif op in ('btlr', 'bflr'):
            if self.cr[number(args[0])] == (1 if op == 'btlr' else 0):
                return self.lr
        elif op == 'bctr':
            return self.ctr & M32
        elif op == 'bctrl':
            self.lr = following
            return self.ctr & M32
        elif op == 'mflr':
            g[d] = self.lr
        elif op == 'mtlr':
            self.lr = r(0)
        elif op == 'mtctr':
            self.ctr = r(0)
        elif op in ('twi', 'nop'):
            pass
        else:
            raise RuntimeError(f'{pc - BASE:x}: {op} {text} is not implemented')
        if recording:
            self.compare(0, signed(g[d], 32), 0)
        return following
