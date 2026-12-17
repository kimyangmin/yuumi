//! 컴파일된 코드가 호출하는 함수들.
//!
//! 메모리는 해제하지 않는다. 프로세스가 끝날 때 운영체제가 회수한다.

use std::alloc::{alloc, alloc_zeroed, realloc, Layout};
use std::cell::{Cell, RefCell};
use std::io::{self, IsTerminal, Write};

use crate::types::TypeName;

/// 생성된 코드가 직접 읽는 배치: len@0, data@16
#[repr(C)]
pub struct List {
    pub len: i64,
    cap: i64,
    data: *mut u8,
}

/// 생성된 코드가 직접 읽는 배치: bytes@0, chars@8, data@16
#[repr(C)]
pub struct Str {
    bytes: i64,
    chars: i64,
    data: *const u8,
}

pub const FAIL_INDEX: i64 = 0;
pub const FAIL_DIVIDE: i64 = 1;
pub const FAIL_STACK: i64 = 2;
pub const FAIL_NO_RETURN: i64 = 3;
pub const FAIL_NULL: i64 = 4;
pub const FAIL_STEP: i64 = 5;
pub const FAIL_EMPTY: i64 = 6;

pub fn elem_size(ty: &TypeName) -> i64 {
    match ty {
        TypeName::Bool => 1,
        TypeName::Float => 4,
        _ => 8,
    }
}

// ---------------------------------------------------------------- 출력

thread_local! {
    static OUT: RefCell<Vec<u8>> = RefCell::new(Vec::with_capacity(1 << 16));
    static TERMINAL: bool = io::stdout().is_terminal();
    static NEXT_OBJECT: Cell<i64> = const { Cell::new(0) };
    static CHARS: RefCell<[usize; 128]> = const { RefCell::new([0; 128]) };
}

pub fn flush() {
    OUT.with(|out| {
        let mut out = out.borrow_mut();
        let mut stdout = io::stdout().lock();
        let _ = stdout.write_all(&out);
        let _ = stdout.flush();
        out.clear();
    });
}

fn emit(text: &str) {
    let full = OUT.with(|out| {
        let mut out = out.borrow_mut();
        out.extend_from_slice(text.as_bytes());
        out.len() >= 1 << 16
    });
    if full {
        flush();
    }
}

fn fail(message: String) -> ! {
    flush();
    eprintln!("runtime error: {message}");
    std::process::exit(1);
}

extern "C" fn yu_fail(code: i64, a: i64, b: i64) {
    fail(match code {
        FAIL_INDEX => format!("index {a} out of range (length {b})"),
        FAIL_DIVIDE => "division by zero".to_string(),
        FAIL_STACK => "stack overflow (recursion too deep)".to_string(),
        FAIL_NO_RETURN => format!("function '{}' ended without return", text(a as *const Str)),
        FAIL_NULL => "object used before it was created".to_string(),
        FAIL_STEP => "range() step must not be zero".to_string(),
        FAIL_EMPTY => "min()/max() of an empty sequence".to_string(),
        _ => "unknown error".to_string(),
    })
}

// ---------------------------------------------------------------- 문자열

fn leak_str(s: String) -> *const Str {
    let chars = s.chars().count() as i64;
    let data: &'static [u8] = Box::leak(s.into_bytes().into_boxed_slice());
    Box::leak(Box::new(Str {
        bytes: data.len() as i64,
        chars,
        data: data.as_ptr(),
    }))
}

/// 컴파일 시점의 문자열 리터럴과 초기값에 쓴다.
pub fn new_str(s: &str) -> *const Str {
    leak_str(s.to_string())
}

fn text<'a>(s: *const Str) -> &'a str {
    // 모든 Str은 leak_str이 UTF-8 String에서 만든다.
    unsafe {
        let s = &*s;
        std::str::from_utf8_unchecked(std::slice::from_raw_parts(s.data, s.bytes as usize))
    }
}

