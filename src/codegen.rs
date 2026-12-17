//! 타입 검사를 마친 IR을 Cranelift로 네이티브 코드로 컴파일해서 실행한다.

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, AbiParam, AliasRegion, Block, InstBuilder, MemFlags, Signature, TrapCode, Type, Value};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};

use crate::parser::BinaryOp;
use crate::runtime::{self, elem_size};
use crate::sema::{Kind, Place, TExpr, TFunc, TProgram, TStmt};
use crate::types::TypeName as Ty;

fn clif_type(ty: &Ty) -> Type {
    match ty {
        Ty::Bool => types::I8,
        Ty::Float => types::F32,
        Ty::Double => types::F64,
        _ => types::I64,
    }
}

// 메모리를 종류별로 나눠 알려 주면, 한 종류에 쓴 뒤에도 다른 종류를 다시 읽지 않는다.
// 같은 위치는 항상 같은 종류로만 접근해야 한다.
fn element_flags(elem: &Ty) -> MemFlags {
    let region = match elem {
        Ty::Str | Ty::List(_) | Ty::Named(_) => AliasRegion::Table,
        _ => AliasRegion::Heap,
    };
    MemFlags::trusted().with_alias_region(Some(region))
}

fn global_flags() -> MemFlags {
    MemFlags::trusted().with_alias_region(Some(AliasRegion::Vmctx))
}

fn signature(module: &JITModule, func: &TFunc) -> Signature {
    let mut sig = module.make_signature();
    for ty in &func.locals[..func.params] {
        sig.params.push(AbiParam::new(clif_type(ty)));
    }
    if func.ret != Ty::Unit {
        sig.returns.push(AbiParam::new(clif_type(&func.ret)));
    }
    sig
}

/// 컴파일한 뒤 바로 실행한다. `stack_budget`은 지금 스레드에서 재귀가 써도 되는 스택 크기.
pub fn run(program: &TProgram, stack_budget: usize) -> Result<(), String> {
    let mut flags = settings::builder();
    for (name, value) in [
        ("opt_level", "speed"),
        ("use_colocated_libcalls", "false"),
        ("is_pic", "false"),
        ("enable_verifier", if cfg!(debug_assertions) { "true" } else { "false" }),
        // Windows는 4KB보다 큰 스택 프레임에 probe가 필요하다.
        ("enable_probestack", "true"),
        ("probestack_strategy", "inline"),
    ] {
        flags.set(name, value).map_err(|e| e.to_string())?;
    }
    let isa = cranelift_native::builder()
        .map_err(|e| e.to_string())?
        .finish(settings::Flags::new(flags))
        .map_err(|e| e.to_string())?;

    let mut jit = JITBuilder::with_isa(isa, default_libcall_names());
    for (name, address) in runtime::symbols() {
        jit.symbol(name, address);
    }
    let mut module = JITModule::new(jit);

    // 전역 변수. 선언 전에 읽어도 죽지 않게 문자열과 리스트는 빈 값으로 채운다.
    let globals: &'static mut [u64] = Box::leak(vec![0u64; program.globals.len()].into_boxed_slice());
    for (slot, ty) in globals.iter_mut().zip(&program.globals) {
        match ty {
            Ty::Str => *slot = runtime::new_str("") as u64,
            Ty::List(elem) => *slot = runtime::yu_list_new(0, elem_size(elem)) as u64,
            _ => {}
        }
    }
    let globals = globals.as_mut_ptr() as i64;

    let marker = 0u8;
    let stack_limit = (std::hint::black_box(&marker) as *const u8 as usize).saturating_sub(stack_budget);

    let mut ids = Vec::new();
    for (index, func) in program.funcs.iter().enumerate() {
        let sig = signature(&module, func);
        let id = module
            .declare_function(&format!("f{index}"), Linkage::Local, &sig)
            .map_err(|e| e.to_string())?;
        ids.push(id);
    }

    let mut context = module.make_context();
    let mut builder_context = FunctionBuilderContext::new();
    for (index, func) in program.funcs.iter().enumerate() {
        context.func.signature = signature(&module, func);
        let emitter = Emitter {
            b: FunctionBuilder::new(&mut context.func, &mut builder_context),
            module: &mut module,
            ids: &ids,
            vars: Vec::new(),
            headers: Vec::new(),
            next_var: 0,
            globals,
            resizable: &program.resizable,
        };
        emitter.function(func, stack_limit as i64)?;
        module
            .define_function(ids[index], &mut context)
            .map_err(|e| format!("cannot compile '{}': {e:?}", func.name))?;
        module.clear_context(&mut context);
    }
    module.finalize_definitions().map_err(|e| e.to_string())?;

    let code = module.get_finalized_function(ids[program.main]);
    let main = unsafe { std::mem::transmute::<*const u8, extern "C" fn()>(code) };
    main();
    runtime::flush();
    Ok(())
}

