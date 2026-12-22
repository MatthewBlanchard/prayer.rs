/**
 * Lightweight Node 24 module resolve hook mapping relative `.js` imports to `.ts`
 * siblings when running TypeScript sources directly without a build step.
 *
 * Usage:
 *   node --import ./setpoint/ts-loader.ts setpoint/daemon.ts
 *   node --import ./setpoint/ts-loader.ts setpoint/smctl.ts status
 *   node --import ./setpoint/ts-loader.ts --test setpoint/tests/*.test.ts
 */

import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import { fileURLToPath } from "node:url";

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (
      (specifier.startsWith("./") || specifier.startsWith("../")) &&
      specifier.endsWith(".js") &&
      context.parentURL?.startsWith("file:")
    ) {
      const tsSpecifier = `${specifier.slice(0, -3)}.ts`;
      const candidateUrl = new URL(tsSpecifier, context.parentURL);
      if (existsSync(fileURLToPath(candidateUrl))) {
        return nextResolve(tsSpecifier, context);
      }
    }
    return nextResolve(specifier, context);
  },
});
