import { readFileSync, mkdtempSync, mkdirSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";

const sdk = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const temp = mkdtempSync(join(tmpdir(), "prayer-sdk-package-"));
const cache = join(temp, "npm-cache");
const run = (command, args, cwd) => {
  const result = spawnSync(command, args, { cwd, stdio: "inherit", shell: process.platform === "win32" });
  if (result.status !== 0) throw new Error(`${command} ${args.join(" ")} failed with ${result.status}`);
};

try {
  run("npm", ["run", "build"], sdk);
  run("npm", ["pack", "--pack-destination", temp, "--cache", cache], sdk);
  const tarball = join(temp, "prayer-sdk-0.1.0-alpha.0.tgz");
  const fixture = join(temp, "consumer");
  mkdirSync(fixture);
  writeFileSync(join(fixture, "package.json"), JSON.stringify({ private: true, type: "module" }));
  run("npm", ["install", "--ignore-scripts", "--package-lock=false", "--cache", cache, tarball], fixture);
  writeFileSync(join(fixture, "node.mjs"), 'import { Prayer } from "@prayer/sdk";\nif (typeof Prayer.connect !== "function") throw new Error("root import failed");\n');
  run("node", ["node.mjs"], fixture);
  writeFileSync(join(fixture, "types.ts"), 'import { Prayer, wait, type ActionRun } from "@prayer/sdk";\nimport type { StateResponse } from "@prayer/sdk/types";\nimport { PrayerApi } from "@prayer/sdk/api";\nconst action = wait(1);\nconst connect = Prayer.connect;\nconst api: typeof PrayerApi = PrayerApi;\nconst consume = (run: ActionRun, state: StateResponse) => [run.id, state, action, connect, api] as const;\nvoid consume;\n');
  const readme = readFileSync(resolve(sdk, "../README.md"), "utf8");
  const snippets = [...readme.matchAll(/^```ts\r?\n([\s\S]*?)^```/gm)];
  if (!snippets.length) throw new Error("README TypeScript example missing");
  const examples = snippets.map(([, source], index) => {
    const name = "readme-" + index + ".mts";
    writeFileSync(join(fixture, name), source);
    return name;
  });
  run(resolve(sdk, "node_modules/.bin/tsc"), ["--noEmit", "--strict", "--target", "ES2022", "--module", "NodeNext", "--moduleResolution", "NodeNext", "types.ts", ...examples], fixture);
} finally {
  rmSync(temp, { recursive: true, force: true });
}
