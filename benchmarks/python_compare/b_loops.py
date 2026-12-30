# Python mirror of benchmarks/native/b_loops.chron (same arithmetic/output).
rows = 400
cols = 400
modulus = 1_000_000_007

checksum = 0
iterations = 0
mix = 7

for r in range(rows):
    for c in range(cols):
        rc = r * c
        mix = (mix * 31 + rc + c + 7) % modulus
        term = r * 131 + c * 17 + (rc % 97)
        square = term * term
        checksum = (checksum + square + (mix % 100_003) + rc) % modulus
        iterations += 1

print("iterations", iterations)
print("checksum", checksum)
assert iterations == 160_000
assert mix == 902_462_967
assert checksum == 827_899_361
print("BENCH OK loops")
