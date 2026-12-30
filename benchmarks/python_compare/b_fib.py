# Python mirror of benchmarks/native/b_fib.chron (same algorithm/output).
def fib(n):
    if n < 2:
        return n
    return fib(n - 1) + fib(n - 2)


result = fib(26)
print("fib26", result)
assert result == 121393, "fib(26) must equal 121393"
print("BENCH OK fib")
