//! Chronicle command-line interface (Rust bootstrap interpreter).
//!
//! Usage:
//!   chronicle <file.chron> [arguments...]
//!   chronicle -e "echo 1 + 2"
//!   chronicle --help

mod ast;
mod builtins;
mod errors;
mod interp;
mod lexer;
mod parser;
mod value;
mod vm;

use std::process::ExitCode;

use errors::ChronError;
use interp::Interpreter;
use lexer::Lexer;
use parser::Parser;

const VERSION: &str = "Chronicle 1.0.0 (Rust bootstrap)";

const HELP: &str = r#"Chronicle — the language where every value remembers.

USAGE
  chronicle <file.chron> [arguments...]
  chronicle -e "source code"
  chronicle --help

BASICS
  Variables     x = 10
  Echo          echo "x =", x
  Numbers       1  3.14        operators: + - * / %
  Strings       "hello"        concatenate with +
  Booleans      true false null;  and or not
  Lists         [1, 2, 3]      xs[0]   append(xs, 4)
  Maps          {name: "Ada", age: 36}   m["name"]   get(m, k, default)
  Functions     func add(a, b) { return a + b }
  Lambdas       map(xs, func(x) { return x * 2 })
  Conditions    if x > 0 { ... } else if x == 0 { ... } else { ... }
  Loops         while cond { ... }    for item in xs { ... }
                break    continue
  Comments      # ...   // ...   /* ... */

TIME — what makes Chronicle different
  Every assignment records a revision of the variable.
    x = 1
    x = 2
    echo x@1            # 1  (one revision ago; x@0 is the current value)
    echo x ago 1        # same as x@1
    echo history(x)     # [1, 2]
    rewind x by 1       # erase the last revision
    p = freeze()        # snapshot the whole global timeline
    restore(p)          # roll the global timeline back to p

BUILDERS (efficient accumulation)
    b = builder()
    push(b, "a")
    xs = items(b)       # ["a"]

FILES
    src = read_file("input.chron")
    write_file("out.txt", "hello")

The full language reference is printed by the Python seed's --help and lives in
grammar/chronicle.ebnf. Example programs are in examples/.
"#;

fn main() -> ExitCode {
    let cli: Vec<String> = std::env::args().skip(1).collect();

    // Run the real work on a large-stack thread so deep Chronicle recursion
    // cannot overflow the default Windows thread stack.
    let handle = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(move || run(cli));

    match handle {
        Ok(join) => match join.join() {
            Ok(code) => ExitCode::from(code as u8),
            Err(_) => {
                eprintln!("chronicle: internal error: interpreter thread panicked");
                ExitCode::from(2)
            }
        },
        Err(e) => {
            eprintln!("chronicle: failed to start: {}", e);
            ExitCode::from(2)
        }
    }
}

fn run(cli: Vec<String>) -> i32 {
    // `--fast` is a host flag accepted before or after the script path.
    let fast = cli.iter().any(|a| a == "--fast");
    let cli: Vec<String> = cli.into_iter().filter(|a| a != "--fast").collect();

    if cli.is_empty() || matches!(cli[0].as_str(), "-h" | "--help" | "help") {
        print!("{}", HELP);
        return 0;
    }
    if matches!(cli[0].as_str(), "-v" | "--version" | "version") {
        println!("{}", VERSION);
        return 0;
    }

    if cli[0] == "-e" || cli[0] == "--eval" {
        if cli.len() < 2 {
            eprintln!("chronicle: {} requires source code", cli[0]);
            return 2;
        }
        return execute(&cli[1], "<eval>", cli[2..].to_vec(), fast);
    }

    let path = cli[0].clone();
    let source = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("chronicle: cannot read {:?}: {}", path, e);
            return 1;
        }
    };
    execute(&source, &path, cli[1..].to_vec(), fast)
}

fn execute(source: &str, _filename: &str, arguments: Vec<String>, fast: bool) -> i32 {
    let tokens = match Lexer::new(source).tokenize() {
        Ok(t) => t,
        Err(e) => return fail(e),
    };
    let program = match Parser::new(tokens).parse() {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let mut interpreter = Interpreter::new(arguments);
    let result = if fast {
        interpreter.run_vm(&program)
    } else {
        interpreter.run(&program)
    };
    match result {
        Ok(()) => 0,
        Err(e) => fail(e),
    }
}

fn fail(error: ChronError) -> i32 {
    eprintln!("chronicle: {}", error.format());
    1
}
