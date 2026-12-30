# Python mirror of benchmarks/native/b_strings.chron (same passes/checksums).
token_count = 8000
modulus = 1_000_000_007

tokens = ["tok" + str(i) for i in range(token_count)]
original = ",".join(tokens)

first_parts = original.split(",")

step1 = original.replace("tok", "item")
step2 = step1.replace("item", "entry")
upper_text = step2.upper()
upper_parts = upper_text.split(",")

final_text = upper_text.replace("ENTRY", "TOKEN")
final_tokens = final_text.split(",")


def fold(items, fn, acc):
    for s in items:
        acc = fn(acc, s)
    return acc


first_checksum = fold(first_parts, lambda a, s: (a * 31 + len(s)) % modulus, 0)
upper_checksum = fold(upper_parts, lambda a, s: (a * 37 + len(s)) % modulus, 0)
token_checksum = fold(final_tokens, lambda a, s: (a * 131 + len(s)) % modulus, 0)

char_checksum = 0
for ch in final_text:
    char_checksum = (char_checksum * 31 + ord(ch)) % modulus

print("token_count", token_count)
print("original_len", len(original))
print("first_split", len(first_parts))
print("upper_len", len(upper_text))
print("upper_split", len(upper_parts))
print("final_len", len(final_text))
print("final_split", len(final_tokens))
print("first_checksum", first_checksum)
print("upper_checksum", upper_checksum)
print("token_checksum", token_checksum)
print("char_checksum", char_checksum)

assert len(tokens) == token_count
assert first_parts[0] == "tok0" and first_parts[-1] == "tok7999"
assert upper_parts[0] == "ENTRY0"
assert final_tokens[0] == "TOKEN0" and final_tokens[-1] == "TOKEN7999"
assert first_checksum == 505_425_056
assert upper_checksum == 769_238_001
assert token_checksum == 256_379_910
assert char_checksum == 582_546_608
print("BENCH OK strings")
