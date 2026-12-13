//! A cell from source to run: the compiler ([`crate::engine::Log`]) makes
//! the cell a shared object, and the loader, which lives as long as the
//! REPL, loads it on top of the cells before. Loading runs the cell's
//! statements at the top level, which the session's incremental mode
//! accepts. Where the compiler and the code run is the [`Platform`]'s: the
//! native `sc` has the compiler in a child and wasmtime; sc.wasm, the
//! session in the same module and the host's primitives.
use crate::engine::{Answer, CellStatus, Compiler, Log, LogError};
use crate::loader::runtime::Runtime;
use crate::loader::{self, source_name, Error, Frame, Lib, Loader, Shown, TrapKind, Val, STACK};
use std::fmt;
use std::io;
use std::path::Path;

mod show;

/// Why a [`Repl`] cannot go on.
#[derive(Debug)]
pub enum ReplError {
    Io(io::Error),
    Loader(Error),
    Log(LogError),
    /// A file that cannot be read, or one not in the pack: what to say.
    Fail(String),
}

impl fmt::Display for ReplError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            ReplError::Io(e) => write!(f, "{e}"),
            ReplError::Loader(e) => write!(f, "{e}"),
            ReplError::Log(e) => write!(f, "{e}"),
            ReplError::Fail(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for ReplError {}

impl From<io::Error> for ReplError {
    fn from(e: io::Error) -> ReplError {
        ReplError::Io(e)
    }
}

impl From<Error> for ReplError {
    fn from(e: Error) -> ReplError {
        ReplError::Loader(e)
    }
}

impl From<LogError> for ReplError {
    fn from(e: LogError) -> ReplError {
        ReplError::Log(e)
    }
}

impl From<String> for ReplError {
    fn from(s: String) -> ReplError {
        ReplError::Fail(s)
    }
}

pub type Result<T> = std::result::Result<T, ReplError>;

/// Where the engine sees the pack, as the session's arguments name it
/// (scripts/flags.py, PACK).
pub const ROOT: &str = "/sc";

/// What a [`Repl`] needs of where it runs.
pub trait Platform: Clone + Send + Sync + 'static {
    type Compiler: Compiler;
    type Runtime: Runtime;
    /// A compiler without a session.
    fn compiler(&self) -> io::Result<Self::Compiler>;
    /// The runtime of the code, whose `main` sees `argv`. Only an
    /// `interactive` one is stopped by Ctrl-C.
    fn runtime(&self, argv: &[String], interactive: bool) -> loader::Result<Self::Runtime>;
    /// The file of the pack at `path` from its root (`repl/c-on.args`).
    fn read(&self, path: &str) -> Option<&'static [u8]>;
    /// Whether the diagnostics have colors.
    fn color(&self) -> bool;
}

/// What one level of indentation is worth, in spaces.
pub const INDENT: usize = 4;

/// The language of `file`: `-x`, else its extension.
pub fn lang_of(lang: Option<Lang>, file: Option<&Path>) -> Lang {
    lang.unwrap_or_else(|| match file.and_then(Path::extension).and_then(|e| e.to_str()) {
        Some("cpp" | "cc" | "cxx" | "C") => Lang::Cxx,
        _ => Lang::C,
    })
}

/// The source of `file`, which the diagnostics name after it (`#line`).
pub fn source(file: &Path) -> Result<String> {
    let src = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let src = String::from_utf8(src).map_err(|e| {
        let valid = &e.as_bytes()[..e.utf8_error().valid_up_to()];
        let line = 1 + valid.iter().filter(|&&b| b == b'\n').count();
        format!("{}:{line}: the file is not in UTF-8, save it in UTF-8", file.display())
    })?;
    // clang skips a BOM only at the start of its buffer, where the #line is
    let src = src.strip_prefix('\u{feff}').unwrap_or(&src);
    let name = file.display().to_string().replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("#line 1 \"{name}\"\n{src}"))
}

/// The exit code of a program that an error stopped, as a shell gives it for
/// `abort` (128 + SIGABRT).
const STOPPED: i32 = 134;

