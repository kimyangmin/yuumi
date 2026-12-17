# Yuumi

`Yuumi`는 파이썬처럼 들여쓰기를 쓰는 정적 타입 언어입니다.
스크립트 전체를 타입 검사한 뒤 Cranelift로 네이티브 코드로 컴파일해서 바로 실행합니다.

## 실행

```bash
cargo run --release -- script.yu
```

`.yu` 확장자 파일만 실행할 수 있습니다. 예제는 [examples/dp.yu](examples/dp.yu), 속도 측정은 [PERFORMANCE.md](PERFORMANCE.md)를 보세요.

## 문법

```yu
int a = 10
float b = 1.5f
double c = 2.0
bool ok = True
str name = "yuumi"
int[] dp = [0] * 100
int[][] grid = [[0] * 4] * 3      // 각 행은 서로 독립

def add(int x, int y):            // 반환 타입은 생략하면 추론
    return x + y

int def fact(int n):              // 직접 적을 수도 있음
    if n < 2:
        return 1
    return n * fact(n - 1)

class Counter:
    public int value = 0
    private int secret = 1

    def init(self, int start):
        self.value = start

    def inc(self):
        self.value = self.value + 1
        return self.value

if a > 0 and not ok:
    println("x")
elif a == 0:
    println("zero")
else:
    println("other")

while a < 20:
    a = a + 1

for i in range(3):                // range(시작, 끝, 간격)도 가능
    println(i)

int p = 1
int q = 2
p, q = q, p                       // 양쪽에 같은 변수들만
dp[0] = add(p, q)
grid[1][2] = 5
println(Counter(10).inc(), dp[0], len(dp), max(dp), min(3, 4))
```

- 타입: `int`(64비트), `float`, `double`, `bool`, `str`, 클래스, 배열(`T[]`, `T[][]`)
- 연산: `+ - * / %`, `== != < <= > >=`, `and or not`, `-x`. int끼리의 `/`는 정수 나눗셈
- 문자열: `+`, `* n`, `s[i]`, `len(s)`
- 배열: `a[i]`, `a.append(v)`, `[x] * n`, `len`, `min`, `max`
- 내장 함수: `print`, `println`, `input`, `type`, `str`, `int`, `float`, `double`
- 클래스: 단일 상속 `class B(A):`, 접근 제한 `public` `default` `private` `protect`
- 가져오기: `import 모듈` 또는 `import "경로.yu"` (최상위에서만)
- 주석: `//`, `/* */`

## 동작 규칙

- 타입 에러(선언 안 한 변수, 타입 불일치, 접근 제한 위반 등)는 **실행 전에** `compile error`로 알려 줍니다.
- `def`와 `class`는 최상위에만 쓸 수 있습니다.
- 함수에서는 자기 지역 변수와 최상위(전역) 변수만 보입니다.
- `return` 값이 있는 함수가 `return` 없이 끝나면 실행 에러입니다.
- 배열은 대입하거나 함수에 넘기면 같은 배열을 공유합니다.
- 실행 에러: 인덱스 범위 초과(음수 포함), 0으로 나누기, 스택 넘침, 문자열 변환 실패
- int 오버플로는 C처럼 **검사 없이 넘칩니다.**
- **메모리를 해제하지 않습니다.** 반복문 안에서 배열이나 문자열을 계속 만들면 사용량이 계속 늘어납니다.
- 재귀만 하고 반환값의 타입을 알 수 없으면 `int def f(...)`처럼 타입을 적어야 합니다.

## 구조

| 파일 | 역할 |
|---|---|
| `src/lexer.rs`, `src/parser.rs` | 토큰화와 구문 분석 |
| `src/sema.rs` | 타입 검사, 타입이 정해진 IR 생성 |
| `src/codegen.rs` | Cranelift 네이티브 코드 생성 |
| `src/runtime.rs` | 생성된 코드가 호출하는 함수 (출력, 문자열, 배열) |
