# funcs.mch -- Tier 3 extras: 2/3/4 args, locals, calls from functions.

func add3(a, b, c) {
    return a + b + c
}

func sum4(a, b, c, d) {
    return a + b + c + d
}

func mul2(x, y) {
    return x * y
}

func square_plus(x) {
    t = x * x
    return t + 1
}

func double(x) {
    return x * 2
}

func quad(x) {
    return double(x) + double(x)
}

func fact(n) {
    if n <= 1 {
        return 1
    }
    return n * fact(n - 1)
}

echo add3(100, 200, 300)
echo sum4(1, 2, 3, 4)
echo mul2(6, 7)
echo square_plus(5)
echo quad(7)
echo fact(6)
