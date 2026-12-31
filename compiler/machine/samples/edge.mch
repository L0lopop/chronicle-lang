# edge.mch -- signed values, larger counted loop, blank echo line.
x = -5
if x < 0 {
    echo "negative"
} else {
    echo "nonnegative"
}

echo 0 - 100
echo -7 / 2
echo -7 % 3

i = 0
s = 0
while i < 100 {
    s = s + i
    i = i + 1
}
echo s

echo
echo "after blank"