/// `sc FILE ARG...`: runs the program, whose `main` sees the file and
/// `args`. The exit code.
pub fn run<P: Platform>(platform: P, lang: Option<Lang>, safety: Safety, file: &Path, args: Vec<String>) -> Result<i32> {
    let src = source(file)?;
    let argv = std::iter::once(file.display().to_string()).chain(args).collect();
    let mut repl = Repl::new(platform, lang_of(lang, Some(file)), safety, argv, false)?;
    match repl.cell(&src)? {
        Outcome::Ok => {}
        Outcome::Refused => return Ok(1),
        Outcome::Error => return Ok(STOPPED),
        Outcome::Exit(code) => return Ok(repl.exit(code)),
    }
    Ok(match repl.main() {
        Outcome::Ok => repl.exit(0),
        Outcome::Refused | Outcome::Error => STOPPED,
        Outcome::Exit(code) => repl.exit(code),
    })
}

/// `sc check FILE`: 0 if the program compiles.
pub fn check<P: Platform>(platform: P, lang: Option<Lang>, safety: Safety, file: &Path) -> Result<i32> {
    let src = source(file)?;
    let mut repl = Repl::new(platform, lang_of(lang, Some(file)), safety, vec!["sc".into()], false)?;
    Ok(if repl.compile(&src)? { 0 } else { 1 })
}

/// The name of the command at the head of the input and what follows it, or
/// none for code, which starts with `:` only as C++'s `::x`.
pub fn split(input: &str) -> Option<(&str, &str)> {
    let trimmed = input.trim();
    if !trimmed.starts_with(':') || trimmed.starts_with("::") {
        return None;
    }
    let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    let (name, arg) = trimmed.split_at(end);
    Some((name, arg.trim_start()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    C,
    Cxx,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::C, Lang::Cxx];

    pub fn name(self) -> &'static str {
        match self {
            Lang::C => "c",
            Lang::Cxx => "c++",
        }
    }

    pub fn parse(s: &str) -> Option<Lang> {
        Lang::ALL.into_iter().find(|l| l.name() == s)
    }
}

/// How much the compiler checks (docs/plan-checks.md §3): `off` is a
/// common compiler's, `on` the default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Safety {
    Off,
    On,
    Strict,
}

impl Safety {
    pub const ALL: [Safety; 3] = [Safety::Off, Safety::On, Safety::Strict];

    pub fn name(self) -> &'static str {
        match self {
            Safety::Off => "off",
            Safety::On => "on",
            Safety::Strict => "strict",
        }
    }

    pub fn parse(s: &str) -> Option<Safety> {
        Safety::ALL.into_iter().find(|l| l.name() == s)
    }
}

/// What Enter does with the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enter {
    Run,
    /// Opens a line indented by this many spaces.
    Open(usize),
}

/// The indentation of a line opened after `before`, whose brackets put it
/// `depth` spaces in. The head of an `if`, `for`, `while`, `else` or `do`
/// without braces puts it one level deeper than that head.
fn after(before: &str, depth: usize) -> usize {
    let last = before.rsplit('\n').next().unwrap_or("");
    if head(last) {
        depth.max(last.len() - last.trim_start().len()) + INDENT
    } else {
        depth
    }
}

/// Returns `true` if `line` ends in the head of an `if`, `for`, `while` or
/// `else` or in a `do`, without the `{` of a block, `false` otherwise.
fn head(line: &str) -> bool {
    let t = line.split("//").next().unwrap_or("").trim().trim_start_matches('}').trim_start();
    if t == "else" || t == "do" {
        return true;
    }
    let t = t.strip_prefix("else").filter(|r| r.starts_with(char::is_whitespace)).map_or(t, str::trim_start);
    let Some(rest) = ["if", "for", "while"].into_iter().find_map(|k| t.strip_prefix(k)) else {
        return false;
    };
    let rest = rest.trim_start();
    if !rest.starts_with('(') {
        return false;
    }
    // the parenthesis after the keyword closes at the end of the line
    let mut d = 0;
    for (i, c) in rest.char_indices() {
        match c {
            '(' => d += 1,
            ')' => {
                d -= 1;
                if d == 0 {
                    return i == rest.len() - 1;
                }
            }
            _ => {}
        }
    }
    false
}

