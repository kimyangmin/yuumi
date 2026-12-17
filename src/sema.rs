//! 타입 검사. AST를 모든 식의 타입이 정해진 IR로 바꾼다.

use std::collections::{HashMap, HashSet};

use crate::parser::{AccessLevel, BinaryOp, ClassMember, Expr, Program, Stmt, UnaryOp};
use crate::types::TypeName as Ty;

pub struct TExpr {
    pub ty: Ty,
    pub kind: Kind,
}

pub enum Kind {
    Int(i64),
    Float(f32),
    Double(f64),
    Bool(bool),
    Str(String),
    Local(usize),
    Global(usize),
    /// 안쪽 식의 타입에서 바깥 타입으로 변환
    Convert(Box<TExpr>),
    Neg(Box<TExpr>),
    Not(Box<TExpr>),
    And(Box<TExpr>, Box<TExpr>),
    Or(Box<TExpr>, Box<TExpr>),
    /// 두 피연산자의 타입은 같다
    Arith(BinaryOp, Box<TExpr>, Box<TExpr>),
    Compare(BinaryOp, Box<TExpr>, Box<TExpr>),
    Concat(Box<TExpr>, Box<TExpr>),
    StrRepeat(Box<TExpr>, Box<TExpr>),
    ListLit(Vec<TExpr>),
    /// `[x] * n` (x는 int/float/double/bool/str)
    Filled(Box<TExpr>, Box<TExpr>),
    ListRepeat(Box<TExpr>, Box<TExpr>),
    Index(Box<TExpr>, Box<TExpr>),
    StrIndex(Box<TExpr>, Box<TExpr>),
    Len(Box<TExpr>),
    MinMax { is_max: bool, args: Vec<TExpr> },
    ListMinMax { is_max: bool, list: Box<TExpr> },
    Call(usize, Vec<TExpr>),
    NewObject(usize),
    Field(Box<TExpr>, usize),
    Append(Box<TExpr>, Box<TExpr>),
    Print { args: Vec<TExpr>, newline: bool },
    Input(Option<Box<TExpr>>),
    /// 앞의 식은 부수효과만 실행하고 뒤의 값을 쓴다
    Then(Box<TExpr>, Box<TExpr>),
}

#[derive(Clone, Copy)]
pub enum Place {
    Local(usize),
    Global(usize),
}

pub enum TStmt {
    Expr(TExpr),
    Set(Place, TExpr),
    SetIndex { list: TExpr, index: TExpr, value: TExpr },
    SetField { object: TExpr, field: usize, value: TExpr },
    /// 대상, 원본, 각 원본의 타입
    Swap(Vec<Place>, Vec<Place>, Vec<Ty>),
    Return(Option<TExpr>),
    If { branches: Vec<(TExpr, Vec<TStmt>)>, else_branch: Vec<TStmt> },
    While { condition: TExpr, body: Vec<TStmt> },
    For { var: usize, start: TExpr, end: TExpr, step: TExpr, body: Vec<TStmt> },
}

pub struct TFunc {
    pub name: String,
    /// locals의 앞 `params`개가 매개변수
    pub params: usize,
    pub locals: Vec<Ty>,
    pub ret: Ty,
    pub body: Vec<TStmt>,
}

pub struct TProgram {
    pub funcs: Vec<TFunc>,
    pub main: usize,
    pub globals: Vec<Ty>,
    /// `append`를 쓰는 리스트의 원소 타입. 나머지 리스트는 길이와 데이터 주소가 바뀌지 않는다.
    pub resizable: Vec<Ty>,
}

#[derive(Clone)]
enum Body {
    Code(Vec<Stmt>),
    Constructor(String),
}

struct Sig {
    name: String,
    params: Vec<(String, Ty)>,
    ret: Ty,
    declared: bool,
    body: Body,
    /// 메서드라면 self의 클래스
    this: Option<String>,
    binds_self: bool,
    /// 접근 제한을 판단할 때의 "현재 클래스" (메서드를 정의한 클래스)
    owner: Option<String>,
    access: AccessLevel,
}

#[derive(Clone)]
struct Field {
    name: String,
    ty: Ty,
    access: AccessLevel,
    owner: String,
    default: Expr,
}

struct Class {
    base: Option<String>,
    fields: Vec<Field>,
    methods: HashMap<String, usize>,
    constructor: usize,
}

#[derive(Default)]
struct Checker {
    sigs: Vec<Sig>,
    functions: HashMap<String, usize>,
    classes: HashMap<String, Class>,
    globals: HashMap<String, usize>,
    global_types: Vec<Ty>,
    consts: HashMap<String, i64>,
    resizable: Vec<Ty>,

    // 아래는 지금 검사 중인 함수의 상태
    locals: Vec<Ty>,
    scopes: Vec<HashMap<String, usize>>,
    owner: Option<String>,
    in_main: bool,
    declared_ret: Option<Ty>,
    inferred: Ty,
    /// 추론이 끝난 마지막 검사
    strict: bool,
}

impl Default for Ty {
    fn default() -> Self {
        Ty::Unknown
    }
}

fn expr(ty: Ty, kind: Kind) -> TExpr {
    TExpr { ty, kind }
}

fn numeric_join(a: &Ty, b: &Ty) -> Option<Ty> {
    if !a.is_numeric() || !b.is_numeric() {
        return None;
    }
    Some(if *a == Ty::Double || *b == Ty::Double {
        Ty::Double
    } else if *a == Ty::Float || *b == Ty::Float {
        Ty::Float
    } else {
        Ty::Int
    })
}

