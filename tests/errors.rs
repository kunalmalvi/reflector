//! The line that says what failed, and which failures are the same, from the output of real runners.

mod common;

use common::Env;
use reflector::text::{fingerprint_error, first_error_line};
use serde_json::json;

fn pytest_failure(test: &str, line: u32, assertion: &str) -> String {
    format!(
        "Exit code 1
============================= test session starts ==============================
platform linux -- Python 3.11.15, pytest-9.2.0, pluggy-1.7.0
rootdir: /tmp/samples/py
collected 3 items

tests/test_app.py F..                                                    [100%]

=================================== FAILURES ===================================
___________________________________ {test} ___________________________________

    def {test}():
>       {assertion}
E       assert 3 == 4
E        +  where 3 = add(1, 2)

tests/test_app.py:{line}: AssertionError
=========================== short test summary info ============================
FAILED tests/test_app.py::{test} - assert 3 == 4
========================= 1 failed, 2 passed in 0.04s ========================="
    )
}

const PYTEST_COLLECTION: &str = "Exit code 2

==================================== ERRORS ====================================
___________________ ERROR collecting backend/tests/test_a.py ___________________
ImportError while importing test module '/repo/backend/tests/test_a.py'.
Hint: make sure your test modules/packages have valid Python names.
Traceback:
/usr/lib/python3.11/importlib/__init__.py:126: in import_module
    return _bootstrap._gcd_import(name[level:], package, level)
           ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
backend/tests/test_a.py:1: in <module>
    from app import x
E   ModuleNotFoundError: No module named 'app'
=========================== short test summary info ============================
ERROR backend/tests/test_a.py
!!!!!!!!!!!!!!!!!!!! Interrupted: 1 error during collection !!!!!!!!!!!!!!!!!!!!
1 error in 0.14s";

fn jest_failure(name: &str, at: u32) -> String {
    format!(
        "Exit code 1
 FAIL  src/sum.test.js
  ● {name}

    expect(received).toBe(expected) // Object.is equality

    Expected: 4
    Received: 3

    > {at} |   expect(sum(1, 2)).toBe(4);
        |                     ^

      at Object.<anonymous> (src/sum.test.js:{at}:21)

Test Suites: 1 failed, 1 total
Tests:       1 failed, 2 passed, 3 total
Snapshots:   0 total
Time:        0.512 s
Ran all test suites."
    )
}

fn vitest_failure(name: &str) -> String {
    format!(
        "Exit code 1
 ❯ src/sum.test.ts (3 tests | 1 failed)
   × {name}
⎯⎯⎯⎯⎯⎯⎯ Failed Tests 1 ⎯⎯⎯⎯⎯⎯⎯

 FAIL  src/sum.test.ts > math > {name}
AssertionError: expected 3 to be 4 // Object.is equality

 Test Files  1 failed (1)
      Tests  1 failed | 2 passed (3)"
    )
}

fn cargo_failure(name: &str, line: u32) -> String {
    format!(
        "Exit code 101
running 2 tests
test tests::{name} ... FAILED
test tests::other ... ok

failures:

---- tests::{name} stdout ----

thread 'tests::{name}' (96) panicked at src/lib.rs:{line}:17:
assertion `left == right` failed
  left: -1
 right: 3
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

failures:
    tests::{name}

test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

error: test failed, to rerun pass `--lib`"
    )
}

fn go_failure(name: &str, line: u32) -> String {
    format!(
        "Exit code 1
--- FAIL: {name} (0.00s)
    add_test.go:{line}: Add(1, 2) = -1; want 3
FAIL
FAIL\texample.com/m\t0.004s
FAIL"
    )
}

#[test]
fn banners_are_passed_over_for_the_line_that_says_what_failed() {
    let pytest = pytest_failure("test_add", 4, "assert add(1, 2) == 4");
    for (output, expected) in [
        (pytest.as_str(), "FAILED tests/test_app.py::test_add - assert 3 == 4"),
        (PYTEST_COLLECTION, "E   ModuleNotFoundError: No module named 'app'"),
        (&jest_failure("adds numbers", 4), "● adds numbers"),
        (&vitest_failure("adds numbers"), "FAIL  src/sum.test.ts > math > adds numbers"),
        (&cargo_failure("adds", 6), "test tests::adds ... FAILED"),
        (&go_failure("TestAdd", 7), "--- FAIL: TestAdd (0.00s)"),
        (
            "Exit code 2\na.ts(1,7): error TS2322: Type 'string' is not assignable to type 'number'.\na.ts(2,30): error TS2304: Cannot find name 'y'.",
            "a.ts(1,7): error TS2322: Type 'string' is not assignable to type 'number'.",
        ),
        (
            "Traceback (most recent call last):\n  File \"a.py\", line 1, in <module>\n    import foo\nModuleNotFoundError: No module named 'foo'",
            "ModuleNotFoundError: No module named 'foo'",
        ),
        (
            "Exit code 1\n FAIL  src/a.test.js\n  ● Test suite failed to run\n\n    Cannot find module './b' from 'src/a.test.js'\n\nTest Suites: 1 failed, 1 total",
            "Cannot find module './b' from 'src/a.test.js'",
        ),
        (
            "# example.com/m [example.com/m.test]\n./add_test.go:13:2: declared and not used: x\nFAIL\texample.com/m [build failed]\nFAIL",
            "./add_test.go:13:2: declared and not used: x",
        ),
        ("===== build =====\n-----\nmake: *** [all] Error 1", "make: *** [all] Error 1"),
    ] {
        assert_eq!(first_error_line(output), expected, "{output}");
    }
}