/// The indentation of the code below the caret, in `after`, the input from
/// the caret on: that of the first line after the caret's own that is
/// neither blank nor a comment. A line opened shallower would close a block
/// that this code still needs open.
fn below(after: &str) -> usize {
    let code = |l: &&str| {
        let t = l.trim_start();
        !t.is_empty() && !t.starts_with("//") && !t.starts_with("/*")
    };
    after.lines().skip(1).find(code).map_or(0, |l| l.len() - l.trim_start().len())
}

/// What became of a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    /// The compiler turned it down. The diagnostics are written.
    Refused,
    /// Its code stopped with an error, which is written.
    Error,
    /// The code called `exit`.
    Exit(i32),
}

pub struct Repl<P: Platform> {
    platform: P,
    lang: Lang,
    safety: Safety,
    argv: Vec<String>,
    log: Log<P::Compiler>,
    loader: Loader<P::Runtime>,
    /// Cells loaded, which names each module for the loader.
    loaded: usize,
    /// The input Enter compiled to know it whole, and the answer, which the
    /// cell takes.
    compiled: Option<(String, Answer)>,
}

impl<P: Platform> Repl<P> {
    /// A session in `lang` at `safety`, whose programs see `argv`. One that
    /// is not `interactive` takes one cell, the whole program. Only an
    /// `interactive` one is stopped by Ctrl-C.
    pub fn new(platform: P, lang: Lang, safety: Safety, argv: Vec<String>, interactive: bool) -> Result<Repl<P>> {
        let file = if interactive { "" } else { "-file" };
        let args_file = format!("repl/{}-{}{file}.args", lang.name(), safety.name());
        let mut args: Vec<String> = String::from_utf8_lossy(platform.read(&args_file).ok_or(format!("{args_file}: not in the pack"))?)
            .lines()
            .map(String::from)
            .collect();
        let link = args.iter().position(|a| a == "--").unwrap_or(args.len());
        if platform.color() {
            args.insert(link, "-fcolor-diagnostics".into());
        }
        if !interactive {
            // the file is the whole program: Sema judges what it leaves
            // unused as a one-shot compile does
            args.insert(link, "-sc-one-cell".into());
        }
        let log = Log::start(platform.compiler()?, args)?;

        let p = platform.clone();
        let libs = Box::new(move |lib: &str| {
            let path = format!("sysroot/lib/wasm32-wasip1/{lib}");
            Some(Lib { wasm: p.read(&path)?.into(), cwasm: p.read(&format!("{path}.cwasm")) })
        });
        let mut loader = Loader::new(platform.runtime(&argv, interactive)?, libs, STACK)?;
        loader.keep_stacks();
        loader.show();
        Ok(Repl { platform, lang, safety, argv, log, loader, loaded: 0, compiled: None })
    }

    pub fn safety(&self) -> Safety {
        self.safety
    }

    /// Starts over, empty, at `safety`: the cells before would have to run
    /// again to be compiled at another level.
    pub fn restart(&mut self, safety: Safety) -> Result<()> {
        *self = Repl::new(self.platform.clone(), self.lang, safety, self.argv.clone(), true)?;
        Ok(())
    }

    /// Compiles `src` without running it: whether the compiler accepted it.
    pub fn compile(&mut self, src: &str) -> Result<bool> {
        let a = self.log.cell(src.as_bytes())?;
        eprint!("{}", a.diags);
        Ok(a.status == CellStatus::Ok)
    }

    /// Writes the type of `expr` without running it: whether it is one.
    pub fn type_of(&mut self, expr: &str) -> Result<bool> {
        if !self.drop_compiled() {
            return Ok(false);
        }
        let t = self.log.type_of(expr.as_bytes())?;
        eprint!("{}", t.diags);
        match t.ty {
            Some(ty) => println!("{ty}"),
            None => return Ok(false),
        }
        Ok(true)
    }

