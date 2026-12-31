<div align="center">

# Chronicle

### The language where every value remembers.

**A small, self-hosting programming language with time-aware variables — its interpreter and native compiler are written in Chronicle itself.**

![license: MIT](https://img.shields.io/badge/license-MIT-2ea44f)
![self-hosted](https://img.shields.io/badge/self--hosted-yes-8a2be2)
![status](https://img.shields.io/badge/status-experimental-orange)

[English](#en) · [Русский](#ru)

</div>

---

<a id="en"></a>
## English

### What makes Chronicle different

In most languages an assignment **overwrites** the old value and it is gone.
In Chronicle every variable is a **chronicle** — an append-only history of all
values it has held. The past is ordinary, queryable syntax.

```chronicle
score = 0
score = score + 10
score = score + 5

echo score          # 15   (current value)
echo score@1        # 10   (one revision ago)
echo score@2        # 0    (two revisions ago)
echo score ago 1    # 10   (same as score@1)
echo history(score) # [0, 10, 15]

rewind score by 1   # erase the last revision
echo score          # 10
```

You can also snapshot and roll back the **entire program state**:

```chronicle
checkpoint = freeze()   # snapshot every global variable
score = 999             # try a risky path
restore(checkpoint)     # roll the whole timeline back
```

This gives undo/redo, speculative “what-if” branches, backtracking search and
time-travel debugging **without** hand-written undo stacks, deep copies or
Memento objects.

### Highlights

- **Time-aware state** — `x@k`, `x ago k`, `history(x)`, `rewind x by n`, `freeze()` / `restore(moment)`.
- **Familiar structured programming** — variables without `let`, `if / else if / else`, `while`, `for … in`, `break / continue`, functions, recursion, closures.
- **Lists and ordered string-keyed maps** with **copy-on-write** updates, so changing `xs[0]` never corrupts `xs@1`.
- **First-class functions** and `map / filter / reduce`; ~46 built-ins for strings, collections, math, files and input.
- **Builders** (`builder()`, `push()`, `items()`) for linear-time accumulation that does not record every intermediate revision.
- **Self-hosted interpreter** (`selfhost/chronicle.chron`) **and self-hosted native compiler** (`compiler/chroniclec.chron`).
- **Tooling** — VS Code syntax/snippet extension, formal EBNF grammar, 561 assertions, a 14-case exact-output golden corpus, and CPython differential benchmarks.

### Quick start

**Prebuilt (Windows x64):** download `chronicle.exe` from the
[Releases](../../releases) page.

**Build from source** — the host is a std-only Rust program:

```bash
cargo build --release
# binary: target/release/chronicle        (Linux/macOS)
#         target/release/chronicle.exe    (Windows)
```

Windows helper (handles the local MSVC/SDK paths and stages `dist\chronicle.exe`):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build.bat
```

Create `hello.chron`:

```chronicle
echo "hello world"
```

Run it:

```bash
chronicle hello.chron
# or, from the project root on Windows:
.\dist\chronicle.exe hello.chron
# or without installing:
cargo run --release -- hello.chron
```

One-liner: `chronicle -e "echo 1 + 2"`.

### A 60-second tour

```chronicle
name = "Ada"
echo "Hello,", name                 # Hello, Ada

nums = [1, 2, 3, 4]
doubled = map(nums, func(x) { return x * 2 })
echo doubled                        # [2, 4, 6, 8]

user = {name: "Ada", year: 2026}    # ordered map, identifier-key sugar
echo user.name, user["year"]        # Ada 2026

total = 0
for i in range(1, 6) { total += i } # 1..5
echo total                          # 15

func fib(n) {
    if n < 2 { return n }
    return fib(n - 1) + fib(n - 2)
}
echo fib(10)                        # 55
```

### Examples

```powershell
.\dist\chronicle.exe examples\hello_world.chron
.\dist\chronicle.exe examples\03_time_travel.chron
.\dist\chronicle.exe examples\04_fibonacci.chron
.\dist\chronicle.exe examples\10_time_loop_game.chron   # interactive; pipe the .input.txt
```

There are 13 numbered example programs plus a minimal `hello_world`.

### Tests

```powershell
.\scripts\test.bat
```

or run the suites directly:

```powershell
.\dist\chronicle.exe tests\test_core.chron
.\dist\chronicle.exe tests\test_temporal.chron
.\dist\chronicle.exe tests\test_collections.chron
.\dist\chronicle.exe tests\test_control.chron
```

The suites contain **561 `assert` calls**; `tests/golden/` holds 14 programs
whose exact stdout is checked. A differential benchmark against CPython lives in
`benchmarks/python_compare/` (`run_compare.ps1`).

### Benchmarks — Chronicle vs CPython 3.12

Identical tasks, median of 5 whole-process runs (milliseconds, lower is better):

| Task | CPython | Chronicle interpreter | Chronicle native exe | Output |
|---|---:|---:|---:|---|
| `fib(26)` naive recursion (~393k calls) | 36.9 | 164.2 | 135.2 | identical |
| 160 000 nested-loop iterations | 79.8 | 257.4 | 198.1 | identical |
| Eratosthenes sieve N=400 (startup-bound) | 28.7 | 11.5 | 9.9 | identical |
| 8 000-token string pipeline | 40.8 | 66.2 | 61.4 | identical |

The native codegen is ~1.1–1.3× faster than the tree-walking interpreter.
CPython remains faster on numeric loops today: Chronicle deliberately stores a
revision history per variable and routes access through named scopes, and the
native backend keeps the same dynamic `Val`/`Env` model (it removes AST walking,
not dynamic dispatch). The sieve row is dominated by process startup.

### Self-hosting

**Chronicle-in-Chronicle interpreter:**

```powershell
.\dist\chronicle.exe selfhost\chronicle.chron selfhost\demo.chron
```

**Chronicle-in-Chronicle native compiler** (emits Rust + a std-only runtime,
then builds an `.exe` with `rustc`):

```powershell
.\dist\chronicle.exe compiler\chroniclec.chron examples\hello_world.chron hello
powershell -ExecutionPolicy Bypass -File compiler\build_native.ps1 hello
.\build\native\hello.exe
```

The compiler can compile itself. The generated stage-1 and stage-2 compiler
sources are **byte-identical** (SHA-256):

```
cstage1.rs = cstage2.rs =
57CA5640101F97E594B9D84C0B4876B6C0E424A3F70D61D21F7A4D5D401E438B

hello.rs = hello_s1.rs =
07870CB975637618149DEB276F2A7D9D5C8E45A3DCDA74CD9D6FC5F4C6BD526F
```

### Direct machine-code backend (no external compiler)

Alongside the full-language Rust-emitting compiler, Chronicle ships an experimental **direct x86-64 / PE32+ backend written in Chronicle itself**: `compiler/machine/machinec.chron`. It emits a complete standalone Windows `.exe` — DOS/PE headers, x86-64 `.text`, `.rdata` strings and the `kernel32` import table — byte-by-byte through the `write_bytes` host builtin. **No rustc, assembler or linker is invoked to produce the output.**

```powershell
.\target\debug\chronicle.exe compiler\machine\machinec.chron compiler\machine\samples\hello.mch build\machine\hello.exe
.\build\machine\hello.exe     # Hello machine
```

Verified end-to-end: string and integer echo, signed arithmetic (including `idiv`), integer variables, `if/else`, `while`, top-level functions and recursive `fib`. Current subset: signed 64-bit integers only (no floats), no lists/maps or string-valued variables; see `compiler/machine/samples/`. For the complete language use `chroniclec` (the Rust-emitting backend). `write_bytes(path, [0..255, ...])` is the host primitive that enables binary emission.

### Project layout

```
chronicle-lang/
├─ src/                     # Rust host: lexer, parser, AST, interpreter, builtins
├─ compiler/
│  ├─ chroniclec.chron      # full-language compiler -> Rust -> native exe
│  ├─ runtime/chronicle_rt.rs  # std-only runtime for Rust-emitted code
│  ├─ machine/machinec.chron   # direct x86-64 PE32+ backend (no rustc)
│  └─ selftest/
├─ selfhost/chronicle.chron # self-hosted tree-walking interpreter
├─ examples/                # 13 numbered programs + hello_world
├─ tests/                   # 4 assertion suites + golden/ exact-output corpus
├─ benchmarks/              # Chronicle vs CPython + native benchmarks
├─ grammar/chronicle.ebnf   # formal grammar
├─ extras/vscode/chronicle/ # VS Code syntax + snippets extension
├─ scripts/                 # build / test / launch helpers (Windows)
└─ Cargo.toml
```

### VS Code extension

Copy `extras/vscode/chronicle` into
`%USERPROFILE%\.vscode\extensions\chronicle.chronicle-lang-1.0.0` and reload
the window. `.chron` files then get highlighting and snippets.

### Limitations / roadmap

- No module/import system yet; the self-hosted compiler and runtime are single files.
- Runtime errors in compiled programs do not yet carry source line numbers; native output omits the interpreter's step/recursion guards.
- The dynamic boxed runtime is not yet faster than CPython on numeric loops. Planned: a bytecode VM, local variable slots, bounded/ring-buffer history for hot counters, and unboxed numeric codegen.
- The Rust host uses only `std` and should build on Linux/macOS via `cargo`, but tooling and prebuilt binaries are currently Windows-first.

---

<a id="ru"></a>
## Русский

### В чём идея

В большинстве языков присваивание **перезаписывает** старое значение. В Chronicle
каждая переменная — это **хроника** всех своих значений, а прошлое доступно
обычным синтаксисом:

```chronicle
score = 0
score = score + 10
score = score + 5

echo score          # 15
echo score@1        # 10  — на одно изменение назад
echo history(score) # [0, 10, 15]

rewind score by 1   # откатить последнюю запись
```

Можно заморозить и откатить **всё состояние программы**:

```chronicle
checkpoint = freeze()
score = 999
restore(checkpoint)
```

Это встроенные undo/redo, «что если»-ветки, поиск с возвратом и отладка времени
без ручных стеков и глубоких копий.

### Возможности

- Состояние со временем: `x@k`, `x ago k`, `history(x)`, `rewind x by n`, `freeze()` / `restore()`.
- Знакомые конструкции: переменные без `let`, `if / else if / else`, `while`, `for … in`, `break / continue`, функции, рекурсия, замыкания.
- Списки и карты со строковыми ключами; изменения по индексу работают по copy-on-write и не портят прошлые ревизии.
- Функции первого класса и `map / filter / reduce`; около 46 встроенных функций для строк, коллекций, математики, файлов и ввода.
- Builder'ы для быстрого накопления больших списков без записи каждой ревизии.
- **Интерпретатор и компилятор написаны на самом Chronicle**; компилятор собирает нативные `.exe` через Rust-бэкенд.
- Расширение для VS Code, формальная EBNF-грамматика, 561 ассерт, 14 golden-тестов и бенчмарки против CPython.

### Быстрый старт

Скачай готовый `chronicle.exe` (Windows x64) из раздела
[Releases](../../releases) или собери из исходников (нужен Rust):

```bash
cargo build --release
```

В Windows можно запустить `scripts\build.bat` — он соберёт релиз и положит
`chronicle.exe` в `dist\`.

Создай `hello.chron`:

```chronicle
echo "hello world"
```

Запусти:

```powershell
.\dist\chronicle.exe hello.chron
```

Без сборки: `cargo run --release -- hello.chron`. Есть и однострочный режим:
`chronicle -e "echo 1 + 2"`.

### Примеры и тесты

```powershell
.\dist\chronicle.exe examples\03_time_travel.chron
.\scripts\test.bat
```

Те же четыре набора тестов можно запустить напрямую:
`tests\test_core.chron`, `test_temporal.chron`, `test_collections.chron`,
`test_control.chron`. Сравнение с Python —
`benchmarks\python_compare\run_compare.ps1`.

### Бенчмарки

На одинаковых задачах и медиане 5 запусков CPython 3.12 пока быстрее Chronicle
на числовых циклах (примерно в 1.6–4.5 раза), на крошечном решете Chronicle
быстрее за счёт старта процесса; нативная компиляция даёт ~1.1–1.3× к
древесному интерпретатору. Полная таблица — в английской секции выше и в
`benchmarks/python_compare/results.txt`.

### Само-хостинг

Интерпретатор на Chronicle:

```powershell
.\dist\chronicle.exe selfhost\chronicle.chron selfhost\demo.chron
```

Компилятор на Chronicle:

```powershell
.\dist\chronicle.exe compiler\chroniclec.chron examples\hello_world.chron hello
powershell -ExecutionPolicy Bypass -File compiler\build_native.ps1 hello
.\build\native\hello.exe
```

Компилятор компилирует сам себя; стадии `cstage1.rs` и `cstage2.rs`
**байт-в-байт идентичны** (SHA-256 приведён в английской секции).

### Машинный бэкенд без внешнего компилятора

Помимо полноязыкового компилятора в Rust, в Chronicle есть экспериментальный **прямой x86-64/PE32+ бэкенд, написанный на самом Chronicle**: `compiler/machine/machinec.chron`. Он сам формирует полный `.exe` (DOS/PE-заголовки, машинный код x86-64, строки `.rdata` и таблицу импорта `kernel32`: `GetStdHandle`, `WriteFile`, `ExitProcess`) и записывает его через встроенную функцию `write_bytes`. **rustc, ассемблер и линкер для получения результата не вызываются.**

```powershell
.\target\debug\chronicle.exe compiler\machine\machinec.chron compiler\machine\samples\hello.mch build\machine\hello.exe
.\build\machine\hello.exe
```

Проверены строковый и числовой вывод, знаковая арифметика (включая `idiv`), целочисленные переменные, `if/else`, `while`, функции верхнего уровня и рекурсивный `fib`. Подмножество: только целые 64-битные числа (без float, списков, карт и строковых переменных); полный язык по-прежнему компилирует `chroniclec` в Rust.

### Структура и VS Code

Дерево проекта — в английской секции выше. Подсветка ставится копированием
`extras/vscode/chronicle` в
`%USERPROFILE%\.vscode\extensions\chronicle.chronicle-lang-1.0.0`
с последующей перезагрузкой окна VS Code.

### Ограничения

Пока нет модулей/импорта; у ошибок в скомпилированных программах нет номеров
строк; динамический рантайм ещё не обгоняет CPython на числовых циклах.
В планах — байт-код-VM, слот-переменные, кольцевые истории для «горячих»
счётчиков и распакованная числовая кодогенерация.

---

MIT License — см. [LICENSE](LICENSE).