/// 한 글자 문자열은 ASCII라면 재사용해서 `s[i]`가 메모리를 늘리지 않게 한다.
fn char_str(c: char) -> *const Str {
    if !c.is_ascii() {
        return leak_str(c.to_string());
    }
    CHARS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let slot = &mut cache[c as usize];
        if *slot == 0 {
            *slot = leak_str(c.to_string()) as usize;
        }
        *slot as *const Str
    })
}

fn char_at(s: *const Str, index: i64) -> char {
    let chars = unsafe { (*s).chars };
    if index < 0 || index >= chars {
        fail(format!("index {index} out of range (length {chars})"));
    }
    text(s).chars().nth(index as usize).expect("index checked")
}

extern "C" fn yu_str_index(s: *const Str, index: i64) -> *const Str {
    char_str(char_at(s, index))
}

extern "C" fn yu_str_char(s: *const Str, index: i64) -> i64 {
    char_at(s, index) as i64
}

extern "C" fn yu_str_cmp(a: *const Str, b: *const Str) -> i64 {
    if a == b {
        return 0;
    }
    text(a).cmp(text(b)) as i64
}

extern "C" fn yu_str_concat(a: *const Str, b: *const Str) -> *const Str {
    leak_str([text(a), text(b)].concat())
}

extern "C" fn yu_str_repeat(s: *const Str, count: i64) -> *const Str {
    let count = count.max(0) as usize;
    let source = text(s);
    if source.len().checked_mul(count).map_or(true, |n| n > 1 << 32) {
        fail("string is too large".to_string());
    }
    leak_str(source.repeat(count))
}

extern "C" fn yu_str_to_int(s: *const Str) -> i64 {
    text(s).trim().parse().unwrap_or_else(|_| fail(format!("cannot convert '{}' to int", text(s))))
}

extern "C" fn yu_str_to_float(s: *const Str) -> f32 {
    text(s).trim().parse().unwrap_or_else(|_| fail(format!("cannot convert '{}' to float", text(s))))
}

extern "C" fn yu_str_to_double(s: *const Str) -> f64 {
    text(s).trim().parse().unwrap_or_else(|_| fail(format!("cannot convert '{}' to double", text(s))))
}

fn show_f32(v: f32) -> String {
    if v.fract() == 0.0 { format!("{v:.1}") } else { v.to_string() }
}

fn show_f64(v: f64) -> String {
    if v.fract() == 0.0 { format!("{v:.1}") } else { v.to_string() }
}

fn show_bool(v: bool) -> &'static str {
    if v { "True" } else { "False" }
}

extern "C" fn yu_int_to_str(v: i64) -> *const Str {
    leak_str(v.to_string())
}

extern "C" fn yu_float_to_str(v: f32) -> *const Str {
    leak_str(show_f32(v))
}

extern "C" fn yu_double_to_str(v: f64) -> *const Str {
    leak_str(show_f64(v))
}

extern "C" fn yu_bool_to_str(v: i64) -> *const Str {
    leak_str(show_bool(v != 0).to_string())
}

extern "C" fn yu_input() -> *const Str {
    flush();
    let mut line = String::new();
    if let Err(err) = io::stdin().read_line(&mut line) {
        fail(format!("input error: {err}"));
    }
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    leak_str(line)
}

// ---------------------------------------------------------------- 리스트와 객체

fn layout(bytes: usize) -> Layout {
    Layout::from_size_align(bytes.max(8), 8).unwrap_or_else(|_| fail("list is too large".to_string()))
}

fn new_buffer(bytes: usize, zeroed: bool) -> *mut u8 {
    let layout = layout(bytes);
    let data = unsafe { if zeroed { alloc_zeroed(layout) } else { alloc(layout) } };
    if data.is_null() {
        fail("out of memory".to_string());
    }
    data
}

fn byte_len(len: i64, size: i64) -> usize {
    len.checked_mul(size)
        .filter(|n| *n < isize::MAX as i64 / 2)
        .unwrap_or_else(|| fail("list is too large".to_string())) as usize
}