    /// What Enter does with `input`, the caret at `cursor`, as the compiler
    /// sees it. With the caret at the end (or in an input of one line), it
    /// runs the input unless the input stops short: a bracket or a comment
    /// left open, the head of an `if` or a loop without braces, or an error
    /// where it ends ([`crate::engine::Mode::Whole`]: a
    /// declaration without its `;`, a function's header without its body).
    /// A blank line runs any input with no bracket open, for the compiler to
    /// say what is wrong with it. With the caret back in an input of several
    /// lines, Enter opens a line there, no shallower than the code below
    /// it.
    pub fn enter(&mut self, input: &str, cursor: usize) -> Enter {
        if split(input).is_some() || input.trim().is_empty() {
            return Enter::Run;
        }
        if self.compiled.as_ref().is_some_and(|(p, _)| p == input) {
            return Enter::Run;
        }
        let mut above = |s: &str| after(s, self.log.depth(s.as_bytes()).unwrap_or(0) as usize * INDENT);
        let at_end = input[cursor..].trim().is_empty();
        if !at_end && input.contains('\n') {
            return Enter::Open(above(&input[..cursor]).max(below(&input[cursor..])));
        }
        let d = above(input);
        if d > 0 {
            return Enter::Open(if at_end { d } else { above(&input[..cursor]) });
        }
        if input.rsplit('\n').next().is_some_and(|l| l.trim().is_empty()) {
            return Enter::Run;
        }
        if !self.drop_compiled() {
            return Enter::Run;
        }
        match self.log.cell_if_whole(input.as_bytes()) {
            Ok(a) if a.status == CellStatus::Incomplete => Enter::Open(0),
            Ok(a) => {
                self.compiled = Some((input.to_string(), a));
                Enter::Run
            }
            // the cell says what went wrong
            Err(_) => Enter::Run,
        }
    }

    /// Compiles `src` (unless Enter did) and runs it.
    pub fn cell(&mut self, src: &str) -> Result<Outcome> {
        let a = match self.compiled.take() {
            Some((p, a)) if p == src => a,
            other => {
                self.compiled = other;
                if !self.drop_compiled() {
                    return Ok(Outcome::Refused);
                }
                self.log.cell(src.as_bytes())?
            }
        };
        eprint!("{}", a.diags);
        if a.status != CellStatus::Ok {
            return Ok(Outcome::Refused);
        }
        self.loaded += 1;
        let name = format!("cell {}", self.loaded);
        let out = self.exec(|l| l.load_bytes(&name, &a.so, true));
        if !self.loader.is_loaded(&name) {
            // nothing of it is in the loader (an import of another type):
            // nor is it in the compiler, so that it can be written again
            if let Err(why) = self.log.undo() {
                eprint!("{why}");
            }
        }
        Ok(out)
    }

    /// Undoes in the compiler the cell that Enter compiled and that never
    /// ran, because the input changed after it. Returns `true` if none is
    /// left, `false` if the undo failed, which is written: the cell stays
    /// for the next call to undo.
    fn drop_compiled(&mut self) -> bool {
        // the log keeps only an accepted cell
        if self.compiled.as_ref().is_some_and(|(_, a)| a.status == CellStatus::Ok) {
            if let Err(why) = self.log.undo() {
                eprint!("{why}");
                return false;
            }
        }
        self.compiled = None;
        true
    }

    /// Undoes the last accepted cell in the compiler: its names can be
    /// defined again. What its code did stays done. Whether it did.
    pub fn undo(&mut self) -> bool {
        if !self.drop_compiled() {
            return false;
        }
        let r = self.log.undo();
        if let Err(why) = &r {
            eprint!("{why}");
        }
        r.is_ok()
    }

    /// Runs `main` and exits.
    pub fn main(&mut self) -> Outcome {
        self.exec(|l| l.run().map(drop))
    }

