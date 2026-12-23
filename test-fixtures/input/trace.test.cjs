"use strict";
const test=require("node:test"), assert=require("node:assert/strict");
const {summarize,compare}=require("./trace.cjs");
const wheel=(t,x,y,mode=0,mods=0)=>({kind:"wheel",t,x,y,mode,mods});
const sample=(...events)=>({schema:1,events});
test("pixel/line units and modifier groups are not mixed",()=>{
  const s=summarize(sample(wheel(1,-2,0),wheel(12,0,5,1),wheel(23,0,9,0,2)));
  assert.deepEqual(s.wheel,{"0:0":{x:-2,y:0,count:1},"0:2":{x:0,y:9,count:1},"1:0":{x:0,y:5,count:1}});
  assert.equal(s.wheelSpanMs,22);
});
test("compares delivered button order and reports wheel differences without declaring parity",()=>{
  const left=sample({kind:"pointerdown",t:0,button:0,mods:0},wheel(1,0,5));
  const right=sample({kind:"pointerdown",t:0,button:2,mods:0},wheel(12,0,10));
  const {delta}=compare(left,right);
  assert.deepEqual(delta.wheel,{"0:0":{x:0,y:5,count:0}});
  assert.equal(delta.sameButtonSequence,false);
  assert.equal(compare(sample(),left).delta.wheelSpanMs,null);
});
test("rejects malformed or out-of-order trace",()=>{
  assert.throws(()=>summarize(sample(wheel(10,0,1),wheel(9,0,1))));
  assert.throws(()=>summarize(sample({kind:"keydown",t:0,mods:0})));
  assert.throws(()=>summarize(sample(wheel(1,NaN,0))));
});
test("identical net wheel totals can hide a reversal and a timing difference",()=>{
  const left=sample(wheel(1,0,1),wheel(9,0,1));
  const right=sample(wheel(1,0,5),wheel(20,0,-3));
  const {delta}=compare(left,right);
  assert.deepEqual(delta.wheel["0:0"],{x:0,y:0,count:0});
  assert.deepEqual(delta.wheelSignature["0:0"],{
    distance:{x:0,y:6},changes:{x:0,y:1},intervalP50Ms:11,intervalP95Ms:11
  });
});
test("wheel timing comparisons stay inside each unit and modifier group",()=>{
  const left=sample(wheel(1,1,0),wheel(4,0,2,1),wheel(10,1,0));
  const right=sample(wheel(1,1,0),wheel(5,0,2,1),wheel(15,1,0,0,1));
  const {left:summary,delta}=compare(left,right);
  assert.equal(summary.wheelSignature["0:0"].intervalP95Ms,9);
  assert.equal(delta.wheelSignature["0:0"].intervalP95Ms,null);
  assert.equal(delta.wheelSignature["1:0"].intervalP50Ms,null);
});
