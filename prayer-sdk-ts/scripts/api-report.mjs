import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const declarations = [
  "jobs.d.ts", "actions.d.ts", "client.d.ts", "conveniences.d.ts", "errors.d.ts",
  "transport.d.ts", "index.d.ts", "api.d.ts", "types.d.ts",
];
const hashed = ["generated/api.d.ts", "generated/types.d.ts"];
const readReportText = (path) => readFileSync(path, "utf8").replaceAll("\r\n", "\n");
const digest = (text) => createHash("sha256").update(text).digest("hex");
const report = [
  ...declarations.map((file) => `// ${file}\n${readReportText(resolve(root, "dist/src", file)).trim()}\n`),
  ...hashed.map((file) => `// ${file} sha256:${digest(readReportText(resolve(root, "dist/src", file)).trim())}\n`),
].join("\n");
const destination = resolve(root, "api-report.d.ts");
if (process.argv.includes("--write")) writeFileSync(destination, report);
else if (readReportText(destination) !== report) {
  throw new Error("TypeScript public API changed; review it and run `npm run api:report`");
}