    /// The status of a program that exits with `code`: at `strict`, the
    /// blocks it lost are told, and make a 0 a 1.
    pub fn exit(&mut self, code: i32) -> i32 {
        if self.safety == Safety::Strict && self.leaks() > 0 && code == 0 { 1 } else { code }
    }

    /// Tells the blocks of the heap that nothing reaches any more (at `on`
    /// and `strict`, whose allocator keeps them): how many groups of them,
    /// by where they were allocated.
    pub fn leaks(&mut self) -> usize {
        const MOST: usize = 10;
        let leaks = match self.loader.leaks() {
            Ok(l) => l,
            Err(e) => {
                eprintln!("{}", runtime_error(&e, &mut self.loader));
                return 0;
            }
        };
        let plural = |n: u32, what: &str| if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") };
        for l in leaks.iter().take(MOST) {
            eprintln!("error: memory leak: {} in {}, never freed", plural(l.bytes, "byte"), plural(l.blocks, "block"));
            let fs = l.allocated.as_ref().map(|fs| frames(fs, &self.loader, false)).unwrap_or_default();
            if l.allocated.is_none() {
                eprintln!("sc keeps where only the first blocks of a program were allocated");
            } else if !fs.is_empty() {
                eprintln!("{} allocated", if l.blocks == 1 { "the block was" } else { "the blocks were" });
                fs.iter().for_each(|f| eprintln!("    {f}"));
            }
        }
        if leaks.len() > MOST {
            let rest = &leaks[MOST..];
            let bytes = rest.iter().map(|l| l.bytes).sum();
            let blocks = rest.iter().map(|l| l.blocks).sum();
            eprintln!("... and {} in {} more, allocated elsewhere", plural(bytes, "byte"), plural(blocks, "block"));
        }
        leaks.len()
    }

    /// The names the cells export.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.log.names()
    }

    /// The value the last cell shows, if it ends in an expression without
    /// its `;`. Read before any other code runs: it may be a string on the
    /// stack.
    fn shown(&mut self) -> Option<String> {
        let s = self.loader.shown()?;
        let null = if self.lang == Lang::C { "NULL" } else { "nullptr" };
        let mut read = |a: u32, n: usize| self.loader.read(a, n);
        Some(match s {
            Shown::Int { ty, kind, value } => show::int(&mut read, ty, kind, value, null),
            Shown::Float { ty, kind, value } => show::float(&mut read, ty, kind, value),
        })
    }

    /// Runs `f` on the loader: what it printed is flushed, and a trap is
    /// told and leaves the loader ready for the next cell.
    fn exec(&mut self, f: impl FnOnce(&mut Loader<P::Runtime>) -> loader::Result<()>) -> Outcome {
        let sp = self.loader.stack_pointer();
        let r = f(&mut self.loader);
        if let Err(Error::Exit(c)) = r {
            return Outcome::Exit(c);
        }
        let shown = self.shown();
        if self.loader.defines("fflush") {
            let _ = self.loader.call("fflush", &[Val::I32(0)]);
        }
        match r {
            Ok(()) => {
                if let Some(v) = shown {
                    println!("{v}");
                }
                Outcome::Ok
            }
            Err(e) => {
                eprintln!("{}", runtime_error(&e, &mut self.loader));
                let _ = self.loader.set_stack_pointer(sp);
                // the frames the trap left below sp keep their shadow (ASan)
                if self.loader.defines("__asan_unpoison_memory_region") {
                    let _ = self.loader.call("__asan_unpoison_memory_region", &[Val::I32(16), Val::I32(sp - 16)]);
                }
                Outcome::Error
            }
        }
    }
}