/// 상수 `d >= 2`로 나누는 것을 곱셈과 시프트로 바꾸기 위한 값 (Hacker's Delight 10-4).
fn magic(d: i64) -> (i64, i64) {
    let two63 = 1u64 << 63;
    let ad = d as u64;
    let anc = two63 - 1 - two63 % ad;
    let mut p = 63;
    let (mut q1, mut r1) = (two63 / anc, two63 % anc);
    let (mut q2, mut r2) = (two63 / ad, two63 % ad);
    loop {
        p += 1;
        q1 = q1.wrapping_mul(2);
        r1 = r1.wrapping_mul(2);
        if r1 >= anc {
            q1 = q1.wrapping_add(1);
            r1 = r1.wrapping_sub(anc);
        }
        q2 = q2.wrapping_mul(2);
        r2 = r2.wrapping_mul(2);
        if r2 >= ad {
            q2 = q2.wrapping_add(1);
            r2 = r2.wrapping_sub(ad);
        }
        let delta = ad - r2;
        if !(q1 < delta || (q1 == delta && r1 == 0)) {
            break;
        }
    }
    (q2.wrapping_add(1) as i64, p - 64)
}

/// 리스트를 읽을 때 길이와 데이터 주소를 어디서 가져올지
enum ListRef {
    /// 지역 변수 옆에 함께 들고 있는 (길이, 데이터 주소)
    Cached(Variable, Variable),
    Pointer(Value),
}

struct Emitter<'a> {
    b: FunctionBuilder<'a>,
    module: &'a mut JITModule,
    ids: &'a [FuncId],
    vars: Vec<Variable>,
    /// 크기가 바뀌지 않는 리스트 지역 변수는 길이와 데이터 주소를 레지스터에 둔다.
    headers: Vec<Option<(Variable, Variable)>>,
    next_var: u32,
    /// 전역 변수 배열의 주소
    globals: i64,
    resizable: &'a [Ty],
}

