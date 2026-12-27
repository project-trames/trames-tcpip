// Cargo runner for the workspace's single-threaded WASI Preview 1 tests.
const fs = require('node:fs');
const { WASI } = require('node:wasi');

const [binary, ...args] = process.argv.slice(2);
const wasi = new WASI({
  version: 'preview1',
  args: [binary, ...args],
  env: {},
  preopens: {},
  returnOnExit: true,
});

async function main() {
  const module = await WebAssembly.compile(fs.readFileSync(binary));
  const instance = await WebAssembly.instantiate(module, wasi.getImportObject());
  process.exitCode = wasi.start(instance);
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
