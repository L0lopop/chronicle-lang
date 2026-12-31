# loop.mch -- Tier 2: integer variables, assignment, while, comparisons.
# Sums 1..10 (must print 55), then counts down 3,2,1.

sum = 0
i = 1
while i <= 10 {
    sum = sum + i
    i = i + 1
}
echo sum

n = 3
while n > 0 {
    echo n
    n = n - 1
}

# Nested loop: product-style accumulation.
total = 0
a = 1
while a <= 3 {
    b = 1
    while b <= 2 {
        total = total + a * b
        b = b + 1
    }
    a = a + 1
}
echo total
