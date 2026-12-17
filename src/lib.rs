pub mod builtins;
pub mod codegen;
pub mod keywords;
pub mod lexer;
pub mod parser;
pub mod runtime;
pub mod sema;
pub mod types;

use std::path::PathBuf;

pub use builtins::{is_range_function, BuiltinFunction};
pub use keywords::{lookup_keyword, Keyword};
pub use lexer::{Lexer, Token};
pub use parser::{BinaryOp, Expr, Parser, Program, Stmt, UnaryOp};
pub use types::{BindingMode, TypeName};

/// 타입 검사 후 네이티브 코드로 컴파일해서 실행한다.
///
/// 컴파일 에러는 `Err`로 돌려주고, 실행 중 에러는 메시지를 출력하고 프로세스를 끝낸다.
/// `stack_budget`은 지금 스레드에서 재귀가 써도 되는 스택 크기다.
pub fn run_program(program: &Program, stack_budget: usize) -> Result<(), String> {
    let mut statements = Vec::new();
    load_imports(&program.statements, &PathBuf::from("."), &mut Vec::new(), &mut statements)?;
    let typed = sema::check(&Program { statements })?;
    codegen::run(&typed, stack_budget)
}

/// 최상위 `import`를 그 자리에 가져온 파일의 내용으로 바꾼다. 같은 파일은 한 번만 가져온다.
fn load_imports(source: &[Stmt], base: &std::path::Path, seen: &mut Vec<PathBuf>, out: &mut Vec<Stmt>) -> Result<(), String> {
    for stmt in source {
        let Stmt::Import { path } = stmt else {
            out.push(stmt.clone());
            continue;
        };
        let file = if path.ends_with(".yu") { path.clone() } else { format!("{path}.yu") };
        let resolved = base.join(file);
        let shown = resolved.display().to_string();
        let identity = resolved.canonicalize().map_err(|e| format!("failed to read import '{shown}': {e}"))?;
        if seen.contains(&identity) {
            continue;
        }
        seen.push(identity);
        let text = std::fs::read_to_string(&resolved).map_err(|e| format!("failed to read import '{shown}': {e}"))?;
        let tokens = Lexer::new(&text).tokenize().map_err(|e| format!("import lexer error in '{shown}': {e}"))?;
        let program = Parser::new(tokens).parse().map_err(|e| format!("import parser error in '{shown}': {e}"))?;
        let parent = resolved.parent().map(PathBuf::from).unwrap_or_default();
        load_imports(&program.statements, &parent, seen, out)?;
    }
    Ok(())
}
