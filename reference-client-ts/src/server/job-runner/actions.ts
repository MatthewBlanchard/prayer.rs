import { actions as commands, go, mine } from "@prayer/sdk";
import type { Action } from "@prayer/sdk/types";
import type { JobConfig } from "./types.js";

const token = (name: string, value: unknown): string => {
  const text = String(value ?? "").trim();
  if (!/^[A-Za-z0-9][A-Za-z0-9_-]*$/.test(text)) throw new Error(`${name} must be an explicit identifier`);
  return text;
};

export function actionsFor(config: JobConfig): Action[] {
  switch (config.kind) {
    case "navigate":
      return [go({ kind: "identifier", value: token("destination", config["destination"]) })];
    case "mine": {
      const ore = token("resourceId", config["resourceId"]);
      const steps: Action[] = [];
      if (config["miningPoi"]) steps.push(go({ kind: "identifier", value: token("miningPoi", config["miningPoi"]) }));
      steps.push(mine(ore));
      if (config["disposition"] === "space") {
        steps.push(commands.transfer({ subject: { kind: "all_cargo" }, from: { kind: "cargo" }, to: { kind: "space", id: null } }));
        return steps;
      }
      const destination = token("destinationPoi", config["destinationPoi"]);
      steps.push(go({ kind: "identifier", value: destination }));
      steps.push(
        commands.transfer({
          subject: { kind: "all_cargo" },
          from: { kind: "cargo" },
          to: config["storageTarget"] === "faction" ? { kind: "faction" } : { kind: "storage" },
        }),
      );
      steps.push(commands.refuel());
      return steps;
    }
    default:
      throw new Error(`${config.kind} uses the economy runner`);
  }
}