fn leak_list(len: i64, data: *mut u8) -> *mut List {
    Box::leak(Box::new(List { len, cap: len, data }))
}

pub extern "C" fn yu_list_new(len: i64, size: i64) -> *mut List {
    let len = len.max(0);
    leak_list(len, new_buffer(byte_len(len, size), true))
}

/// `[x] * n`. bits는 원소의 비트 표현.
extern "C" fn yu_list_filled(len: i64, size: i64, bits: u64) -> *mut List {
    let len = len.max(0);
    let bytes = byte_len(len, size);
    if bits == 0 {
        // calloc처럼 0으로 채워진 페이지를 그대로 쓴다.
        return leak_list(len, new_buffer(bytes, true));
    }
    let data = new_buffer(bytes, false);
    let n = len as usize;
    unsafe {
        match size {
            1 => std::ptr::write_bytes(data, bits as u8, n),
            4 => std::slice::from_raw_parts_mut(data as *mut u32, n).fill(bits as u32),
            _ => std::slice::from_raw_parts_mut(data as *mut u64, n).fill(bits),
        }
    }
    leak_list(len, data)
}

fn elem_of(ty: *const TypeName) -> &'static TypeName {
    // 생성 코드가 넘기는 타입 설명은 컴파일할 때 leak한 리스트 타입이다.
    match unsafe { &*ty } {
        TypeName::List(elem) => elem,
        _ => fail("internal error: not a list".to_string()),
    }
}

/// 안쪽 리스트까지 복사하면서 `count`번 이어 붙인다.
fn repeat(list: *const List, count: i64, elem: &'static TypeName) -> *mut List {
    let list = unsafe { &*list };
    let count = count.max(0);
    let size = elem_size(elem);
    let len = list.len.checked_mul(count).unwrap_or_else(|| fail("list is too large".to_string()));
    let data = new_buffer(byte_len(len, size), false);
    let source = byte_len(list.len, size);
    for round in 0..count as usize {
        unsafe {
            let target = data.add(round * source);
            if let TypeName::List(inner) = elem {
                let from = list.data as *const *const List;
                for i in 0..list.len as usize {
                    (target as *mut *mut List).add(i).write(repeat(*from.add(i), 1, inner));
                }
            } else {
                std::ptr::copy_nonoverlapping(list.data, target, source);
            }
        }
    }
    leak_list(len, data)
}

extern "C" fn yu_list_repeat(list: *const List, count: i64, ty: *const TypeName) -> *mut List {
    repeat(list, count, elem_of(ty))
}

extern "C" fn yu_list_push(list: *mut List, bits: u64, size: i64) {
    let list = unsafe { &mut *list };
    if list.len == list.cap {
        let cap = (list.cap * 2).max(4);
        let bytes = byte_len(cap, size);
        // 데이터 포인터는 접근할 때마다 새로 읽으므로 옮겨도 된다.
        let old = layout(byte_len(list.cap, size));
        let data = unsafe { realloc(list.data, old, layout(bytes).size()) };
        if data.is_null() {
            fail("out of memory".to_string());
        }
        list.data = data;
        list.cap = cap;
    }
    unsafe {
        let at = list.data.add((list.len * size) as usize);
        match size {
            1 => at.write(bits as u8),
            4 => (at as *mut u32).write(bits as u32),
            _ => (at as *mut u64).write(bits),
        }
    }
    list.len += 1;
}

