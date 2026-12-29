// Run each case in a fresh V8 process with the same xterm library and input.
const { spawnSync } = require("node:child_process");
const { Terminal } = require("@xterm/xterm");
const { scrollbackFor } = require("../src/consoleFeed.ts");

if (!process.argv[2]) {
  for (const cols of [120, 1000]) {
    for (const preset of ["previous", "current"]) {
      const run = spawnSync(
        process.execPath,
        ["--experimental-strip-types", "--expose-gc", __filename, String(cols), preset],
        { stdio: "inherit" },
      );
      if (run.status !== 0) process.exit(run.status ?? 1);
    }
  }
} else {
  const cols = Number(process.argv[2]);
  const preset = process.argv[3];
  const scrollback = preset === "previous" ? 20000 : scrollbackFor(cols);
  const term = new Terminal({ cols, rows: 40, scrollback, disableStdin: true });
  const data = "2026-12-29 DEBUG request received\r\n".repeat(20500);
  global.gc();
  const before = process.memoryUsage();
  term.write(data, () => {
    global.gc();
    const after = process.memoryUsage();
    const delta = (key) => ((after[key] - before[key]) / 1048576).toFixed(2);
    console.log(
      preset,
      cols,
      "columns,",
      term.buffer.active.length,
      "rows,",
      data.length,
      "input bytes,",
      delta("arrayBuffers"),
      "MiB ArrayBuffers,",
      delta("heapUsed"),
      "MiB JS heap growth",
    );
    term.dispose();
  });
}