fn is_unknown(ty: &Ty) -> bool {
    match ty {
        Ty::Unknown => true,
        Ty::List(elem) => is_unknown(elem),
        _ => false,
    }
}

fn coerce(e: TExpr, to: &Ty) -> Result<TExpr, String> {
    if e.ty == *to || is_unknown(to) {
        return Ok(e);
    }
    if is_unknown(&e.ty) {
        return Ok(expr(to.clone(), e.kind));
    }
    let allowed = match to {
        Ty::Int => matches!(e.ty, Ty::Float | Ty::Double | Ty::Bool | Ty::Str),
        Ty::Float | Ty::Double => matches!(e.ty, Ty::Int | Ty::Float | Ty::Double | Ty::Str),
        Ty::Bool => e.ty == Ty::Int,
        Ty::Str => matches!(e.ty, Ty::Int | Ty::Float | Ty::Double | Ty::Bool),
        _ => false,
    };
    if !allowed {
        return Err(format!("cannot assign value of type '{}' to '{}'", e.ty.keyword(), to.keyword()));
    }
    Ok(expr(to.clone(), Kind::Convert(Box::new(e))))
}

/// if/while/and/or/not의 조건: 모든 타입을 참/거짓으로 본다.
fn truthy(e: TExpr) -> Result<TExpr, String> {
    match e.ty {
        Ty::Bool => Ok(e),
        Ty::Unit => Err("this expression has no value to test".to_string()),
        _ => Ok(expr(Ty::Bool, Kind::Convert(Box::new(e)))),
    }
}

// ---------------------------------------------------------------- AST 순회

fn walk_stmts<'a>(stmts: &'a [Stmt], visit: &mut dyn FnMut(&'a Stmt)) {
    for stmt in stmts {
        visit(stmt);
        match stmt {
            Stmt::FunctionDef { body, .. } | Stmt::While { body, .. } | Stmt::ForRange { body, .. } => walk_stmts(body, visit),
            Stmt::If { branches, else_branch } => {
                for (_, body) in branches {
                    walk_stmts(body, visit);
                }
                walk_stmts(else_branch, visit);
            }
            Stmt::ClassDef { members, .. } => {
                for member in members {
                    if let ClassMember::Method { body, .. } = member {
                        walk_stmts(body, visit);
                    }
                }
            }
            _ => {}
        }
    }
}

fn expr_names(e: &Expr, out: &mut HashSet<String>) {
    match e {
        Expr::Variable(name) => {
            out.insert(name.clone());
        }
        Expr::List(items) => items.iter().for_each(|i| expr_names(i, out)),
        Expr::Call { args, .. } => args.iter().for_each(|a| expr_names(a, out)),
        Expr::Member { object, .. } => expr_names(object, out),
        Expr::MethodCall { object, args, .. } => {
            expr_names(object, out);
            args.iter().for_each(|a| expr_names(a, out));
        }
        Expr::Index { object, index } => {
            expr_names(object, out);
            expr_names(index, out);
        }
        Expr::Unary { expr, .. } => expr_names(expr, out),
        Expr::Binary { left, right, .. } => {
            expr_names(left, out);
            expr_names(right, out);
        }
        _ => {}
    }
}

fn stmt_names(stmt: &Stmt, out: &mut HashSet<String>) {
    match stmt {
        Stmt::Expr(e) | Stmt::Return(Some(e)) => expr_names(e, out),
        Stmt::VarDecl { value, .. } => expr_names(value, out),
        Stmt::Assign { name, value } => {
            out.insert(name.clone());
            expr_names(value, out);
        }
        Stmt::MemberAssign { object, value, .. } => {
            expr_names(object, out);
            expr_names(value, out);
        }
        Stmt::IndexAssign { object, index, value } => {
            expr_names(object, out);
            expr_names(index, out);
            expr_names(value, out);
        }
        Stmt::Swap { left, .. } => out.extend(left.iter().cloned()),
        Stmt::If { branches, .. } => branches.iter().for_each(|(c, _)| expr_names(c, out)),
        Stmt::While { condition, .. } => expr_names(condition, out),
        Stmt::ForRange { start, end, step, .. } => {
            expr_names(start, out);
            expr_names(end, out);
            if let Some(step) = step {
                expr_names(step, out);
            }
        }
        _ => {}
    }
}

