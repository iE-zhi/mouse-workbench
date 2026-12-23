"use strict";
const test=require("node:test"), assert=require("node:assert/strict");
const {compareBatch}=require("./native-batch.cjs");
const row={id:"left_down_up",kind:"button",reference:"ref.json",candidate:"candidate.json"};
const click=[{tMs:0,edge:"down",button:0,modifiers:0,clickCount:1},{tMs:20,edge:"up",button:0,modifiers:0,clickCount:1}];
test("batch separates unrun, empty, incomplete and structurally matching samples",()=>{
  const report=compareBatch({referenceVersion:"1.7.9171",cases:[
    row,{...row,id:"not_run",candidate:null},{...row,id:"empty",candidate:"empty.json"},
    {...row,id:"unpaired",candidate:"onlyup.json"}
  ]},name=>name==="empty.json"?[]:name==="onlyup.json"?click.slice(1):click);
  assert.deepEqual(report.cases.map(c=>c.state),["same_structure","missing_sample","empty_sample","observed_difference"]);
  assert.equal(report.parityVerified,false);
  assert.equal(report.cases[3].observed.firstMismatch.index,0);
});
test("batch rejects incorrect reference, traversal and duplicate cases",()=>{
  const run=cases=>compareBatch({referenceVersion:"1.7.9171",cases},()=>click);
  assert.throws(()=>run([{...row,reference:"../ref.json"}]));
  assert.throws(()=>run([row,row]));
  assert.throws(()=>compareBatch({referenceVersion:"1.7.4690",cases:[row]},()=>click));
});

test("an absent capture file does not hide comparisons from completed cases",()=>{
  const manifest={referenceVersion:"1.7.9171",cases:[
    {...row,id:"absent_reference",reference:"absent.json"},
    {...row,id:"both_absent",reference:"absent.json",candidate:null},row
  ]};
  const report=compareBatch(manifest,name=>{
    if(name==="absent.json") throw Object.assign(Error("file missing"),{code:"ENOENT"});
    return click;
  });
  assert.deepEqual(report.cases.map(({state,missingSides})=>[state,missingSides]),[
    ["missing_sample",["reference"]],["missing_sample",["reference","candidate"]],["same_structure",undefined]
  ]);
  assert.throws(()=>compareBatch(manifest,()=>{throw Object.assign(Error("permission denied"),{code:"EACCES"});}),/permission denied/);
});
