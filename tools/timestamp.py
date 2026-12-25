"""Prefix each line of stdin with the seconds since start."""
import sys
import time

start = time.monotonic()
for line in sys.stdin.buffer:
    sys.stdout.buffer.write(b"%7.2f " % (time.monotonic() - start) + line)
    sys.stdout.buffer.flush()
