# fib.mch -- Tier 3: functions, parameters, return, recursion.
# fib(0)=0 fib(1)=1 fib(5)=5 fib(10)=55

func fib(n) {
    if n < 2 {
        return n
    }
    return fib(n - 1) + fib(n - 2)
}

echo fib(0)
echo fib(1)
echo fib(5)
echo fib(10)
