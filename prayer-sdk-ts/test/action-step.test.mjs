import test from "node:test";
import assert from "node:assert/strict";
import {resolveActionStep} from "../dist/src/index.js";

test("an admitted step retains custody across a miss, a conflict and a late native receipt", async () => {
  let id = null, nativeSuccess = false;
  const reader = {
    lookupRun: async (...args) => {
      assert.deepEqual(args.slice(0,4),["pilot","actions","step",[{type:"wait",request:{ticks:1}}]]);
      return id;
    },
    advanced:{api:{getActionRun:async(botId,runId)=>({botId,runId,status:"succeeded",outcome:{status:"succeeded"},
      progress:{disposition:"complete",reason:"confirmed",nativeSuccess,interrupt:false}})}}
  };
  const step = {botId:"pilot",key:"step",actions:[{type:"wait",request:{ticks:1}}],runId:"original",deadline:100};
  let now = 1;
  const observe = () => resolveActionStep(reader,step,{now:()=>now,signal:new AbortController().signal,validate(){}});
  assert.equal((await observe()).state,"waiting");
  now = 100;
  assert.equal((await observe()).state,"escalated");
  id = "foreign";
  assert.equal((await observe()).state,"conflict");
  id = "original";
  assert.equal((await observe()).state,"escalated");
  nativeSuccess = true;
  assert.equal((await observe()).state,"confirmed");
});
