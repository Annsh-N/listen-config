import { cpSync, mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";

const libc = process.platform === "linux" && !process.report.getReport().header.glibcVersionRuntime ? "musl" : "gnu";
const platform = process.platform === "darwin" ? `darwin-${process.arch}`
  : process.platform === "win32" ? `win32-${process.arch}-msvc`
  : `linux-${process.arch}-${libc}`;
const root = resolve(import.meta.dirname, "..");
const native = join(root, "native", `index.${platform}.node`);
const platformDirectory = join(root, "npm", platform);
const platformBinary = join(platformDirectory, `index.${platform}.node`);
const temporary = mkdtempSync(join(tmpdir(), "listen-config-package-"));
const application = join(temporary, "application");
mkdirSync(application);
cpSync(native, platformBinary);

const npmCli = process.env.npm_execpath;
if (!npmCli) throw new Error("package smoke test must run through npm");

function run(args, cwd = root) {
  const result = spawnSync(process.execPath, [npmCli, ...args], { cwd, encoding: "utf8" });
  if (result.status !== 0) {
    throw new Error(`npm ${args.join(" ")} failed\n${result.stdout ?? ""}\n${result.stderr ?? result.error ?? ""}`);
  }
  return result.stdout;
}

function pack(path) {
  const output = JSON.parse(run(["pack", path, "--json", "--pack-destination", temporary]));
  return join(temporary, output[0].filename);
}

try {
  const platformPackage = pack(`./npm/${platform}`);
  const rootPackage = pack(".");
  writeFileSync(join(application, "package.json"), JSON.stringify({ private: true, type: "module" }));
  run(["install", "--ignore-scripts", rootPackage, platformPackage], application);
  const cjs = spawnSync(process.execPath, ["-e", "const sdk=require('listen-config'); if(typeof sdk.Policy!=='function') process.exit(1)"], { cwd: application, stdio: "inherit" });
  if (cjs.status !== 0) throw new Error("CommonJS package smoke test failed");
  const esm = spawnSync(process.execPath, ["--input-type=module", "-e", "import {Policy} from 'listen-config'; if(typeof Policy!=='function') process.exit(1)"], { cwd: application, stdio: "inherit" });
  if (esm.status !== 0) throw new Error("ES module package smoke test failed");
  console.log(`package smoke test passed for ${platform}`);
} finally {
  rmSync(platformBinary, { force: true });
  rmSync(temporary, { recursive: true, force: true });
}
