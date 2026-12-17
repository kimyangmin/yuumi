use std::env;
use std::fs;
use std::path::Path;
use std::process;

use yuumi::{run_program, Lexer, Parser};

/// 예약만 하는 크기라 실제로 쓴 만큼만 메모리를 차지한다.
const STACK_SIZE: usize = 256 << 20;
/// 재귀가 아닌 부분(런타임 함수 등)을 위해 남겨 두는 스택
const STACK_RESERVE: usize = 4 << 20;

fn main() {
    let interpreter = std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(run)
        .expect("failed to start the main thread");
    if interpreter.join().is_err() {
        process::exit(101);
    }
}

fn run() {
    let script_path = parse_cli(env::args().skip(1));
    let source = match load_source(script_path.as_deref()) {
        Ok(source) => source,
        Err(err) => {
            eprintln!("input error: {err}");
            process::exit(1);
        }
    };

    let tokens = match Lexer::new(&source).tokenize() {
        Ok(tokens) => tokens,
        Err(err) => {
            eprintln!("lexer error: {err}");
            process::exit(1);
        }
    };

    let program = match Parser::new(tokens).parse() {
        Ok(program) => program,
        Err(err) => {
            eprintln!("parser error: {err}");
            process::exit(1);
        }
    };

    if let Err(err) = run_program(&program, STACK_SIZE - STACK_RESERVE) {
        eprintln!("compile error: {err}");
        process::exit(1);
    }
}

fn parse_cli(args: impl Iterator<Item = String>) -> Option<String> {
    let mut script_path = None;

    for arg in args {
        if arg.starts_with("--engine=") {
            eprintln!("--engine option is ignored: native is always used");
            continue;
        }

        if script_path.is_none() {
            script_path = Some(arg);
        }
    }

    script_path
}

fn load_source(script_path: Option<&str>) -> Result<String, String> {
    match script_path {
        Some(path) => {
            let ext = Path::new(path)
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("");
            if ext != "yu" {
                return Err(format!("script extension must be .yu: {path}"));
            }

            fs::read_to_string(path).map_err(|err| format!("failed to read '{path}': {err}"))
        }
        None => Ok("int score = 30\nif score == 30:\n    println(score)\nelse:\n    println(0)\n".to_string()),
    }
}
