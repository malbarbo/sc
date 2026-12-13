//! The log that recreates a lost session (docs/plan-repl.md §3.6), over any
//! [`Compiler`]: sc.wasm's session on wasmtime (`Guest`), or the session in
//! the same module (inside sc.wasm).
use super::{CellStatus, Mode};
use std::fmt;
use std::io;

/// The answer to a request, owned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: CellStatus,
    /// The diagnostics, as clang and wasm-ld print them.
    pub diags: String,
    /// The cell as a wasm shared object.
    pub so: Vec<u8>,
    /// The names the cell exports; [`Mode::Type`]: the type, which
    /// [`Log::type_of`] takes out.
    pub names: Vec<String>,
}

impl Answer {
    /// An answer with diagnostics alone.
    pub fn bare(status: CellStatus, diags: String) -> Answer {
        Answer { status, diags, so: vec![], names: vec![] }
    }
}

/// The type of an expression ([`Log::type_of`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeOf {
    /// None if the source is not an expression.
    pub ty: Option<String>,
    /// The diagnostics, as clang prints them.
    pub diags: String,
}

/// What a cell answers when the engine crashed on it and the copy put the
/// session back.
pub const CRASHED: &str = "sc: the engine crashed on this cell; the session is as it was before it\n";

/// What a cell answers when the compiler ran out of stack on it, as in a
/// recursion of templates or constexpr deeper than the stack allows.
pub const OVERFLOWED: &str = "sc: the compiler ran out of stack on this cell (a recursion too deep?)\n";

/// A compiler with one session at a time, which a [`Log`] drives. A
/// failed cell leaves nothing in it: the session is as before the cell.
pub trait Compiler: Sized {
    /// Another compiler as this one, without a session.
    fn another(&self) -> Result<Self, CompilerError>;
    /// A session of `args`, in place of the one before: see
    /// [`super::sys::sc_session_new`]. [`CompilerError::Start`] if it does
    /// not start.
    fn new_session(&mut self, args: &[String]) -> Result<(), CompilerError>;
    fn cell(&mut self, src: &[u8], mode: Mode) -> Result<Answer, CompilerError>;
    /// See [`super::sys::sc_session_depth`].
    fn depth(&mut self, src: &[u8]) -> Result<u32, CompilerError>;
    /// Whether it takes more memory than it may: the [`Log`] replays the
    /// log in another.
    fn over_memory(&self) -> bool {
        false
    }
}

/// Why a [`Compiler`] did not answer.
#[derive(Debug)]
pub enum CompilerError {
    /// The compiler ended, and the session with it: why.
    Lost(String),
    /// The session did not start: the diagnostics.
    Start(String),
    /// The cell is over the engine's 4 GiB.
    TooLong,
    /// The compiler did not start, or it refused the request.
    Io(io::Error),
}

impl fmt::Display for CompilerError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            CompilerError::Lost(why) => write!(f, "the engine ended ({why})"),
            CompilerError::Start(d) => write!(f, "the session did not start: {d}"),
            CompilerError::TooLong => write!(f, "the cell is too long"),
            CompilerError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for CompilerError {}

impl From<io::Error> for CompilerError {
    fn from(e: io::Error) -> CompilerError {
        CompilerError::Io(e)
    }
}

/// Why a [`Log`] cannot go on.
#[derive(Debug)]
pub enum LogError {
    Compiler(CompilerError),
    /// The replay of the cell at this index of the log did not give what it
    /// gave the first time: the student must restart the session.
    Diverged(usize),
}

impl fmt::Display for LogError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            LogError::Compiler(e) => write!(f, "{e}"),
            LogError::Diverged(i) => write!(f, "the replay of cell {} diverged", i + 1),
        }
    }
}

impl std::error::Error for LogError {}

impl From<CompilerError> for LogError {
    fn from(e: CompilerError) -> LogError {
        LogError::Compiler(e)
    }
}

/// An accepted cell of the log: its source and the names it exported.
struct Entry {
    src: Vec<u8>,
    names: Vec<String>,
}

/// A session, with the log of its accepted cells. A failed cell leaves
/// nothing in the compiler, so the log does not keep it. When the session
/// is lost (the compiler ended, an undo), another compiler replays the log
/// without the backend, and each cell must export the same names (§3.6).
pub struct Log<C: Compiler> {
    args: Vec<String>,
    pub(super) compiler: C,
    cells: Vec<Entry>,
    /// The compiler has no session: it ended, and the replay failed. The
    /// next request replays first.
    lost: bool,
}

