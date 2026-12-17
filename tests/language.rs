use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// 스크립트를 실제 실행 파일로 돌린다. 성공하면 stdout, 실패하면 stderr를 돌려준다.
fn run(name: &str, source: &str) -> Result<String, String> {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.yu"));
    fs::write(&path, source).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_yuumi")).arg(&path).output().expect("run yuumi");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim_end().replace("\r\n", "\n");
    if output.status.success() {
        Ok(text(&output.stdout))
    } else {
        Err(text(&output.stderr))
    }
}

#[track_caller]
fn prints(name: &str, source: &str, expected: &str) {
    assert_eq!(run(name, source), Ok(expected.to_string()));
}

#[track_caller]
fn fails(name: &str, source: &str, message: &str) {
    let error = run(name, source).expect_err("script should fail");
    assert!(error.contains(message), "expected '{message}' in '{error}'");
}

#[test]
fn dp_examples() {
    let source = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/dp.yu")).expect("example");
    prints("dp", &source, "fib(80) = 23416728348467685\nknapsack = 7\nlcs = 4\ncoins = 419\nlis = 4");
}

#[test]
fn values_print_like_before() {
    prints(
        "print",
        "float f = 3\ndouble d = 1.5 + 2\nbool b = 1\nstr[] s = [\"a\", \"b\"]\nint[][] g = [[0] * 2] * 2\ng[0][0] = 9\nprintln(f, d, b, s, g, -7 / 2, -7 % 2)\nprint(1, 2)\nprintln()\n",
        "3.0 3.5 True [\"a\", \"b\"] [[9, 0], [0, 0]] -3 -1\n1 2",
    );
}

#[test]
fn types_and_conversions() {
    prints(
        "types",
        "class Box:\n    int v = 0\nBox b = Box()\nint x = int(\"42\")\nint y = 2.9\nprintln(type(1), type(1.0f), type(2.0), type(True), type(\"x\"), type(b), type([1]))\nprintln(x + y, str(3) + \"!\", float(\"3\"), b)\n",
        "int float double bool str Box int[]\n44 3! 3.0 <Box#0>",
    );
}

#[test]
fn classes_inheritance_and_access() {
    let source = "class A:\n    protect int v = 7\n    def get(self):\n        return self.step() + self.v\n    def step(self):\n        return 1\nclass B(A):\n    def step(self):\n        return 100\nA a = A()\nB b = B()\nprintln(a.get(), b.get())\n";
    prints("inherit", source, "8 107");
    fails(
        "private",
        "class Box:\n    private int secret = 7\nBox b = Box()\nprintln(b.secret)\n",
        "cannot access restricted member of class 'Box'",
    );
}

#[test]
fn recursion_memo_and_globals() {
    let source = "int[] memo = [-1] * 91\nint MOD = 1000000007\nint calls = 0\ndef fib(int n):\n    calls = calls + 1\n    if n < 2:\n        return n\n    if memo[n] != -1:\n        return memo[n]\n    memo[n] = (fib(n - 1) + fib(n - 2)) % MOD\n    return memo[n]\nprintln(fib(90), calls)\n";
    prints("memo", source, "210345902 179");
}

#[test]
fn constant_divisors_match_division() {
    // 상수 나눗셈은 곱셈으로 바뀌므로, 변수로 나눈 결과와 비교한다.
    let mut source = String::from("def div(int a, int b):\n    return a / b\ndef mod(int a, int b):\n    return a % b\nint bad = 0\n");
    for d in ["2", "3", "5", "7", "10", "64", "1000003", "1000000007", "4611686018427387904"] {
        source.push_str(&format!(
            "for i in range(-1000, 1001):\n    int n = i * 9223372036854775 + i\n    if n / {d} != div(n, {d}) or n % {d} != mod(n, {d}):\n        bad = bad + 1\n"
        ));
    }
    source.push_str("int low = -9223372036854775807 - 1\nint m = -1\nprintln(bad, low / m == low, low % m)\n");
    prints("magic", &source, "0 True 0");
}

#[test]
fn strings() {
    let source = "str a = \"yu\"\nstr b = a + \"umi\"\nstr k = \"한글\"\nprintln(b == \"yuumi\", b[0] == \"y\", b[0] == b[1], k[1], k[1] == \"글\", len(k), \"ab\" * 3, max(\"a\", \"b\"), \"http://x\")\n";
    prints("strings", source, "True True False 글 True 2 ababab b http://x");
}

#[test]
fn control_flow() {
    let source = "int seen = 0\nfor i in range(3, 0, -1):\n    seen = seen * 10 + i\n    i = 100\nint step = 2\nfor i in range(0, 5, step):\n    seen = seen * 10 + i\nint a = 1\nint b = 2\na, b = b, a\nif a > 1 and not (b > 1) or a == 0:\n    println(seen, a, b)\nint[] xs = []\nwhile len(xs) < 3:\n    xs.append(len(xs) * len(xs))\nprintln(xs, max(xs), min(4, 9, 2), min(1, 0.5))\n";
    prints("control", source, "321024 2 1\n[0, 1, 4] 4 2 0.5");
}

#[test]
fn runtime_errors() {
    fails("oob", "int[] a = [1]\nprintln(a[-1])\n", "index -1 out of range (length 1)");
    fails("oobs", "str s = \"ab\"\nprintln(s[2] == \"a\")\n", "index 2 out of range (length 2)");
    fails("div", "int z = 0\nprintln(1 / z)\n", "division by zero");
    fails("mod", "int[] z = [0]\nprintln(1 % z[0])\n", "division by zero");
    fails("deep", "int def down(int n):\n    return down(n + 1) + 1\nprintln(down(0))\n", "stack overflow");
    fails("cast", "int x = int(\"abc\")\n", "cannot convert 'abc' to int");
}

#[test]
fn compile_errors() {
    fails("scope", "def f():\n    return hidden\ndef g():\n    int hidden = 1\n    return f()\ng()\n", "undefined variable: hidden");
    fails("mismatch", "int[] a = [1]\nstr[] b = a\n", "cannot assign value of type 'int[]' to 'str[]'");
    fails("argc", "def f(int a):\n    return a\nf()\n", "argument count mismatch");
    fails("infer", "def f(int a):\n    return f(a)\n", "cannot infer return type of 'f'");
}

#[test]
fn imports() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::write(dir.join("helper.yu"), "def twice(int x):\n    return x * 2\n").expect("write helper");
    let path = dir.join("helper.yu").display().to_string().replace('\\', "/");
    prints("importer", &format!("import \"{path}\"\nprintln(twice(21))\n"), "42");
}