pub fn check(program: &Program) -> Result<TProgram, String> {
    let mut checker = Checker::default();
    checker.collect_classes(&program.statements)?;
    checker.collect_functions(&program.statements)?;
    checker.collect_globals(&program.statements)?;

    let main_body: Vec<Stmt> = program
        .statements
        .iter()
        .filter(|s| !matches!(s, Stmt::FunctionDef { .. } | Stmt::ClassDef { .. }))
        .cloned()
        .collect();

    // 선언이 없는 반환 타입은 더 바뀌지 않을 때까지 반복해서 추론한다.
    loop {
        let mut changed = false;
        for id in 0..checker.sigs.len() {
            if checker.sigs[id].declared {
                continue;
            }
            checker.function(id)?;
            if checker.inferred != Ty::Unknown && checker.inferred != checker.sigs[id].ret {
                checker.sigs[id].ret = checker.inferred.clone();
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    if let Some(sig) = checker.sigs.iter().find(|s| is_unknown(&s.ret)) {
        return Err(format!("cannot infer return type of '{0}'; declare it like: int def {0}(...)", sig.name));
    }

    checker.strict = true;
    let mut funcs = Vec::new();
    for id in 0..checker.sigs.len() {
        funcs.push(checker.function(id)?);
    }

    checker.reset_function();
    checker.in_main = true;
    let body = checker.statements(&main_body)?;
    funcs.push(TFunc {
        name: "main".to_string(),
        params: 0,
        locals: std::mem::take(&mut checker.locals),
        ret: Ty::Unit,
        body,
    });

    Ok(TProgram {
        main: funcs.len() - 1,
        funcs,
        globals: checker.global_types,
        resizable: checker.resizable,
    })
}

impl Checker {
    // ------------------------------------------------------------ 선언 수집

    fn collect_classes(&mut self, statements: &[Stmt]) -> Result<(), String> {
        let mut defs: HashMap<&str, (&Option<String>, &Vec<ClassMember>)> = HashMap::new();
        let mut order = Vec::new();
        for stmt in statements {
            if let Stmt::ClassDef { name, base, members } = stmt {
                if defs.insert(name, (base, members)).is_some() {
                    return Err(format!("class '{name}' is defined twice"));
                }
                order.push(name.as_str());
            }
        }

        // 타입 검사에서 클래스 이름이 모두 보이도록 먼저 등록한다.
        for name in &order {
            self.classes.insert(
                name.to_string(),
                Class {
                    base: defs[name].0.clone(),
                    fields: Vec::new(),
                    methods: HashMap::new(),
                    constructor: 0,
                },
            );
        }

        for name in &order {
            let mut chain = vec![*name];
            while let Some(base) = defs[chain[chain.len() - 1]].0 {
                if !defs.contains_key(base.as_str()) {
                    return Err(format!("unknown class: {base}"));
                }
                if chain.contains(&base.as_str()) {
                    return Err(format!("circular inheritance at class '{name}'"));
                }
                chain.push(base);
            }

            let mut fields: Vec<Field> = Vec::new();
            // 메서드는 상속받은 것까지 클래스마다 따로 만든다. self의 타입이 정해져 호출이 정적으로 결정된다.
            let mut methods = HashMap::new();
            for owner in chain.iter().rev() {
                for member in defs[owner].1 {
                    match member {
                        ClassMember::Field { access, name: field, ty, value } => {
                            self.check_type(ty)?;
                            let new = Field {
                                name: field.clone(),
                                ty: ty.clone(),
                                access: *access,
                                owner: owner.to_string(),
                                default: value.clone(),
                            };
                            match fields.iter_mut().find(|f| f.name == *field) {
                                Some(old) => *old = new,
                                None => fields.push(new),
                            }
                        }
                        ClassMember::Method { access, name: method, return_type, params, body } => {
                            let display = format!("{name}.{method}");
                            let mut typed = Vec::new();
                            let mut binds_self = false;
                            for param in params {
                                match &param.ty {
                                    Some(ty) => {
                                        self.check_type(ty)?;
                                        typed.push((param.name.clone(), ty.clone()));
                                    }
                                    None if param.name == "self" => binds_self = true,
                                    None => return Err(format!("parameter '{}' must have a type", param.name)),
                                }
                            }
                            methods.insert(method.clone(), (display, typed, binds_self, return_type.clone(), body.clone(), owner.to_string(), *access));
                        }
                    }
                }
            }

            let mut ids = HashMap::new();
            for (method, (display, params, binds_self, return_type, body, owner, access)) in methods {
                let id = self.add_sig(display, params, return_type, body, access)?;
                let sig = &mut self.sigs[id];
                sig.this = Some(name.to_string());
                sig.binds_self = binds_self;
                sig.owner = Some(owner);
                ids.insert(method, id);
            }

            let params = ids.get("init").map(|id| self.sigs[*id].params.clone()).unwrap_or_default();
            let constructor = self.sigs.len();
            self.sigs.push(Sig {
                name: name.to_string(),
                params,
                ret: Ty::Named(name.to_string()),
                declared: true,
                body: Body::Constructor(name.to_string()),
                this: None,
                binds_self: false,
                owner: None,
                access: AccessLevel::Public,
            });

            let class = self.classes.get_mut(*name).expect("registered above");
            class.fields = fields;
            class.methods = ids;
            class.constructor = constructor;
        }
        Ok(())
    }

    fn add_sig(&mut self, name: String, params: Vec<(String, Ty)>, return_type: Option<Ty>, body: Vec<Stmt>, access: AccessLevel) -> Result<usize, String> {
        if let Some(ty) = &return_type {
            self.check_type(ty)?;
        }
        let mut returns_value = false;
        walk_stmts(&body, &mut |s| returns_value |= matches!(s, Stmt::Return(Some(_))));
        let declared = return_type.is_some() || !returns_value;
        let ret = match return_type {
            Some(ty) => ty,
            None if returns_value => Ty::Unknown,
            None => Ty::Unit,
        };
        self.sigs.push(Sig {
            name,
            params,
            ret,
            declared,
            body: Body::Code(body),
            this: None,
            binds_self: false,
            owner: None,
            access,
        });
        Ok(self.sigs.len() - 1)
    }

    fn collect_functions(&mut self, statements: &[Stmt]) -> Result<(), String> {
        for stmt in statements {
            if let Stmt::FunctionDef { access, return_type, name, params, body } = stmt {
                let mut typed = Vec::new();
                for param in params {
                    let ty = param.ty.clone().ok_or_else(|| format!("parameter '{}' must have a type", param.name))?;
                    self.check_type(&ty)?;
                    typed.push((param.name.clone(), ty));
                }
                let id = self.add_sig(name.clone(), typed, return_type.clone(), body.clone(), *access)?;
                if self.functions.insert(name.clone(), id).is_some() {
                    return Err(format!("function '{name}' is defined twice"));
                }
            }
        }
        Ok(())
    }

    fn collect_globals(&mut self, statements: &[Stmt]) -> Result<(), String> {
        // 함수·메서드·필드 기본값에서 쓰는 이름만 전역 메모리에 둔다.
        // 나머지 최상위 변수는 main의 지역 변수라서 레지스터에 올라간다.
        let mut used = HashSet::new();
        for stmt in statements {
            match stmt {
                Stmt::FunctionDef { body, .. } => walk_stmts(body, &mut |s| stmt_names(s, &mut used)),
                Stmt::ClassDef { members, .. } => {
                    for member in members {
                        match member {
                            ClassMember::Method { body, .. } => walk_stmts(body, &mut |s| stmt_names(s, &mut used)),
                            ClassMember::Field { value, .. } => expr_names(value, &mut used),
                        }
                    }
                }
                _ => {}
            }
        }

        // 한 번만 선언되고 바뀌지 않는 최상위 int 리터럴은 상수로 취급한다 (`int MOD = 1000000007`).
        let mut declarations: HashMap<String, usize> = HashMap::new();
        let mut assigned = HashSet::new();
        walk_stmts(statements, &mut |s| match s {
            Stmt::VarDecl { name, .. } | Stmt::ForRange { name, .. } => *declarations.entry(name.clone()).or_default() += 1,
            Stmt::Assign { name, .. } => {
                assigned.insert(name.clone());
            }
            Stmt::Swap { left, .. } => assigned.extend(left.iter().cloned()),
            Stmt::FunctionDef { params, .. } => {
                for param in params {
                    *declarations.entry(param.name.clone()).or_default() += 1;
                }
            }
            Stmt::ClassDef { members, .. } => {
                for member in members {
                    if let ClassMember::Method { params, .. } = member {
                        for param in params {
                            *declarations.entry(param.name.clone()).or_default() += 1;
                        }
                    }
                }
            }
            _ => {}
        });

        for stmt in statements {
            let Stmt::VarDecl { name, ty, value, .. } = stmt else { continue };
            self.check_type(ty)?;
            if let (Ty::Int, Expr::IntLiteral(v)) = (ty, value) {
                if declarations[name] == 1 && !assigned.contains(name) {
                    self.consts.insert(name.clone(), *v);
                    continue;
                }
            }
            if !used.contains(name) {
                continue;
            }
            match self.globals.get(name) {
                Some(&g) if self.global_types[g] != *ty => {
                    return Err(format!("global '{name}' is used by functions and cannot be redeclared with another type"));
                }
                Some(_) => {}
                None => {
                    self.globals.insert(name.clone(), self.global_types.len());
                    self.global_types.push(ty.clone());
                }
            }
        }
        Ok(())
    }

    fn check_type(&self, ty: &Ty) -> Result<(), String> {
        match ty {
            Ty::Named(name) if !self.classes.contains_key(name) => Err(format!("unknown type: {name}")),
            Ty::List(elem) => self.check_type(elem),
            _ => Ok(()),
        }
    }

    // ------------------------------------------------------------ 함수

    fn reset_function(&mut self) {
        self.locals = Vec::new();
        self.scopes = vec![HashMap::new()];
        self.owner = None;
        self.in_main = false;
        self.declared_ret = None;
        self.inferred = Ty::Unknown;
    }

    fn new_local(&mut self, ty: Ty) -> usize {
        self.locals.push(ty);
        self.locals.len() - 1
    }

    fn bind(&mut self, name: &str, ty: Ty) -> usize {
        let index = self.new_local(ty);
        self.scopes.last_mut().expect("at least one scope").insert(name.to_string(), index);
        index
    }

    fn function(&mut self, id: usize) -> Result<TFunc, String> {
        self.reset_function();
        let sig = &self.sigs[id];
        let (name, params, this, binds_self, body) = (sig.name.clone(), sig.params.clone(), sig.this.clone(), sig.binds_self, sig.body.clone());
        self.owner = sig.owner.clone();
        if sig.declared || self.strict {
            self.declared_ret = Some(sig.ret.clone());
        }

        if let Some(class) = this {
            if binds_self {
                self.bind("self", Ty::Named(class));
            } else {
                self.new_local(Ty::Named(class));
            }
        }
        for (param, ty) in &params {
            self.bind(param, ty.clone());
        }
        let param_count = self.locals.len();

        let body = match body {
            Body::Code(stmts) => self.statements(&stmts)?,
            Body::Constructor(class) => self.constructor(&class)?,
        };
        Ok(TFunc {
            name,
            params: param_count,
            locals: std::mem::take(&mut self.locals),
            ret: self.sigs[id].ret.clone(),
            body,
        })
    }

    fn constructor(&mut self, class: &str) -> Result<Vec<TStmt>, String> {
        let param_count = self.locals.len();
        // 필드 기본값에서는 매개변수가 보이지 않는다.
        self.scopes = vec![HashMap::new()];
        let fields = self.classes[class].fields.clone();
        let init = self.classes[class].methods.get("init").copied();
        let ty = Ty::Named(class.to_string());
        let object = self.new_local(ty.clone());
        let load = || Box::new(expr(ty.clone(), Kind::Local(object)));

        let mut out = vec![TStmt::Set(Place::Local(object), expr(ty.clone(), Kind::NewObject(fields.len())))];
        for (index, field) in fields.iter().enumerate() {
            let value = self.value(&field.default, &field.ty)?;
            out.push(TStmt::SetField { object: *load(), field: index, value });
        }
        if let Some(init) = init {
            let mut args = vec![*load()];
            for index in 0..param_count {
                args.push(expr(self.locals[index].clone(), Kind::Local(index)));
            }
            let ret = self.sigs[init].ret.clone();
            out.push(TStmt::Expr(expr(ret, Kind::Call(init, args))));
        }
        out.push(TStmt::Return(Some(*load())));
        Ok(out)
    }

    // ------------------------------------------------------------ 문장

    fn block(&mut self, stmts: &[Stmt]) -> Result<Vec<TStmt>, String> {
        self.scopes.push(HashMap::new());
        let out = self.statements(stmts);
        self.scopes.pop();
        out
    }

    fn statements(&mut self, stmts: &[Stmt]) -> Result<Vec<TStmt>, String> {
        let mut out = Vec::new();
        for stmt in stmts {
            self.statement(stmt, &mut out)?;
        }
        Ok(out)
    }

    fn lookup_local(&self, name: &str) -> Option<usize> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name).copied())
    }

    fn variable(&self, name: &str) -> Result<(Place, Ty), String> {
        if let Some(index) = self.lookup_local(name) {
            return Ok((Place::Local(index), self.locals[index].clone()));
        }
        match self.globals.get(name) {
            Some(&g) => Ok((Place::Global(g), self.global_types[g].clone())),
            None => Err(format!("undefined variable: {name}")),
        }
    }

    fn statement(&mut self, stmt: &Stmt, out: &mut Vec<TStmt>) -> Result<(), String> {
        match stmt {
            Stmt::Expr(e) => {
                let e = self.expr(e, None)?;
                out.push(TStmt::Expr(e));
            }
            Stmt::Import { .. } => return Err("import is only allowed at the top level".to_string()),
            Stmt::FunctionDef { .. } | Stmt::ClassDef { .. } => {
                return Err("def and class are only allowed at the top level".to_string())
            }
            Stmt::VarDecl { name, ty, value, .. } => {
                self.check_type(ty)?;
                if self.consts.contains_key(name) {
                    return Ok(());
                }
                let value = self.value(value, ty)?;
                let top_level = self.in_main && self.scopes.len() == 1;
                let place = match self.globals.get(name) {
                    Some(&g) if top_level => Place::Global(g),
                    _ => Place::Local(self.bind(name, ty.clone())),
                };
                out.push(TStmt::Set(place, value));
            }
            Stmt::Assign { name, value } => {
                let (place, ty) = self.variable(name)?;
                let value = self.value(value, &ty)?;
                out.push(TStmt::Set(place, value));
            }
            Stmt::MemberAssign { object, member, value } => {
                let object = self.expr(object, None)?;
                if is_unknown(&object.ty) {
                    self.expr(value, None)?;
                    return Ok(());
                }
                let (field, ty) = self.field(&object.ty, member)?;
                let value = self.value(value, &ty)?;
                out.push(TStmt::SetField { object, field, value });
            }
            Stmt::IndexAssign { object, index, value } => {
                let list = self.expr(object, None)?;
                let index = self.value_of_index(index)?;
                let elem = match &list.ty {
                    Ty::List(elem) => (**elem).clone(),
                    Ty::Unknown => Ty::Unknown,
                    _ => return Err("index assignment requires a list".to_string()),
                };
                let value = self.value(value, &elem)?;
                out.push(TStmt::SetIndex { list, index, value });
            }
            Stmt::Swap { left, right } => {
                let mut targets = Vec::new();
                let mut sources = Vec::new();
                let mut kinds = Vec::new();
                for (l, r) in left.iter().zip(right) {
                    let (target, left_ty) = self.variable(l)?;
                    let (source, right_ty) = self.variable(r)?;
                    if left_ty != right_ty {
                        return Err(format!(
                            "swap requires same type: '{l}' is '{}', '{r}' is '{}'",
                            left_ty.keyword(),
                            right_ty.keyword()
                        ));
                    }
                    targets.push(target);
                    sources.push(source);
                    kinds.push(right_ty);
                }
                out.push(TStmt::Swap(targets, sources, kinds));
            }
            Stmt::Return(value) => self.return_statement(value.as_ref(), out)?,
            Stmt::If { branches, else_branch } => {
                let mut typed = Vec::new();
                for (condition, body) in branches {
                    let condition = truthy(self.expr(condition, None)?)?;
                    typed.push((condition, self.block(body)?));
                }
                let else_branch = self.block(else_branch)?;
                out.push(TStmt::If { branches: typed, else_branch });
            }
            Stmt::While { condition, body } => {
                let condition = truthy(self.expr(condition, None)?)?;
                let body = self.block(body)?;
                out.push(TStmt::While { condition, body });
            }
            Stmt::ForRange { name, start, end, step, body } => {
                let start = self.value(start, &Ty::Int)?;
                let end = self.value(end, &Ty::Int)?;
                let step = match step {
                    Some(step) => self.value(step, &Ty::Int)?,
                    None => expr(Ty::Int, Kind::Int(1)),
                };
                self.scopes.push(HashMap::new());
                let var = self.bind(name, Ty::Int);
                let body = self.block(body);
                self.scopes.pop();
                out.push(TStmt::For { var, start, end, step, body: body? });
            }
        }
        Ok(())
    }

    fn return_statement(&mut self, value: Option<&Expr>, out: &mut Vec<TStmt>) -> Result<(), String> {
        if self.in_main {
            if let Some(value) = value {
                out.push(TStmt::Expr(self.expr(value, None)?));
            }
            out.push(TStmt::Return(None));
            return Ok(());
        }
        let Some(value) = value else {
            if self.strict && self.declared_ret != Some(Ty::Unit) {
                return Err("return without a value in a function that returns one".to_string());
            }
            out.push(TStmt::Return(None));
            return Ok(());
        };
        let value = match self.declared_ret.clone() {
            Some(ty) => self.value(value, &ty)?,
            None => {
                let value = self.expr(value, None)?;
                if !is_unknown(&value.ty) {
                    self.inferred = match numeric_join(&self.inferred, &value.ty) {
                        Some(ty) => ty,
                        None if self.inferred == Ty::Unknown => value.ty.clone(),
                        None if self.inferred == value.ty => value.ty.clone(),
                        None => {
                            return Err(format!(
                                "function returns both '{}' and '{}'",
                                self.inferred.keyword(),
                                value.ty.keyword()
                            ))
                        }
                    };
                }
                value
            }
        };
        out.push(TStmt::Return(Some(value)));
        Ok(())
    }

    // ------------------------------------------------------------ 식

    fn value(&mut self, e: &Expr, ty: &Ty) -> Result<TExpr, String> {
        let typed = self.expr(e, Some(ty))?;
        coerce(typed, ty)
    }

    fn value_of_index(&mut self, e: &Expr) -> Result<TExpr, String> {
        let index = self.expr(e, None)?;
        match index.ty {
            Ty::Int => Ok(index),
            Ty::Unknown => Ok(expr(Ty::Int, index.kind)),
            _ => Err("index must be an int".to_string()),
        }
    }

    fn check_access(&self, class: &str, owner: &str, access: AccessLevel) -> Result<(), String> {
        let current = self.owner.as_deref();
        let allowed = match access {
            AccessLevel::Public | AccessLevel::Default => true,
            AccessLevel::Private => current == Some(owner),
            AccessLevel::Protect => {
                let mut cursor = current.map(str::to_string);
                loop {
                    match cursor {
                        Some(c) if c == owner => break true,
                        Some(c) => cursor = self.classes.get(&c).and_then(|c| c.base.clone()),
                        None => break false,
                    }
                }
            }
        };
        if allowed {
            Ok(())
        } else {
            Err(format!("cannot access restricted member of class '{class}'"))
        }
    }

    fn field(&self, object: &Ty, member: &str) -> Result<(usize, Ty), String> {
        let Ty::Named(class) = object else {
            return Err("member access requires an object instance".to_string());
        };
        let fields = &self.classes[class].fields;
        let index = fields
            .iter()
            .position(|f| f.name == member)
            .ok_or_else(|| format!("unknown field '{class}.{member}'"))?;
        self.check_access(&fields[index].owner, &fields[index].owner, fields[index].access)?;
        Ok((index, fields[index].ty.clone()))
    }

    fn arguments(&mut self, id: usize, args: &[Expr], out: &mut Vec<TExpr>) -> Result<(), String> {
        let params = self.sigs[id].params.clone();
        if params.len() != args.len() {
            return Err(format!("function '{}' argument count mismatch", self.sigs[id].name));
        }
        for (arg, (_, ty)) in args.iter().zip(&params) {
            out.push(self.value(arg, ty)?);
        }
        Ok(())
    }

    fn expr(&mut self, e: &Expr, expected: Option<&Ty>) -> Result<TExpr, String> {
        Ok(match e {
            Expr::IntLiteral(v) => expr(Ty::Int, Kind::Int(*v)),
            Expr::FloatLiteral(v) => expr(Ty::Float, Kind::Float(*v)),
            Expr::DoubleLiteral(v) => expr(Ty::Double, Kind::Double(*v)),
            Expr::StringLiteral(v) => expr(Ty::Str, Kind::Str(v.clone())),
            Expr::BoolLiteral(v) => expr(Ty::Bool, Kind::Bool(*v)),
            Expr::Variable(name) => {
                if self.lookup_local(name).is_none() {
                    if let Some(v) = self.consts.get(name) {
                        return Ok(expr(Ty::Int, Kind::Int(*v)));
                    }
                }
                match self.variable(name)? {
                    (Place::Local(i), ty) => expr(ty, Kind::Local(i)),
                    (Place::Global(g), ty) => expr(ty, Kind::Global(g)),
                }
            }
            Expr::List(items) => self.list(items, expected)?,
            Expr::Unary { op: UnaryOp::Neg, expr: inner } => {
                let inner = self.expr(inner, None)?;
                match inner.kind {
                    Kind::Int(v) => expr(Ty::Int, Kind::Int(v.wrapping_neg())),
                    _ if inner.ty.is_numeric() || is_unknown(&inner.ty) => expr(inner.ty.clone(), Kind::Neg(Box::new(inner))),
                    _ => return Err("unary '-' expects numeric value".to_string()),
                }
            }
            Expr::Unary { op: UnaryOp::Not, expr: inner } => {
                let inner = truthy(self.expr(inner, None)?)?;
                expr(Ty::Bool, Kind::Not(Box::new(inner)))
            }
            Expr::Binary { left, op, right } => self.binary(left, *op, right, expected)?,
            Expr::Call { name, args } => self.call(name, args)?,
            Expr::Member { object, member } => {
                let object = self.expr(object, None)?;
                if is_unknown(&object.ty) {
                    return Ok(expr(Ty::Unknown, Kind::Int(0)));
                }
                let (field, ty) = self.field(&object.ty, member)?;
                expr(ty, Kind::Field(Box::new(object), field))
            }
            Expr::Index { object, index } => {
                let object = self.expr(object, None)?;
                let index = self.value_of_index(index)?;
                match &object.ty {
                    Ty::List(elem) => expr((**elem).clone(), Kind::Index(Box::new(object), Box::new(index))),
                    Ty::Str => expr(Ty::Str, Kind::StrIndex(Box::new(object), Box::new(index))),
                    Ty::Unknown => expr(Ty::Unknown, Kind::Int(0)),
                    _ => return Err("indexing requires a list or str".to_string()),
                }
            }
            Expr::MethodCall { object, method, args } => {
                let object = self.expr(object, None)?;
                match object.ty.clone() {
                    Ty::List(elem) => {
                        if method != "append" || args.len() != 1 {
                            return Err("lists support only append(value)".to_string());
                        }
                        let value = self.value(&args[0], &elem)?;
                        if !self.resizable.contains(&*elem) {
                            self.resizable.push((*elem).clone());
                        }
                        expr(Ty::Unit, Kind::Append(Box::new(object), Box::new(value)))
                    }
                    Ty::Named(class) => {
                        let id = *self.classes[&class]
                            .methods
                            .get(method)
                            .ok_or_else(|| format!("unknown method '{class}.{method}'"))?;
                        let sig = &self.sigs[id];
                        let owner = sig.owner.clone().unwrap_or_default();
                        self.check_access(&owner, &owner, sig.access)?;
                        let mut typed = vec![object];
                        self.arguments(id, args, &mut typed)?;
                        expr(self.sigs[id].ret.clone(), Kind::Call(id, typed))
                    }
                    Ty::Unknown => {
                        for arg in args {
                            self.expr(arg, None)?;
                        }
                        expr(Ty::Unknown, Kind::Int(0))
                    }
                    _ => return Err("member access requires an object instance".to_string()),
                }
            }
        })
    }

    fn list(&mut self, items: &[Expr], expected: Option<&Ty>) -> Result<TExpr, String> {
        let mut elem = match expected {
            Some(Ty::List(elem)) => Some((**elem).clone()),
            _ => None,
        };
        let mut typed = Vec::new();
        for item in items {
            typed.push(self.expr(item, elem.as_ref())?);
        }
        if elem.is_none() {
            for item in &typed {
                elem = Some(match &elem {
                    Some(prev) => numeric_join(prev, &item.ty).unwrap_or_else(|| prev.clone()),
                    None => item.ty.clone(),
                });
            }
        }
        let elem = match elem {
            Some(elem) => elem,
            None if self.strict => return Err("cannot infer the type of an empty list".to_string()),
            None => Ty::Unknown,
        };
        let typed = typed.into_iter().map(|item| coerce(item, &elem)).collect::<Result<Vec<_>, _>>()?;
        Ok(expr(Ty::List(Box::new(elem)), Kind::ListLit(typed)))
    }

    fn binary(&mut self, left: &Expr, op: BinaryOp, right: &Expr, expected: Option<&Ty>) -> Result<TExpr, String> {
        if matches!(op, BinaryOp::And | BinaryOp::Or) {
            let l = Box::new(truthy(self.expr(left, None)?)?);
            let r = Box::new(truthy(self.expr(right, None)?)?);
            let kind = if op == BinaryOp::And { Kind::And(l, r) } else { Kind::Or(l, r) };
            return Ok(expr(Ty::Bool, kind));
        }

        let list_hint = expected.filter(|t| op == BinaryOp::Mul && matches!(t, Ty::List(_)));
        let l = self.expr(left, list_hint)?;
        let r = self.expr(right, list_hint)?;
        let comparison = matches!(
            op,
            BinaryOp::Eq | BinaryOp::NotEq | BinaryOp::Lt | BinaryOp::Lte | BinaryOp::Gt | BinaryOp::Gte
        );
        if is_unknown(&l.ty) || is_unknown(&r.ty) {
            let ty = if comparison { Ty::Bool } else { Ty::Unknown };
            return Ok(expr(ty, Kind::Int(0)));
        }

        if op == BinaryOp::Mul {
            match (&l.ty, &r.ty) {
                (Ty::List(_), Ty::Int) => return Ok(repeat(l, r)),
                (Ty::Int, Ty::List(_)) => return Ok(repeat(r, l)),
                (Ty::Str, Ty::Int) => return Ok(expr(Ty::Str, Kind::StrRepeat(Box::new(l), Box::new(r)))),
                (Ty::Int, Ty::Str) => return Ok(expr(Ty::Str, Kind::StrRepeat(Box::new(r), Box::new(l)))),
                _ => {}
            }
        }
        if op == BinaryOp::Add && l.ty == Ty::Str && r.ty == Ty::Str {
            return Ok(expr(Ty::Str, Kind::Concat(Box::new(l), Box::new(r))));
        }

        let common = match numeric_join(&l.ty, &r.ty) {
            Some(ty) => ty,
            None if comparison && l.ty == r.ty && matches!(l.ty, Ty::Str | Ty::Bool) => l.ty.clone(),
            None => return Err(format!("operands are not compatible: '{}' and '{}'", l.ty.keyword(), r.ty.keyword())),
        };
        if op == BinaryOp::Mod && common != Ty::Int {
            return Err("'%' supports int only".to_string());
        }
        let l = Box::new(coerce(l, &common)?);
        let r = Box::new(coerce(r, &common)?);
        Ok(if comparison {
            expr(Ty::Bool, Kind::Compare(op, l, r))
        } else {
            expr(common, Kind::Arith(op, l, r))
        })
    }

    fn call(&mut self, name: &str, args: &[Expr]) -> Result<TExpr, String> {
        if let Some(class) = self.classes.get(name) {
            let id = class.constructor;
            let init = class.methods.get("init").copied();
            match init {
                Some(init) => {
                    let sig = &self.sigs[init];
                    let owner = sig.owner.clone().unwrap_or_default();
                    self.check_access(&owner, &owner, sig.access)?;
                }
                None if !args.is_empty() => {
                    return Err(format!("class '{name}' does not define init(...) but arguments were provided"))
                }
                None => {}
            }
            let mut typed = Vec::new();
            self.arguments(id, args, &mut typed)?;
            return Ok(expr(Ty::Named(name.to_string()), Kind::Call(id, typed)));
        }

        let one = |count: usize| {
            if count == 1 {
                Ok(())
            } else {
                Err(format!("{name}() expects exactly one argument"))
            }
        };
        let user_defined = self.functions.contains_key(name);
        Ok(match name {
            "print" | "println" => {
                let mut typed = Vec::new();
                for arg in args {
                    typed.push(self.expr(arg, None)?);
                }
                expr(Ty::Unit, Kind::Print { args: typed, newline: name == "println" })
            }
            "input" => {
                if args.len() > 1 {
                    return Err("input() accepts zero or one argument".to_string());
                }
                let prompt = match args.first() {
                    Some(p) => Some(Box::new(self.expr(p, None)?)),
                    None => None,
                };
                expr(Ty::Str, Kind::Input(prompt))
            }
            "type" => {
                one(args.len())?;
                let value = self.expr(&args[0], None)?;
                let text = expr(Ty::Str, Kind::Str(value.ty.keyword()));
                expr(Ty::Str, Kind::Then(Box::new(value), Box::new(text)))
            }
            "str" | "int" | "float" | "double" => {
                one(args.len())?;
                let target = match name {
                    "str" => Ty::Str,
                    "int" => Ty::Int,
                    "float" => Ty::Float,
                    _ => Ty::Double,
                };
                self.value(&args[0], &target)?
            }
            "len" if !user_defined => {
                one(args.len())?;
                let value = self.expr(&args[0], None)?;
                if !matches!(value.ty, Ty::List(_) | Ty::Str | Ty::Unknown) {
                    return Err("len() expects a list or str".to_string());
                }
                expr(Ty::Int, Kind::Len(Box::new(value)))
            }
            "min" | "max" if !user_defined => self.min_max(name == "max", args)?,
            _ => {
                let id = *self.functions.get(name).ok_or_else(|| format!("unknown function: {name}"))?;
                let mut typed = Vec::new();
                self.arguments(id, args, &mut typed)?;
                expr(self.sigs[id].ret.clone(), Kind::Call(id, typed))
            }
        })
    }

    fn min_max(&mut self, is_max: bool, args: &[Expr]) -> Result<TExpr, String> {
        let mut typed = Vec::new();
        for arg in args {
            typed.push(self.expr(arg, None)?);
        }
        if typed.len() == 1 {
            if let Ty::List(elem) = typed[0].ty.clone() {
                let list = Box::new(typed.remove(0));
                return Ok(expr(*elem, Kind::ListMinMax { is_max, list }));
            }
        }
        let Some(first) = typed.first() else {
            return Err("min()/max() of an empty sequence".to_string());
        };
        if typed.iter().any(|a| is_unknown(&a.ty)) {
            return Ok(expr(Ty::Unknown, Kind::Int(0)));
        }
        let mut common = first.ty.clone();
        for arg in &typed {
            common = match numeric_join(&common, &arg.ty) {
                Some(ty) => ty,
                None if common == arg.ty && matches!(common, Ty::Str | Ty::Bool) => common,
                None => return Err("min()/max() arguments are not comparable".to_string()),
            };
        }
        let typed = typed.into_iter().map(|a| coerce(a, &common)).collect::<Result<Vec<_>, _>>()?;
        Ok(expr(common, Kind::MinMax { is_max, args: typed }))
    }
}

fn repeat(mut list: TExpr, count: TExpr) -> TExpr {
    let ty = list.ty.clone();
    // `[x] * n`은 임시 리스트를 만들지 않고 바로 채운다.
    if let (Ty::List(elem), Kind::ListLit(items)) = (&ty, &mut list.kind) {
        if items.len() == 1 && matches!(**elem, Ty::Int | Ty::Float | Ty::Double | Ty::Bool | Ty::Str) {
            let item = items.pop().expect("one item");
            return expr(ty, Kind::Filled(Box::new(item), Box::new(count)));
        }
    }
    expr(ty, Kind::ListRepeat(Box::new(list), Box::new(count)))
}