impl<C: Compiler> Log<C> {
    /// A session of `args` in `compiler`.
    pub fn start(compiler: C, args: Vec<String>) -> Result<Log<C>, LogError> {
        let compiler = open(compiler, &args)?;
        Ok(Log { args, compiler, cells: vec![], lost: false })
    }

    /// Another compiler replays the log. It replaces the one before only
    /// once the whole log is replayed: on an error, the compiler and the
    /// log are as they were. The REPL calls it when the compiler takes too
    /// much memory (docs/plan-repl.md §4).
    pub fn restart(&mut self) -> Result<(), LogError> {
        let mut compiler = open(self.compiler.another()?, &self.args)?;
        for (i, e) in self.cells.iter().enumerate() {
            let a = compiler.cell(&e.src, Mode::Replay)?;
            if a.status != CellStatus::Ok || a.names != e.names {
                return Err(LogError::Diverged(i));
            }
        }
        self.compiler = compiler;
        self.lost = false;
        Ok(())
    }

    /// The accepted cells.
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// No cell accepted yet.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// The names the accepted cells export.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.cells.iter().flat_map(|e| &e.names).map(String::as_str)
    }

    /// Compiles a cell. [`CellStatus::Lost`]: the cell ended the session (its
    /// diagnostics, or how the compiler ended), which is back as before it,
    /// or will be at the next request if the replay failed. If that replay
    /// fails too, the cell does not compile, and the answer is the same.
    pub fn cell(&mut self, src: &[u8]) -> Result<Answer, LogError> {
        self.compile(src, Mode::So)
    }

    /// [`Log::cell`], or [`CellStatus::Incomplete`] if the cell stops short
    /// ([`Mode::Whole`]): nothing of it is kept.
    pub fn cell_if_whole(&mut self, src: &[u8]) -> Result<Answer, LogError> {
        self.compile(src, Mode::Whole)
    }

    /// The type of `src`, an expression without its `;`. Nothing of it is
    /// kept.
    pub fn type_of(&mut self, src: &[u8]) -> Result<TypeOf, LogError> {
        let a = self.compile(src, Mode::Type)?;
        let ty = if a.status == CellStatus::Ok { a.names.into_iter().next() } else { None };
        Ok(TypeOf { ty, diags: a.diags })
    }

    /// See [`super::sys::sc_session_depth`].
    pub fn depth(&mut self, src: &[u8]) -> Result<u32, LogError> {
        match self.compiler.depth(src) {
            Err(CompilerError::Lost(_)) => {
                self.lost = true;
                self.restart()?;
                Ok(self.compiler.depth(src)?)
            }
            r => Ok(r?),
        }
    }

    fn compile(&mut self, src: &[u8], mode: Mode) -> Result<Answer, LogError> {
        if self.lost {
            if let Err(e) = self.restart() {
                return Ok(Answer::bare(CellStatus::Lost, not_restored(&e)));
            }
        }
        let (mut a, ended) = self.ask(src, mode)?;
        // the compiler had no memory for the copy: the replay left one that
        // takes less, where the cell may have its own answer
        if a.status == CellStatus::Lost && !ended && !self.lost {
            a = self.ask(src, mode)?.0;
        }
        // the cell is in the log: on an error, the compiler stays, and its
        // next reply above the limit loses it
        if self.compiler.over_memory() {
            let _ = self.restart();
        }
        Ok(a)
    }

    /// The compiler's answer to a cell, with the log and the session as it
    /// leaves them, and `true` if the compiler ended, `false` otherwise.
    fn ask(&mut self, src: &[u8], mode: Mode) -> Result<(Answer, bool), LogError> {
        let (mut a, ended) = match self.compiler.cell(src, mode) {
            Ok(a) => (a, false),
            Err(e @ CompilerError::Lost(_)) => (Answer::bare(CellStatus::Lost, format!("sc: {e}\n")), true),
            Err(e) => return Err(e.into()),
        };
        match a.status {
            CellStatus::Ok if mode != Mode::Type => self.cells.push(Entry { src: src.to_vec(), names: a.names.clone() }),
            CellStatus::Ok | CellStatus::Error | CellStatus::Incomplete => {}
            // a replay that fails (interrupted too, or above the limits)
            // leaves the compiler that ended: the next request replays again
            CellStatus::Lost => {
                self.lost = true;
                if let Err(e) = self.restart() {
                    a.diags += &not_restored(&e);
                }
            }
        }
        Ok((a, ended))
    }

    /// Undoes the last accepted cell. An `Err` says why not, for the
    /// student: there is none, or the replay failed, and the session stays
    /// as it was.
    pub fn undo(&mut self) -> Result<(), String> {
        let Some(last) = self.cells.pop() else {
            return Err("sc: no cell to undo\n".into());
        };
        // the generated code cannot be undone in the session (§3.3)
        if let Err(e) = self.restart() {
            self.cells.push(last);
            return Err(format!("sc: the cell was not undone: {e}\n"));
        }
        Ok(())
    }
}

