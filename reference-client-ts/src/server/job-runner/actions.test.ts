import assert from "node:assert/strict";
import test from "node:test";
import { actionsFor } from "./actions.js";

test("builds canonical navigation and bounded mining action batches", () => {
  assert.deepEqual(actionsFor({ kind: "navigate", botIds: ["a"], destination: "poi-1" }), [
    { type: "go", request: { destination: { kind: "identifier", value: "poi-1" } } },
  ]);
  assert.deepEqual(actionsFor({ kind: "mine", botIds: ["a"], resourceId: "iron", quantity: 50, disposition: "storage", destinationPoi: "base" }), [
    { type: "mine", request: { resource: "iron" } },
    { type: "go", request: { destination: { kind: "identifier", value: "base" } } },
    { type: "transfer", request: { subject: { kind: "all_cargo" }, from: { kind: "cargo" }, to: { kind: "storage" } } },
    { type: "refuel", request: { target: null, quantity: null, item: null } },
  ]);
  assert.deepEqual(
    actionsFor({ kind: "mine", botIds: ["a"], resourceId: "iron", quantity: 50, disposition: "storage", destinationPoi: "base", storageTarget: "faction" }),
    [
      { type: "mine", request: { resource: "iron" } },
      { type: "go", request: { destination: { kind: "identifier", value: "base" } } },
      { type: "transfer", request: { subject: { kind: "all_cargo" }, from: { kind: "cargo" }, to: { kind: "faction" } } },
      { type: "refuel", request: { target: null, quantity: null, item: null } },
    ],
  );
});

test("rejects invalid identifiers in generated action targets", () => {
  assert.throws(() => actionsFor({ kind: "navigate", botIds: ["a"], destination: "home; self_destruct" }), /explicit identifier/);
});
