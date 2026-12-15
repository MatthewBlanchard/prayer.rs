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
      progress:{actionIndex:0,disposition:"complete",reason:"confirmed",nativeSuccess,interrupt:false}})}}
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

test("refusal requires both original action indices and a single-action intent",async()=>{
  const action={type:"wait",request:{ticks:1}};
  const options={signal:new AbortController().signal,validate(){},now:()=>1};
  const step={botId:"pilot",key:"step",actions:action,runId:"original",deadline:10};
  for(const [outcomeIndex,progressIndex,expected] of [
    [0,0,"refused"],[1,0,"conflict"],[0,1,"conflict"],[-1,0,"conflict"],[undefined,0,"conflict"],[0,undefined,"waiting"],
  ]){
    const reader={lookupRun:async()=>"original",advanced:{api:{getActionRun:async(botId,runId)=>({
      botId,runId,status:"failed",outcome:{status:"failed",action_index:outcomeIndex},
      progress:{actionIndex:progressIndex,disposition:"stop",reason:"refused",nativeSuccess:false,interrupt:false}
    })}}};
    assert.equal((await resolveActionStep(reader,step,options)).state,expected);
  }
  for(const actions of [[],[action,action]]){
    const reader={lookupRun:()=>assert.fail("A partial batch cannot prove a single step")};
    assert.equal((await resolveActionStep(reader,{...step,actions},options)).state,"conflict");
  }
});