/// `compiler` with a session of `args`.
fn open<C: Compiler>(mut compiler: C, args: &[String]) -> Result<C, LogError> {
    compiler.new_session(args)?;
    Ok(compiler)
}

/// What the student reads when the replay of a lost session fails.
fn not_restored(e: &LogError) -> String {
    format!("sc: the session was not restored ({e}): the next cell tries again\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    /// Accepts any cell. Ends at each of the next `ends` cells, and has no
    /// session after it. Says that each of the next `full` cells loses it.
    #[derive(Default)]
    struct Fake {
        ends: Rc<Cell<u32>>,
        full: Rc<Cell<u32>>,
        cells: Option<Vec<Vec<u8>>>,
    }

    impl Compiler for Fake {
        fn another(&self) -> Result<Fake, CompilerError> {
            Ok(Fake { ends: self.ends.clone(), full: self.full.clone(), cells: None })
        }

        fn new_session(&mut self, _args: &[String]) -> Result<(), CompilerError> {
            self.cells = Some(vec![]);
            Ok(())
        }

        fn cell(&mut self, src: &[u8], mode: Mode) -> Result<Answer, CompilerError> {
            let Some(cells) = &mut self.cells else {
                return Err(CompilerError::Lost("no session".into()));
            };
            if self.ends.get() > 0 {
                self.ends.set(self.ends.get() - 1);
                self.cells = None;
                return Err(CompilerError::Lost("a crash".into()));
            }
            if mode != Mode::Replay && self.full.get() > 0 {
                self.full.set(self.full.get() - 1);
                return Ok(Answer::bare(CellStatus::Lost, String::new()));
            }
            cells.push(src.to_vec());
            Ok(Answer::bare(CellStatus::Ok, String::new()))
        }

        fn depth(&mut self, _src: &[u8]) -> Result<u32, CompilerError> {
            Ok(0)
        }
    }

    #[test]
    fn replay_again_after_a_failed_replay() {
        let ends = Rc::new(Cell::new(0));
        let mut log = Log::start(Fake { ends: ends.clone(), ..Fake::default() }, vec![]).unwrap();
        assert_eq!(log.cell(b"a").unwrap().status, CellStatus::Ok);

        // the cell and its replay, then the replay of the next cell
        ends.set(3);
        for src in [b"b", b"c"] {
            let a = log.cell(src).unwrap();
            assert_eq!(a.status, CellStatus::Lost);
            assert!(a.diags.contains("the next cell tries again"), "{}", a.diags);
        }
        assert_eq!(ends.get(), 0);

        assert_eq!(log.cell(b"d").unwrap().status, CellStatus::Ok);
        assert_eq!(log.compiler.cells, Some(vec![b"a".to_vec(), b"d".to_vec()]));
        assert_eq!(log.len(), 2);
    }
    #[test]
    fn ask_once_more_after_a_lost_answer() {
        let full = Rc::new(Cell::new(1));
        let mut log = Log::start(Fake { full: full.clone(), ..Fake::default() }, vec![]).unwrap();
        assert_eq!(log.cell(b"a").unwrap().status, CellStatus::Ok);
        full.set(2);
        assert_eq!(log.cell(b"b").unwrap().status, CellStatus::Lost);
        assert_eq!(log.compiler.cells, Some(vec![b"a".to_vec()]));
    }
}