#[test]
fn each_failing_test_has_its_own_fingerprint() {
    let pytest = |test: &str| pytest_failure(test, 4, "assert add(1, 2) == 4");
    for outputs in [
        [pytest("test_add"), pytest("test_sub"), pytest("test_mul")],
        // Names that differ only in digits, or share most of their words.
        [pytest("test_case_1"), pytest("test_case_2"), pytest("test_case_3")],
        [
            jest_failure("adds two numbers", 4),
            jest_failure("subtracts two numbers", 4),
            jest_failure("adds 2 numbers", 4),
        ],
        [
            vitest_failure("adds"),
            vitest_failure("subtracts"),
            vitest_failure("divides"),
        ],
        [
            cargo_failure("adds", 6),
            cargo_failure("parses", 8),
            cargo_failure("prints", 9),
        ],
        [
            go_failure("TestAdd", 7),
            go_failure("TestSub", 7),
            go_failure("TestAdd/negative", 7),
        ],
    ] {
        let mut prints: Vec<String> = outputs.iter().map(|o| fingerprint_error(o)).collect();
        prints.sort();
        prints.dedup();
        assert_eq!(prints.len(), 3, "{outputs:?}");
    }
    // Line numbers and messages that move between runs do not make another test of it.
    for (a, b) in [
        (
            pytest_failure("test_add", 4, "assert add(1, 2) == 4"),
            pytest_failure("test_add", 40, "assert add(2, 3) == 9"),
        ),
        (jest_failure("adds", 4), jest_failure("adds", 14)),
        (cargo_failure("adds", 6), cargo_failure("adds", 60)),
        (go_failure("TestAdd", 7), go_failure("TestAdd", 70)),
    ] {
        assert_eq!(fingerprint_error(&a), fingerprint_error(&b));
    }
}

/// Runs each output as a failed test command and returns how many patterns resulted.
fn patterns(command: &str, outputs: &[String]) -> usize {
    let env = Env::new();
    let s = env.session("s1");
    s.prompt("run the tests");
    for output in outputs {
        s.fail_call("Bash", json!({ "command": command }), output);
    }
    s.state().patterns.len()
}

#[test]
fn three_failing_tests_are_three_patterns_and_one_test_failing_thrice_is_one() {
    let pytest = |test: &str| pytest_failure(test, 4, "assert add(1, 2) == 4");
    for (command, different, same) in [
        (
            "pytest -q",
            [pytest("test_add"), pytest("test_sub"), pytest("test_mul")],
            pytest("test_add"),
        ),
        (
            "npx jest",
            [
                jest_failure("adds two numbers", 4),
                jest_failure("subtracts two numbers", 9),
                jest_failure("divides two numbers", 14),
            ],
            jest_failure("adds two numbers", 4),
        ),
        (
            "cargo test",
            [
                cargo_failure("adds", 6),
                cargo_failure("parses", 8),
                cargo_failure("prints", 9),
            ],
            cargo_failure("adds", 6),
        ),
        (
            "go test ./...",
            [
                go_failure("TestAdd", 7),
                go_failure("TestSub", 17),
                go_failure("TestMul", 27),
            ],
            go_failure("TestAdd", 7),
        ),
    ] {
        assert_eq!(patterns(command, &different), 3, "{command}");
        let thrice = [same.clone(), same.clone(), same];
        assert_eq!(patterns(command, &thrice), 1, "{command}");
    }
    let tsc = "Exit code 2\nsrc/a.ts(1,7): error TS2322: Type 'string' is not assignable to type 'number'.".to_owned();
    assert_eq!(patterns("npx tsc --noEmit", &[tsc.clone(), tsc.clone(), tsc]), 1);
    let collection = PYTEST_COLLECTION.to_owned();
    assert_eq!(
        patterns("pytest -q", &[collection.clone(), collection.clone(), collection]),
        1
    );
}
