# Python mirror of benchmarks/native/b_sieve.chron (same algorithm/output).
limit = 400

prime = [True] * (limit + 1)
prime[0] = False
prime[1] = False

p = 2
while p * p <= limit:
    if prime[p]:
        m = p * p
        while m <= limit:
            prime[m] = False
            m += p
    p += 1

prime_count = 0
largest_prime = 0
for i in range(2, limit + 1):
    if prime[i]:
        prime_count += 1
        largest_prime = i

print("prime_count", prime_count)
print("largest_prime", largest_prime)
assert prime_count == 78
assert largest_prime == 397
assert prime[2] is True and prime[397] is True and prime[400] is False
print("BENCH OK sieve")