/// What stopped the code, and where: the frames of the student's code.
fn runtime_error<R: Runtime>(e: &Error, loader: &mut Loader<R>) -> String {
    let msg = message(e, loader);
    let library = !msg.is_empty() && msg != "aborted";
    let mut out: Vec<String> = Some(msg).filter(|m| !m.is_empty()).into_iter().collect();
    if let Error::Trap(t) = e {
        out.extend(frames(&t.frames, loader, library).iter().map(|f| format!("    {f}")));
    }
    // the block of a report of ASan's: where it was freed and allocated
    let (allocated, freed) = loader.blamed();
    let and = if freed.is_some() { "and allocated" } else { "the block was allocated" };
    for (what, bt) in [("the block was freed", freed), (and, allocated)] {
        let fs = bt.map(|fs| frames(&fs, loader, false)).unwrap_or_default();
        if !fs.is_empty() {
            out.push(what.into());
            out.extend(fs.iter().map(|f| format!("    {f}")));
        }
    }
    out.join("\n")
}

/// What stopped the code; empty when libsc_rt has said it (a check of
/// UBSan or of libc++'s hardening, rt/sc_rt.c).
fn message<R: Runtime>(e: &Error, loader: &mut Loader<R>) -> String {
    let t = match e {
        Error::Trap(t) => t,
        Error::Fail(m) => return format!("error: {m}"),
        Error::Exit(c) => return format!("exit({c})"),
    };
    if t.frames.iter().any(|f| f.func.as_deref() == Some("__sc_rt_report")) {
        return String::new();
    }
    if let Some(n) = loader.missing() {
        return format!("error: undefined symbol: {n}");
    }
    if let Some(n) = t.fault.and_then(|a| loader.undefined_at(a)) {
        return format!("error: undefined symbol: {n}");
    }
    // the stack grows down from STACK: below 0 it wraps around
    let below = loader.stack_pointer() as u32 > STACK;
    // -ftrivial-auto-var-init=pattern's pointer, plus an offset: a local
    // the code never set (--safety=on)
    let uninit = t.fault.is_some_and(|a| (0xffff_ffff..0x1_0000_ffff).contains(&a));
    match t.kind {
        TrapKind::Interrupt => "interrupted".into(),
        TrapKind::StackOverflow => "error: stack overflow (infinite recursion?)".into(),
        TrapKind::MemoryOutOfBounds if below => "error: stack overflow (infinite recursion?)".into(),
        TrapKind::MemoryOutOfBounds if uninit => "error: invalid memory access through an uninitialized pointer".into(),
        TrapKind::MemoryOutOfBounds => "error: invalid memory access".into(),
        TrapKind::IntegerDivisionByZero => "error: division by zero".into(),
        TrapKind::IntegerOverflow => "error: integer overflow in a division (INT_MIN / -1)".into(),
        TrapKind::BadSignature => "error: call through a function pointer of the wrong type".into(),
        TrapKind::IndirectCallToNull => "error: call through a null function pointer".into(),
        TrapKind::TableOutOfBounds => "error: call through an invalid function pointer".into(),
        TrapKind::Unreachable => "aborted".into(),
        TrapKind::Other => format!("error: {}", t.message),
    }
}

