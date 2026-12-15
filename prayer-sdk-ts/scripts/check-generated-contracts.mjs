import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "../..");
const generated = readFileSync(resolve(root, "prayer-sdk-ts/src/generated/types.ts"), "utf8");

// These are upstream or workflow-owned JSON bags whose keys are not a stable
// Prayer contract. Every other generated public declaration must be typed.
const opaqueContracts = new Map([
  ["RuntimeGalaxySystemInfoDto", "SpaceMolt survey signatures and wildlife summaries have no published stable shape."],
  ["CatalogShip", "SpaceMolt's generated required_items catalog field is intentionally open JSON."],
  ["V1ErrorDetail", "Error details vary by error code and are intentionally open JSON."],
  ["V2GameStateModulesItem", "SpaceMolt module stats are a server-defined stat bag."],
  ["V2GameStatePlayer", "SpaceMolt player stats are a server-defined stat bag."],
]);

for (const declaration of generated.matchAll(/^export (?:interface|type) (\w+).*\bunknown\b.*$/gm)) {
  const [, name] = declaration;
  if (!opaqueContracts.has(name)) {
    throw new Error(`Unexpected unknown in generated public contract ${name}`);
  }
}
