//! The platform of the native `sc`: the compiler is sc.wasm's session in
//! this process, the code on wasmtime, the pack embedded.
use crate::{pack, repl_reader};
use sc::engine::{Guest, Limits};
use sc::loader::native::Wasmtime;
use std::io::{self, IsTerminal};
use std::time::Duration;
use wasmtime_wasi::{FsPerms, WasiCtxBuilder};

/// How long a cell may take to compile, and how much memory the compiler
/// may keep: above it, a new one replays the cells (docs/plan-repl.md §4).
const TIMEOUT: Duration = Duration::from_secs(60);
const MEMORY: u64 = 1 << 30;

#[derive(Clone)]
pub struct Native;

/// The REPL of `sc`.
pub type Repl = sc::repl::Repl<Native>;
/// The shell of `sc`'s REPL.
pub type Shell = sc::shell::Shell<Native>;

impl sc::repl::Platform for Native {
    type Compiler = Guest;
    type Runtime = Wasmtime;

    fn compiler(&self) -> io::Result<Guest> {
        Guest::new(Limits { timeout: Some(TIMEOUT), memory: Some(MEMORY) })
    }

    fn runtime(&self, argv: &[String], interactive: bool) -> sc::loader::Result<Wasmtime> {
        let mut wasi = WasiCtxBuilder::new();
        wasi.inherit_stdio().inherit_env().args(argv);
        // a relative path in the program names a file in the directory where sc runs
        wasi.preopened_dir(".", ".", FsPerms::ReadWrite).map_err(|e| sc::loader::Error::Fail(e.to_string()))?;
        let rt = Wasmtime::new(wasi.build_p1()).map_err(|e| sc::loader::Error::Fail(e.to_string()))?;
        if interactive {
            rt.on_ctrl_c(sc::engine::interrupt);
        }
        Ok(rt)
    }

    fn read(&self, path: &str) -> Option<&'static [u8]> {
        pack::read(path)
    }

    fn color(&self) -> bool {
        repl_reader::color(io::stderr().is_terminal())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc::repl::{Enter, Lang, Outcome, Safety};

    fn repl() -> Repl {
        Repl::new(Native, Lang::C, Safety::On, vec!["sc".into()], true).unwrap()
    }

    fn enter(r: &mut Repl, src: &str) {
        assert_eq!(r.enter(src, src.len()), Enter::Run, "{src:?}");
    }

    /// The input changes after Enter compiled it: the cell that never ran is
    /// in the way of no later request.
    #[test]
    fn input_changed_after_enter() {
        let mut r = repl();
        enter(&mut r, "int x = 1;");
        assert_eq!(r.cell("int x = 2;").unwrap(), Outcome::Ok);
        assert_eq!(r.cell("if (x != 2) __builtin_trap();").unwrap(), Outcome::Ok);

        // Enter asks again about the new text
        enter(&mut r, "int y = 1;");
        enter(&mut r, "double y = 2;");
        assert_eq!(r.cell("double y = 2;").unwrap(), Outcome::Ok);

        // a cell with an error is not in the log: nothing to undo
        enter(&mut r, "int z = w;");
        assert_eq!(r.cell("int z = 3;").unwrap(), Outcome::Ok);
        assert_eq!(r.names().filter(|n| ["x", "y", "z"].contains(n)).count(), 3);
    }

    #[test]
    fn command_after_enter() {
        let mut r = repl();
        assert_eq!(r.cell("int x = 1;").unwrap(), Outcome::Ok);
        enter(&mut r, "int y = 1;");
        assert!(!r.type_of("y").unwrap());
        // the cell undone is x's, the last one that ran
        enter(&mut r, "int y = 1;");
        assert!(r.undo());
        assert_eq!(r.names().filter(|n| ["x", "y"].contains(n)).count(), 0);
    }
}