impl Emitter<'_> {
    fn function(mut self, func: &TFunc, stack_limit: i64) -> Result<(), String> {
        let entry = self.b.create_block();
        self.b.append_block_params_for_function_params(entry);
        self.b.switch_to_block(entry);

        for ty in &func.locals {
            let var = self.new_var(clif_type(ty));
            self.vars.push(var);
            let header = match ty {
                Ty::List(elem) if !self.resizable.contains(elem) => {
                    Some((self.new_var(types::I64), self.new_var(types::I64)))
                }
                _ => None,
            };
            self.headers.push(header);
        }
        let params = self.b.block_params(entry).to_vec();
        for (i, value) in params.into_iter().enumerate() {
            self.write(Place::Local(i), value);
        }

        let stack = self.b.ins().get_stack_pointer(types::I64);
        let limit = self.int(stack_limit);
        let overflow = self.b.ins().icmp(IntCC::UnsignedLessThan, stack, limit);
        self.guard(overflow, runtime::FAIL_STACK, None)?;

        self.statements(&func.body)?;

        if func.ret == Ty::Unit {
            self.b.ins().return_(&[]);
        } else {
            let name = self.int(runtime::new_str(&func.name) as i64);
            self.fail(runtime::FAIL_NO_RETURN, Some((name, name)))?;
        }
        self.b.seal_all_blocks();
        self.b.finalize();
        Ok(())
    }

    // ------------------------------------------------------------ 도우미

    fn new_var(&mut self, ty: Type) -> Variable {
        let var = Variable::from_u32(self.next_var);
        self.next_var += 1;
        self.b.declare_var(var, ty);
        var
    }

    fn int(&mut self, value: i64) -> Value {
        self.b.ins().iconst(types::I64, value)
    }

    fn call_runtime(&mut self, name: &str, args: &[Value], ret: Option<Type>) -> Result<Option<Value>, String> {
        let mut sig = self.module.make_signature();
        for arg in args {
            sig.params.push(AbiParam::new(self.b.func.dfg.value_type(*arg)));
        }
        if let Some(ret) = ret {
            sig.returns.push(AbiParam::new(ret));
        }
        let id = self
            .module
            .declare_function(name, Linkage::Import, &sig)
            .map_err(|e| e.to_string())?;
        let func = self.module.declare_func_in_func(id, self.b.func);
        let call = self.b.ins().call(func, args);
        Ok(ret.map(|_| self.b.inst_results(call)[0]))
    }

    fn runtime_value(&mut self, name: &str, args: &[Value], ret: Type) -> Result<Value, String> {
        self.call_runtime(name, args, Some(ret))?
            .ok_or_else(|| format!("internal error: {name} has no value"))
    }

    /// 에러를 알리고 끝낸다. 현재 블록은 여기서 종료된다.
    fn fail(&mut self, code: i64, detail: Option<(Value, Value)>) -> Result<(), String> {
        let code = self.int(code);
        let (a, b) = match detail {
            Some(pair) => pair,
            None => {
                let zero = self.int(0);
                (zero, zero)
            }
        };
        self.call_runtime("yu_fail", &[code, a, b], None)?;
        self.b.ins().trap(TrapCode::user(1).expect("nonzero trap code"));
        Ok(())
    }

    /// `bad`가 참이면 런타임 에러.
    fn guard(&mut self, bad: Value, code: i64, detail: Option<(Value, Value)>) -> Result<(), String> {
        let fail = self.b.create_block();
        let ok = self.b.create_block();
        self.b.set_cold_block(fail);
        self.b.ins().brif(bad, fail, &[], ok, &[]);
        self.b.switch_to_block(fail);
        self.fail(code, detail)?;
        self.b.switch_to_block(ok);
        Ok(())
    }

    /// 조건에 따라 `yes` 또는 `no`로 분기한다. and/or는 단락 평가.
    fn branch(&mut self, e: &TExpr, yes: Block, no: Block) -> Result<(), String> {
        match &e.kind {
            Kind::And(a, b) => {
                let next = self.b.create_block();
                self.branch(a, next, no)?;
                self.b.switch_to_block(next);
                self.branch(b, yes, no)
            }
            Kind::Or(a, b) => {
                let next = self.b.create_block();
                self.branch(a, yes, next)?;
                self.b.switch_to_block(next);
                self.branch(b, yes, no)
            }
            Kind::Not(inner) => self.branch(inner, no, yes),
            _ => {
                let value = self.value(e)?;
                self.b.ins().brif(value, yes, &[], no, &[]);
                Ok(())
            }
        }
    }

    fn to_bits(&mut self, value: Value, ty: &Ty) -> Value {
        match ty {
            Ty::Bool => self.b.ins().uextend(types::I64, value),
            Ty::Float => {
                let raw = self.b.ins().bitcast(types::I32, MemFlags::new(), value);
                self.b.ins().uextend(types::I64, raw)
            }
            Ty::Double => self.b.ins().bitcast(types::I64, MemFlags::new(), value),
            _ => value,
        }
    }

    fn from_bits(&mut self, bits: Value, ty: &Ty) -> Value {
        match ty {
            Ty::Bool => self.b.ins().ireduce(types::I8, bits),
            Ty::Float => {
                let raw = self.b.ins().ireduce(types::I32, bits);
                self.b.ins().bitcast(types::F32, MemFlags::new(), raw)
            }
            Ty::Double => self.b.ins().bitcast(types::F64, MemFlags::new(), bits),
            _ => bits,
        }
    }

    fn load(&mut self, ty: Type, address: Value, offset: i32) -> Value {
        self.b.ins().load(ty, MemFlags::trusted(), address, offset)
    }

    fn store(&mut self, value: Value, address: Value, offset: i32) {
        self.b.ins().store(MemFlags::trusted(), value, address, offset);
    }

    /// 리스트의 (길이, 데이터 주소).
    /// readonly로 표시하면 Cranelift가 쓰는 곳마다 다시 읽으므로 표시하지 않는다.
    fn header(&mut self, list: Value) -> (Value, Value) {
        let len = self.load(types::I64, list, 0);
        let data = self.load(types::I64, list, 16);
        (len, data)
    }

    fn list_ref(&mut self, list: &TExpr) -> Result<ListRef, String> {
        if let Kind::Local(i) = list.kind {
            if let Some((len, data)) = self.headers[i] {
                return Ok(ListRef::Cached(len, data));
            }
        }
        Ok(ListRef::Pointer(self.value(list)?))
    }

    /// 범위를 검사한 원소 주소. 음수는 unsigned 비교에서 함께 걸린다.
    /// 인덱스를 계산하다가 append될 수 있으므로 헤더는 여기서 읽는다.
    fn element(&mut self, list: ListRef, index: Value, elem: &Ty) -> Result<Value, String> {
        let (len, data) = match list {
            ListRef::Cached(len, data) => (self.b.use_var(len), self.b.use_var(data)),
            ListRef::Pointer(list) => self.header(list),
        };
        let bad = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, index, len);
        self.guard(bad, runtime::FAIL_INDEX, Some((index, len)))?;
        let offset = match elem_size(elem) {
            1 => index,
            4 => self.b.ins().ishl_imm(index, 2),
            _ => self.b.ins().ishl_imm(index, 3),
        };
        Ok(self.b.ins().iadd(data, offset))
    }

    fn object(&mut self, object: &TExpr) -> Result<Value, String> {
        let object = self.value(object)?;
        let null = self.b.ins().icmp_imm(IntCC::Equal, object, 0);
        self.guard(null, runtime::FAIL_NULL, None)?;
        Ok(object)
    }

    fn read(&mut self, place: Place, ty: Type) -> Value {
        match place {
            Place::Local(i) => self.b.use_var(self.vars[i]),
            Place::Global(g) => {
                let base = self.int(self.globals);
                self.b.ins().load(ty, global_flags(), base, 8 * g as i32)
            }
        }
    }

    fn write(&mut self, place: Place, value: Value) {
        match place {
            Place::Local(i) => {
                self.b.def_var(self.vars[i], value);
                if let Some((len, data)) = self.headers[i] {
                    let (new_len, new_data) = self.header(value);
                    self.b.def_var(len, new_len);
                    self.b.def_var(data, new_data);
                }
            }
            Place::Global(g) => {
                let base = self.int(self.globals);
                self.b.ins().store(global_flags(), value, base, 8 * g as i32);
            }
        }
    }

    // ------------------------------------------------------------ 문장

    fn statements(&mut self, stmts: &[TStmt]) -> Result<(), String> {
        for stmt in stmts {
            self.statement(stmt)?;
        }
        Ok(())
    }

    fn statement(&mut self, stmt: &TStmt) -> Result<(), String> {
        match stmt {
            TStmt::Expr(e) => {
                self.expr(e)?;
            }
            TStmt::Set(place, value) => {
                let value = self.value(value)?;
                self.write(*place, value);
            }
            TStmt::SetIndex { list, index, value } => {
                let item = self.value(value)?;
                let list = self.list_ref(list)?;
                let index = self.value(index)?;
                let address = self.element(list, index, &value.ty)?;
                self.b.ins().store(element_flags(&value.ty), item, address, 0);
            }
            TStmt::SetField { object, field, value } => {
                let item = self.value(value)?;
                let object = self.object(object)?;
                self.store(item, object, 8 * (*field as i32 + 1));
            }
            TStmt::Swap(targets, sources, kinds) => {
                let values: Vec<Value> = sources.iter().zip(kinds).map(|(s, ty)| self.read(*s, clif_type(ty))).collect();
                for (target, value) in targets.iter().zip(values) {
                    self.write(*target, value);
                }
            }
            TStmt::Return(value) => {
                let value = match value {
                    Some(value) => self.expr(value)?,
                    None => None,
                };
                match value {
                    Some(value) => self.b.ins().return_(&[value]),
                    None => self.b.ins().return_(&[]),
                };
                // 뒤에 남은 (실행되지 않는) 코드를 받을 블록
                let dead = self.b.create_block();
                self.b.switch_to_block(dead);
            }
            TStmt::If { branches, else_branch } => {
                let merge = self.b.create_block();
                for (condition, body) in branches {
                    let then = self.b.create_block();
                    let next = self.b.create_block();
                    self.branch(condition, then, next)?;
                    self.b.switch_to_block(then);
                    self.statements(body)?;
                    self.b.ins().jump(merge, &[]);
                    self.b.switch_to_block(next);
                }
                self.statements(else_branch)?;
                self.b.ins().jump(merge, &[]);
                self.b.switch_to_block(merge);
            }
            TStmt::While { condition, body } => {
                let header = self.b.create_block();
                let inside = self.b.create_block();
                let exit = self.b.create_block();
                self.b.ins().jump(header, &[]);
                self.b.switch_to_block(header);
                self.branch(condition, inside, exit)?;
                self.b.switch_to_block(inside);
                self.statements(body)?;
                self.b.ins().jump(header, &[]);
                self.b.switch_to_block(exit);
            }
            TStmt::For { var, start, end, step, body } => {
                let first = self.value(start)?;
                let limit = self.value(end)?;
                let constant = match step.kind {
                    Kind::Int(v) if v != 0 => Some(v),
                    _ => None,
                };
                let stride = self.value(step)?;
                if constant.is_none() {
                    let zero = self.b.ins().icmp_imm(IntCC::Equal, stride, 0);
                    self.guard(zero, runtime::FAIL_STEP, None)?;
                }
                // 본문에서 반복 변수를 바꿔도 반복에는 영향이 없도록 카운터를 따로 둔다.
                let counter = self.new_var(types::I64);
                self.b.def_var(counter, first);

                let header = self.b.create_block();
                let inside = self.b.create_block();
                let exit = self.b.create_block();
                self.b.ins().jump(header, &[]);
                self.b.switch_to_block(header);
                let current = self.b.use_var(counter);
                let more = match constant {
                    Some(v) if v > 0 => self.b.ins().icmp(IntCC::SignedLessThan, current, limit),
                    Some(_) => self.b.ins().icmp(IntCC::SignedGreaterThan, current, limit),
                    None => {
                        let up = self.b.ins().icmp_imm(IntCC::SignedGreaterThan, stride, 0);
                        let below = self.b.ins().icmp(IntCC::SignedLessThan, current, limit);
                        let above = self.b.ins().icmp(IntCC::SignedGreaterThan, current, limit);
                        self.b.ins().select(up, below, above)
                    }
                };
                self.b.ins().brif(more, inside, &[], exit, &[]);

                self.b.switch_to_block(inside);
                let current = self.b.use_var(counter);
                self.b.def_var(self.vars[*var], current);
                self.statements(body)?;
                let current = self.b.use_var(counter);
                let next = self.b.ins().iadd(current, stride);
                self.b.def_var(counter, next);
                self.b.ins().jump(header, &[]);
                self.b.switch_to_block(exit);
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ 식

    fn value(&mut self, e: &TExpr) -> Result<Value, String> {
        self.expr(e)?.ok_or_else(|| "cannot use a value of type 'unit'".to_string())
    }

    fn values(&mut self, list: &[TExpr]) -> Result<Vec<Value>, String> {
        list.iter().map(|e| self.value(e)).collect()
    }

    fn expr(&mut self, e: &TExpr) -> Result<Option<Value>, String> {
        let value = match &e.kind {
            Kind::Int(v) => self.int(*v),
            Kind::Float(v) => self.b.ins().f32const(*v),
            Kind::Double(v) => self.b.ins().f64const(*v),
            Kind::Bool(v) => self.b.ins().iconst(types::I8, i64::from(*v)),
            Kind::Str(s) => self.int(runtime::new_str(s) as i64),
            Kind::Local(i) => self.read(Place::Local(*i), clif_type(&e.ty)),
            Kind::Global(g) => self.read(Place::Global(*g), clif_type(&e.ty)),
            Kind::Convert(inner) => self.convert(inner, &e.ty)?,
            Kind::Neg(inner) => {
                let value = self.value(inner)?;
                if e.ty == Ty::Int {
                    self.b.ins().ineg(value)
                } else {
                    self.b.ins().fneg(value)
                }
            }
            Kind::Not(inner) => {
                let value = self.value(inner)?;
                self.b.ins().bxor_imm(value, 1)
            }
            Kind::And(..) | Kind::Or(..) => {
                let yes = self.b.create_block();
                let no = self.b.create_block();
                let merge = self.b.create_block();
                let result = self.b.append_block_param(merge, types::I8);
                self.branch(e, yes, no)?;
                for (block, v) in [(yes, 1), (no, 0)] {
                    self.b.switch_to_block(block);
                    let v = self.b.ins().iconst(types::I8, v);
                    self.b.ins().jump(merge, &[v]);
                }
                self.b.switch_to_block(merge);
                result
            }
            Kind::Arith(op, l, r) => self.arithmetic(*op, l, r, &e.ty)?,
            Kind::Compare(op, l, r) => self.compare(*op, l, r)?,
            Kind::Concat(a, b) => {
                let args = [self.value(a)?, self.value(b)?];
                self.runtime_value("yu_str_concat", &args, types::I64)?
            }
            Kind::StrRepeat(s, n) => {
                let args = [self.value(s)?, self.value(n)?];
                self.runtime_value("yu_str_repeat", &args, types::I64)?
            }
            Kind::ListLit(items) => {
                let values = self.values(items)?;
                let Ty::List(elem) = &e.ty else {
                    return Err("internal error: list literal".to_string());
                };
                let size = elem_size(elem);
                let args = [self.int(values.len() as i64), self.int(size)];
                let list = self.runtime_value("yu_list_new", &args, types::I64)?;
                if !values.is_empty() {
                    let data = self.load(types::I64, list, 16);
                    for (i, value) in values.into_iter().enumerate() {
                        self.b.ins().store(element_flags(elem), value, data, (i as i64 * size) as i32);
                    }
                }
                list
            }
            Kind::Filled(item, count) => {
                let value = self.value(item)?;
                let count = self.value(count)?;
                let bits = self.to_bits(value, &item.ty);
                let size = self.int(elem_size(&item.ty));
                self.runtime_value("yu_list_filled", &[count, size, bits], types::I64)?
            }
            Kind::ListRepeat(list, count) => {
                let list = self.value(list)?;
                let count = self.value(count)?;
                let ty = self.descriptor(&e.ty);
                self.runtime_value("yu_list_repeat", &[list, count, ty], types::I64)?
            }
            Kind::Index(list, index) => {
                let list = self.list_ref(list)?;
                let index = self.value(index)?;
                let address = self.element(list, index, &e.ty)?;
                self.b.ins().load(clif_type(&e.ty), element_flags(&e.ty), address, 0)
            }
            Kind::StrIndex(s, i) => {
                let args = [self.value(s)?, self.value(i)?];
                self.runtime_value("yu_str_index", &args, types::I64)?
            }
            Kind::Len(inner) => {
                let value = self.value(inner)?;
                let offset = if inner.ty == Ty::Str { 8 } else { 0 };
                self.load(types::I64, value, offset)
            }
            Kind::MinMax { is_max, args } => self.min_max(*is_max, args, &e.ty)?,
            Kind::ListMinMax { is_max, list } => {
                let value = self.value(list)?;
                let ty = self.descriptor(&list.ty);
                let is_max = self.int(i64::from(*is_max));
                let bits = self.runtime_value("yu_list_minmax", &[value, ty, is_max], types::I64)?;
                self.from_bits(bits, &e.ty)
            }
            Kind::Call(id, args) => {
                let values = self.values(args)?;
                let func = self.module.declare_func_in_func(self.ids[*id], self.b.func);
                let call = self.b.ins().call(func, &values);
                return Ok(self.b.inst_results(call).first().copied());
            }
            Kind::NewObject(fields) => {
                let fields = self.int(*fields as i64);
                self.runtime_value("yu_new_object", &[fields], types::I64)?
            }
            Kind::Field(object, field) => {
                let object = self.object(object)?;
                self.load(clif_type(&e.ty), object, 8 * (*field as i32 + 1))
            }
            Kind::Append(list, item) => {
                let list = self.value(list)?;
                let value = self.value(item)?;
                let bits = self.to_bits(value, &item.ty);
                let size = self.int(elem_size(&item.ty));
                self.call_runtime("yu_list_push", &[list, bits, size], None)?;
                return Ok(None);
            }
            Kind::Print { args, newline } => {
                self.print(args, *newline)?;
                return Ok(None);
            }
            Kind::Input(prompt) => {
                if let Some(prompt) = prompt {
                    self.print(std::slice::from_ref(&**prompt), false)?;
                }
                self.runtime_value("yu_input", &[], types::I64)?
            }
            Kind::Then(first, second) => {
                self.expr(first)?;
                return self.expr(second);
            }
        };
        Ok(Some(value))
    }

    fn descriptor(&mut self, ty: &Ty) -> Value {
        let ty: &'static Ty = Box::leak(Box::new(ty.clone()));
        self.int(ty as *const Ty as i64)
    }

    fn print(&mut self, args: &[TExpr], newline: bool) -> Result<(), String> {
        // 인자를 모두 계산한 다음 출력한다.
        let mut values = Vec::new();
        for arg in args {
            values.push((self.expr(arg)?, &arg.ty));
        }
        for (i, (value, ty)) in values.into_iter().enumerate() {
            if i > 0 {
                self.call_runtime("yu_print_space", &[], None)?;
            }
            match (value, ty) {
                (Some(v), Ty::Int) => {
                    self.call_runtime("yu_print_int", &[v], None)?;
                }
                (Some(v), Ty::Str) => {
                    self.call_runtime("yu_print_str", &[v], None)?;
                }
                (value, ty) => {
                    let bits = match value {
                        Some(v) => self.to_bits(v, ty),
                        None => self.int(0),
                    };
                    let ty = self.descriptor(ty);
                    self.call_runtime("yu_print_value", &[bits, ty], None)?;
                }
            }
        }
        let end = if newline { "yu_print_newline" } else { "yu_print_end" };
        self.call_runtime(end, &[], None)?;
        Ok(())
    }

    fn convert(&mut self, inner: &TExpr, to: &Ty) -> Result<Value, String> {
        let value = self.value(inner)?;
        Ok(match (&inner.ty, to) {
            (Ty::Float | Ty::Double, Ty::Int) => self.b.ins().fcvt_to_sint_sat(types::I64, value),
            (Ty::Bool, Ty::Int) => self.b.ins().uextend(types::I64, value),
            (Ty::Str, Ty::Int) => self.runtime_value("yu_str_to_int", &[value], types::I64)?,
            (Ty::Int, Ty::Float) => self.b.ins().fcvt_from_sint(types::F32, value),
            (Ty::Int, Ty::Double) => self.b.ins().fcvt_from_sint(types::F64, value),
            (Ty::Float, Ty::Double) => self.b.ins().fpromote(types::F64, value),
            (Ty::Double, Ty::Float) => self.b.ins().fdemote(types::F32, value),
            (Ty::Str, Ty::Float) => self.runtime_value("yu_str_to_float", &[value], types::F32)?,
            (Ty::Str, Ty::Double) => self.runtime_value("yu_str_to_double", &[value], types::F64)?,
            (Ty::Int, Ty::Str) => self.runtime_value("yu_int_to_str", &[value], types::I64)?,
            (Ty::Float, Ty::Str) => self.runtime_value("yu_float_to_str", &[value], types::I64)?,
            (Ty::Double, Ty::Str) => self.runtime_value("yu_double_to_str", &[value], types::I64)?,
            (Ty::Bool, Ty::Str) => {
                let wide = self.b.ins().uextend(types::I64, value);
                self.runtime_value("yu_bool_to_str", &[wide], types::I64)?
            }
            // 아래는 참/거짓 판정
            (Ty::Int, Ty::Bool) => self.b.ins().icmp_imm(IntCC::NotEqual, value, 0),
            (Ty::Float, Ty::Bool) => {
                let zero = self.b.ins().f32const(0.0);
                self.b.ins().fcmp(FloatCC::NotEqual, value, zero)
            }
            (Ty::Double, Ty::Bool) => {
                let zero = self.b.ins().f64const(0.0);
                self.b.ins().fcmp(FloatCC::NotEqual, value, zero)
            }
            // 문자열은 바이트 길이, 리스트는 길이가 0번 위치에 있다.
            (Ty::Str | Ty::List(_), Ty::Bool) => {
                let len = self.load(types::I64, value, 0);
                self.b.ins().icmp_imm(IntCC::NotEqual, len, 0)
            }
            (Ty::Named(_), Ty::Bool) => self.b.ins().iconst(types::I8, 1),
            (from, to) => return Err(format!("cannot convert '{}' to '{}'", from.keyword(), to.keyword())),
        })
    }

    fn arithmetic(&mut self, op: BinaryOp, l: &TExpr, r: &TExpr, ty: &Ty) -> Result<Value, String> {
        let a = self.value(l)?;
        if *ty == Ty::Int {
            if let Kind::Int(d) = r.kind {
                if d >= 2 && op == BinaryOp::Div {
                    return Ok(self.divide_constant(a, d));
                }
                if d >= 2 && op == BinaryOp::Mod {
                    let quotient = self.divide_constant(a, d);
                    let product = self.b.ins().imul_imm(quotient, d);
                    return Ok(self.b.ins().isub(a, product));
                }
            }
            let b = self.value(r)?;
            return Ok(match op {
                BinaryOp::Add => self.b.ins().iadd(a, b),
                BinaryOp::Sub => self.b.ins().isub(a, b),
                BinaryOp::Mul => self.b.ins().imul(a, b),
                _ => self.divide(a, b, op == BinaryOp::Mod)?,
            });
        }
        let b = self.value(r)?;
        Ok(match op {
            BinaryOp::Add => self.b.ins().fadd(a, b),
            BinaryOp::Sub => self.b.ins().fsub(a, b),
            BinaryOp::Mul => self.b.ins().fmul(a, b),
            _ => self.b.ins().fdiv(a, b),
        })
    }

    fn divide_constant(&mut self, n: Value, d: i64) -> Value {
        let (multiplier, shift) = magic(d);
        let m = self.int(multiplier);
        let mut q = self.b.ins().smulhi(n, m);
        if multiplier < 0 {
            q = self.b.ins().iadd(q, n);
        }
        if shift > 0 {
            q = self.b.ins().sshr_imm(q, shift);
        }
        let sign = self.b.ins().ushr_imm(n, 63);
        self.b.ins().iadd(q, sign)
    }

    fn divide(&mut self, a: Value, b: Value, remainder: bool) -> Result<Value, String> {
        // 0과 -1만 따로 처리한다. (-1은 i64::MIN에서 CPU 예외가 난다.)
        let special = self.b.create_block();
        let normal = self.b.create_block();
        let merge = self.b.create_block();
        let result = self.b.append_block_param(merge, types::I64);
        let shifted = self.b.ins().iadd_imm(b, 1);
        let is_special = self.b.ins().icmp_imm(IntCC::UnsignedLessThanOrEqual, shifted, 1);
        self.b.set_cold_block(special);
        self.b.ins().brif(is_special, special, &[], normal, &[]);

        self.b.switch_to_block(special);
        let zero = self.b.ins().icmp_imm(IntCC::Equal, b, 0);
        self.guard(zero, runtime::FAIL_DIVIDE, None)?;
        let by_minus_one = if remainder { self.int(0) } else { self.b.ins().ineg(a) };
        self.b.ins().jump(merge, &[by_minus_one]);

        self.b.switch_to_block(normal);
        let value = if remainder { self.b.ins().srem(a, b) } else { self.b.ins().sdiv(a, b) };
        self.b.ins().jump(merge, &[value]);

        self.b.switch_to_block(merge);
        Ok(result)
    }

    fn min_max(&mut self, is_max: bool, args: &[TExpr], ty: &Ty) -> Result<Value, String> {
        let values = self.values(args)?;
        let mut best = values[0];
        for &value in &values[1..] {
            let better = match ty {
                Ty::Float | Ty::Double => {
                    let cc = if is_max { FloatCC::GreaterThan } else { FloatCC::LessThan };
                    self.b.ins().fcmp(cc, value, best)
                }
                Ty::Str => {
                    let order = self.runtime_value("yu_str_cmp", &[value, best], types::I64)?;
                    let cc = if is_max { IntCC::SignedGreaterThan } else { IntCC::SignedLessThan };
                    self.b.ins().icmp_imm(cc, order, 0)
                }
                _ => {
                    let cc = if is_max { IntCC::SignedGreaterThan } else { IntCC::SignedLessThan };
                    self.b.ins().icmp(cc, value, best)
                }
            };
            best = self.b.ins().select(better, value, best);
        }
        Ok(best)
    }

    /// `s[i]`나 한 글자 리터럴을 문자열을 만들지 않고 문자 코드로 읽는다.
    fn char_code(&mut self, e: &TExpr) -> Result<Value, String> {
        let (s, i) = match &e.kind {
            Kind::Str(literal) => return Ok(self.int(literal.chars().next().map_or(0, |c| c as i64))),
            Kind::StrIndex(s, i) => (s, i),
            _ => return Err("internal error: not a character".to_string()),
        };
        let s = self.value(s)?;
        let index = self.value(i)?;
        let bytes = self.load(types::I64, s, 0);
        let chars = self.load(types::I64, s, 8);
        let ascii = self.b.ins().icmp(IntCC::Equal, bytes, chars);

        let fast = self.b.create_block();
        let slow = self.b.create_block();
        let merge = self.b.create_block();
        let result = self.b.append_block_param(merge, types::I64);
        self.b.ins().brif(ascii, fast, &[], slow, &[]);

        self.b.switch_to_block(fast);
        let bad = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, index, bytes);
        self.guard(bad, runtime::FAIL_INDEX, Some((index, chars)))?;
        let data = self.load(types::I64, s, 16);
        let address = self.b.ins().iadd(data, index);
        let code = self.b.ins().uload8(types::I64, MemFlags::trusted(), address, 0);
        self.b.ins().jump(merge, &[code]);

        self.b.switch_to_block(slow);
        let code = self.runtime_value("yu_str_char", &[s, index], types::I64)?;
        self.b.ins().jump(merge, &[code]);

        self.b.switch_to_block(merge);
        Ok(result)
    }

    fn compare(&mut self, op: BinaryOp, l: &TExpr, r: &TExpr) -> Result<Value, String> {
        let signed = match op {
            BinaryOp::Eq => IntCC::Equal,
            BinaryOp::NotEq => IntCC::NotEqual,
            BinaryOp::Lt => IntCC::SignedLessThan,
            BinaryOp::Lte => IntCC::SignedLessThanOrEqual,
            BinaryOp::Gt => IntCC::SignedGreaterThan,
            _ => IntCC::SignedGreaterThanOrEqual,
        };
        Ok(match l.ty {
            Ty::Float | Ty::Double => {
                let cc = match op {
                    BinaryOp::Eq => FloatCC::Equal,
                    BinaryOp::NotEq => FloatCC::NotEqual,
                    BinaryOp::Lt => FloatCC::LessThan,
                    BinaryOp::Lte => FloatCC::LessThanOrEqual,
                    BinaryOp::Gt => FloatCC::GreaterThan,
                    _ => FloatCC::GreaterThanOrEqual,
                };
                let a = self.value(l)?;
                let b = self.value(r)?;
                self.b.ins().fcmp(cc, a, b)
            }
            Ty::Str => {
                let indexed = matches!(l.kind, Kind::StrIndex(..)) || matches!(r.kind, Kind::StrIndex(..));
                let is_char = |e: &TExpr| match &e.kind {
                    Kind::StrIndex(..) => true,
                    Kind::Str(s) => s.chars().count() == 1,
                    _ => false,
                };
                if indexed && is_char(l) && is_char(r) {
                    let a = self.char_code(l)?;
                    let b = self.char_code(r)?;
                    self.b.ins().icmp(signed, a, b)
                } else {
                    let args = [self.value(l)?, self.value(r)?];
                    let order = self.runtime_value("yu_str_cmp", &args, types::I64)?;
                    self.b.ins().icmp_imm(signed, order, 0)
                }
            }
            _ => {
                let a = self.value(l)?;
                let b = self.value(r)?;
                self.b.ins().icmp(signed, a, b)
            }
        })
    }
}
