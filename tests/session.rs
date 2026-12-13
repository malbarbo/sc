//! The REPL's side over sc.wasm's session on wasmtime (Guest, the sc.wasm
//! that sc embeds): a cell with an error, a crash, the replay, undo, the
//! limits, Enter, the shown values and `:type`. The shared objects run in
//! the loader (build/cargo/release/scload).
use sc::engine::{CellStatus, Compiler, Guest, Limits, Log, Mode};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::io::{Read, Write};
use std::fs;

fn build() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("build").canonicalize().unwrap()
}

/// The session's arguments: cc1 for -fPIC, then the link (scripts/flags.py).
fn args(cxx: bool) -> Vec<String> {
    let b = build();
    let out = Command::new(b.join("../scripts/flags.py"))
        .args(["--session", if cxx { "c++" } else { "c" }])
        .arg(&b)
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().lines().map(String::from).collect()
}

/// Runs the shared objects in the loader; its output.
fn run(name: &str, sos: &[Vec<u8>]) -> String {
    let b = build();
    let dir = std::env::temp_dir().join(format!("sc-proto-{}-{name}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut cmd = Command::new(b.join("cargo/release/scload"));
    cmd.arg("-L").arg(b.join("sysroot/lib/wasm32-wasip1"));
    for (i, so) in sos.iter().enumerate() {
        let p = dir.join(format!("{}.so", i + 1));
        fs::write(&p, so).unwrap();
        cmd.arg(p);
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"").unwrap();
    let out = child.wait_with_output().unwrap();
    fs::remove_dir_all(&dir).unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

const C: &[&str] = &[
    "#include <stdio.h>",
    "static int cnt;",
    "int next(void) { return ++cnt; }",
    "int y = ;",
    "int main(void) { next(); printf(\"%d\\n\", next()); return 0; }",
];

/// A session in C or C++, without limits.
fn repl(cxx: bool) -> Log<Guest> {
    Log::start(Guest::new(Limits::default()).unwrap(), args(cxx)).unwrap()
}

#[test]
fn cells() {
    let mut r = repl(false);
    let mut sos = vec![];
    fn cell(r: &mut Log<Guest>, sos: &mut Vec<Vec<u8>>, src: &str) -> sc::engine::Answer {
        let a = r.cell(src.as_bytes()).unwrap();
        if a.status == CellStatus::Ok {
            sos.push(a.so.clone());
        }
        a
    }
    for src in &C[..3] {
        assert_eq!(cell(&mut r, &mut sos, src).status, CellStatus::Ok);
    }
    assert_eq!(cell(&mut r, &mut sos, "int y = ;").status, CellStatus::Error);
    // a failed cell leaves nothing behind, not even the guard of a header
    let a = cell(&mut r, &mut sos, "#include <stdio.h>\nint z = ;");
    assert_eq!(a.status, CellStatus::Error);
    assert_eq!(cell(&mut r, &mut sos, "#include <stdio.h>\nint p(void) { return EOF; }").status, CellStatus::Ok);
    sos.pop();
    assert_eq!(r.undo(), Ok(()));
    // a crash traps, and the copy from before the cell puts the session back
    let a = cell(&mut r, &mut sos, "#pragma clang __debug crash");
    assert_eq!(a.status, CellStatus::Error);
    assert!(a.diags.contains("the engine crashed"), "{a:?}");
    assert_eq!(r.len(), 3);
    // undo replays the log without the last accepted cell
    assert_eq!(cell(&mut r, &mut sos, "int bad(void) { return 1; }").status, CellStatus::Ok);
    assert_eq!(r.undo(), Ok(()));
    sos.pop();
    assert_eq!(r.len(), 3);
    // the static of the first instance is the one of the cells after the replays
    assert_eq!(cell(&mut r, &mut sos, C[4]).status, CellStatus::Ok);
    assert_eq!(run("repl", &sos), "2\n");
    drop(r);

    // nothing to undo
    let mut r = repl(false);
    assert!(r.undo().is_err());
}

/// Above a limit (a timeout of 0, Ctrl-C, the memory) the call stops, and
/// the copy puts the session back: the cell is an error. A replay that
/// fails so (an undo) is told in the answer, and the session stays.
#[test]
fn limits() {
    let mut r = repl(true);
    assert_eq!(r.cell(b"int x1 = 1;").unwrap().status, CellStatus::Ok);
    r.limit(Limits { timeout: Some(std::time::Duration::ZERO), memory: None });
    let a = r.cell(b"#include <regex>").unwrap();
    assert_eq!(a.status, CellStatus::Error);
    assert!(a.diags.contains("the compiler took more than 0 s"), "{a:?}");
    assert_eq!(r.len(), 1);
    r.limit(Limits::default());
    assert_eq!(r.cell(b"#include <regex>").unwrap().status, CellStatus::Ok);
    assert_eq!(r.cell(b"int x2 = x1;").unwrap().status, CellStatus::Ok);
    // the replay of <regex> takes more than the watchdog's tick
    r.limit(Limits { timeout: Some(std::time::Duration::ZERO), memory: None });
    let why = r.undo().unwrap_err();
    assert!(why.contains("the cell was not undone"), "{why}");
    assert_eq!(r.len(), 3);
    r.limit(Limits::default());
    assert_eq!(r.cell(b"int x3 = x2;").unwrap().status, CellStatus::Ok);
    assert_eq!(r.len(), 4);

    let mut r = repl(true);
    // enough for the copy: without it, the cell that stops is Lost
    r.limit(Limits { timeout: None, memory: Some(32 << 20) });
    let a = r.cell(b"#include <regex>").unwrap();
    assert_eq!(a.status, CellStatus::Error);
    assert!(a.diags.contains("the compiler took more than 32 MB"), "{a:?}");
}

/// A session above the memory limit asks for a replay. The replayed one, which
/// the copy before its next cell takes above the limit again, does not.
#[test]
fn memory_after_replay() {
    let over = |mode| {
        let mut g = Guest::new(Limits { timeout: None, memory: Some(100 << 20) }).unwrap();
        g.new_session(&args(true)).unwrap();
        for (src, mode) in [("#include <iostream>", mode), ("#include <regex>", mode), ("int x = 1;", Mode::So)] {
            assert_eq!(g.cell(src.as_bytes(), mode).unwrap().status, CellStatus::Ok, "{src}");
        }
        g.over_memory()
    };
    assert!(over(Mode::So));
    assert!(!over(Mode::Replay));
}

/// What the heap grew in a cell that failed serves the next one.
#[test]
fn memory_after_errors() {
    let mut g = Guest::new(Limits { timeout: None, memory: Some(200 << 20) }).unwrap();
    g.new_session(&args(true)).unwrap();
    for _ in 0..8 {
        assert_eq!(g.cell(b"#include <map>\nint x = nope;", Mode::So).unwrap().status, CellStatus::Error);
    }
    assert!(!g.over_memory());
}

/// Without the memory for the copy, a cell that fails loses the session, and
/// one that compiles does not.
#[test]
fn no_memory_for_the_copy() {
    let mut r = repl(true);
    // the heap is now larger than the room that its copy left
    assert_eq!(r.cell(b"#include <map>").unwrap().status, CellStatus::Ok);
    r.limit(Limits { timeout: None, memory: Some(0) });
    let a = r.cell(b"int x = nope;").unwrap();
    assert_eq!(a.status, CellStatus::Lost);
    assert!(a.diags.contains("use of undeclared identifier 'nope'"), "{a:?}");
    r.limit(Limits::default());
    assert_eq!(r.cell(b"std::map<int, int> m;").unwrap().status, CellStatus::Ok);
}

/// An input that stops short leaves nothing without the copy too, here the
/// guard of a header.
#[test]
fn no_memory_for_an_unfinished_input() {
    let mut r = repl(true);
    assert_eq!(r.cell(b"#include <map>").unwrap().status, CellStatus::Ok);
    r.limit(Limits { timeout: None, memory: Some(0) });
    let guard = "#ifndef H\n#define H\nint g();\n#endif\n";
    let a = r.cell_if_whole(format!("{guard}int f()").as_bytes()).unwrap();
    assert_eq!(a.status, CellStatus::Lost);
    r.limit(Limits::default());
    assert_eq!(r.cell(format!("{guard}int f() {{ return g(); }}").as_bytes()).unwrap().status, CellStatus::Ok);
}

/// Enter in the REPL: a cell whose first error is at its end stops short and
/// leaves nothing; the depth comes from the lexer.
#[test]
fn whole() {
    let mut r = repl(false);
    let mut st = |src: &str| r.cell_if_whole(src.as_bytes()).unwrap().status;
    for src in [
        "int main(void)",
        "int x = 5",
        "for (int i = 0; i < 3; i++)",
        "if (1) ; else",
        "struct ponto",
        "int y = 1 +",
        "int main(void) // the body comes next",
    ] {
        assert_eq!(st(src), CellStatus::Incomplete, "{src:?}");
    }
    for (src, want) in [
        ("#include <stdio.h>", CellStatus::Ok),
        ("int x = 5;", CellStatus::Ok),
        ("x", CellStatus::Ok),
        ("x * 2", CellStatus::Ok),
        ("printf(\"%d\\n\", x)", CellStatus::Ok),
        ("y", CellStatus::Error),
        ("int z = );", CellStatus::Error),
        ("int w = 1 + nada", CellStatus::Error),
    ] {
        assert_eq!(st(src), want, "{src:?}");
    }
    // a type the session knows: a declaration, not a product
    assert_eq!(st("typedef int T;"), CellStatus::Ok);
    assert_eq!(st("T *f(T n)"), CellStatus::Incomplete);
    assert_eq!(st("x * f(2)"), CellStatus::Error);
    let a = r.cell_if_whole(b"int main(void)").unwrap();
    assert!(a.diags.is_empty(), "{a:?}");
    assert_eq!(r.len(), 6);

    for (src, d) in [
        ("int f(void) {", 1),
        ("puts(\"{\"); // {", 0),
        ("f((", 2),
        ("/* a comment", 1),
        ("/* a comment */ x", 0),
        ("#define F(x) \\", 1),
        ("char c = '{';", 0),
    ] {
        assert_eq!(r.depth(src.as_bytes()).unwrap(), d, "{src:?}");
    }
}

#[test]
fn show() {
    let mut r = repl(false);
    let mut cell = |src: &str| r.cell(src.as_bytes()).unwrap();
    let has = |so: &[u8], s: &str| so.windows(s.len()).any(|w| w == s.as_bytes());
    assert_eq!(cell("int x = 3; struct p { int a; } q;").status, CellStatus::Ok);
    // an expression without its `;` calls the host with its type and value
    for (src, call, ty) in [("x", "__sc_show_int", "int\0"), ("x / 2.0", "__sc_show_float", "double\0"),
                            ("sizeof x", "__sc_show_int", "size_t\0"), ("-x", "__sc_show_int", "int\0")] {
        let a = cell(src);
        assert_eq!(a.status, CellStatus::Ok, "{src:?}: {a:?}");
        assert!(has(&a.so, call) && has(&a.so, ty), "{src:?}");
        assert!(a.diags.is_empty(), "{src:?}: {}", a.diags);
    }
    // its value is not discarded; with the `;`, it is
    assert!(cell("x > 2").diags.is_empty());
    assert!(cell("x > 2;").diags.contains("-Wunused-comparison"));
    assert!(cell("x + 1;").diags.contains("-Wunused-value"));
    // a value that is not a scalar is not shown
    let a = cell("q");
    assert_eq!(a.status, CellStatus::Ok);
    assert!(!has(&a.so, "__sc_show"));
    // a placeholder is an error, as with the `;`
    let a = cell("__builtin_abs");
    assert_eq!(a.status, CellStatus::Error);
    assert!(a.diags.contains("must be directly called"), "{}", a.diags);

    // C++: the temporaries die after the call
    let mut r = repl(true);
    let mut cell = |src: &str| r.cell(src.as_bytes()).unwrap();
    assert_eq!(cell("struct T { ~T() {} int n() { return 1; } }; T t;").status, CellStatus::Ok);
    let a = cell("T().n()");
    assert_eq!(a.status, CellStatus::Ok, "{a:?}");
    assert!(has(&a.so, "__sc_show_int") && has(&a.so, "_ZN1TD"));
    let a = cell("t.n");
    assert_eq!(a.status, CellStatus::Error);
    assert!(a.diags.contains("must be called"), "{}", a.diags);
}

/// `:type`: the type of an expression, as a shown value writes it; nothing
/// of the expression stays in the session.
#[test]
fn type_of() {
    let mut r = repl(false);
    assert_eq!(r.cell(b"int x = 3; struct p { int a; } q;").unwrap().status, CellStatus::Ok);
    let mut ty = |src: &str| {
        let t = r.type_of(src.as_bytes()).unwrap();
        (t.ty, t.diags)
    };
    for (src, want) in [("x", "int"), ("q", "struct p"), ("&q.a", "int *"), ("sizeof x", "size_t"),
                        ("\"ab\"", "char[3]"), ("x / 2.0", "double"), ("(struct r { int b; }){1}", "struct r")] {
        let (t, d) = ty(src);
        assert_eq!(t.as_deref(), Some(want), "{src:?}: {d}");
        assert!(d.is_empty(), "{src:?}: {d}");
    }
    for src in ["int", "x;", "1; 2", "y", ""] {
        let (t, d) = ty(src);
        assert_eq!(t, None, "{src:?}");
        assert!(d.contains("error:"), "{src:?}: {d}");
    }
    // the struct of the expression is gone, and the log has the one cell
    assert_eq!(r.cell(b"struct r { char c; };").unwrap().status, CellStatus::Ok);
    assert_eq!(r.len(), 2);

    // C++: the names of a class or a template's inside are left out; the
    // copy constructor Sema defines goes with the expression
    let mut r = repl(true);
    let src = "#include <regex>\n#include <vector>\nstd::string s; std::vector<int> v; struct T { std::string a; } t;";
    assert_eq!(r.cell(src.as_bytes()).unwrap().status, CellStatus::Ok);
    for (src, want) in [("s", "std::string"), ("s + \"c\"", "std::string"), ("s.size()", "size_t"),
                        ("v[0]", "int"), ("v.begin()", "std::__wrap_iter<int *>"), ("T(t)", "T")] {
        let t = r.type_of(src.as_bytes()).unwrap();
        assert_eq!(t.ty.as_deref(), Some(want), "{src:?}: {}", t.diags);
    }
    assert_eq!(r.cell(b"T u = t;").unwrap().status, CellStatus::Ok);
}

/// Each way out of sc's REPL saves the history.
#[cfg(target_os = "linux")]
#[test]
fn history() {
    for (name, end) in [("eof", ""), ("quit", ":quit\n"), ("exit", "#include <stdlib.h>\nexit(0);\n")] {
        let dir = std::env::temp_dir().join(format!("sc-history-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_sc"))
            .env("XDG_DATA_HOME", &dir)
            .env("XDG_CONFIG_HOME", &dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(format!("int x = 1;\n{end}").as_bytes()).unwrap();
        assert!(child.wait().unwrap().success(), "{name}");
        let history = fs::read_to_string(dir.join("sc/history")).unwrap_or_default();
        fs::remove_dir_all(&dir).unwrap();
        assert!(history.contains("int x = 1;"), "{name}: {history:?}");
    }
}

/// A file that starts with a BOM, as some editors on Windows save it, and
/// whose error stays on its line and column.
#[test]
fn bom() {
    let file = std::env::temp_dir().join(format!("sc-bom-{}.c", std::process::id()));
    let sc = |args: &[&str], src: &str| {
        fs::write(&file, src).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_sc")).args(args).arg(&file).stdin(Stdio::null()).output().unwrap();
        fs::remove_file(&file).unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let ok = "\u{feff}int main(void) { return 0; }\n";
    assert_eq!(sc(&[], ok), (Some(0), String::new()));
    assert_eq!(sc(&["check"], ok), (Some(0), String::new()));
    let (code, err) = sc(&["check"], "\u{feff}int x = y;\n");
    assert_eq!(code, Some(1));
    assert!(err.contains(".c:1:9: error:"), "{err}");
}

/// A first cell that the loader refuses, in the group of the libraries,
/// leaves a session whose next cells allocate, and write a prompt before
/// they read.
#[test]
fn first_cell_refused() {
    let cells = r#"__attribute__((import_module("x"), import_name("y"))) void y(void); void f(void) { y(); }
#include <stdio.h>
#include <stdlib.h>
int *p = NULL; p = malloc(4); *p = 41;
int n = 0; printf("n? "); scanf("%d", &n); printf("%d\n", *p + n);
"#;
    for safety in ["off", "on"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sc"))
            .args(["-q", &format!("--safety={safety}")])
            .env("XDG_DATA_HOME", "/dev/null")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        stdin.write_all(cells.as_bytes()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut prompt = [0; 3];
            let _ = stdout.read_exact(&mut prompt);
            let _ = tx.send(prompt);
            let mut rest = String::new();
            stdout.read_to_string(&mut rest).unwrap();
            rest
        });
        let prompt = rx.recv_timeout(std::time::Duration::from_secs(30));
        // the scanf that waits gets its number, whether the prompt came or not
        stdin.write_all(b"1\n").unwrap();
        drop(stdin);
        let out = child.wait_with_output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stderr), "error: cell 1: unsupported import x.y\n", "{safety}");
        assert_eq!(prompt.as_ref().map(|p| &p[..]), Ok(&b"n? "[..]), "{safety}");
        assert_eq!(reader.join().unwrap(), "42\n", "{safety}");
    }
}