extern "C" fn yu_list_minmax(list: *const List, ty: *const TypeName, is_max: i64) -> u64 {
    let list = unsafe { &*list };
    if list.len == 0 {
        fail("min()/max() of an empty sequence".to_string());
    }
    let n = list.len as usize;
    let is_max = is_max != 0;
    macro_rules! best {
        ($t:ty, $better:expr) => {{
            let items = unsafe { std::slice::from_raw_parts(list.data as *const $t, n) };
            let mut best = items[0];
            for &item in &items[1..] {
                if $better(item, best) {
                    best = item;
                }
            }
            best
        }};
    }
    match elem_of(ty) {
        TypeName::Int => best!(i64, |a: i64, b: i64| if is_max { a > b } else { a < b }) as u64,
        TypeName::Bool => best!(u8, |a: u8, b: u8| if is_max { a > b } else { a < b }) as u64,
        TypeName::Float => best!(f32, |a: f32, b: f32| if is_max { a > b } else { a < b }).to_bits() as u64,
        TypeName::Double => best!(f64, |a: f64, b: f64| if is_max { a > b } else { a < b }).to_bits(),
        TypeName::Str => best!(*const Str, |a: *const Str, b: *const Str| {
            if is_max { text(a) > text(b) } else { text(a) < text(b) }
        }) as u64,
        _ => fail("min()/max() does not support this element type".to_string()),
    }
}

/// 배치: 객체 번호@0, 필드 i@8*(i+1)
extern "C" fn yu_new_object(fields: i64) -> *mut u8 {
    let object = new_buffer(byte_len(fields + 1, 8), true);
    let id = NEXT_OBJECT.with(|next| next.replace(next.get() + 1));
    unsafe { (object as *mut i64).write(id) };
    object
}

// ---------------------------------------------------------------- print

fn render(bits: u64, ty: &TypeName, out: &mut String) {
    match ty {
        TypeName::Int => out.push_str(&(bits as i64).to_string()),
        TypeName::Bool => out.push_str(show_bool(bits & 0xff != 0)),
        TypeName::Float => out.push_str(&show_f32(f32::from_bits(bits as u32))),
        TypeName::Double => out.push_str(&show_f64(f64::from_bits(bits))),
        TypeName::Str => {
            out.push('"');
            out.push_str(text(bits as *const Str));
            out.push('"');
        }
        TypeName::Named(name) => {
            let id = if bits == 0 { -1 } else { unsafe { *(bits as *const i64) } };
            out.push_str(&format!("<{name}#{id}>"));
        }
        TypeName::List(elem) => {
            let list = unsafe { &*(bits as *const List) };
            out.push('[');
            for i in 0..list.len as usize {
                if i > 0 {
                    out.push_str(", ");
                }
                let bits = unsafe {
                    match elem_size(elem) {
                        1 => *list.data.add(i) as u64,
                        4 => *(list.data as *const u32).add(i) as u64,
                        _ => *(list.data as *const u64).add(i),
                    }
                };
                render(bits, elem, out);
            }
            out.push(']');
        }
        TypeName::Unit | TypeName::Unknown => out.push_str("()"),
    }
}

extern "C" fn yu_print_value(bits: u64, ty: *const TypeName) {
    let mut out = String::new();
    render(bits, unsafe { &*ty }, &mut out);
    emit(&out);
}

extern "C" fn yu_print_int(v: i64) {
    emit(&v.to_string());
}

extern "C" fn yu_print_str(s: *const Str) {
    emit(text(s));
}

extern "C" fn yu_print_space() {
    emit(" ");
}

extern "C" fn yu_print_newline() {
    emit("\n");
    if TERMINAL.with(|t| *t) {
        flush();
    }
}

extern "C" fn yu_print_end() {
    if TERMINAL.with(|t| *t) {
        flush();
    }
}

pub fn symbols() -> Vec<(&'static str, *const u8)> {
    macro_rules! symbols {
        ($($name:ident),* $(,)?) => { vec![$((stringify!($name), $name as *const u8)),*] };
    }
    symbols![
        yu_fail, yu_str_index, yu_str_char, yu_str_cmp, yu_str_concat, yu_str_repeat,
        yu_str_to_int, yu_str_to_float, yu_str_to_double,
        yu_int_to_str, yu_float_to_str, yu_double_to_str, yu_bool_to_str, yu_input,
        yu_list_new, yu_list_filled, yu_list_repeat, yu_list_push, yu_list_minmax, yu_new_object,
        yu_print_value, yu_print_int, yu_print_str, yu_print_space, yu_print_newline, yu_print_end,
    ]
}
