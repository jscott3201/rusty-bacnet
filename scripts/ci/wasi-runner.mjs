// Runs a wasm32-wasip1 program under Node's built-in WASI, as Cargo's target
// runner: `node wasi-runner.mjs <program.wasm> <args>...` (test-wasm.sh).
// Its exit code is the program's; a trap, which is how a panic ends there, exits 1.
import { readFile } from 'node:fs/promises';
import { argv, cwd, env, exit } from 'node:process';
import { fileURLToPath } from 'node:url';
import { WASI } from 'node:wasi';

const [, , program, ...args] = argv;
if (!program) {
  console.error('usage: node wasi-runner.mjs <program.wasm> [<args>...]');
  exit(2);
}
// The program sees the repository, where it is on the host, for tests that read
// fixtures or sources by their absolute path, and the working directory, which
// is the crate's, for relative ones. It sees nothing else of the file system.
const repository = fileURLToPath(new URL('../..', import.meta.url)).replace(/\/$/, '');
const wasi = new WASI({
  version: 'preview1',
  args: [program, ...args],
  env,
  preopens: { '.': cwd(), [repository]: repository },
  returnOnExit: true,
});
const { instance } = await WebAssembly.instantiate(await readFile(program), wasi.getImportObject());
try {
  exit(wasi.start(instance));
} catch (error) {
  console.error(error);
  exit(1);
}
