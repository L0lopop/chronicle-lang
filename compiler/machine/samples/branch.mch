# branch.mch -- Tier 2: if / else and all six comparisons.
x = 7

if x > 5 {
    echo "big"
} else {
    echo "small"
}

if x == 7 {
    echo "seven"
}

y = 2
if y == 1 {
    echo "one"
} else {
    echo "not one"
}

if x != 7 { echo "ne" } else { echo "eq" }
if x < 7 { echo "lt" } else { echo "not lt" }
if x >= 7 { echo "ge" } else { echo "not ge" }
if x <= 6 { echo "le6" } else { echo "gt6" }

# else-if chain
if x < 0 {
    echo "neg"
} else if x == 7 {
    echo "exact"
} else {
    echo "other"
}