/// The frames of `fs`, innermost first, as `at f (file:line:column)`: those
/// of the student's code, after the innermost frame if it is not (a
/// function of the libraries, where the code stopped; not when `abort`
/// stopped it, which says it was called). A frame repeated in a row, as in
/// a recursion, comes once, with how many times; a cycle of 2 to 4 frames
/// too. A long list keeps its start and its end.
fn frames<R: Runtime>(fs: &[Frame], loader: &Loader<R>, library: bool) -> Vec<String> {
    // the headers' code, compiled in the cell, is from the pack; the
    // compiler-rt in libc++.so from wasi-sdk's build, without -ffile-prefix-map
    let pack = format!("{ROOT}/");
    let theirs = [pack.as_str(), "/src/src/llvm-project/", "/src/build/"];
    // (function, where in the student's code), inlined functions first
    let entries = fs.iter().flat_map(|f| {
        let name = f.func.as_deref().map(source_name).unwrap_or_default();
        let syms: Vec<_> = loader.symbols(f).into_iter().map(|s| {
            // the libraries' own sources are wasi-sdk's (wasisdk://...)
            let file = s.file.unwrap_or_default();
            let user = !file.is_empty() && !theirs.iter().any(|p| file.starts_with(p)) && !file.contains("://");
            let at = s.line.filter(|_| user).map(|l| format!("{file}:{l}:{}", s.column.unwrap_or(0)));
            (s.name.as_deref().map(source_name).unwrap_or_else(|| name.clone()), at)
        }).collect();
        if syms.is_empty() { vec![(name, None)] } else { syms }
    });
    let mut fs: Vec<(String, u32)> = Vec::new();
    for (k, (n, at)) in entries.enumerate() {
        let line = match at {
            Some(at) if n.starts_with("__stmts__") => format!("at {at}"),
            Some(at) => format!("at {n} ({at})"),
            None if k == 0 && library && !n.is_empty() => format!("in {n}"),
            None => continue,
        };
        match fs.last_mut() {
            Some((l, times)) if *l == line => *times += 1,
            _ => fs.push((line, 1)),
        }
    }
    // a stack overflow stops a function before its first line
    if let [(first, 1), rest @ ..] = &fs[..] {
        let name = first.strip_prefix("in ").unwrap_or_default();
        if rest.iter().any(|(l, _)| l.starts_with(&format!("at {name} ("))) {
            fs.remove(0);
        }
    }
    // from the outside in: where a recursion starts does not depend on
    // where the stack ran out, which changes with the build
    fs.reverse();
    let mut groups = Vec::new();
    let mut i = 0;
    while i < fs.len() {
        // a recursion through more than one function: its cycle once
        let cycle = (2..=4).filter_map(|p| {
            let k = (1..).take_while(|&k| fs.get(i + (k + 1) * p - 1).is_some()
                && fs[i + k * p..i + (k + 1) * p] == fs[i..i + p]).count() + 1;
            (k >= 3).then_some((p, k))
        }).next();
        let (p, k) = cycle.unwrap_or((1, 1));
        let mut g: Vec<String> = fs[i..i + p].iter().rev()
            .map(|(l, times)| if *times > 1 { format!("{l}, {times} times") } else { l.clone() })
            .collect();
        if k > 1 {
            g.push(format!("(the {p} frames above, {k} times)"));
        }
        groups.push(g);
        i += p * k;
        // the innermost frames, the cycle cut short: nothing more to say
        let rest = fs.len() - i;
        if k > 1 && rest < p && fs[i..] == fs[i - p..i - p + rest] {
            i = fs.len();
        }
    }
    let mut out: Vec<String> = groups.into_iter().rev().flatten().collect();
    // what is left of a long recursion: its start and its end
    const HEAD: usize = 10;
    const TAIL: usize = 3;
    if out.len() > HEAD + TAIL + 1 {
        let more = out.len() - HEAD - TAIL;
        out.splice(HEAD..out.len() - TAIL, [format!("... {more} more")]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_below() {
        assert_eq!(below(""), 0);
        assert_eq!(below("x = 1;"), 0);
        assert_eq!(below("\n    x = 1;\n}"), 4);
        assert_eq!(below(" + 1;\n\n        // a comment\n          b);\n"), 10);
        assert_eq!(below("\n    /* a comment */\n}"), 0);
    }

    #[test]
    fn heads() {
        for l in ["if (x > 0)", "    while (f(x) && y)", "for (int i = 0; i < n; i++)", "else", "} else", "else if (x)",
                  "} else if (x) // a comment", "do", "for (auto c : s)"] {
            assert!(head(l), "{l:?}");
        }
        for l in ["if (x > 0) {", "if (x) y++;", "while (x);", "if (a) f(b)", "elsewhere", "} else {", "do {", "iffy(x)",
                  "format(x)", "x = 1", ""] {
            assert!(!head(l), "{l:?}");
        }
        assert_eq!(after("if (x)", 0), 4);
        assert_eq!(after("if (a)\n    if (b)", 0), 8);
        assert_eq!(after("int f(void) {\n    for (;;)", 4), 8);
        assert_eq!(after("int f(void) {\n    x++;", 4), 4);
    }
}
