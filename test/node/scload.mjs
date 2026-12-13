// scload on Node: runs wasm shared objects from files with the JS loader
// (loader.mjs), as src/bin/scload.rs does with src/loader.rs, and says what
// stops them as scload does, for test/split.py and test/session.py.
//
// usage: node scload.mjs [-L dir]... [--dir host::guest]... [--stack bytes] first.so [entry.so]... [-- args...]
// process is the global one: an import of node:process reads process.stdin, which
// makes fd 0 non-blocking, and a program that waits for its input fails to read
import { WASI } from 'node:wasi';
import { Exit, Loader, STACK, libdirs } from './loader.mjs';

const USAGE = 'usage: scload [-L dir]... [--dir host::guest]... [--stack bytes] first.so [entry.so]... [-- args...]';
const [dirs, mods, preopens, args] = [[], [], {}, []];
let stack = STACK;
for (let a = process.argv.slice(2), i = 0; i < a.length; i++) {
  if (a[i] === '-L') dirs.push(a[++i]);
  else if (a[i] === '--dir') {
    const [h, g] = a[++i].split('::');
    preopens[g ?? h] = h;
  } else if (a[i] === '--stack') stack = +a[++i];
  else if (a[i] === '--') args.push(...a.slice(i + 1)), (i = a.length);
  else if (a[i].startsWith('-L')) dirs.push(a[i].slice(2));
  else mods.push(a[i]);
}
if (!mods.length) {
  console.error(USAGE);
  process.exit(2);
}

// wasmtime's words for a trap, which test/corpuslib.py's norm_hash keeps
const TRAPS = [
  [/^unreachable/, 'wasm `unreachable` instruction executed'],
  [/^memory access out of bounds/, 'out of bounds memory access'],
  [/^(divide|remainder) by zero/, 'integer divide by zero'],
  [/^(integer overflow|divide result unrepresentable)/, 'integer overflow'],
  [/^float unrepresentable/, 'invalid conversion to integer'],
  [/^table index is out of bounds/, 'undefined element: out of bounds table access'],
  [/^null function or function signature mismatch/, 'indirect call type mismatch'],
  [/^Maximum call stack size exceeded/, 'call stack exhausted'],
];

/// as scload says what stopped the code: wasmtime's words for a trap
function trap(e, cause) {
  if (!cause) {
    const t = TRAPS.find(([re]) => re.test(e.message));
    cause = t ? `wasm trap: ${t[1]}` : e.message;
  }
  console.error(`scload: ${cause}`);
  return 134;
}

const wasi = new WASI({ version: 'preview1', args: [mods[0], ...args], env: process.env, preopens });
let l;
function main() {
  l = new Loader(wasi, libdirs(dirs), stack);
  try {
    mods.forEach((m, i) => l.load(m, i > 0));
    return l.run();
  } catch (e) {
    if (e instanceof WebAssembly.Exception) l.uncaught(e);
    throw e;
  }
}

let code;
try {
  code = main();
} catch (e) {
  const f = l?.failed;
  if (f instanceof Exit) code = f.code;
  else if (f) code = trap(e, f.message);
  else if (e instanceof WebAssembly.RuntimeError || e instanceof RangeError) code = trap(e);
  else {
    console.error(`scload: ${e?.message ?? e}`);
    code = 134;
  }
}
// not process.exit: its wait for the threads of V8 sometimes never ends
process.exitCode = code;
