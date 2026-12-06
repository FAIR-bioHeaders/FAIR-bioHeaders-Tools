# OpenSSL SHA-512/256 through hashlib: the same 512 MiB pattern, 1 MiB per
# update, median of 5 per round, 3 rounds (run with python3 -I).
import hashlib
import statistics
import time

n = 512 << 20
d = bytes((i * 7 + i // 13) & 255 for i in range(1 << 20)) * 512
for r in range(3):
    rs = []
    for _ in range(5):
        s = time.perf_counter()
        h = hashlib.new("sha512_256")
        for i in range(0, n, 1 << 20):
            h.update(d[i : i + (1 << 20)])
        rs.append(512 / (time.perf_counter() - s))
    print("openssl median %.0f MiB/s" % statistics.median(rs))
